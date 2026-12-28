use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// A project's sidebar is a flat list: a tag owns every terminal after it, up to the next tag.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Item {
    Term(u32),
    Tag {
        name: String,
        #[serde(default)]
        collapsed: bool,
    },
}

pub type Layouts = HashMap<PathBuf, Vec<Item>>;

struct Block {
    name: String,
    collapsed: bool,
    terms: Vec<u32>,
}

fn split(items: &[Item]) -> (Vec<u32>, Vec<Block>) {
    let mut untagged = Vec::new();
    let mut blocks: Vec<Block> = Vec::new();
    for item in items {
        match item {
            Item::Term(id) => match blocks.last_mut() {
                Some(block) => block.terms.push(*id),
                None => untagged.push(*id),
            },
            Item::Tag { name, collapsed } => blocks.push(Block {
                name: name.clone(),
                collapsed: *collapsed,
                terms: Vec::new(),
            }),
        }
    }
    (untagged, blocks)
}

fn join(untagged: Vec<u32>, blocks: Vec<Block>) -> Vec<Item> {
    let mut items: Vec<Item> = untagged.into_iter().map(Item::Term).collect();
    for block in blocks {
        items.push(Item::Tag {
            name: block.name,
            collapsed: block.collapsed,
        });
        items.extend(block.terms.into_iter().map(Item::Term));
    }
    items
}

/// Drops terminals that no longer exist and puts unknown ones at the end of the untagged section.
pub fn normalized(items: &[Item], live: &[u32]) -> Vec<Item> {
    let mut seen: Vec<u32> = Vec::new();
    let mut out: Vec<Item> = Vec::new();
    for item in items {
        match item {
            Item::Term(id) => {
                if live.contains(id) && !seen.contains(id) {
                    seen.push(*id);
                    out.push(item.clone());
                }
            }
            Item::Tag { .. } => out.push(item.clone()),
        }
    }
    let first_tag = out
        .iter()
        .position(|i| matches!(i, Item::Tag { .. }))
        .unwrap_or(out.len());
    let fresh: Vec<Item> = live
        .iter()
        .filter(|id| !seen.contains(id))
        .map(|id| Item::Term(*id))
        .collect();
    out.splice(first_tag..first_tag, fresh);
    out
}

pub fn term_ids(items: &[Item]) -> Vec<u32> {
    items
        .iter()
        .filter_map(|i| match i {
            Item::Term(id) => Some(*id),
            Item::Tag { .. } => None,
        })
        .collect()
}

pub fn tag_count(items: &[Item]) -> usize {
    split(items).1.len()
}

pub fn tag_name(items: &[Item], tag_idx: usize) -> Option<String> {
    split(items).1.get(tag_idx).map(|b| b.name.clone())
}

pub fn tag_of(items: &[Item], term: u32) -> Option<usize> {
    split(items).1.iter().position(|b| b.terms.contains(&term))
}

pub fn move_term(items: &mut [Item], term: u32, down: bool) -> bool {
    let Some(pos) = items.iter().position(|i| *i == Item::Term(term)) else {
        return false;
    };
    let other = if down {
        pos + 1
    } else if pos > 0 {
        pos - 1
    } else {
        return false;
    };
    if other >= items.len() {
        return false;
    }
    if let Item::Tag { collapsed, .. } = &mut items[other] {
        *collapsed = false;
    }
    items.swap(pos, other);
    true
}

/// Moves a tag with all its terminals past the neighbouring tag. Returns the tag's new index.
pub fn move_tag(items: &mut Vec<Item>, tag_idx: usize, down: bool) -> Option<usize> {
    let (untagged, mut blocks) = split(items);
    let other = if down {
        tag_idx + 1
    } else {
        tag_idx.checked_sub(1)?
    };
    if tag_idx >= blocks.len() || other >= blocks.len() {
        return None;
    }
    blocks.swap(tag_idx, other);
    *items = join(untagged, blocks);
    Some(other)
}

/// Puts a terminal at the end of the named tag, creating the tag when it does not exist.
pub fn assign(items: &mut Vec<Item>, term: Option<u32>, name: &str) -> usize {
    let (mut untagged, mut blocks) = split(items);
    if let Some(term) = term {
        untagged.retain(|id| *id != term);
        for block in &mut blocks {
            block.terms.retain(|id| *id != term);
        }
    }
    let idx = blocks
        .iter()
        .position(|b| b.name.eq_ignore_ascii_case(name))
        .unwrap_or_else(|| {
            blocks.push(Block {
                name: name.to_string(),
                collapsed: false,
                terms: Vec::new(),
            });
            blocks.len() - 1
        });
    if let Some(term) = term {
        blocks[idx].terms.push(term);
        blocks[idx].collapsed = false;
    }
    *items = join(untagged, blocks);
    idx
}

/// Removes the tag and returns its terminals to the untagged section.
pub fn remove_tag(items: &mut Vec<Item>, tag_idx: usize) -> Option<String> {
    let (mut untagged, mut blocks) = split(items);
    if tag_idx >= blocks.len() {
        return None;
    }
    let block = blocks.remove(tag_idx);
    untagged.extend(block.terms);
    *items = join(untagged, blocks);
    Some(block.name)
}

pub fn rename_tag(items: &mut Vec<Item>, tag_idx: usize, name: &str) {
    let (untagged, mut blocks) = split(items);
    if let Some(block) = blocks.get_mut(tag_idx) {
        block.name = name.to_string();
    }
    *items = join(untagged, blocks);
}

pub fn set_collapsed(items: &mut Vec<Item>, tag_idx: usize, collapsed: Option<bool>) {
    let (untagged, mut blocks) = split(items);
    if let Some(block) = blocks.get_mut(tag_idx) {
        block.collapsed = collapsed.unwrap_or(!block.collapsed);
    }
    *items = join(untagged, blocks);
}

pub fn config_file(name: &str) -> PathBuf {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("HOME")
                .or_else(|| env::var_os("USERPROFILE"))
                .map(|h| PathBuf::from(h).join(".config"))
        })
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("paty").join(name)
}

pub fn load() -> Layouts {
    fs::read_to_string(config_file("tags.json"))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

pub fn save(layouts: &Layouts) {
    let path = config_file("tags.json");
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(layouts) {
        let _ = fs::write(path, json);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(name: &str) -> Item {
        Item::Tag {
            name: name.into(),
            collapsed: false,
        }
    }

    #[test]
    fn new_terminals_land_before_the_first_tag() {
        let items = vec![Item::Term(1), tag("paulo"), Item::Term(2), Item::Term(9)];
        let out = normalized(&items, &[1, 2, 3]);
        assert_eq!(out, vec![Item::Term(1), Item::Term(3), tag("paulo"), Item::Term(2)]);
    }

    #[test]
    fn assign_creates_the_tag_and_moves_the_terminal() {
        let mut items = vec![Item::Term(1), Item::Term(2)];
        let idx = assign(&mut items, Some(1), "paulo");
        assert_eq!(idx, 0);
        assert_eq!(items, vec![Item::Term(2), tag("paulo"), Item::Term(1)]);
        assign(&mut items, Some(2), "Paulo");
        assert_eq!(items, vec![tag("paulo"), Item::Term(1), Item::Term(2)]);
        assert_eq!(tag_of(&items, 2), Some(0));
    }

    #[test]
    fn moving_a_tag_carries_its_terminals() {
        let mut items = vec![Item::Term(1), tag("a"), Item::Term(2), tag("b"), Item::Term(3)];
        assert_eq!(move_tag(&mut items, 0, true), Some(1));
        assert_eq!(items, vec![Item::Term(1), tag("b"), Item::Term(3), tag("a"), Item::Term(2)]);
        assert_eq!(move_tag(&mut items, 1, true), None);
    }

    #[test]
    fn moving_a_terminal_across_a_tag_changes_its_tag() {
        let mut items = vec![Item::Term(1), tag("a"), Item::Term(2)];
        assert!(move_term(&mut items, 1, true));
        assert_eq!(items, vec![tag("a"), Item::Term(1), Item::Term(2)]);
        assert_eq!(tag_of(&items, 1), Some(0));
    }

    #[test]
    fn removing_a_tag_returns_terminals_to_untagged() {
        let mut items = vec![Item::Term(1), tag("a"), Item::Term(2), tag("b"), Item::Term(3)];
        assert_eq!(remove_tag(&mut items, 0), Some("a".into()));
        assert_eq!(items, vec![Item::Term(1), Item::Term(2), tag("b"), Item::Term(3)]);
    }
}
