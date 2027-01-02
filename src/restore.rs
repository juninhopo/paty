use std::collections::{BTreeMap, HashMap};
use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::tags::config_file;

// A reboot kills the agents seconds before it kills the daemon. Waiting before we
// believe a terminal is gone keeps that last moment from wiping the saved list.
const LOSS_GRACE: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedTerminal {
    pub id: u32,
    pub path: PathBuf,
    pub title: String,
    #[serde(default)]
    pub custom_title: bool,
    pub rows: u16,
    pub cols: u16,
    #[serde(default)]
    pub resume: Option<String>,
}

pub struct Registry {
    saved: BTreeMap<u32, SavedTerminal>,
    lost: HashMap<u32, Instant>,
}

impl Registry {
    pub fn new(terminals: Vec<SavedTerminal>) -> Self {
        Self {
            saved: terminals.into_iter().map(|t| (t.id, t)).collect(),
            lost: HashMap::new(),
        }
    }

    pub fn terminals(&self) -> Vec<SavedTerminal> {
        self.saved.values().cloned().collect()
    }

    pub fn forget(&mut self, id: u32) {
        self.saved.remove(&id);
        self.lost.remove(&id);
    }

    pub fn observe(&mut self, live: Vec<SavedTerminal>, now: Instant) {
        let live: BTreeMap<u32, SavedTerminal> = live.into_iter().map(|t| (t.id, t)).collect();
        let gone: Vec<u32> = self
            .saved
            .keys()
            .filter(|id| !live.contains_key(id))
            .copied()
            .collect();
        for id in gone {
            if self.loss_confirmed(id, now) {
                self.forget(id);
            }
        }
        for (id, terminal) in live {
            let agent_left = terminal.resume.is_none()
                && self.saved.get(&id).is_some_and(|old| old.resume.is_some());
            if agent_left && !self.loss_confirmed(id, now) {
                continue;
            }
            self.lost.remove(&id);
            self.saved.insert(id, terminal);
        }
    }

    fn loss_confirmed(&mut self, id: u32, now: Instant) -> bool {
        let since = *self.lost.entry(id).or_insert(now);
        now.duration_since(since) >= LOSS_GRACE
    }
}

pub fn load() -> Vec<SavedTerminal> {
    fs::read_to_string(config_file("sessions.json"))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

pub fn save(terminals: &[SavedTerminal]) -> io::Result<()> {
    let path = config_file("sessions.json");
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_string_pretty(terminals)?)?;
    fs::rename(tmp, path)
}

pub fn clear() {
    let _ = fs::remove_file(config_file("sessions.json"));
}

/// Agents animate a symbol in front of their title; saving it would rewrite the file nonstop.
pub fn steady_title(title: &str) -> &str {
    match title.split_once(' ') {
        Some((mark, rest))
            if mark != "🌐" && mark.chars().count() == 1 && !mark.is_ascii() && !rest.is_empty() =>
        {
            rest
        }
        _ => title,
    }
}

pub struct Foreground {
    pub pid: u32,
    pub path: PathBuf,
    pub osc_title: String,
}

/// Returns the command that brings each foreground agent's conversation back, by pid.
pub fn resume_commands(foreground: &[Foreground]) -> HashMap<u32, String> {
    if foreground.is_empty() {
        return HashMap::new();
    }
    let pids: Vec<String> = foreground.iter().map(|f| f.pid.to_string()).collect();
    let Ok(out) = Command::new("ps")
        .args(["-o", "pid=,command=", "-p", &pids.join(",")])
        .output()
    else {
        return HashMap::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let (pid, command) = line.trim().split_once(' ')?;
            let pid = pid.parse().ok()?;
            let target = foreground.iter().find(|f| f.pid == pid)?;
            Some((pid, resume_command(target, command.trim())?))
        })
        .collect()
}

fn resume_command(target: &Foreground, command: &str) -> Option<String> {
    let bin = command.split_whitespace().next()?.rsplit('/').next()?;
    match bin {
        "claude" => {
            let file = home()?.join(format!(".claude/sessions/{}.json", target.pid));
            claude_resume(&fs::read_to_string(file).ok()?, command, &target.path)
        }
        "opencode" => Some(
            opencode_session(&target.osc_title)
                .map(|(id, dir)| in_dir(&dir, &target.path, format!("opencode -s {id}")))
                .unwrap_or_else(|| "opencode".into()),
        ),
        _ => None,
    }
}

fn claude_resume(session_json: &str, command: &str, path: &Path) -> Option<String> {
    let session: serde_json::Value = serde_json::from_str(session_json).ok()?;
    let id = session.get("sessionId")?.as_str().filter(|id| is_plain_id(id))?;
    let mut resume = format!("claude --resume {id}");
    let skip = "--dangerously-skip-permissions";
    if command.split_whitespace().any(|arg| arg == skip) {
        resume = format!("{resume} {skip}");
    }
    let cwd = session.get("cwd").and_then(|c| c.as_str()).map(PathBuf::from);
    Some(in_dir(cwd.as_deref().unwrap_or(path), path, resume))
}

// OpenCode does not expose which session a process shows, only its (truncated) title.
fn opencode_session(osc_title: &str) -> Option<(String, PathBuf)> {
    let title = osc_title.strip_prefix("OC | ")?;
    let title = title.trim_end_matches("...").trim_end_matches('…');
    let query = format!(
        "select id, directory from session_v2 where parent_id is null and substr(title, 1, {}) = '{}' limit 2",
        title.chars().count(),
        title.replace('\'', "''"),
    );
    let out = Command::new("sqlite3")
        .arg("-readonly")
        .arg(home()?.join(".local/share/opencode/opencode.db"))
        .arg(query)
        .output()
        .ok()?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut rows = stdout.lines();
    let (id, dir) = rows.next()?.split_once('|')?;
    (rows.next().is_none() && is_plain_id(id)).then(|| (id.to_string(), PathBuf::from(dir)))
}

fn in_dir(dir: &Path, project: &Path, command: String) -> String {
    if dir == project || !dir.is_dir() {
        return command;
    }
    let quoted = dir.to_string_lossy().replace('\'', r"'\''");
    format!("cd '{quoted}' && {command}")
}

fn is_plain_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('-')
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn home() -> Option<PathBuf> {
    env::var_os("HOME").map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terminal(id: u32, resume: Option<&str>) -> SavedTerminal {
        SavedTerminal {
            id,
            path: "/p".into(),
            title: format!("t{id}"),
            custom_title: false,
            rows: 24,
            cols: 80,
            resume: resume.map(Into::into),
        }
    }

    #[test]
    fn a_reboot_killing_agents_and_shells_keeps_the_saved_list() {
        let start = Instant::now();
        let mut reg = Registry::new(Vec::new());
        let before = vec![terminal(1, Some("claude --resume a")), terminal(2, None)];
        reg.observe(before.clone(), start);
        reg.observe(vec![terminal(1, None), terminal(2, None)], start + Duration::from_secs(5));
        reg.observe(Vec::new(), start + Duration::from_secs(10));
        assert_eq!(reg.terminals(), before);
    }

    #[test]
    fn an_agent_that_stays_closed_is_dropped_after_the_grace_period() {
        let start = Instant::now();
        let mut reg = Registry::new(vec![terminal(1, Some("claude --resume a")), terminal(2, None)]);
        reg.observe(vec![terminal(1, None)], start);
        reg.observe(vec![terminal(1, None)], start + LOSS_GRACE);
        assert_eq!(reg.terminals(), vec![terminal(1, None)]);
    }

    #[test]
    fn an_agent_that_comes_back_restarts_the_grace_period() {
        let start = Instant::now();
        let mut reg = Registry::new(vec![terminal(1, Some("a"))]);
        reg.observe(vec![terminal(1, None)], start);
        reg.observe(vec![terminal(1, Some("b"))], start + Duration::from_secs(30));
        reg.observe(vec![terminal(1, None)], start + LOSS_GRACE);
        assert_eq!(reg.terminals(), vec![terminal(1, Some("b"))]);
    }

    #[test]
    fn closing_a_terminal_forgets_it_at_once() {
        let mut reg = Registry::new(vec![terminal(1, Some("a")), terminal(2, None)]);
        reg.forget(1);
        assert_eq!(reg.terminals(), vec![terminal(2, None)]);
    }

    #[test]
    fn claude_resume_keeps_the_permission_flag_and_rejects_unsafe_ids() {
        let json = r#"{"sessionId":"ab-12","cwd":"/p"}"#;
        let path = Path::new("/p");
        assert_eq!(claude_resume(json, "claude .", path).as_deref(), Some("claude --resume ab-12"));
        assert_eq!(
            claude_resume(json, "claude . --dangerously-skip-permissions", path).as_deref(),
            Some("claude --resume ab-12 --dangerously-skip-permissions")
        );
        assert_eq!(claude_resume(r#"{"sessionId":"a; rm x"}"#, "claude", path), None);
    }

    #[test]
    fn resume_returns_to_the_folder_the_agent_ran_in() {
        assert_eq!(in_dir(Path::new("/"), Path::new("/p"), "x".into()), "cd '/' && x");
        assert_eq!(in_dir(Path::new("/gone-folder"), Path::new("/p"), "x".into()), "x");
    }

    #[test]
    fn steady_title_drops_only_the_animated_symbol() {
        assert_eq!(steady_title("◐ Ledger"), "Ledger");
        assert_eq!(steady_title("✳ Ledger"), "Ledger");
        assert_eq!(steady_title("OC | Ledger"), "OC | Ledger");
        assert_eq!(steady_title("🌐 site"), "🌐 site");
        assert_eq!(steady_title("a b"), "a b");
    }
}
