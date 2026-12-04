use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_ENTRIES: usize = 500;

#[derive(Clone)]
pub struct LogEntry {
    pub time: String,
    pub level: &'static str,
    pub message: String,
}

pub struct EventLog {
    pub entries: Vec<LogEntry>,
}

impl EventLog {
    pub fn new() -> Self {
        let mut log = Self {
            entries: Vec::new(),
        };
        log.info("paty started");
        log
    }

    pub fn info(&mut self, msg: impl Into<String>) {
        self.push("INFO", msg.into());
    }

    pub fn warn(&mut self, msg: impl Into<String>) {
        self.push("WARN", msg.into());
    }

    fn push(&mut self, level: &'static str, message: String) {
        let time = current_hms();
        let line = format!("[{time}] [{level}] {message}\n");
        append_to_file(&line);

        self.entries.push(LogEntry {
            time,
            level,
            message,
        });
        if self.entries.len() > MAX_ENTRIES {
            let overflow = self.entries.len() - MAX_ENTRIES;
            self.entries.drain(0..overflow);
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn yank_all(&self) -> Result<usize, String> {
        let mut text = String::new();
        for e in &self.entries {
            text.push_str(&format!("[{}] [{}] {}\n", e.time, e.level, e.message));
        }
        copy_to_clipboard(&text)?;
        Ok(self.entries.len())
    }
}

fn log_path() -> PathBuf {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("HOME")
                .or_else(|| env::var_os("USERPROFILE"))
                .map(|h| PathBuf::from(h).join(".config"))
        })
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("paty").join("paty.log")
}

fn append_to_file(line: &str) {
    let path = log_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(line.as_bytes());
    }
}

fn current_hms() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let day_secs = secs % 86400;
    let h = day_secs / 3600;
    let m = (day_secs % 3600) / 60;
    let s = day_secs % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

fn copy_to_clipboard(text: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let mut cmd = Command::new("pbcopy");
    #[cfg(target_os = "linux")]
    let mut cmd = Command::new("wl-copy");
    #[cfg(target_os = "windows")]
    let mut cmd = Command::new("clip");

    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("clipboard failed: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| e.to_string())?;
    }
    let _ = child.wait();
    Ok(())
}
