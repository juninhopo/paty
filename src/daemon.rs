use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::restore::{self, Foreground, Registry, SavedTerminal};
use crate::term::{TermFrame, TerminalSession};

const PROTOCOL_VERSION: u32 = 2;
const SAVE_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Clone, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: u32,
    pub path: PathBuf,
    pub title: String,
    pub busy: bool,
    pub idle_secs: u64,
    pub scroll_offset: usize,
    #[serde(default)]
    pub needs_attention: bool,
    #[serde(default)]
    pub sleeping: bool,
}

#[derive(Serialize, Deserialize)]
pub enum Request {
    Ping,
    New {
        path: PathBuf,
        title: String,
        rows: u16,
        cols: u16,
        #[serde(default)]
        pixel_width: u16,
        #[serde(default)]
        pixel_height: u16,
    },
    Close {
        id: u32,
    },
    CloseProject {
        path: PathBuf,
    },
    Rename {
        id: u32,
        title: String,
    },
    Input {
        id: u32,
        bytes: Vec<u8>,
    },
    Resize {
        id: u32,
        rows: u16,
        cols: u16,
        #[serde(default)]
        pixel_width: u16,
        #[serde(default)]
        pixel_height: u16,
    },
    Scroll {
        id: u32,
        delta: isize,
        #[serde(default)]
        col: u16,
        #[serde(default)]
        row: u16,
    },
    Mouse {
        id: u32,
        code: u8,
        col: u16,
        row: u16,
        pressed: bool,
    },
    Ack {
        id: u32,
    },
    List,
    Snapshot {
        id: u32,
    },
    Shutdown,
}

#[derive(Serialize, Deserialize)]
pub enum Response {
    Ok,
    Pong(u32),
    Opened(u32),
    Err(String),
    Sessions(Vec<SessionSummary>),
    Frame(Option<TermFrame>),
}

struct StoredSession {
    path: PathBuf,
    term: TerminalSession,
    sleeping: Option<Sleeping>,
}

/// A restored agent that has not been resumed yet; it wakes when its terminal is first viewed.
struct Sleeping {
    title: String,
    resume: String,
}

impl StoredSession {
    fn wake(&mut self) {
        if let Some(sleeping) = self.sleeping.take() {
            self.term.write_raw(format!("{}\r", sleeping.resume).as_bytes());
        }
    }
}

struct ServerState {
    next_id: u32,
    sessions: BTreeMap<u32, StoredSession>,
    registry: Registry,
}

impl ServerState {
    fn restored(saved: Vec<SavedTerminal>) -> Self {
        let mut sessions = BTreeMap::new();
        for t in &saved {
            let Ok(mut term) =
                TerminalSession::spawn(&t.path, t.title.clone(), t.rows, t.cols, 0, 0)
            else {
                continue;
            };
            if t.custom_title {
                term.set_custom_title(t.title.clone());
            }
            let sleeping = t.resume.clone().map(|resume| Sleeping {
                title: t.title.clone(),
                resume,
            });
            sessions.insert(
                t.id,
                StoredSession {
                    path: t.path.clone(),
                    term,
                    sleeping,
                },
            );
        }
        Self {
            next_id: saved.iter().map(|t| t.id).max().unwrap_or(0) + 1,
            sessions,
            registry: Registry::new(saved),
        }
    }

    fn reap_dead(&mut self) {
        self.sessions.retain(|_, s| s.term.is_alive());
    }
}

pub fn socket_path() -> PathBuf {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("paty").join("daemon.sock")
}

pub fn run_server() -> io::Result<()> {
    let sock = socket_path();
    if let Some(parent) = sock.parent() {
        fs::create_dir_all(parent)?;
    }

    if sock.exists() {
        if UnixStream::connect(&sock).is_ok() {
            return Ok(());
        }
        let _ = fs::remove_file(&sock);
    }

    let listener = UnixListener::bind(&sock)?;
    listener.set_nonblocking(true)?;

    let state = Arc::new(Mutex::new(ServerState::restored(restore::load())));
    let shutdown = Arc::new(AtomicBool::new(false));

    let saver = {
        let state = Arc::clone(&state);
        let shutdown = Arc::clone(&shutdown);
        thread::spawn(move || save_loop(&state, &shutdown))
    };

    while !shutdown.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _)) => {
                let state = Arc::clone(&state);
                let shutdown = Arc::clone(&shutdown);
                thread::spawn(move || handle_client(stream, state, shutdown));
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                if let Ok(mut st) = state.lock() {
                    st.reap_dead();
                }
                thread::sleep(Duration::from_millis(50));
            }
            Err(_) => break,
        }
    }

    shutdown.store(true, Ordering::Relaxed);
    let _ = saver.join();
    if let Ok(mut st) = state.lock() {
        st.sessions.clear();
    }
    let _ = fs::remove_file(&sock);
    Ok(())
}

fn save_loop(state: &Mutex<ServerState>, shutdown: &AtomicBool) {
    let mut written = None;
    loop {
        let due = Instant::now() + SAVE_INTERVAL;
        while Instant::now() < due && !shutdown.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(100));
        }
        let stopping = shutdown.load(Ordering::Relaxed);
        if let Some(terminals) = observe_sessions(state)
            && written.as_ref() != Some(&terminals)
            && restore::save(&terminals).is_ok()
        {
            written = Some(terminals);
        }
        if stopping {
            return;
        }
    }
}

fn observe_sessions(state: &Mutex<ServerState>) -> Option<Vec<SavedTerminal>> {
    let mut foreground = Vec::new();
    let mut live = Vec::new();
    for (&id, s) in &state.lock().ok()?.sessions {
        if !s.term.is_alive() {
            continue;
        }
        let pid = s.term.foreground_pid();
        if let Some(pid) = pid {
            foreground.push(Foreground {
                pid,
                path: s.path.clone(),
                osc_title: s.term.osc_title(),
            });
        }
        let (rows, cols) = s.term.size();
        let title = match &s.sleeping {
            Some(sleeping) => sleeping.title.clone(),
            None => s.term.display_title(),
        };
        let terminal = SavedTerminal {
            id,
            path: s.path.clone(),
            title: restore::steady_title(&title).to_string(),
            custom_title: s.term.has_custom_title(),
            rows,
            cols,
            resume: s.sleeping.as_ref().map(|sleeping| sleeping.resume.clone()),
        };
        live.push((pid, terminal));
    }

    let commands = restore::resume_commands(&foreground);
    let mut st = state.lock().ok()?;
    let live = live
        .into_iter()
        .filter(|(_, t)| st.sessions.contains_key(&t.id))
        .map(|(pid, mut t)| {
            if t.resume.is_none() {
                t.resume = pid.and_then(|pid| commands.get(&pid).cloned());
            }
            t
        })
        .collect();
    st.registry.observe(live, Instant::now());
    Some(st.registry.terminals())
}

fn handle_client(
    stream: UnixStream,
    state: Arc<Mutex<ServerState>>,
    shutdown: Arc<AtomicBool>,
) {
    let _ = stream.set_nonblocking(false);
    let Ok(writer_stream) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let mut writer = writer_stream;
    let mut line = String::new();

    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }

        let response = match serde_json::from_str::<Request>(&line) {
            Ok(req) => process_request(req, &state, &shutdown),
            Err(e) => Response::Err(e.to_string()),
        };

        if let Ok(mut encoded) = serde_json::to_vec(&response) {
            encoded.push(b'\n');
            if writer.write_all(&encoded).is_err() || writer.flush().is_err() {
                break;
            }
        }

        if shutdown.load(Ordering::Relaxed) {
            break;
        }
    }
}

fn process_request(
    req: Request,
    state: &Arc<Mutex<ServerState>>,
    shutdown: &Arc<AtomicBool>,
) -> Response {
    let Ok(mut st) = state.lock() else {
        return Response::Err("lock poisoned".into());
    };
    st.reap_dead();

    match req {
        Request::Ping => Response::Pong(PROTOCOL_VERSION),
        Request::New {
            path,
            title,
            rows,
            cols,
            pixel_width,
            pixel_height,
        } => match TerminalSession::spawn(&path, title, rows, cols, pixel_width, pixel_height) {
            Ok(term) => {
                let id = st.next_id;
                st.next_id += 1;
                st.sessions.insert(id, StoredSession { path, term, sleeping: None });
                Response::Opened(id)
            }
            Err(e) => Response::Err(e.to_string()),
        },
        Request::Close { id } => {
            st.registry.forget(id);
            if st.sessions.remove(&id).is_some() {
                Response::Ok
            } else {
                Response::Err("no open terminal here".into())
            }
        }
        Request::CloseProject { path } => {
            let closed: Vec<u32> = st
                .sessions
                .iter()
                .filter(|(_, s)| s.path == path)
                .map(|(&id, _)| id)
                .collect();
            for id in closed {
                st.sessions.remove(&id);
                st.registry.forget(id);
            }
            Response::Ok
        }
        Request::Rename { id, title } => {
            if let Some(s) = st.sessions.get_mut(&id) {
                if let Some(sleeping) = &mut s.sleeping {
                    sleeping.title = title.clone();
                }
                s.term.set_custom_title(title);
                Response::Ok
            } else {
                Response::Err("no open terminal here".into())
            }
        }
        Request::Input { id, bytes } => {
            if let Some(s) = st.sessions.get_mut(&id) {
                s.wake();
                s.term.write_raw(&bytes);
            }
            Response::Ok
        }
        Request::Resize {
            id,
            rows,
            cols,
            pixel_width,
            pixel_height,
        } => {
            if let Some(s) = st.sessions.get_mut(&id) {
                s.term.resize(rows, cols, pixel_width, pixel_height);
            }
            Response::Ok
        }
        Request::Scroll {
            id,
            delta,
            col,
            row,
        } => {
            if let Some(s) = st.sessions.get_mut(&id) {
                s.term.scroll_with_mouse(delta, col, row);
            }
            Response::Ok
        }
        Request::Mouse {
            id,
            code,
            col,
            row,
            pressed,
        } => {
            if let Some(s) = st.sessions.get_mut(&id) {
                s.term.mouse_event(code, col, row, pressed);
            }
            Response::Ok
        }
        Request::Ack { id } => {
            if let Some(s) = st.sessions.get_mut(&id) {
                s.term.clear_attention();
            }
            Response::Ok
        }
        Request::List => {
            let list = st
                .sessions
                .iter()
                .map(|(&id, s)| SessionSummary {
                    id,
                    path: s.path.clone(),
                    title: match &s.sleeping {
                        Some(sleeping) => sleeping.title.clone(),
                        None => s.term.display_title(),
                    },
                    busy: s.sleeping.is_none() && s.term.is_busy(),
                    idle_secs: s.term.idle_secs(),
                    scroll_offset: s.term.scroll_offset(),
                    needs_attention: s.term.needs_attention(),
                    sleeping: s.sleeping.is_some(),
                })
                .collect();
            Response::Sessions(list)
        }
        Request::Snapshot { id } => {
            Response::Frame(st.sessions.get_mut(&id).map(|s| {
                s.wake();
                s.term.snapshot()
            }))
        }
        Request::Shutdown => {
            shutdown.store(true, Ordering::Relaxed);
            Response::Ok
        }
    }
}

pub struct DaemonClient {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
}

impl DaemonClient {
    pub fn connect_or_spawn() -> io::Result<Self> {
        let sock = socket_path();
        if let Ok(mut client) = Self::connect_raw(&sock) {
            if matches!(client.call(Request::Ping), Ok(Response::Pong(v)) if v == PROTOCOL_VERSION)
            {
                return Ok(client);
            }
            // Outdated daemon from an older build: shut it down cleanly and respawn.
            client.shutdown();
            let _ = fs::remove_file(&sock);
        }

        let exe = env::current_exe()?;
        let mut cmd = Command::new(exe);
        cmd.arg("daemon")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0);
        cmd.spawn()?;

        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if let Ok(mut client) = Self::connect_raw(&sock)
                && matches!(client.call(Request::Ping), Ok(Response::Pong(v)) if v == PROTOCOL_VERSION)
            {
                return Ok(client);
            }
            thread::sleep(Duration::from_millis(25));
        }
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "paty daemon did not start in time",
        ))
    }

    pub fn stop_if_running(keep_terminals: bool) -> io::Result<bool> {
        let sock = socket_path();
        let Ok(mut client) = Self::connect_raw(&sock) else {
            return Ok(false);
        };
        if keep_terminals {
            client.shutdown();
        } else {
            client.close_all();
        }
        Ok(true)
    }

    fn connect_raw(sock: &Path) -> io::Result<Self> {
        let stream = UnixStream::connect(sock)?;
        let writer = stream.try_clone()?;
        Ok(Self {
            reader: BufReader::new(stream),
            writer,
        })
    }

    fn call(&mut self, req: Request) -> io::Result<Response> {
        let mut encoded =
            serde_json::to_vec(&req).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        encoded.push(b'\n');
        self.writer.write_all(&encoded)?;
        self.writer.flush()?;

        let mut line = String::new();
        let n = self.reader.read_line(&mut line)?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "daemon closed connection",
            ));
        }
        serde_json::from_str(&line).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    pub fn new_terminal(
        &mut self,
        path: &Path,
        title: String,
        rows: u16,
        cols: u16,
    ) -> Result<u32, String> {
        let (pixel_width, pixel_height) = pane_pixels(rows, cols);
        match self.call(Request::New {
            path: path.to_path_buf(),
            title,
            rows,
            cols,
            pixel_width,
            pixel_height,
        }) {
            Ok(Response::Opened(id)) => Ok(id),
            Ok(Response::Err(e)) => Err(e),
            Ok(_) => Err("unexpected daemon response".into()),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn close(&mut self, id: u32) -> Result<(), String> {
        match self.call(Request::Close { id }) {
            Ok(Response::Ok) => Ok(()),
            Ok(Response::Err(e)) => Err(e),
            Ok(_) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }

    #[allow(dead_code)]
    pub fn close_project(&mut self, path: &Path) {
        let _ = self.call(Request::CloseProject {
            path: path.to_path_buf(),
        });
    }

    pub fn rename(&mut self, id: u32, title: String) -> Result<(), String> {
        match self.call(Request::Rename { id, title }) {
            Ok(Response::Ok) => Ok(()),
            Ok(Response::Err(e)) => Err(e),
            Ok(_) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn input(&mut self, id: u32, bytes: Vec<u8>) {
        let _ = self.call(Request::Input { id, bytes });
    }

    pub fn resize(&mut self, id: u32, rows: u16, cols: u16) {
        let (pixel_width, pixel_height) = pane_pixels(rows, cols);
        let _ = self.call(Request::Resize {
            id,
            rows,
            cols,
            pixel_width,
            pixel_height,
        });
    }

    pub fn scroll(&mut self, id: u32, delta: isize, col: u16, row: u16) {
        let _ = self.call(Request::Scroll {
            id,
            delta,
            col,
            row,
        });
    }

    pub fn mouse(&mut self, id: u32, code: u8, col: u16, row: u16, pressed: bool) {
        let _ = self.call(Request::Mouse {
            id,
            code,
            col,
            row,
            pressed,
        });
    }

    pub fn ack(&mut self, id: u32) {
        let _ = self.call(Request::Ack { id });
    }

    /// `None` means the daemon is unreachable, which is not the same as having no terminals.
    pub fn list(&mut self) -> Option<Vec<SessionSummary>> {
        if let Ok(Response::Sessions(list)) = self.call(Request::List) {
            return Some(list);
        }
        *self = Self::connect_raw(&socket_path()).ok()?;
        match self.call(Request::List) {
            Ok(Response::Sessions(list)) => Some(list),
            _ => None,
        }
    }

    pub fn snapshot(&mut self, id: u32) -> Option<TermFrame> {
        match self.call(Request::Snapshot { id }) {
            Ok(Response::Frame(frame)) => frame,
            _ => None,
        }
    }

    /// Stops the daemon; its terminals come back the next time it starts.
    pub fn shutdown(&mut self) {
        let _ = self.call(Request::Shutdown);
        let deadline = Instant::now() + Duration::from_secs(3);
        while socket_path().exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(25));
        }
    }

    /// Stops the daemon and closes its terminals for good.
    pub fn close_all(&mut self) {
        self.shutdown();
        restore::clear();
    }
}

fn pane_pixels(rows: u16, cols: u16) -> (u16, u16) {
    if let Ok(ws) = crossterm::terminal::window_size()
        && ws.columns > 0
        && ws.rows > 0
        && ws.width > 0
        && ws.height > 0
    {
        let pw = ((ws.width as u32 * cols as u32) / ws.columns as u32).min(u16::MAX as u32) as u16;
        let ph = ((ws.height as u32 * rows as u32) / ws.rows as u32).min(u16::MAX as u32) as u16;
        return (pw, ph);
    }
    (cols.saturating_mul(9), rows.saturating_mul(19))
}
