use std::env;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};

pub struct TerminalSession {
    default_title: String,
    custom_title: Option<String>,
    parser: Arc<Mutex<vt100::Parser>>,
    writer: Box<dyn Write + Send>,
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
    alive: Arc<AtomicBool>,
    last_activity: Arc<Mutex<Instant>>,
    size: (u16, u16),
}

impl TerminalSession {
    pub fn spawn(cwd: &Path, title: String, rows: u16, cols: u16) -> io::Result<Self> {
        let rows = rows.max(2);
        let cols = cols.max(10);

        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(io::Error::other)?;

        let shell = default_shell();
        let mut cmd = CommandBuilder::new(&shell);
        cmd.cwd(cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");

        let child = pair.slave.spawn_command(cmd).map_err(io::Error::other)?;
        let mut reader = pair.master.try_clone_reader().map_err(io::Error::other)?;
        let writer = pair.master.take_writer().map_err(io::Error::other)?;

        let parser = Arc::new(Mutex::new(vt100::Parser::new(rows, cols, 1000)));
        let alive = Arc::new(AtomicBool::new(true));
        let last_activity = Arc::new(Mutex::new(Instant::now()));

        let parser_bg = Arc::clone(&parser);
        let alive_bg = Arc::clone(&alive);
        let activity_bg = Arc::clone(&last_activity);
        thread::spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if let Ok(mut p) = parser_bg.lock() {
                            p.process(&buf[..n]);
                        }
                        if let Ok(mut ts) = activity_bg.lock() {
                            *ts = Instant::now();
                        }
                    }
                }
            }
            alive_bg.store(false, Ordering::Relaxed);
        });

        Ok(Self {
            default_title: title,
            custom_title: None,
            parser,
            writer,
            master: pair.master,
            child,
            alive,
            last_activity,
            size: (rows, cols),
        })
    }

    pub fn display_title(&self) -> String {
        if let Some(custom) = &self.custom_title {
            return custom.clone();
        }
        if let Ok(parser) = self.parser.lock() {
            let osc_title = parser.screen().title().trim();
            if !osc_title.is_empty() {
                return osc_title.to_string();
            }
        }
        self.default_title.clone()
    }

    pub fn set_custom_title(&mut self, title: String) {
        self.custom_title = Some(title);
    }

    pub fn is_busy(&self) -> bool {
        self.last_activity
            .lock()
            .map(|ts| ts.elapsed() < Duration::from_secs(2))
            .unwrap_or(false)
    }

    pub fn idle_age(&self) -> String {
        let secs = self
            .last_activity
            .lock()
            .map(|ts| ts.elapsed().as_secs())
            .unwrap_or(0);
        if secs < 60 {
            format!("{secs}s")
        } else if secs < 3600 {
            format!("{}m", secs / 60)
        } else if secs < 86400 {
            format!("{}h", secs / 3600)
        } else {
            format!("{}d", secs / 86400)
        }
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Relaxed)
    }

    pub fn write_key(&mut self, key: KeyEvent) {
        if let Some(bytes) = encode_key(key) {
            let _ = self.writer.write_all(&bytes);
            let _ = self.writer.flush();
            if let Ok(mut ts) = self.last_activity.lock() {
                *ts = Instant::now();
            }
        }
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        let rows = rows.max(2);
        let cols = cols.max(10);
        if self.size == (rows, cols) {
            return;
        }
        self.size = (rows, cols);
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
        if let Ok(mut p) = self.parser.lock() {
            p.set_size(rows, cols);
        }
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, focused: bool) {
        let Ok(parser) = self.parser.lock() else {
            return;
        };
        let screen = parser.screen();
        let buf = frame.buffer_mut();

        for row in 0..area.height {
            for col in 0..area.width {
                let Some(cell) = screen.cell(row, col) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let x = area.x + col;
                let y = area.y + row;
                let target = &mut buf[(x, y)];
                let contents = cell.contents();
                target.set_symbol(if contents.is_empty() { " " } else { &contents });
                target.set_style(cell_style(cell));
            }
        }

        if focused && !screen.hide_cursor() {
            let (cy, cx) = screen.cursor_position();
            if cy < area.height && cx < area.width {
                frame.set_cursor_position(Position::new(area.x + cx, area.y + cy));
            }
        }
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

fn default_shell() -> String {
    env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "cmd.exe".into()
            } else {
                "/bin/sh".into()
            }
        })
}

fn cell_style(cell: &vt100::Cell) -> Style {
    let mut fg = map_color(cell.fgcolor());
    let mut bg = map_color(cell.bgcolor());
    if cell.inverse() {
        std::mem::swap(&mut fg, &mut bg);
    }

    let mut style = Style::new();
    if let Some(c) = fg {
        style = style.fg(c);
    }
    if let Some(c) = bg {
        style = style.bg(c);
    }
    if cell.bold() {
        style = style.add_modifier(Modifier::BOLD);
    }
    if cell.italic() {
        style = style.add_modifier(Modifier::ITALIC);
    }
    if cell.underline() {
        style = style.add_modifier(Modifier::UNDERLINED);
    }
    style
}

fn map_color(color: vt100::Color) -> Option<Color> {
    match color {
        vt100::Color::Default => None,
        vt100::Color::Idx(i) => Some(Color::Indexed(i)),
        vt100::Color::Rgb(r, g, b) => Some(Color::Rgb(r, g, b)),
    }
}

fn encode_key(key: KeyEvent) -> Option<Vec<u8>> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);

    let bytes = match key.code {
        KeyCode::Enter => vec![b'\r'],
        KeyCode::Backspace => vec![0x7f],
        KeyCode::Tab => vec![b'\t'],
        KeyCode::BackTab => b"\x1b[Z".to_vec(),
        KeyCode::Esc => vec![0x1b],
        KeyCode::Up => b"\x1b[A".to_vec(),
        KeyCode::Down => b"\x1b[B".to_vec(),
        KeyCode::Right => b"\x1b[C".to_vec(),
        KeyCode::Left => b"\x1b[D".to_vec(),
        KeyCode::Home => b"\x1b[H".to_vec(),
        KeyCode::End => b"\x1b[F".to_vec(),
        KeyCode::Delete => b"\x1b[3~".to_vec(),
        KeyCode::PageUp => b"\x1b[5~".to_vec(),
        KeyCode::PageDown => b"\x1b[6~".to_vec(),
        KeyCode::Char(c) if ctrl => {
            let lower = c.to_ascii_lowercase();
            if lower.is_ascii_lowercase() {
                vec![(lower as u8) - b'a' + 1]
            } else {
                return None;
            }
        }
        KeyCode::Char(c) => {
            let mut out = Vec::new();
            if alt {
                out.push(0x1b);
            }
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            out
        }
        _ => return None,
    };

    Some(bytes)
}
