use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const REFRESH_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Clone, Default)]
pub struct GitInfo {
    pub branch: String,
    pub dirty: bool,
}

pub struct GitCache {
    data: Arc<Mutex<HashMap<PathBuf, GitInfo>>>,
    last_refresh: Instant,
    in_flight: Arc<Mutex<bool>>,
}

impl GitCache {
    pub fn new() -> Self {
        Self {
            data: Arc::new(Mutex::new(HashMap::new())),
            last_refresh: Instant::now() - REFRESH_INTERVAL,
            in_flight: Arc::new(Mutex::new(false)),
        }
    }

    pub fn refresh_if_due(&mut self, paths: Vec<PathBuf>) {
        if self.last_refresh.elapsed() < REFRESH_INTERVAL {
            return;
        }
        let Ok(mut busy) = self.in_flight.lock() else {
            return;
        };
        if *busy {
            return;
        }
        *busy = true;
        self.last_refresh = Instant::now();

        let data = Arc::clone(&self.data);
        let in_flight = Arc::clone(&self.in_flight);
        thread::spawn(move || {
            let mut next = HashMap::new();
            for path in paths {
                if let Some(info) = probe_git(&path) {
                    next.insert(path, info);
                }
            }
            if let Ok(mut guard) = data.lock() {
                *guard = next;
            }
            if let Ok(mut flag) = in_flight.lock() {
                *flag = false;
            }
        });
    }

    pub fn get(&self, path: &Path) -> Option<GitInfo> {
        self.data.lock().ok()?.get(path).cloned()
    }
}

fn probe_git(dir: &Path) -> Option<GitInfo> {
    if !dir.join(".git").exists() {
        return None;
    }
    let out = Command::new("git")
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .current_dir(dir)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let branch = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if branch.is_empty() {
        return None;
    }

    let dirty = Command::new("git")
        .args(["status", "--porcelain"])
        .current_dir(dir)
        .output()
        .ok()
        .is_some_and(|o| o.status.success() && !o.stdout.is_empty());

    Some(GitInfo { branch, dirty })
}

#[derive(Clone)]
pub struct FileDiff {
    pub path: String,
    pub added: usize,
    pub removed: usize,
    pub lines: Vec<String>,
}

pub fn diff_files(dir: &Path) -> Result<Vec<FileDiff>, String> {
    if !dir.join(".git").exists() {
        return Err("not a git repository".into());
    }

    let unstaged = Command::new("git")
        .args(["diff", "--no-color"])
        .current_dir(dir)
        .output()
        .map_err(|e| e.to_string())?;
    let staged = Command::new("git")
        .args(["diff", "--cached", "--no-color"])
        .current_dir(dir)
        .output()
        .map_err(|e| e.to_string())?;

    let mut files = parse_diff(&String::from_utf8_lossy(&staged.stdout), true);
    files.extend(parse_diff(&String::from_utf8_lossy(&unstaged.stdout), false));

    if files.is_empty() {
        return Err("working tree is clean (no diff)".into());
    }
    Ok(files)
}

fn parse_diff(raw: &str, staged: bool) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = Vec::new();
    let mut current: Option<FileDiff> = None;

    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            if let Some(prev) = current.take() {
                files.push(prev);
            }
            let path = rest
                .split(" b/")
                .nth(1)
                .unwrap_or(rest)
                .to_string();
            let display = if staged {
                format!("{path} (staged)")
            } else {
                path
            };
            current = Some(FileDiff {
                path: display,
                added: 0,
                removed: 0,
                lines: vec![line.to_string()],
            });
            continue;
        }
        if let Some(file) = &mut current {
            if line.starts_with('+') && !line.starts_with("+++") {
                file.added += 1;
            } else if line.starts_with('-') && !line.starts_with("---") {
                file.removed += 1;
            }
            file.lines.push(line.to_string());
        }
    }
    if let Some(last) = current {
        files.push(last);
    }
    files
}

pub fn open_pr(dir: &Path) -> Result<(), String> {
    let out = Command::new("gh")
        .args(["pr", "view", "--web"])
        .current_dir(dir)
        .output()
        .map_err(|e| format!("gh failed: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if msg.is_empty() {
            "no pull request for this branch".into()
        } else {
            msg
        })
    }
}

pub fn copy_pr_url(dir: &Path) -> Result<String, String> {
    let out = Command::new("gh")
        .args(["pr", "view", "--json", "url", "-q", ".url"])
        .current_dir(dir)
        .output()
        .map_err(|e| format!("gh failed: {e}"))?;
    if !out.status.success() {
        return Err("no pull request for this branch".into());
    }
    let url = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if url.is_empty() {
        return Err("no pull request URL found".into());
    }
    copy_to_clipboard(&url)?;
    Ok(url)
}

pub fn merge_pr_squash(dir: &Path) -> Result<String, String> {
    if !dir.join(".git").exists() {
        return Err("not a git repository".into());
    }
    let out = Command::new("gh")
        .args(["pr", "merge", "--squash", "--delete-branch"])
        .current_dir(dir)
        .output()
        .map_err(|e| format!("gh failed: {e}"))?;
    if out.status.success() {
        let msg = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Ok(if msg.is_empty() {
            "PR merged (squash)".into()
        } else {
            msg
        })
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() {
            "gh pr merge failed".into()
        } else {
            err
        })
    }
}

pub fn pr_checks_summary(dir: &Path) -> Result<String, String> {
    if !dir.join(".git").exists() {
        return Err("not a git repository".into());
    }
    let out = Command::new("gh")
        .args(["pr", "checks"])
        .current_dir(dir)
        .output()
        .map_err(|e| format!("gh failed: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !stdout.is_empty() {
        Ok(stdout)
    } else if !stderr.is_empty() {
        Err(stderr)
    } else {
        Err("no checks found for this branch".into())
    }
}

pub fn create_worktree(dir: &Path, name: &str) -> Result<PathBuf, String> {
    if !dir.join(".git").exists() {
        return Err("not a git repository".into());
    }
    let clean = name.trim();
    if clean.is_empty() {
        return Err("branch name cannot be empty".into());
    }
    let folder_suffix: String = clean
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    let repo_name = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "repo".into());
    let parent = dir
        .parent()
        .ok_or_else(|| "cannot resolve parent directory".to_string())?;
    let target = parent.join(format!("{repo_name}-{folder_suffix}"));

    let out = Command::new("git")
        .args(["worktree", "add", "-b", clean])
        .arg(&target)
        .current_dir(dir)
        .output()
        .map_err(|e| e.to_string())?;

    if out.status.success() {
        Ok(target)
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() {
            "git worktree add failed".into()
        } else {
            err
        })
    }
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
