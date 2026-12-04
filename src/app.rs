use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use crossterm::event::KeyEvent;
use ratatui::layout::Rect;

use crate::ai_stats::AiStats;
use crate::daemon::{DaemonClient, SessionSummary};
use crate::metrics::Metrics;
use crate::palette::{CommandId, Palette, PaletteMode, PromptKind};
use crate::store::{self, Project};
use crate::term::{self, TermFrame};
use crate::toast::Toast;

const SIDEBAR_MIN: u16 = 22;
const SIDEBAR_MAX: u16 = 52;
const SIDEBAR_DEFAULT: u16 = 30;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Sidebar,
    Terminal,
}

#[derive(Default)]
pub struct LayoutHit {
    pub sidebar_area: Rect,
    pub main_area: Rect,
    pub term_inner: Rect,
    pub project_rows: Vec<(u16, u16, usize)>,
}

pub struct App {
    pub host: String,
    pub projects: Vec<Project>,
    pub selected: usize,
    pub metrics: Metrics,
    pub ai: AiStats,
    pub daemon: DaemonClient,
    pub sessions: HashMap<PathBuf, SessionSummary>,
    pub active_frame: Option<TermFrame>,
    pub sidebar_visible: bool,
    pub sidebar_width: u16,
    pub sidebar_scroll: u16,
    pub focus: Focus,
    pub collapsed: HashSet<PathBuf>,
    pub pane_size: (u16, u16),
    pub hit: LayoutHit,
    pub palette: Option<Palette>,
    pub show_keys: bool,
    pub toast: Option<Toast>,
    pub should_quit: bool,
}

impl App {
    pub fn load(daemon: DaemonClient) -> Self {
        let mut app = Self {
            host: detect_hostname(),
            projects: store::load(),
            selected: 0,
            metrics: Metrics::new(),
            ai: AiStats::new(),
            daemon,
            sessions: HashMap::new(),
            active_frame: None,
            sidebar_visible: true,
            sidebar_width: SIDEBAR_DEFAULT,
            sidebar_scroll: 0,
            focus: Focus::Sidebar,
            collapsed: HashSet::new(),
            pane_size: (24, 80),
            hit: LayoutHit::default(),
            palette: None,
            show_keys: false,
            toast: None,
            should_quit: false,
        };
        app.refresh_sessions();
        app
    }

    pub fn tick(&mut self) {
        self.metrics.refresh_if_due();
        self.ai.refresh_if_due();
        if self.toast.as_ref().is_some_and(Toast::is_expired) {
            self.toast = None;
        }
        self.refresh_sessions();
    }

    fn refresh_sessions(&mut self) {
        let list = self.daemon.list();
        self.sessions.clear();
        for s in list {
            self.sessions.insert(s.path.clone(), s);
        }

        let selected_path = self.selected_project().map(|p| p.path.clone());
        if let Some(path) = selected_path {
            if self.sessions.contains_key(&path) {
                self.active_frame = self.daemon.snapshot(&path);
            } else {
                self.active_frame = None;
                if self.focus == Focus::Terminal {
                    self.focus = Focus::Sidebar;
                }
            }
        } else {
            self.active_frame = None;
            if self.focus == Focus::Terminal {
                self.focus = Focus::Sidebar;
            }
        }
    }

    pub fn sync_pane_size(&mut self, rows: u16, cols: u16) {
        let changed = self.pane_size != (rows, cols);
        self.pane_size = (rows, cols);
        if changed
            && let Some(path) = self.selected_project().map(|p| p.path.clone())
            && self.sessions.contains_key(&path)
        {
            self.daemon.resize(&path, rows, cols);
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

    pub fn selected_session(&self) -> Option<&SessionSummary> {
        let path = &self.selected_project()?.path;
        self.sessions.get(path)
    }

    pub fn open_or_focus_terminal(&mut self) {
        let Some(project) = self.selected_project() else {
            self.toast = Some(Toast::warn("no project selected"));
            return;
        };
        let path = project.path.clone();
        let title = project.name.clone();
        let (rows, cols) = self.pane_size;

        if let Err(err) = self.daemon.open(&path, title, rows, cols) {
            self.toast = Some(Toast::warn(format!("terminal failed: {err}")));
            return;
        }
        self.daemon.resize(&path, rows, cols);
        self.daemon.ack(&path);
        self.focus = Focus::Terminal;
        self.refresh_sessions();
    }

    pub fn close_selected_terminal(&mut self) {
        let Some(path) = self.selected_project().map(|p| p.path.clone()) else {
            return;
        };
        match self.daemon.close(&path) {
            Ok(()) => {
                self.focus = Focus::Sidebar;
                self.toast = Some(Toast::info("terminal closed"));
                self.refresh_sessions();
            }
            Err(err) => {
                self.toast = Some(Toast::warn(err));
            }
        }
    }

    pub fn send_key_to_terminal(&mut self, key: KeyEvent) {
        let Some(path) = self.selected_project().map(|p| p.path.clone()) else {
            return;
        };
        if let Some(bytes) = term::encode_key(key) {
            self.daemon.input(&path, bytes);
        }
    }

    pub fn scroll_terminal(&mut self, delta: isize) {
        if let Some(path) = self.selected_project().map(|p| p.path.clone())
            && self.sessions.contains_key(&path)
        {
            self.daemon.scroll(&path, delta);
        }
    }

    pub fn remove_selected_project(&mut self) {
        if self.selected < self.projects.len() {
            let removed = self.projects.remove(self.selected);
            let _ = self.daemon.close(&removed.path);
            self.collapsed.remove(&removed.path);
            if self.selected >= self.projects.len() && self.selected > 0 {
                self.selected -= 1;
            }
            let _ = store::save(&self.projects);
            self.toast = Some(Toast::info(format!("removed {}", removed.name)));
            self.refresh_sessions();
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
        if let Some(path) = self.selected_project().map(|p| p.path.clone())
            && !self.collapsed.remove(&path)
        {
            self.collapsed.insert(path);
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

    pub fn grow_sidebar(&mut self) {
        self.sidebar_width = (self.sidebar_width + 2).min(SIDEBAR_MAX);
    }

    pub fn shrink_sidebar(&mut self) {
        self.sidebar_width = self.sidebar_width.saturating_sub(2).max(SIDEBAR_MIN);
    }

    pub fn handle_click(&mut self, col: u16, row: u16, open_link: bool) {
        if self.palette.is_some() || self.show_keys {
            return;
        }
        let pos = ratatui::layout::Position::new(col, row);
        if open_link && self.hit.term_inner.contains(pos) {
            let rel_row = (row - self.hit.term_inner.y) as usize;
            let rel_col = (col - self.hit.term_inner.x) as usize;
            if let Some(frame) = &self.active_frame
                && let Some(url) = term::url_at(frame, rel_row, rel_col)
            {
                open_url_in_browser(&url);
                self.toast = Some(Toast::info(format!("opened {url}")));
                return;
            }
        }
        if self.sidebar_visible && self.hit.sidebar_area.contains(pos) {
            self.focus = Focus::Sidebar;
            if let Some((_, _, idx)) = self
                .hit
                .project_rows
                .iter()
                .find(|(y0, y1, _)| row >= *y0 && row < *y1)
                .copied()
            {
                if self.selected == idx {
                    self.open_or_focus_terminal();
                } else {
                    self.selected = idx;
                }
            }
        } else if self.hit.main_area.contains(pos) {
            self.open_or_focus_terminal();
        }
    }

    pub fn handle_scroll(&mut self, col: u16, row: u16, up: bool) {
        if self.palette.is_some() || self.show_keys {
            return;
        }
        let pos = ratatui::layout::Position::new(col, row);
        if self.sidebar_visible && self.hit.sidebar_area.contains(pos) {
            if up {
                self.select_prev();
            } else {
                self.select_next();
            }
        } else if self.hit.main_area.contains(pos) {
            self.scroll_terminal(if up { 3 } else { -3 });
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
                let current = self.selected_session().map(|s| s.title.clone());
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
                if !self.sidebar_visible && self.selected_session().is_some() {
                    self.focus = Focus::Terminal;
                }
            }
            CommandId::GrowSidebar => {
                self.palette = None;
                self.grow_sidebar();
            }
            CommandId::ShrinkSidebar => {
                self.palette = None;
                self.shrink_sidebar();
            }
            CommandId::SwapFocus => {
                self.palette = None;
                self.swap_focus();
            }
            CommandId::Detach => {
                self.palette = None;
                self.should_quit = true;
            }
            CommandId::StopDaemon => {
                self.palette = None;
                self.daemon.shutdown();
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
                if let Some(path) = self.selected_project().map(|p| p.path.clone()) {
                    match self.daemon.rename(&path, trimmed.to_string()) {
                        Ok(()) => {
                            self.toast = Some(Toast::info(format!("terminal renamed to {trimmed}")));
                        }
                        Err(err) => {
                            self.toast = Some(Toast::warn(err));
                        }
                    }
                }
            }
        }
    }
}

fn open_url_in_browser(url: &str) {
    let url = url.to_string();
    std::thread::spawn(move || {
        #[cfg(target_os = "macos")]
        let _ = Command::new("open").arg(&url).status();
        #[cfg(target_os = "linux")]
        let _ = Command::new("xdg-open").arg(&url).status();
        #[cfg(target_os = "windows")]
        let _ = Command::new("cmd").args(["/C", "start", "", &url]).status();
    });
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
