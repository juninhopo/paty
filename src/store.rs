use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ratatui::style::Color;
use serde::{Deserialize, Serialize};

const PALETTE: &[Color] = &[
    Color::Rgb(158, 224, 158),
    Color::Rgb(122, 162, 247),
    Color::Rgb(224, 175, 104),
    Color::Rgb(187, 154, 247),
    Color::Rgb(125, 207, 255),
    Color::Rgb(247, 118, 142),
];

#[derive(Clone, Serialize, Deserialize)]
pub struct Project {
    pub name: String,
    pub path: PathBuf,
    pub color_index: usize,
}

impl Project {
    pub fn color(&self) -> Color {
        PALETTE[self.color_index % PALETTE.len()]
    }

    pub fn display_path(&self) -> String {
        if let Some(home) = home_dir()
            && let Ok(rel) = self.path.strip_prefix(&home)
        {
            return rel.display().to_string();
        }
        self.path.display().to_string()
    }
}

pub fn load_sidebar_width() -> Option<u16> {
    let raw = fs::read_to_string(paty_config_path()).ok()?;
    let val: serde_json::Value = serde_json::from_str(&raw).ok()?;
    val.get("sidebar_width")?.as_u64().map(|v| v as u16)
}

pub fn save_sidebar_width(width: u16) {
    let path = paty_config_path();
    let mut root: serde_json::Value = fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    if let Some(obj) = root.as_object_mut() {
        obj.insert("sidebar_width".into(), serde_json::json!(width));
    }
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(&root) {
        let _ = fs::write(path, json);
    }
}

fn paty_config_path() -> PathBuf {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|h| h.join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("paty").join("config.json")
}

pub fn config_path() -> PathBuf {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|h| h.join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("paty").join("projects.json")
}

pub fn load() -> Vec<Project> {
    let path = config_path();
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn save(projects: &[Project]) -> io::Result<()> {
    let path = config_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(projects)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    fs::write(path, json)
}

/// Adds a folder (if not already present) and returns its index in the list.
pub fn add_folder(projects: &mut Vec<Project>, input: &Path) -> io::Result<usize> {
    let abs = fs::canonicalize(input)?;
    if !abs.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("not a directory: {}", abs.display()),
        ));
    }

    if let Some(idx) = projects.iter().position(|p| p.path == abs) {
        return Ok(idx);
    }

    let name = abs
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| abs.display().to_string());

    let color_index = projects.len() % PALETTE.len();
    projects.push(Project {
        name,
        path: abs,
        color_index,
    });
    save(projects)?;
    Ok(projects.len() - 1)
}

pub fn complete_folders(raw: &str) -> Vec<PathBuf> {
    let trimmed = raw.trim();
    let expanded = expand_tilde(if trimmed.is_empty() { "~/" } else { trimmed });
    let ends_with_sep = trimmed.ends_with('/') || trimmed.ends_with(std::path::MAIN_SEPARATOR);

    let (parent, query) = if ends_with_sep && expanded.is_dir() {
        (expanded, String::new())
    } else {
        let p = expanded
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("/"));
        let q = expanded
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        (p, q)
    };

    let Ok(entries) = fs::read_dir(&parent) else {
        return Vec::new();
    };

    let mut starts = Vec::new();
    let mut contains = Vec::new();

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        if name.starts_with('.') && !query.starts_with('.') {
            continue;
        }
        let low = name.to_ascii_lowercase();
        if query.is_empty() || low.starts_with(&query) {
            starts.push(path);
        } else if low.contains(&query) {
            contains.push(path);
        }
    }

    starts.sort();
    contains.sort();
    starts.extend(contains);
    starts.truncate(30);
    starts
}

pub fn format_with_tilde(path: &Path) -> String {
    if let Some(home) = home_dir()
        && let Ok(rel) = path.strip_prefix(&home)
    {
        if rel.as_os_str().is_empty() {
            return "~".into();
        }
        return format!("~/{}", rel.display());
    }
    path.display().to_string()
}

pub fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("~/")
        && let Some(home) = home_dir()
    {
        return home.join(rest);
    }
    if trimmed == "~"
        && let Some(home) = home_dir()
    {
        return home;
    }
    PathBuf::from(trimmed)
}

fn home_dir() -> Option<PathBuf> {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}
