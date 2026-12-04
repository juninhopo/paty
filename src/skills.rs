use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

#[derive(Clone)]
pub struct SkillEntry {
    pub name: String,
    pub description: String,
}

#[derive(Clone)]
pub struct AgentOption {
    pub command: &'static str,
    pub label: &'static str,
    pub installed: bool,
}

const KNOWN_AGENTS: &[(&str, &str)] = &[
    ("claude", "Claude Code"),
    ("opencode", "OpenCode"),
    ("codex", "Codex CLI"),
    ("gemini", "Gemini CLI"),
    ("aider", "Aider"),
];

pub fn available_agents() -> Vec<AgentOption> {
    KNOWN_AGENTS
        .iter()
        .map(|&(command, label)| AgentOption {
            command,
            label,
            installed: is_on_path(command),
        })
        .collect()
}

pub fn load_default_agent() -> String {
    if let Some(saved) = read_config_agent() {
        return saved;
    }
    available_agents()
        .into_iter()
        .find(|a| a.installed)
        .map(|a| a.command.to_string())
        .unwrap_or_else(|| "claude".into())
}

pub fn save_default_agent(cmd: &str) -> Result<(), String> {
    let path = config_path();
    let mut root: Value = fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    if let Some(obj) = root.as_object_mut() {
        obj.insert("default_agent".into(), Value::String(cmd.to_string()));
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    fs::write(path, json).map_err(|e| e.to_string())
}

pub fn discover_skills(project_dir: Option<&Path>) -> Vec<SkillEntry> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(proj) = project_dir {
        roots.push(proj.join(".claude").join("skills"));
        roots.push(proj.join(".opencode").join("skills"));
    }
    if let Some(home) = home_dir() {
        roots.push(home.join(".claude").join("skills"));
        roots.push(home.join(".config").join("opencode").join("skills"));
        roots.push(home.join(".agents").join("skills"));
    }

    let mut found: BTreeMap<String, SkillEntry> = BTreeMap::new();
    for root in roots {
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let dir = entry.path();
            let skill_file = dir.join("SKILL.md");
            if !skill_file.is_file() {
                continue;
            }
            let fallback_name = dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if fallback_name.is_empty() {
                continue;
            }
            let (name, description) = parse_skill_frontmatter(&skill_file, fallback_name);
            found.entry(name.clone()).or_insert(SkillEntry {
                name,
                description,
            });
        }
    }

    found.into_values().collect()
}

fn parse_skill_frontmatter(path: &Path, fallback_name: String) -> (String, String) {
    let Ok(raw) = fs::read_to_string(path) else {
        return (fallback_name, String::new());
    };
    let mut name = fallback_name;
    let mut description = String::new();

    let mut lines = raw.lines();
    if lines.next().map(str::trim) == Some("---") {
        for line in lines {
            let trimmed = line.trim();
            if trimmed == "---" {
                break;
            }
            if let Some(val) = trimmed.strip_prefix("name:") {
                let v = val.trim().trim_matches(['"', '\'']);
                if !v.is_empty() {
                    name = v.to_string();
                }
            } else if let Some(val) = trimmed.strip_prefix("description:") {
                let v = val.trim().trim_matches(['"', '\'']);
                if !v.is_empty() {
                    description = v.to_string();
                }
            }
        }
    }
    (name, description)
}

fn read_config_agent() -> Option<String> {
    let raw = fs::read_to_string(config_path()).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    val.get("default_agent")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn is_on_path(cmd: &str) -> bool {
    Command::new("which")
        .arg(cmd)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn config_path() -> PathBuf {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|h| h.join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("paty").join("config.json")
}

fn home_dir() -> Option<PathBuf> {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}
