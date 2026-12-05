use std::collections::{HashMap, HashSet};
use std::env;
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::Duration;

#[derive(Clone)]
pub struct AgentProcess {
    pub pid: u32,
    pub name: String,
    pub ram_mb: u64,
    pub cpu_pct: f32,
    pub inside_paty: bool,
    pub cwd: String,
    pub command: String,
}

const AGENT_BINS: &[&str] = &["claude", "opencode", "codex", "gemini", "aider"];

/// Scans all running coding agents on the machine, tagging each as inside or outside `paty`.
pub fn scan_all_agents() -> Vec<AgentProcess> {
    let Ok(out) = Command::new("ps")
        .args(["-axo", "pid=,ppid=,rss=,%cpu=,command="])
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }

    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut ppid_map: HashMap<u32, u32> = HashMap::new();
    let mut daemon_pids: HashSet<u32> = HashSet::new();
    let mut candidates: Vec<(u32, String, u64, f32, String)> = Vec::new();

    let self_pid = std::process::id();

    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(pid) = parts.next().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        let Some(ppid) = parts.next().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        let Some(rss_kb) = parts.next().and_then(|s| s.parse::<u64>().ok()) else {
            continue;
        };
        let Some(cpu_pct) = parts.next().and_then(|s| s.parse::<f32>().ok()) else {
            continue;
        };
        let cmd: String = parts.collect::<Vec<_>>().join(" ");
        ppid_map.insert(pid, ppid);

        if cmd.contains("paty daemon") || pid == self_pid {
            daemon_pids.insert(pid);
        }

        if let Some(agent_name) = classify_agent(&cmd) {
            candidates.push((pid, agent_name, rss_kb / 1024, cpu_pct, cmd));
        }
    }

    let mut agents = Vec::new();
    for (pid, name, ram_mb, cpu_pct, command) in candidates {
        let inside_paty = has_ancestor(pid, &ppid_map, &daemon_pids);
        let cwd = detect_cwd(pid).unwrap_or_else(|| "-".into());
        agents.push(AgentProcess {
            pid,
            name,
            ram_mb,
            cpu_pct,
            inside_paty,
            cwd,
            command,
        });
    }

    // Outside-paty agents first (so stray RAM hogs are at the top), then highest RAM first.
    agents.sort_by(|a, b| {
        a.inside_paty
            .cmp(&b.inside_paty)
            .then_with(|| b.ram_mb.cmp(&a.ram_mb))
    });
    agents
}

/// Sends SIGTERM (or SIGKILL when `force` is true) and waits briefly for exit.
/// Returns `Ok(true)` if the process exited, `Ok(false)` if still alive after waiting.
pub fn kill_agent(pid: u32, force: bool) -> Result<bool, String> {
    let sig = if force { "-9" } else { "-15" };
    let out = Command::new("kill")
        .args([sig, &pid.to_string()])
        .output()
        .map_err(|e| format!("kill failed: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("could not kill PID {pid}")
        } else {
            err
        });
    }

    for _ in 0..10 {
        thread::sleep(Duration::from_millis(50));
        if !is_alive(pid) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn is_alive(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

pub fn format_ram(mb: u64) -> String {
    if mb >= 1024 {
        format!("{:.1} GB", mb as f64 / 1024.0)
    } else {
        format!("{mb} MB")
    }
}

fn classify_agent(cmd: &str) -> Option<String> {
    if cmd.contains("/Applications/Claude.app")
        || cmd.contains("crashpad")
        || cmd.contains("claude-p-proxy")
        || cmd.contains("opencode serve")
        || cmd.contains("mcp")
    {
        return None;
    }
    let first = cmd.split_whitespace().next()?;
    let bin = first.rsplit('/').next().unwrap_or(first);
    for &known in AGENT_BINS {
        if bin == known {
            return Some(known.to_string());
        }
    }
    None
}

fn has_ancestor(pid: u32, ppid_map: &HashMap<u32, u32>, targets: &HashSet<u32>) -> bool {
    let mut cur = pid;
    for _ in 0..32 {
        if targets.contains(&cur) {
            return true;
        }
        match ppid_map.get(&cur) {
            Some(&parent) if parent != cur && parent > 1 => cur = parent,
            _ => return false,
        }
    }
    false
}

fn detect_cwd(pid: u32) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let path = std::fs::read_link(format!("/proc/{pid}/cwd")).ok()?;
        return Some(shorten_home(&path));
    }

    #[cfg(target_os = "macos")]
    {
        let out = Command::new("lsof")
            .args(["-a", "-p", &pid.to_string(), "-d", "cwd", "-Fn"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            if let Some(raw) = line.strip_prefix('n') {
                return Some(shorten_home(&PathBuf::from(raw)));
            }
        }
        None
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = pid;
        None
    }
}

fn shorten_home(path: &PathBuf) -> String {
    if let Some(home) = env::var_os("HOME").map(PathBuf::from)
        && let Ok(rel) = path.strip_prefix(&home)
    {
        return format!("~/{}", rel.display());
    }
    path.display().to_string()
}
