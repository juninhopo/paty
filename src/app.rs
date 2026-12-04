use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use crossterm::event::KeyEvent;
use ratatui::layout::Rect;

use crate::ai_stats::AiStats;
use crate::daemon::{DaemonClient, SessionSummary};
use crate::git::{self, FileDiff, GitCache};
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SidebarRow {
    Project(usize),
    Terminal { project_idx: usize, term_id: u32 },
}

#[derive(Default)]
pub struct LayoutHit {
    pub sidebar_area: Rect,
    pub main_area: Rect,
    pub term_inner: Rect,
    pub rows: Vec<(u16, u16, SidebarRow)>,
}

pub struct DiffView {
    pub title: String,
    pub files: Vec<FileDiff>,
    pub selected_file: usize,
    pub focus_files: bool,
    pub scroll: u16,
}

impl DiffView {
    pub fn current_file(&self) -> Option<&FileDiff> {
        self.files.get(self.selected_file)
    }

    pub fn next_file(&mut self) {
        if !self.files.is_empty() {
            self.selected_file = (self.selected_file + 1) % self.files.len();
            self.scroll = 0;
        }
    }

    pub fn prev_file(&mut self) {
        if !self.files.is_empty() {
            self.selected_file = (self.selected_file + self.files.len() - 1) % self.files.len();
            self.scroll = 0;
        }
    }

    pub fn max_scroll(&self) -> u16 {
        self.current_file()
            .map(|f| f.lines.len().saturating_sub(1) as u16)
            .unwrap_or(0)
    }
}

pub struct App {
    pub host: String,
    pub projects: Vec<Project>,
    pub selected: usize,
    pub selected_term_id: Option<u32>,
    pub metrics: Metrics,
    pub ai: AiStats,
    pub git: GitCache,
    pub daemon: DaemonClient,
    pub sessions: Vec<SessionSummary>,
    pub active_frame: Option<TermFrame>,
    pub sidebar_visible: bool,
    pub sidebar_width: u16,
    pub sidebar_scroll: u16,
    pub focus: Focus,
    pub collapsed: HashSet<PathBuf>,
    pub pane_size: (u16, u16),
    pub hit: LayoutHit,
    pub palette: Option<Palette>,
    pub diff_view: Option<DiffView>,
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
            selected_term_id: None,
            metrics: Metrics::new(),
            ai: AiStats::new(),
            git: GitCache::new(),
            daemon,
            sessions: Vec::new(),
            active_frame: None,
            sidebar_visible: true,
            sidebar_width: SIDEBAR_DEFAULT,
            sidebar_scroll: 0,
            focus: Focus::Sidebar,
            collapsed: HashSet::new(),
            pane_size: (24, 80),
            hit: LayoutHit::default(),
            palette: None,
            diff_view: None,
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
        let paths: Vec<PathBuf> = self.projects.iter().map(|p| p.path.clone()).collect();
        self.git.refresh_if_due(paths);
        if self.toast.as_ref().is_some_and(Toast::is_expired) {
            self.toast = None;
        }
        self.refresh_sessions();
    }

    fn refresh_sessions(&mut self) {
        self.sessions = self.daemon.list();

        if let Some(id) = self.selected_term_id
            && !self.sessions.iter().any(|s| s.id == id)
        {
            self.selected_term_id = None;
        }

        if let Some(id) = self.active_terminal_id() {
            self.active_frame = self.daemon.snapshot(id);
        } else {
            self.active_frame = None;
            if self.focus == Focus::Terminal {
                self.focus = Focus::Sidebar;
            }
        }
    }

    pub fn sessions_for_project(&self, path: &Path) -> Vec<&SessionSummary> {
        self.sessions.iter().filter(|s| s.path == path).collect()
    }

    pub fn sidebar_rows(&self) -> Vec<SidebarRow> {
        let mut rows = Vec::new();
        for (idx, project) in self.projects.iter().enumerate() {
            rows.push(SidebarRow::Project(idx));
            if !self.collapsed.contains(&project.path) {
                for s in self.sessions.iter().filter(|s| s.path == project.path) {
                    rows.push(SidebarRow::Terminal {
                        project_idx: idx,
                        term_id: s.id,
                    });
                }
            }
        }
        rows
    }

    pub fn current_row(&self) -> Option<SidebarRow> {
        if self.projects.is_empty() {
            return None;
        }
        if let Some(id) = self.selected_term_id {
            Some(SidebarRow::Terminal {
                project_idx: self.selected,
                term_id: id,
            })
        } else {
            Some(SidebarRow::Project(self.selected))
        }
    }

    fn apply_row(&mut self, row: SidebarRow) {
        match row {
            SidebarRow::Project(idx) => {
                self.selected = idx;
                self.selected_term_id = None;
            }
            SidebarRow::Terminal {
                project_idx,
                term_id,
            } => {
                self.selected = project_idx;
                self.selected_term_id = Some(term_id);
            }
        }
    }

    pub fn active_terminal_id(&self) -> Option<u32> {
        if let Some(id) = self.selected_term_id
            && self.sessions.iter().any(|s| s.id == id)
        {
            return Some(id);
        }
        let path = &self.selected_project()?.path;
        self.sessions.iter().find(|s| &s.path == path).map(|s| s.id)
    }

    pub fn active_session(&self) -> Option<&SessionSummary> {
        let id = self.active_terminal_id()?;
        self.sessions.iter().find(|s| s.id == id)
    }

    pub fn sync_pane_size(&mut self, rows: u16, cols: u16) {
        let changed = self.pane_size != (rows, cols);
        self.pane_size = (rows, cols);
        if changed && let Some(id) = self.active_terminal_id() {
            self.daemon.resize(id, rows, cols);
        }
    }

    pub fn add_and_select(&mut self, path: &Path) -> io::Result<usize> {
        let idx = store::add_folder(&mut self.projects, path)?;
        self.selected = idx;
        self.selected_term_id = None;
        Ok(idx)
    }

    pub fn selected_project(&self) -> Option<&Project> {
        self.projects.get(self.selected)
    }

    pub fn open_or_focus_terminal(&mut self) {
        if let Some(id) = self.active_terminal_id() {
            let (rows, cols) = self.pane_size;
            self.daemon.resize(id, rows, cols);
            self.daemon.ack(id);
            self.selected_term_id = Some(id);
            self.focus = Focus::Terminal;
            self.refresh_sessions();
            return;
        }
        self.new_terminal_in_selected_project();
    }

    pub fn new_terminal_in_selected_project(&mut self) {
        let Some(project) = self.selected_project() else {
            self.toast = Some(Toast::warn("no project selected"));
            return;
        };
        let path = project.path.clone();
        let count = self.sessions_for_project(&path).len();
        let title = if count == 0 {
            project.name.clone()
        } else {
            format!("{} {}", project.name, count + 1)
        };
        let (rows, cols) = self.pane_size;

        match self.daemon.new_terminal(&path, title, rows, cols) {
            Ok(id) => {
                self.collapsed.remove(&path);
                self.selected_term_id = Some(id);
                self.focus = Focus::Terminal;
                self.refresh_sessions();
            }
            Err(err) => {
                self.toast = Some(Toast::warn(format!("terminal failed: {err}")));
            }
        }
    }

    pub fn close_selected_terminal(&mut self) {
        let Some(id) = self.active_terminal_id() else {
            self.toast = Some(Toast::warn("no open terminal here"));
            return;
        };
        match self.daemon.close(id) {
            Ok(()) => {
                self.selected_term_id = None;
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
        let Some(id) = self.active_terminal_id() else {
            return;
        };
        if let Some(bytes) = term::encode_key(key) {
            self.daemon.input(id, bytes);
        }
    }

    pub fn scroll_terminal(&mut self, delta: isize, col: u16, row: u16) {
        if let Some(id) = self.active_terminal_id() {
            self.daemon.scroll(id, delta, col, row);
        }
    }

    pub fn remove_selected_project(&mut self) {
        if self.selected < self.projects.len() {
            let removed = self.projects.remove(self.selected);
            self.daemon.close_project(&removed.path);
            self.collapsed.remove(&removed.path);
            self.selected_term_id = None;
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
        let rows = self.sidebar_rows();
        if rows.is_empty() {
            return;
        }
        let pos = self
            .current_row()
            .and_then(|cur| rows.iter().position(|r| *r == cur))
            .unwrap_or(0);
        self.apply_row(rows[(pos + 1) % rows.len()]);
    }

    pub fn select_prev(&mut self) {
        let rows = self.sidebar_rows();
        if rows.is_empty() {
            return;
        }
        let pos = self
            .current_row()
            .and_then(|cur| rows.iter().position(|r| *r == cur))
            .unwrap_or(0);
        self.apply_row(rows[(pos + rows.len() - 1) % rows.len()]);
    }

    pub fn select_first(&mut self) {
        if let Some(first) = self.sidebar_rows().first().copied() {
            self.apply_row(first);
        }
    }

    pub fn select_last(&mut self) {
        if let Some(last) = self.sidebar_rows().last().copied() {
            self.apply_row(last);
        }
    }

    pub fn toggle_collapse_selected(&mut self) {
        if let Some(path) = self.selected_project().map(|p| p.path.clone()) {
            if !self.collapsed.remove(&path) {
                self.collapsed.insert(path);
                self.selected_term_id = None;
            }
        }
    }

    pub fn set_collapsed_selected(&mut self, collapsed: bool) {
        if let Some(path) = self.selected_project().map(|p| p.path.clone()) {
            if collapsed {
                self.collapsed.insert(path);
                self.selected_term_id = None;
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

    pub fn open_diff(&mut self) {
        let Some(project) = self.selected_project() else {
            self.toast = Some(Toast::warn("no project selected"));
            return;
        };
        match git::diff_files(&project.path) {
            Ok(files) => {
                self.diff_view = Some(DiffView {
                    title: format!("Diff · {}", project.name),
                    files,
                    selected_file: 0,
                    focus_files: true,
                    scroll: 0,
                });
            }
            Err(err) => {
                self.toast = Some(Toast::warn(err));
            }
        }
    }

    pub fn handle_click(&mut self, col: u16, row: u16, open_link: bool) {
        if self.palette.is_some() || self.show_keys || self.diff_view.is_some() {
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
            if let Some((_, _, hit_row)) = self
                .hit
                .rows
                .iter()
                .find(|(y0, y1, _)| row >= *y0 && row < *y1)
                .copied()
            {
                if self.current_row() == Some(hit_row) {
                    self.open_or_focus_terminal();
                } else {
                    self.apply_row(hit_row);
                }
            }
        } else if self.hit.main_area.contains(pos) {
            self.open_or_focus_terminal();
            if self.hit.term_inner.contains(pos)
                && let Some(id) = self.active_terminal_id()
            {
                let rel_col = col - self.hit.term_inner.x;
                let rel_row = row - self.hit.term_inner.y;
                self.daemon.mouse(id, 0, rel_col, rel_row, true);
            }
        }
    }

    pub fn handle_mouse_drag(&mut self, col: u16, row: u16) {
        if self.palette.is_some() || self.show_keys || self.diff_view.is_some() {
            return;
        }
        let pos = ratatui::layout::Position::new(col, row);
        if self.hit.term_inner.contains(pos)
            && let Some(id) = self.active_terminal_id()
        {
            let rel_col = col - self.hit.term_inner.x;
            let rel_row = row - self.hit.term_inner.y;
            self.daemon.mouse(id, 32, rel_col, rel_row, true);
        }
    }

    pub fn handle_mouse_up(&mut self, col: u16, row: u16) {
        if self.palette.is_some() || self.show_keys || self.diff_view.is_some() {
            return;
        }
        let pos = ratatui::layout::Position::new(col, row);
        if self.hit.term_inner.contains(pos)
            && let Some(id) = self.active_terminal_id()
        {
            let rel_col = col - self.hit.term_inner.x;
            let rel_row = row - self.hit.term_inner.y;
            self.daemon.mouse(id, 0, rel_col, rel_row, false);
        }
    }

    pub fn handle_scroll(&mut self, col: u16, row: u16, up: bool) {
        if let Some(diff) = &mut self.diff_view {
            if up {
                diff.scroll = diff.scroll.saturating_sub(3);
            } else {
                let max = diff.max_scroll();
                diff.scroll = (diff.scroll + 3).min(max);
            }
            return;
        }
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
            let rel_col = col.saturating_sub(self.hit.term_inner.x);
            let rel_row = row.saturating_sub(self.hit.term_inner.y);
            self.scroll_terminal(if up { 3 } else { -3 }, rel_col, rel_row);
        }
    }

    pub fn open_palette(&mut self) {
        self.palette = Some(Palette::open());
    }

    pub fn run_command(&mut self, id: CommandId) {
        match id {
            CommandId::OpenTerminal => {
                self.palette = None;
                self.new_terminal_in_selected_project();
            }
            CommandId::CloseTerminal => {
                self.palette = None;
                self.close_selected_terminal();
            }
            CommandId::RenameTerminal => {
                let current = self.active_session().map(|s| s.title.clone());
                if let Some(title) = current {
                    if let Some(palette) = &mut self.palette {
                        palette.start_prompt(PromptKind::RenameTerminal, "Terminal title", title);
                    }
                } else {
                    self.palette = None;
                    self.toast = Some(Toast::warn("no open terminal here"));
                }
            }
            CommandId::NewWorktree => {
                if let Some(palette) = &mut self.palette {
                    palette.start_prompt(PromptKind::NewWorktree, "New worktree / branch", String::new());
                }
            }
            CommandId::GitDiff => {
                self.palette = None;
                self.open_diff();
            }
            CommandId::GitOpenPr => {
                self.palette = None;
                if let Some(p) = self.selected_project() {
                    match git::open_pr(&p.path) {
                        Ok(()) => self.toast = Some(Toast::info("opened PR in browser")),
                        Err(err) => self.toast = Some(Toast::warn(err)),
                    }
                }
            }
            CommandId::GitCopyPrLink => {
                self.palette = None;
                if let Some(p) = self.selected_project() {
                    match git::copy_pr_url(&p.path) {
                        Ok(url) => self.toast = Some(Toast::info(format!("copied {url}"))),
                        Err(err) => self.toast = Some(Toast::warn(err)),
                    }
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
                if !self.sidebar_visible && self.active_terminal_id().is_some() {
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
            PromptKind::NewWorktree => {
                let Some(dir) = self.selected_project().map(|p| p.path.clone()) else {
                    self.toast = Some(Toast::warn("no project selected"));
                    return;
                };
                match git::create_worktree(&dir, &value) {
                    Ok(wt_path) => {
                        match self.add_and_select(&wt_path) {
                            Ok(_) => {
                                self.toast = Some(Toast::info(format!(
                                    "worktree created: {}",
                                    wt_path.display()
                                )));
                                self.new_terminal_in_selected_project();
                            }
                            Err(err) => self.toast = Some(Toast::warn(err.to_string())),
                        }
                    }
                    Err(err) => self.toast = Some(Toast::warn(err)),
                }
            }
            PromptKind::RenameTerminal => {
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    self.toast = Some(Toast::warn("title cannot be empty"));
                    return;
                }
                if let Some(id) = self.active_terminal_id() {
                    match self.daemon.rename(id, trimmed.to_string()) {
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
