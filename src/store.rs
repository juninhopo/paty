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
