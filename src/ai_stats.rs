use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

const REFRESH_INTERVAL: Duration = Duration::from_secs(3);
const MAX_STALE: Duration = Duration::from_secs(60 * 60);

#[derive(Clone, Default)]
pub struct RateWindow {
    pub used_pct: u8,
    pub resets_at: Option<u64>,
}

impl RateWindow {
    pub fn remaining_label(&self) -> Option<String> {
        let reset = self.resets_at?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
        let rem = reset.saturating_sub(now);
        if rem == 0 {
            return None;
        }
        let days = rem / 86400;
        let hours = (rem % 86400) / 3600;
        let mins = (rem % 3600) / 60;
        if days > 0 {
            Some(format!("{days}d{hours}h"))
        } else if hours > 0 && mins > 0 {
            Some(format!("{hours}h{mins}m"))
        } else if hours > 0 {
            Some(format!("{hours}h"))
        } else {
            Some(format!("{}m", mins.max(1)))
        }
    }
}

#[derive(Clone)]
pub struct ContextInfo {
    pub used_pct: u8,
    pub window_size: u64,
}

impl ContextInfo {
    pub fn label(&self) -> String {
        let size = format_tokens(self.window_size);
        format!("{}%/{size}", self.used_pct)
    }
}

#[derive(Clone, Default)]
pub struct SessionTelemetry {
    pub cwd: Option<PathBuf>,
    pub model: Option<String>,
    pub context: Option<ContextInfo>,
    pub five_hour: Option<RateWindow>,
    pub seven_day: Option<RateWindow>,
    pub updated_at: Option<SystemTime>,
}

#[derive(Clone, Default)]
pub struct AiSnapshot {
    pub model: Option<String>,
    pub effort: Option<String>,
    pub context: Option<ContextInfo>,
    pub five_hour: Option<RateWindow>,
    pub seven_day: Option<RateWindow>,
}

pub struct AiStats {
    last_refresh: Instant,
    sessions: Vec<SessionTelemetry>,
    effort: Option<String>,
}

impl AiStats {
    pub fn new() -> Self {
        if home_dir().is_some_and(|h| h.join(".claude").is_dir()) {
            let _ = setup_claude_hook();
        }
        let mut stats = Self {
            last_refresh: Instant::now() - REFRESH_INTERVAL,
            sessions: Vec::new(),
            effort: None,
        };
        stats.refresh_if_due();
        stats
    }

    pub fn refresh_if_due(&mut self) {
        if self.last_refresh.elapsed() < REFRESH_INTERVAL {
            return;
        }
        self.last_refresh = Instant::now();
        self.effort = read_claude_effort();
        self.sessions = read_telemetry_files();
    }

    pub fn snapshot_for(&self, project_path: Option<&Path>) -> AiSnapshot {
        let matched = project_path.and_then(|dir| {
            self.sessions
                .iter()
                .filter(|s| s.cwd.as_deref().is_some_and(|cwd| cwd.starts_with(dir)))
                .max_by_key(|s| s.updated_at)
        });

        let freshest = self.sessions.iter().max_by_key(|s| s.updated_at);
        let session = matched.or(freshest);

        let five_hour = self
            .sessions
            .iter()
            .filter(|s| s.five_hour.is_some())
            .max_by_key(|s| s.updated_at)
            .and_then(|s| s.five_hour.clone());
        let seven_day = self
            .sessions
            .iter()
            .filter(|s| s.seven_day.is_some())
            .max_by_key(|s| s.updated_at)
            .and_then(|s| s.seven_day.clone());

        AiSnapshot {
            model: session.and_then(|s| s.model.clone()),
            effort: self.effort.clone(),
            context: matched.and_then(|s| s.context.clone()),
            five_hour,
            seven_day,
        }
    }
}

pub fn telemetry_dir() -> PathBuf {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|h| h.join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("paty").join("telemetry")
}

/// Runs as a Claude Code `statusLine` hook: saves stdin JSON for paty and optionally chains.
pub fn run_statusline_hook(chain: Option<&str>) -> io::Result<()> {
    let mut buf = Vec::new();
    io::stdin().read_to_end(&mut buf)?;

    if !buf.is_empty() && buf.len() <= 128_000 {
        let dir = telemetry_dir();
        if fs::create_dir_all(&dir).is_ok() {
            let id = parent_pid_or_self();
            let tmp = dir.join(format!(".{id}.tmp"));
            let dst = dir.join(format!("{id}.json"));
            if fs::write(&tmp, &buf).is_ok() {
                let _ = fs::rename(&tmp, &dst);
            }
        }
    }

    if let Some(cmd) = chain.filter(|c| !c.trim().is_empty()) {
        let mut child = Command::new("sh")
            .arg("-c")
            .arg(cmd)
            .stdin(Stdio::piped())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(&buf);
        }
        let _ = child.wait();
    }

    Ok(())
}

/// Configures `~/.claude/settings.json` to pipe Claude Code's statusLine through `paty`.
pub fn setup_claude_hook() -> io::Result<String> {
    let Some(home) = home_dir() else {
        return Err(io::Error::new(io::ErrorKind::NotFound, "HOME not set"));
    };
    let settings_path = home.join(".claude").join("settings.json");
    let raw = fs::read_to_string(&settings_path).unwrap_or_else(|_| "{}".into());
    let mut root: Value = serde_json::from_str(&raw)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

    let existing_cmd = root
        .get("statusLine")
        .and_then(|v| v.get("command"))
        .and_then(Value::as_str)
        .map(str::to_string);

    if let Some(cmd) = &existing_cmd
        && (cmd.contains("paty statusline-hook") || cmd.contains("lune-statusline.sh"))
    {
        return Ok("Claude Code statusLine hook already configured.".into());
    }

    let new_cmd = match existing_cmd {
        Some(prev) if !prev.trim().is_empty() => {
            let escaped = prev.replace('\'', "'\\''");
            format!("paty statusline-hook --chain '{escaped}'")
        }
        _ => "paty statusline-hook".to_string(),
    };

    if let Some(obj) = root.as_object_mut() {
        obj.insert(
            "statusLine".into(),
            serde_json::json!({
                "type": "command",
                "command": new_cmd,
            }),
        );
    }

    if let Some(parent) = settings_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let out = serde_json::to_string_pretty(&root)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    fs::write(&settings_path, out)?;

    Ok(format!("Configured Claude Code statusLine in {}", settings_path.display()))
}

fn read_telemetry_files() -> Vec<SessionTelemetry> {
    let mut dirs = vec![telemetry_dir()];
    if let Some(alt) = external_statusline_dir()
        && alt != dirs[0]
    {
        dirs.push(alt);
    }

    let mut out = Vec::new();
    for dir in dirs {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let modified = entry.metadata().ok().and_then(|m| m.modified().ok());
            if let Some(ts) = modified
                && ts.elapsed().unwrap_or_default() > MAX_STALE
            {
                continue;
            }
            let Ok(raw) = fs::read_to_string(&path) else {
                continue;
            };
            let Ok(val) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            let state = val.get("state").unwrap_or(&val);
            out.push(parse_session(state, modified));
        }
    }
    out
}

/// If another tool's statusLine wrapper (e.g. lune) is currently active in `~/.claude/settings.json`,
/// read its JSON output directory too so paty stays live without fighting over `settings.json`.
fn external_statusline_dir() -> Option<PathBuf> {
    let claude = home_dir()?.join(".claude");
    let script = fs::read_to_string(claude.join("lune-statusline.sh")).ok()?;
    for line in script.lines().take(10) {
        if let Some(rest) = line.strip_prefix("dir='")
            && let Some(path) = rest.strip_suffix('\'')
        {
            let dir = PathBuf::from(path);
            if dir.is_dir() {
                return Some(dir);
            }
        }
    }
    None
}

fn parse_session(val: &Value, updated_at: Option<SystemTime>) -> SessionTelemetry {
    let cwd = val
        .get("workspace")
        .and_then(|w| w.get("current_dir"))
        .or_else(|| val.get("cwd"))
        .and_then(Value::as_str)
        .map(PathBuf::from);

    let model = val
        .get("model")
        .and_then(|m| m.get("display_name").or_else(|| m.get("id")).or(Some(m)))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let context = val.get("context_window").and_then(|cw| {
        let size = cw.get("context_window_size").and_then(Value::as_u64)?;
        let pct = cw.get("used_percentage").and_then(Value::as_f64)?;
        Some(ContextInfo {
            used_pct: pct.round().clamp(0.0, 100.0) as u8,
            window_size: size,
        })
    });

    let rate_limits = val.get("rate_limits");
    let five_hour = rate_limits
        .and_then(|r| r.get("five_hour"))
        .and_then(parse_rate_window);
    let seven_day = rate_limits
        .and_then(|r| r.get("seven_day"))
        .and_then(parse_rate_window);

    SessionTelemetry {
        cwd,
        model,
        context,
        five_hour,
        seven_day,
        updated_at,
    }
}

fn parse_rate_window(val: &Value) -> Option<RateWindow> {
    let pct = val.get("used_percentage").and_then(Value::as_f64)?;
    let resets_at = val.get("resets_at").and_then(Value::as_u64);
    Some(RateWindow {
        used_pct: pct.round().clamp(0.0, 100.0) as u8,
        resets_at,
    })
}

fn read_claude_effort() -> Option<String> {
    let path = home_dir()?.join(".claude").join("settings.json");
    let raw = fs::read_to_string(path).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    val.get("effortLevel")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn format_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        if tokens.is_multiple_of(1_000_000) {
            format!("{}M", tokens / 1_000_000)
        } else {
            format!("{:.1}M", tokens as f64 / 1_000_000.0)
        }
    } else if tokens >= 1_000 {
        format!("{}k", tokens / 1_000)
    } else {
        tokens.to_string()
    }
}

fn parent_pid_or_self() -> u32 {
    #[cfg(unix)]
    {
        std::os::unix::process::parent_id()
    }
    #[cfg(not(unix))]
    {
        std::process::id()
    }
}

fn home_dir() -> Option<PathBuf> {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}
