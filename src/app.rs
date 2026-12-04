use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::ai_stats::AiStats;
use crate::metrics::Metrics;
use crate::palette::{CommandId, Palette, PaletteMode, PromptKind};
use crate::store::{self, Project};
use crate::term::TerminalSession;
use crate::toast::Toast;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Sidebar,
    Terminal,
}

pub struct App {
    pub host: String,
    pub projects: Vec<Project>,
    pub selected: usize,
    pub metrics: Metrics,
    pub ai: AiStats,
    pub sidebar_visible: bool,
    pub focus: Focus,
    pub terminals: HashMap<PathBuf, TerminalSession>,
    pub collapsed: HashSet<PathBuf>,
    pub pane_size: (u16, u16),
    pub palette: Option<Palette>,
    pub show_keys: bool,
    pub toast: Option<Toast>,
    pub should_quit: bool,
}

impl App {
    pub fn load() -> Self {
        Self {
            host: detect_hostname(),
            projects: store::load(),
            selected: 0,
            metrics: Metrics::new(),
            ai: AiStats::new(),
            sidebar_visible: true,
            focus: Focus::Sidebar,
            terminals: HashMap::new(),
            collapsed: HashSet::new(),
            pane_size: (24, 80),
            palette: None,
            show_keys: false,
            toast: None,
            should_quit: false,
        }
    }

    pub fn tick(&mut self) {
        self.metrics.refresh_if_due();
        self.ai.refresh_if_due();
        if self.toast.as_ref().is_some_and(Toast::is_expired) {
            self.toast = None;
        }

        let selected_path = self.selected_project().map(|p| p.path.clone());
        self.terminals.retain(|_, term| term.is_alive());
        if self.focus == Focus::Terminal {
            let active_alive = selected_path
                .as_ref()
                .is_some_and(|p| self.terminals.contains_key(p));
            if !active_alive {
                self.focus = Focus::Sidebar;
            }
        }
    }

    pub fn sync_pane_size(&mut self, rows: u16, cols: u16) {
        self.pane_size = (rows, cols);
        if let Some(term) = self.selected_terminal_mut() {
            term.resize(rows, cols);
        }
    }

    pub fn add_and_select(&mut self, path: &Path) -> io::Result<usize> {
        let idx = store::add_folder(&mut self.projects, path)?;
        self.selected = idx;
        Ok(idx)
    }

    pub fn selected_project(&self) -> Option<&Project> {
        self.projects.get(self.selected)
    }

    pub fn selected_terminal(&self) -> Option<&TerminalSession> {
        let path = &self.selected_project()?.path;
        self.terminals.get(path)
    }

    pub fn selected_terminal_mut(&mut self) -> Option<&mut TerminalSession> {
        let path = self.selected_project()?.path.clone();
        self.terminals.get_mut(&path)
    }

    pub fn open_or_focus_terminal(&mut self) {
        let Some(project) = self.selected_project() else {
            self.toast = Some(Toast::warn("no project selected"));
            return;
        };
        let path = project.path.clone();
        let title = project.name.clone();

        if !self.terminals.contains_key(&path) {
            let (rows, cols) = self.pane_size;
            match TerminalSession::spawn(&path, title, rows, cols) {
                Ok(term) => {
                    self.terminals.insert(path, term);
                }
                Err(err) => {
                    self.toast = Some(Toast::warn(format!("terminal failed: {err}")));
                    return;
                }
            }
        }
        self.focus = Focus::Terminal;
    }

    pub fn close_selected_terminal(&mut self) {
        let Some(path) = self.selected_project().map(|p| p.path.clone()) else {
            return;
        };
        if self.terminals.remove(&path).is_some() {
            self.focus = Focus::Sidebar;
            self.toast = Some(Toast::info("terminal closed"));
        } else {
            self.toast = Some(Toast::warn("no open terminal here"));
        }
    }

    pub fn remove_selected_project(&mut self) {
        if self.selected < self.projects.len() {
            let removed = self.projects.remove(self.selected);
            self.terminals.remove(&removed.path);
            self.collapsed.remove(&removed.path);
            if self.selected >= self.projects.len() && self.selected > 0 {
                self.selected -= 1;
            }
            let _ = store::save(&self.projects);
            self.toast = Some(Toast::info(format!("removed {}", removed.name)));
        } else {
            self.toast = Some(Toast::warn("no project selected"));
        }
    }

    pub fn swap_focus(&mut self) {
        match self.focus {
            Focus::Sidebar => self.open_or_focus_terminal(),
            Focus::Terminal => {
                self.sidebar_visible = true;
                self.focus = Focus::Sidebar;
            }
        }
    }

    pub fn select_next(&mut self) {
        if !self.projects.is_empty() {
            self.selected = (self.selected + 1) % self.projects.len();
        }
    }

    pub fn select_prev(&mut self) {
        if !self.projects.is_empty() {
            self.selected = (self.selected + self.projects.len() - 1) % self.projects.len();
        }
    }

    pub fn select_first(&mut self) {
        self.selected = 0;
    }

    pub fn select_last(&mut self) {
        if !self.projects.is_empty() {
            self.selected = self.projects.len() - 1;
        }
    }

    pub fn toggle_collapse_selected(&mut self) {
        if let Some(path) = self.selected_project().map(|p| p.path.clone()) {
            if !self.collapsed.remove(&path) {
                self.collapsed.insert(path);
            }
        }
    }

    pub fn set_collapsed_selected(&mut self, collapsed: bool) {
        if let Some(path) = self.selected_project().map(|p| p.path.clone()) {
            if collapsed {
                self.collapsed.insert(path);
            } else {
                self.collapsed.remove(&path);
            }
        }
    }

    pub fn move_down(&mut self) {
        if self.selected + 1 < self.projects.len() {
            self.projects.swap(self.selected, self.selected + 1);
            self.selected += 1;
            let _ = store::save(&self.projects);
        }
    }

    pub fn move_up(&mut self) {
        if self.selected > 0 && self.selected < self.projects.len() {
            self.projects.swap(self.selected, self.selected - 1);
            self.selected -= 1;
            let _ = store::save(&self.projects);
        }
    }

    pub fn open_palette(&mut self) {
        self.palette = Some(Palette::open());
    }

    pub fn run_command(&mut self, id: CommandId) {
        match id {
            CommandId::OpenTerminal => {
                self.palette = None;
                self.open_or_focus_terminal();
            }
            CommandId::CloseTerminal => {
                self.palette = None;
                self.close_selected_terminal();
            }
            CommandId::RenameTerminal => {
                let current = self.selected_terminal().map(|t| t.display_title());
                if let Some(title) = current {
                    if let Some(palette) = &mut self.palette {
                        palette.start_prompt(PromptKind::RenameTerminal, "Terminal title", title);
                    }
                } else {
                    self.palette = None;
                    self.toast = Some(Toast::warn("no open terminal here"));
                }
            }
            CommandId::AddProject => {
                if let Some(palette) = &mut self.palette {
                    palette.start_prompt(PromptKind::AddProject, "Folder path", "~/".into());
                }
            }
            CommandId::RenameProject => {
                let current = self
                    .selected_project()
                    .map(|p| p.name.clone())
                    .unwrap_or_default();
                if current.is_empty() {
                    self.palette = None;
                    self.toast = Some(Toast::warn("no project selected"));
                } else if let Some(palette) = &mut self.palette {
                    palette.start_prompt(PromptKind::RenameProject, "New project name", current);
                }
            }
            CommandId::RemoveProject => {
                self.palette = None;
                self.remove_selected_project();
            }
            CommandId::MoveProjectUp => {
                self.palette = None;
                self.move_up();
            }
            CommandId::MoveProjectDown => {
                self.palette = None;
                self.move_down();
            }
            CommandId::ToggleSidebar => {
                self.palette = None;
                self.sidebar_visible = !self.sidebar_visible;
                if !self.sidebar_visible && self.selected_terminal().is_some() {
                    self.focus = Focus::Terminal;
                }
            }
            CommandId::SwapFocus => {
                self.palette = None;
                self.swap_focus();
            }
            CommandId::Quit => {
                self.palette = None;
                self.should_quit = true;
            }
        }
    }

    pub fn submit_prompt(&mut self) {
        let Some(palette) = self.palette.take() else {
            return;
        };
        let PaletteMode::Prompt { kind, value, .. } = palette.mode else {
            return;
        };

        match kind {
            PromptKind::AddProject => {
                let path = store::expand_tilde(&value);
                match self.add_and_select(&path) {
                    Ok(idx) => {
                        let name = self.projects[idx].name.clone();
                        self.toast = Some(Toast::info(format!("added {name}")));
                    }
                    Err(err) => {
                        self.toast = Some(Toast::warn(format!("add failed: {err}")));
                    }
                }
            }
            PromptKind::RenameProject => {
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    self.toast = Some(Toast::warn("name cannot be empty"));
                    return;
                }
                if let Some(project) = self.projects.get_mut(self.selected) {
                    project.name = trimmed.to_string();
                    let _ = store::save(&self.projects);
                    self.toast = Some(Toast::info(format!("renamed to {trimmed}")));
                }
            }
            PromptKind::RenameTerminal => {
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    self.toast = Some(Toast::warn("title cannot be empty"));
                    return;
                }
                if let Some(term) = self.selected_terminal_mut() {
                    term.set_custom_title(trimmed.to_string());
                    self.toast = Some(Toast::info(format!("terminal renamed to {trimmed}")));
                }
            }
        }
    }
}

fn detect_hostname() -> String {
    Command::new("hostname")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().trim_end_matches(".local").to_ascii_uppercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "LOCALHOST".into())
}
