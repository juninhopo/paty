use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Instant;

use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
pub struct AskTurn {
    pub role: String,
    pub text: String,
}

pub struct AskBox {
    pub project_index: usize,
    pub project_key: String,
    pub input: String,
    pub turns: Vec<AskTurn>,
    pub scroll: u16,
    pub max_scroll: u16,
    pub follow_bottom: bool,
    pending: Option<Receiver<Result<String, String>>>,
    started: Instant,
}

impl AskBox {
    pub fn open(project_index: usize, project_name: &str) -> Self {
        let project_key = sanitize_key(project_name);
        let turns = load_history(&project_key);
        Self {
            project_index,
            project_key,
            input: String::new(),
            turns,
            scroll: 0,
            max_scroll: 0,
            follow_bottom: true,
            pending: None,
            started: Instant::now(),
        }
    }

    pub fn switch_project(&mut self, project_index: usize, project_name: &str) {
        if self.is_busy() {
            return;
        }
        self.project_index = project_index;
        self.project_key = sanitize_key(project_name);
        self.turns = load_history(&self.project_key);
        self.scroll = 0;
        self.max_scroll = 0;
        self.follow_bottom = true;
    }

    pub fn clear_history(&mut self) {
        self.turns.clear();
        self.scroll = 0;
        self.max_scroll = 0;
        self.follow_bottom = true;
        save_history(&self.project_key, &self.turns);
    }

    pub fn scroll_up(&mut self, lines: u16) {
        self.follow_bottom = false;
        self.scroll = self.scroll.saturating_sub(lines);
    }

    pub fn scroll_down(&mut self, lines: u16) {
        self.scroll = self.scroll.saturating_add(lines).min(self.max_scroll);
        if self.scroll >= self.max_scroll {
            self.follow_bottom = true;
        }
    }

    pub fn cancel_pending(&mut self) {
        if self.pending.take().is_some() {
            self.turns.push(AskTurn {
                role: "error".into(),
                text: "cancelled".into(),
            });
            self.follow_bottom = true;
        }
    }

    pub fn is_busy(&self) -> bool {
        self.pending.is_some()
    }

    pub fn busy_secs(&self) -> Option<u64> {
        self.is_busy().then(|| self.started.elapsed().as_secs())
    }

    pub fn poll(&mut self) {
        let Some(rx) = &self.pending else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(reply)) => {
                self.turns.push(AskTurn {
                    role: "assistant".into(),
                    text: reply,
                });
                save_history(&self.project_key, &self.turns);
                self.follow_bottom = true;
                self.pending = None;
            }
            Ok(Err(err)) => {
                self.turns.push(AskTurn {
                    role: "error".into(),
                    text: err,
                });
                self.pending = None;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.turns.push(AskTurn {
                    role: "error".into(),
                    text: "assistant process ended unexpectedly".into(),
                });
                self.pending = None;
            }
        }
    }

    pub fn submit(
        &mut self,
        project_name: String,
        project_path: PathBuf,
        issues_repo: Option<String>,
    ) {
        let question = self.input.trim().to_string();
        if question.is_empty() || self.is_busy() {
            return;
        }
        self.input.clear();
        self.turns.push(AskTurn {
            role: "you".into(),
            text: question,
        });
        self.follow_bottom = true;
        save_history(&self.project_key, &self.turns);

        let history: Vec<AskTurn> = self.turns.clone();
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        self.started = Instant::now();

        thread::spawn(move || {
            let prompt = build_prompt(&project_name, &project_path, issues_repo.as_deref(), &history);
            let res = run_agent_cli(&project_path, &prompt);
            let _ = tx.send(res);
        });
    }
}

fn history_dir() -> PathBuf {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("HOME")
                .or_else(|| env::var_os("USERPROFILE"))
                .map(|h| PathBuf::from(h).join(".config"))
        })
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("paty").join("ask")
}

fn sanitize_key(name: &str) -> String {
    let out: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    if out.is_empty() { "workspace".into() } else { out }
}

fn load_history(key: &str) -> Vec<AskTurn> {
    let path = history_dir().join(format!("{key}.json"));
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn save_history(key: &str, turns: &[AskTurn]) {
    let dir = history_dir();
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = dir.join(format!("{key}.json"));
    if let Ok(json) = serde_json::to_string_pretty(turns) {
        let _ = fs::write(path, json);
    }
}

fn build_prompt(
    project_name: &str,
    project_path: &Path,
    issues_repo: Option<&str>,
    history: &[AskTurn],
) -> String {
    let issues_rule = match issues_repo {
        Some(repo) => format!(
            "The user's configured personal issues repository is `{repo}`. \
             You may create, comment on, edit, and close GitHub issues using `gh issue` ONLY in `{repo}`. \
             NEVER create, edit, comment on, or close issues in any other repository."
        ),
        None => "The user has not configured a personal issues repository yet. \
                 Do not create GitHub issues; tell them to press `i` in paty to pick or create a private repo first."
            .to_string(),
    };

    let mut out = format!(
        "You are paty's built-in assistant.\n\
         Active project: `{project_name}` at `{}`.\n\
         You can drive paty via its CLI:\n\
         - `paty list` — list projects and running terminals\n\
         - `paty add <dir>` — add a folder to the sidebar\n\
         - `paty open <dir> [--title \"<name>\"] [-- <command...>]` — open a live terminal in paty's sidebar (and optionally run a command like `opencode` or `claude` inside it)\n\
         {issues_rule}\n\
         Keep replies concise and plain text (no wide tables).\n\n",
        project_path.display()
    );

    for turn in history {
        out.push_str(&turn.role);
        out.push_str(": ");
        out.push_str(&turn.text);
        out.push('\n');
    }
    out
}

fn run_agent_cli(cwd: &PathBuf, prompt: &str) -> Result<String, String> {
    if let Ok(out) = Command::new("claude")
        .args([
            "-p",
            prompt,
            "--output-format",
            "text",
            "--permission-mode",
            "bypassPermissions",
        ])
        .current_dir(cwd)
        .output()
    {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return Ok(if text.is_empty() {
                "(empty response)".into()
            } else {
                text
            });
        }
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if !err.is_empty() {
            return Err(err);
        }
    }

    if let Ok(out) = Command::new("opencode")
        .args(["run", prompt])
        .current_dir(cwd)
        .output()
    {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return Ok(if text.is_empty() {
                "(empty response)".into()
            } else {
                text
            });
        }
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if !err.is_empty() {
            return Err(err);
        }
    }

    Err("no supported agent CLI found on PATH (install `claude` or `opencode`)".into())
}
