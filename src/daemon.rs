use std::collections::HashMap;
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

use crate::term::{TermFrame, TerminalSession};

#[derive(Clone, Serialize, Deserialize)]
pub struct SessionSummary {
    pub path: PathBuf,
    pub title: String,
    pub busy: bool,
    pub idle_secs: u64,
    pub scroll_offset: usize,
    #[serde(default)]
    pub needs_attention: bool,
}

#[derive(Serialize, Deserialize)]
pub enum Request {
    Ping,
    Open {
        path: PathBuf,
        title: String,
        rows: u16,
        cols: u16,
    },
    Close {
        path: PathBuf,
    },
    Rename {
        path: PathBuf,
        title: String,
    },
    Input {
        path: PathBuf,
        bytes: Vec<u8>,
    },
    Resize {
        path: PathBuf,
        rows: u16,
        cols: u16,
    },
    Scroll {
        path: PathBuf,
        delta: isize,
    },
    Ack {
        path: PathBuf,
    },
    List,
    Snapshot {
        path: PathBuf,
    },
    Shutdown,
}

#[derive(Serialize, Deserialize)]
pub enum Response {
    Ok,
    Err(String),
    Sessions(Vec<SessionSummary>),
    Frame(Option<TermFrame>),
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

    let sessions: Arc<Mutex<HashMap<PathBuf, TerminalSession>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let shutdown = Arc::new(AtomicBool::new(false));

    while !shutdown.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _)) => {
                let sessions = Arc::clone(&sessions);
                let shutdown = Arc::clone(&shutdown);
                thread::spawn(move || handle_client(stream, sessions, shutdown));
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                if let Ok(mut map) = sessions.lock() {
                    map.retain(|_, t| t.is_alive());
                }
                thread::sleep(Duration::from_millis(50));
            }
            Err(_) => break,
        }
    }

    if let Ok(mut map) = sessions.lock() {
        map.clear();
    }
    let _ = fs::remove_file(&sock);
    Ok(())
}

fn handle_client(
    stream: UnixStream,
    sessions: Arc<Mutex<HashMap<PathBuf, TerminalSession>>>,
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
            Ok(req) => process_request(req, &sessions, &shutdown),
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
    sessions: &Arc<Mutex<HashMap<PathBuf, TerminalSession>>>,
    shutdown: &Arc<AtomicBool>,
) -> Response {
    let Ok(mut map) = sessions.lock() else {
        return Response::Err("lock poisoned".into());
    };
    map.retain(|_, t| t.is_alive());

    match req {
        Request::Ping => Response::Ok,
        Request::Open {
            path,
            title,
            rows,
            cols,
        } => {
            if !map.contains_key(&path) {
                match TerminalSession::spawn(&path, title, rows, cols) {
                    Ok(term) => {
                        map.insert(path, term);
                    }
                    Err(e) => return Response::Err(e.to_string()),
                }
            }
            Response::Ok
        }
        Request::Close { path } => {
            if map.remove(&path).is_some() {
                Response::Ok
            } else {
                Response::Err("no open terminal here".into())
            }
        }
        Request::Rename { path, title } => {
            if let Some(term) = map.get_mut(&path) {
                term.set_custom_title(title);
                Response::Ok
            } else {
                Response::Err("no open terminal here".into())
            }
        }
        Request::Input { path, bytes } => {
            if let Some(term) = map.get_mut(&path) {
                term.write_raw(&bytes);
            }
            Response::Ok
        }
        Request::Resize { path, rows, cols } => {
            if let Some(term) = map.get_mut(&path) {
                term.resize(rows, cols);
            }
            Response::Ok
        }
        Request::Scroll { path, delta } => {
            if let Some(term) = map.get_mut(&path) {
                if delta > 0 {
                    term.scroll_up(delta as usize);
                } else if delta < 0 {
                    term.scroll_down(delta.unsigned_abs());
                }
            }
            Response::Ok
        }
        Request::Ack { path } => {
            if let Some(term) = map.get_mut(&path) {
                term.clear_attention();
            }
            Response::Ok
        }
        Request::List => {
            let list = map
                .iter()
                .map(|(path, term)| SessionSummary {
                    path: path.clone(),
                    title: term.display_title(),
                    busy: term.is_busy(),
                    idle_secs: term.idle_secs(),
                    scroll_offset: term.scroll_offset(),
                    needs_attention: term.needs_attention(),
                })
                .collect();
            Response::Sessions(list)
        }
        Request::Snapshot { path } => Response::Frame(map.get(&path).map(TerminalSession::snapshot)),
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
        if let Ok(client) = Self::connect(&sock) {
            return Ok(client);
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
            if let Ok(client) = Self::connect(&sock) {
                return Ok(client);
            }
            thread::sleep(Duration::from_millis(25));
        }
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "paty daemon did not start in time",
        ))
    }

    pub fn stop_if_running() -> io::Result<bool> {
        let sock = socket_path();
        let Ok(mut client) = Self::connect(&sock) else {
            return Ok(false);
        };
        let _ = client.call(Request::Shutdown)?;
        Ok(true)
    }

    fn connect(sock: &Path) -> io::Result<Self> {
        let stream = UnixStream::connect(sock)?;
        let writer = stream.try_clone()?;
        let mut client = Self {
            reader: BufReader::new(stream),
            writer,
        };
        client.call(Request::Ping)?;
        Ok(client)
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

    pub fn open(&mut self, path: &Path, title: String, rows: u16, cols: u16) -> Result<(), String> {
        match self.call(Request::Open {
            path: path.to_path_buf(),
            title,
            rows,
            cols,
        }) {
            Ok(Response::Ok) => Ok(()),
            Ok(Response::Err(e)) => Err(e),
            Ok(_) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn close(&mut self, path: &Path) -> Result<(), String> {
        match self.call(Request::Close {
            path: path.to_path_buf(),
        }) {
            Ok(Response::Ok) => Ok(()),
            Ok(Response::Err(e)) => Err(e),
            Ok(_) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn rename(&mut self, path: &Path, title: String) -> Result<(), String> {
        match self.call(Request::Rename {
            path: path.to_path_buf(),
            title,
        }) {
            Ok(Response::Ok) => Ok(()),
            Ok(Response::Err(e)) => Err(e),
            Ok(_) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn input(&mut self, path: &Path, bytes: Vec<u8>) {
        let _ = self.call(Request::Input {
            path: path.to_path_buf(),
            bytes,
        });
    }

    pub fn resize(&mut self, path: &Path, rows: u16, cols: u16) {
        let _ = self.call(Request::Resize {
            path: path.to_path_buf(),
            rows,
            cols,
        });
    }

    pub fn scroll(&mut self, path: &Path, delta: isize) {
        let _ = self.call(Request::Scroll {
            path: path.to_path_buf(),
            delta,
        });
    }

    pub fn ack(&mut self, path: &Path) {
        let _ = self.call(Request::Ack {
            path: path.to_path_buf(),
        });
    }

    pub fn list(&mut self) -> Vec<SessionSummary> {
        match self.call(Request::List) {
            Ok(Response::Sessions(list)) => list,
            _ => Vec::new(),
        }
    }

    pub fn snapshot(&mut self, path: &Path) -> Option<TermFrame> {
        match self.call(Request::Snapshot {
            path: path.to_path_buf(),
        }) {
            Ok(Response::Frame(frame)) => frame,
            _ => None,
        }
    }

    pub fn shutdown(&mut self) {
        let _ = self.call(Request::Shutdown);
    }
}
