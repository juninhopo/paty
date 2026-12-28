use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::tags::config_file;

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
pub struct Link {
    pub url: String,
    pub path: PathBuf,
}

pub type Links = HashMap<u32, Link>;

pub fn normalize(raw: &str) -> Option<String> {
    let url = raw.trim();
    if url.is_empty() || url.contains(char::is_whitespace) {
        return None;
    }
    if url.contains("://") {
        Some(url.to_string())
    } else {
        Some(format!("https://{url}"))
    }
}

// Terminal ids restart from 1 with the daemon, so a link only counts while
// the terminal still lives in the folder it was attached in.
pub fn get<'a>(links: &'a Links, id: u32, path: &Path) -> Option<&'a str> {
    links
        .get(&id)
        .filter(|link| link.path == path)
        .map(|link| link.url.as_str())
}

pub fn load() -> Links {
    fs::read_to_string(config_file("links.json"))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

pub fn save(links: &Links) {
    let path = config_file("links.json");
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(links) {
        let _ = fs::write(path, json);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_adds_scheme_and_rejects_junk() {
        assert_eq!(normalize("  https://a.slack.com/archives/C1/p2 ").as_deref(), Some("https://a.slack.com/archives/C1/p2"));
        assert_eq!(normalize("a.slack.com/x").as_deref(), Some("https://a.slack.com/x"));
        assert_eq!(normalize("slack://channel?id=C1").as_deref(), Some("slack://channel?id=C1"));
        assert_eq!(normalize(""), None);
        assert_eq!(normalize("two words"), None);
    }

    #[test]
    fn link_is_ignored_when_the_id_was_reused_in_another_folder() {
        let mut links = Links::new();
        links.insert(3, Link { url: "https://x".into(), path: "/a".into() });
        assert_eq!(get(&links, 3, Path::new("/a")), Some("https://x"));
        assert_eq!(get(&links, 3, Path::new("/b")), None);
        assert_eq!(get(&links, 4, Path::new("/a")), None);
    }
}
