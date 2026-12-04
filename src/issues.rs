use std::env;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::Command;

use serde::{Deserialize, Serialize};

#[derive(Default, Serialize, Deserialize)]
struct PatyConfig {
    personal_issues_repo: Option<String>,
}

#[derive(Clone, Deserialize)]
pub struct RepoEntry {
    #[serde(rename = "nameWithOwner")]
    pub name_with_owner: String,
    #[serde(rename = "isPrivate")]
    pub is_private: bool,
}

#[derive(Clone, Deserialize)]
pub struct IssueEntry {
    pub number: u64,
    pub title: String,
    pub url: String,
}

fn config_path() -> PathBuf {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("HOME")
                .or_else(|| env::var_os("USERPROFILE"))
                .map(|h| PathBuf::from(h).join(".config"))
        })
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("paty").join("config.json")
}

pub fn load_repo() -> Option<String> {
    let raw = fs::read_to_string(config_path()).ok()?;
    let cfg: PatyConfig = serde_json::from_str(&raw).ok()?;
    cfg.personal_issues_repo.filter(|s| !s.trim().is_empty())
}

pub fn save_repo(repo: &str) -> io::Result<()> {
    let path = config_path();
    let mut cfg: PatyConfig = fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    cfg.personal_issues_repo = Some(repo.trim().to_string());
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(&cfg)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    fs::write(path, json)
}

pub fn list_user_repos() -> Result<Vec<RepoEntry>, String> {
    let out = Command::new("gh")
        .args([
            "repo",
            "list",
            "--limit",
            "200",
            "--json",
            "nameWithOwner,isPrivate",
        ])
        .output()
        .map_err(|e| format!("gh CLI failed: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "gh repo list failed (run `gh auth login`)".into()
        } else {
            err
        });
    }
    let mut repos: Vec<RepoEntry> =
        serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    // Show private repositories first so the recommended choice is right at the top.
    repos.sort_by_key(|r| !r.is_private);
    Ok(repos)
}

pub fn create_private_repo(name: &str) -> Result<String, String> {
    let clean = name.trim();
    if clean.is_empty() {
        return Err("repository name cannot be empty".into());
    }
    let out = Command::new("gh")
        .args([
            "repo",
            "create",
            clean,
            "--private",
            "--description",
            "Personal issues managed from paty",
        ])
        .output()
        .map_err(|e| format!("gh CLI failed: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "gh repo create failed".into()
        } else {
            err
        });
    }

    // Resolve the canonical `owner/name` via gh.
    let view = Command::new("gh")
        .args(["repo", "view", clean, "--json", "nameWithOwner", "-q", ".nameWithOwner"])
        .output()
        .map_err(|e| e.to_string())?;
    let full = String::from_utf8_lossy(&view.stdout).trim().to_string();
    let repo_id = if full.is_empty() {
        clean.to_string()
    } else {
        full
    };
    save_repo(&repo_id).map_err(|e| e.to_string())?;
    Ok(repo_id)
}

pub fn list_issues(repo: &str) -> Result<Vec<IssueEntry>, String> {
    let out = Command::new("gh")
        .args([
            "issue",
            "list",
            "--repo",
            repo,
            "--state",
            "open",
            "--limit",
            "40",
            "--json",
            "number,title,url",
        ])
        .output()
        .map_err(|e| format!("gh CLI failed: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "gh issue list failed".into()
        } else {
            err
        });
    }
    serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())
}

pub fn create_issue(repo: &str, title: &str, project_context: Option<&str>) -> Result<String, String> {
    let clean = title.trim();
    if clean.is_empty() {
        return Err("issue title cannot be empty".into());
    }
    let body = match project_context {
        Some(p) if !p.is_empty() => format!("Filed from paty (project: `{p}`)"),
        _ => "Filed from paty".to_string(),
    };
    let out = Command::new("gh")
        .args(["issue", "create", "--repo", repo, "--title", clean, "--body", &body])
        .output()
        .map_err(|e| format!("gh CLI failed: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "gh issue create failed".into()
        } else {
            err
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn comment_issue(repo: &str, number: u64, body: &str) -> Result<(), String> {
    let clean = body.trim();
    if clean.is_empty() {
        return Err("comment cannot be empty".into());
    }
    let num = number.to_string();
    let out = Command::new("gh")
        .args(["issue", "comment", &num, "--repo", repo, "--body", clean])
        .output()
        .map_err(|e| format!("gh CLI failed: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() {
            "gh issue comment failed".into()
        } else {
            err
        })
    }
}

pub fn close_issue(repo: &str, number: u64) -> Result<(), String> {
    let num = number.to_string();
    let out = Command::new("gh")
        .args(["issue", "close", &num, "--repo", repo])
        .output()
        .map_err(|e| format!("gh CLI failed: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() {
            "gh issue close failed".into()
        } else {
            err
        })
    }
}
