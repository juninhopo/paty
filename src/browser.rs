use std::env;
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::fs::symlink;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::{Deserialize, Serialize};

const IMAGE_ID_BASE: u32 = 0x0050_0000;

#[derive(Clone)]
pub struct BrowserFrame {
    pub shm: String,
    pub width: u32,
    pub height: u32,
    pub cols: u16,
    pub rows: u16,
    pub generation: u64,
}

enum BrowserEvent {
    Ready,
    Frame(BrowserFrame),
    Title(String),
    Clipboard(String),
    Error(String),
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum ToGuest {
    Init {
        #[serde(rename = "cols")]
        columns: u16,
        rows: u16,
        width: u32,
        height: u32,
        cell: [u16; 2],
        #[serde(rename = "imageId")]
        image_id: u32,
        transport: &'static str,
        focused: bool,
    },
    Size {
        #[serde(rename = "cols")]
        columns: u16,
        rows: u16,
        width: u32,
        height: u32,
        cell: [u16; 2],
    },
    Key {
        key: String,
        kind: &'static str,
        text: String,
        mods: GuestMods,
    },
    Paste {
        text: String,
    },
    Mouse {
        kind: &'static str,
        button: &'static str,
        mods: GuestMods,
        x: u32,
        y: u32,
    },
    Focus {
        focused: bool,
    },
    Visible {
        value: bool,
    },
}

#[derive(Clone, Copy, Default, Serialize)]
struct GuestMods {
    shift: bool,
    alt: bool,
    ctrl: bool,
    #[serde(rename = "super")]
    super_key: bool,
}

impl GuestMods {
    fn from(m: KeyModifiers) -> Self {
        Self {
            shift: m.contains(KeyModifiers::SHIFT),
            alt: m.contains(KeyModifiers::ALT),
            ctrl: m.contains(KeyModifiers::CONTROL),
            super_key: m.contains(KeyModifiers::SUPER),
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum FromGuest {
    Join {},
    Frame {
        shm: String,
        width: u32,
        height: u32,
        #[serde(rename = "cols")]
        columns: u16,
        rows: u16,
        #[serde(default)]
        generation: u64,
    },
    Title {
        text: String,
    },
    Clipboard {
        text: String,
    },
    #[serde(other)]
    Other,
}

pub struct BrowserView {
    pub id: u32,
    pub project_path: PathBuf,
    pub title: String,
    pub image_id: u32,
    pub latest_frame: Option<BrowserFrame>,
    pub displayed_gen: Option<u64>,
    pub ready: bool,
    pub error: Option<String>,
    size: (u16, u16),
    socket_path: PathBuf,
    tty_path: PathBuf,
    child: Child,
    tx_to_guest: Sender<ToGuest>,
    rx_from_guest: Receiver<BrowserEvent>,
}

impl BrowserView {
    pub fn spawn(
        id: u32,
        project_path: PathBuf,
        url: String,
        title: String,
        cols: u16,
        rows: u16,
    ) -> io::Result<Self> {
        let cols = cols.max(20);
        let rows = rows.max(6);
        let image_id = IMAGE_ID_BASE + id;
        let sock = env::temp_dir().join(format!("paty-browser-{}-{id}.sock", std::process::id()));
        let tty = env::temp_dir().join(format!("paty-browser-{}-{id}.tty", std::process::id()));
        let _ = fs::remove_file(&sock);
        let _ = fs::remove_file(&tty);
        symlink("/dev/null", &tty)?;
        let listener = UnixListener::bind(&sock)?;
        listener.set_nonblocking(true)?;

        let mut cmd = Command::new("terminal-browser");
        cmd.arg("open")
            .arg(&url)
            .env_remove("PIXEL_PANE")
            .env("PIXEL_EMBED", &sock)
            .env("PIXEL_TTY", &tty)
            .env("TERMINAL_BROWSER_START_PAGE", "1")
            .env("TERMINAL_BROWSER_COPY_ON_SELECT", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0);
        let child = cmd.spawn()?;

        let (tx_ev, rx_ev) = mpsc::channel();
        let (tx_cmd, rx_cmd) = mpsc::channel::<ToGuest>();
        let (cell_w, cell_h) = detect_cell_pixels();

        thread::spawn(move || {
            run_bridge(
                listener,
                rx_cmd,
                tx_ev,
                cols,
                rows,
                cell_w,
                cell_h,
                image_id,
            );
        });

        Ok(Self {
            id,
            project_path,
            title,
            image_id,
            latest_frame: None,
            displayed_gen: None,
            ready: false,
            error: None,
            size: (cols, rows),
            socket_path: sock,
            tty_path: tty,
            child,
            tx_to_guest: tx_cmd,
            rx_from_guest: rx_ev,
        })
    }

    pub fn poll(&mut self) -> Option<String> {
        let mut copied = None;
        while let Ok(ev) = self.rx_from_guest.try_recv() {
            match ev {
                BrowserEvent::Ready => self.ready = true,
                BrowserEvent::Frame(f) => {
                    if self
                        .latest_frame
                        .as_ref()
                        .is_none_or(|prev| f.generation >= prev.generation)
                    {
                        self.latest_frame = Some(f);
                    }
                }
                BrowserEvent::Title(t) => {
                    let clean = t.trim();
                    if !clean.is_empty() {
                        self.title = clean.to_string();
                    }
                }
                BrowserEvent::Clipboard(text) => copied = Some(text),
                BrowserEvent::Error(err) => self.error = Some(err),
            }
        }
        copied
    }

    pub fn sync_size(&mut self, cols: u16, rows: u16) {
        let cols = cols.max(20);
        let rows = rows.max(6);
        if self.size == (cols, rows) {
            return;
        }
        self.size = (cols, rows);
        let (cw, ch) = detect_cell_pixels();
        let _ = self.tx_to_guest.send(ToGuest::Size {
            columns: cols,
            rows,
            width: cols as u32 * cw as u32,
            height: rows as u32 * ch as u32,
            cell: [cw, ch],
        });
    }

    pub fn set_visible(&self, value: bool) {
        let _ = self.tx_to_guest.send(ToGuest::Visible { value });
    }

    pub fn set_focused(&self, focused: bool) {
        let _ = self.tx_to_guest.send(ToGuest::Focus { focused });
    }

    pub fn send_key(&self, key: KeyEvent) {
        let Some((name, text)) = map_key_name(key.code) else {
            return;
        };
        let _ = self.tx_to_guest.send(ToGuest::Key {
            key: name,
            kind: "press",
            text,
            mods: GuestMods::from(key.modifiers),
        });
    }

    pub fn send_paste(&self, text: String) {
        let _ = self.tx_to_guest.send(ToGuest::Paste { text });
    }

    pub fn send_mouse(
        &self,
        kind: &'static str,
        button: &'static str,
        mods: KeyModifiers,
        rel_col: u16,
        rel_row: u16,
    ) {
        let (cw, ch) = detect_cell_pixels();
        let x = rel_col as u32 * cw as u32 + (cw as u32 / 2);
        let y = rel_row as u32 * ch as u32 + (ch as u32 / 2);
        let _ = self.tx_to_guest.send(ToGuest::Mouse {
            kind,
            button,
            mods: GuestMods::from(mods),
            x,
            y,
        });
    }

    pub fn kitty_display_seq(&self, screen_x: u16, screen_y: u16) -> Option<(u64, String)> {
        let f = self.latest_frame.as_ref()?;
        let b64 = base64_encode(f.shm.as_bytes());
        let seq = format!(
            "\x1b[s\x1b[{};{}H\x1b_Ga=T,f=32,s={},v={},t=s,i={},c={},r={},q=2;{}\x1b\\\x1b[u",
            screen_y + 1,
            screen_x + 1,
            f.width,
            f.height,
            self.image_id,
            f.cols,
            f.rows,
            b64
        );
        Some((f.generation, seq))
    }

    pub fn kitty_delete_seq(&self) -> String {
        format!("\x1b_Ga=d,d=I,i={},q=2\x1b\\", self.image_id)
    }
}

impl Drop for BrowserView {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_file(&self.socket_path);
        let _ = fs::remove_file(&self.tty_path);
    }
}

#[allow(clippy::too_many_arguments)]
fn run_bridge(
    listener: UnixListener,
    rx_cmd: Receiver<ToGuest>,
    tx_ev: Sender<BrowserEvent>,
    cols: u16,
    rows: u16,
    cell_w: u16,
    cell_h: u16,
    image_id: u32,
) {
    let deadline = Instant::now() + Duration::from_secs(8);
    let stream = loop {
        match listener.accept() {
            Ok((s, _)) => break s,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    let _ = tx_ev.send(BrowserEvent::Error(
                        "terminal-browser timed out connecting".into(),
                    ));
                    return;
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                let _ = tx_ev.send(BrowserEvent::Error(e.to_string()));
                return;
            }
        }
    };

    let _ = stream.set_nonblocking(false);
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };

    let tx_writer = tx_ev.clone();
    thread::spawn(move || {
        while let Ok(msg) = rx_cmd.recv() {
            if write_json_line(&mut writer, &msg).is_err() {
                let _ = tx_writer.send(BrowserEvent::Error("browser disconnected".into()));
                break;
            }
        }
    });

    let Ok(mut init_writer) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let mut initialized = false;

    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => {
                let _ = tx_ev.send(BrowserEvent::Error("terminal-browser closed".into()));
                break;
            }
            Ok(_) => {}
        }

        let Ok(msg) = serde_json::from_str::<FromGuest>(&line) else {
            continue;
        };
        match msg {
            FromGuest::Join {} if !initialized => {
                initialized = true;
                let init = ToGuest::Init {
                    columns: cols,
                    rows,
                    width: cols as u32 * cell_w as u32,
                    height: rows as u32 * cell_h as u32,
                    cell: [cell_w, cell_h],
                    image_id,
                    transport: "host",
                    focused: true,
                };
                if write_json_line(&mut init_writer, &init).is_err() {
                    break;
                }
                let _ = tx_ev.send(BrowserEvent::Ready);
            }
            FromGuest::Frame {
                shm,
                width,
                height,
                columns,
                rows,
                generation,
            } => {
                let _ = tx_ev.send(BrowserEvent::Frame(BrowserFrame {
                    shm,
                    width,
                    height,
                    cols: columns,
                    rows,
                    generation,
                }));
            }
            FromGuest::Title { text } => {
                let _ = tx_ev.send(BrowserEvent::Title(text));
            }
            FromGuest::Clipboard { text } => {
                let _ = tx_ev.send(BrowserEvent::Clipboard(text));
            }
            _ => {}
        }
    }
}

fn write_json_line(w: &mut UnixStream, msg: &ToGuest) -> io::Result<()> {
    let mut bytes =
        serde_json::to_vec(msg).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    bytes.push(b'\n');
    w.write_all(&bytes)?;
    w.flush()
}

pub fn detect_cell_pixels() -> (u16, u16) {
    if let Ok(ws) = crossterm::terminal::window_size()
        && ws.columns > 0
        && ws.rows > 0
        && ws.width > 0
        && ws.height > 0
    {
        let cw = (ws.width / ws.columns).max(4);
        let ch = (ws.height / ws.rows).max(8);
        return (cw, ch);
    }
    (16, 32)
}

fn map_key_name(code: KeyCode) -> Option<(String, String)> {
    let (name, text) = match code {
        KeyCode::Enter => ("enter".into(), String::new()),
        KeyCode::Backspace => ("backspace".into(), String::new()),
        KeyCode::Tab => ("tab".into(), String::new()),
        KeyCode::Esc => ("escape".into(), String::new()),
        KeyCode::Left => ("left".into(), String::new()),
        KeyCode::Right => ("right".into(), String::new()),
        KeyCode::Up => ("up".into(), String::new()),
        KeyCode::Down => ("down".into(), String::new()),
        KeyCode::Home => ("home".into(), String::new()),
        KeyCode::End => ("end".into(), String::new()),
        KeyCode::PageUp => ("pageup".into(), String::new()),
        KeyCode::PageDown => ("pagedown".into(), String::new()),
        KeyCode::Delete => ("delete".into(), String::new()),
        KeyCode::Char(c) => (c.to_string(), c.to_string()),
        _ => return None,
    };
    Some((name, text))
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

pub fn is_available() -> bool {
    Command::new("which")
        .arg("terminal-browser")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

pub fn short_host(url: &str) -> String {
    let stripped = url
        .trim_start_matches("https://")
        .trim_start_matches("http://");
    stripped.split('/').next().unwrap_or(stripped).to_string()
}

pub fn has_path_match(b: &BrowserView, path: &Path) -> bool {
    b.project_path == path
}
