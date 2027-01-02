use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime};

use crossterm::event::KeyEvent;
use ratatui::layout::Rect;

use crate::ai_stats::AiStats;
use crate::ask::AskBox;
use crate::browser::{self, BrowserView};
use crate::copy_mode::{CopyMode, VisualMode};
use crate::links;
use crate::tags;
use crate::translate::TranslateView;
use crate::daemon::{DaemonClient, SessionSummary};
use crate::git::{self, FileDiff, GitCache};
use crate::issues::{self, IssueEntry, RepoEntry};
use crate::log::EventLog;
use crate::metrics::Metrics;
use crate::orphan_agents::{self, AgentProcess};
use crate::palette::{CommandId, Palette, PaletteMode, PromptKind};
use crate::skills::{self, AgentOption, SkillEntry};
use crate::store::{self, Project};
use crate::term::{self, TermFrame};
use crate::toast::Toast;
use crate::voice::{DictateTarget, Dictation, Speaker};

const SIDEBAR_MIN: u16 = 22;
const SIDEBAR_MAX: u16 = 64;
const SIDEBAR_DEFAULT: u16 = 34;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Sidebar,
    Terminal,
    Browser,
    Ask,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SidebarRow {
    ProjectHome(usize),
    Project(usize),
    Terminal { project_idx: usize, term_id: u32 },
    Tag { project_idx: usize, tag_idx: usize },
    Browser { project_idx: usize, browser_id: u32 },
}

pub struct FoundSession {
    pub id: u32,
    pub path: PathBuf,
    pub project: String,
    pub title: String,
    pub tag: Option<String>,
    pub link: Option<String>,
}

pub struct ClosedTerminal {
    pub path: PathBuf,
    pub title: String,
    pub tag: Option<String>,
    pub link: Option<String>,
    pub closed_at: SystemTime,
    pub at: Instant,
}

#[derive(Default)]
pub struct LayoutHit {
    pub sidebar_area: Rect,
    pub main_area: Rect,
    pub browser_inner: Option<Rect>,
    pub ask_history: Option<Rect>,
    pub links: Vec<(Rect, String)>,
    pub panes: Vec<(Rect, Rect, u32)>,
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

pub struct BriefView {
    pub title: String,
    pub text: String,
    pub scroll: u16,
    pub busy: bool,
    rx: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
}

impl BriefView {
    pub fn start(title: String, prompt: String) -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let res = run_brief_cli(&prompt);
            let _ = tx.send(res);
        });
        Self {
            title,
            text: String::new(),
            scroll: 0,
            busy: true,
            rx: Some(rx),
        }
    }

    pub fn poll(&mut self) {
        let Some(rx) = &self.rx else {
            return;
        };
        if let Ok(res) = rx.try_recv() {
            self.busy = false;
            self.rx = None;
            match res {
                Ok(t) => self.text = t,
                Err(e) => self.text = format!("Error: {e}"),
            }
        }
    }
}

pub enum ConfirmAction {
    RemoveProject {
        name: String,
    },
    CloseTerminal {
        title: String,
    },
    CloseBrowser {
        title: String,
    },
    KillAgent {
        pid: u32,
        name: String,
        ram: String,
        force: bool,
        outside_only: bool,
    },
    StopDaemon,
}

pub enum AgentModal {
    Skills {
        items: Vec<SkillEntry>,
        query: String,
        selected: usize,
    },
    SwitchAgent {
        agents: Vec<AgentOption>,
        current: String,
        selected: usize,
    },
    BackgroundAgents {
        items: Vec<AgentProcess>,
        outside_only: bool,
        selected: usize,
    },
}

pub enum IssueModal {
    PickRepo {
        repos: Vec<RepoEntry>,
        query: String,
        selected: usize,
    },
    CreateRepo {
        value: String,
    },
    List {
        repo: String,
        items: Vec<IssueEntry>,
        selected: usize,
    },
    NewIssue {
        repo: String,
        value: String,
    },
    Comment {
        repo: String,
        number: u64,
        title: String,
        value: String,
    },
}

pub struct App {
    pub host: String,
    pub projects: Vec<Project>,
    pub selected: usize,
    pub selected_home: bool,
    pub selected_term_id: Option<u32>,
    pub selected_browser_id: Option<u32>,
    pub browsers: Vec<BrowserView>,
    pub next_browser_id: u32,
    pub metrics: Metrics,
    pub ai: AiStats,
    pub git: GitCache,
    pub daemon: DaemonClient,
    pub sessions: Vec<SessionSummary>,
    daemon_lost: bool,
    pub layouts: tags::Layouts,
    pub links: links::Links,
    selected_tag: Option<(PathBuf, usize)>,
    pub frames: std::collections::HashMap<u32, TermFrame>,
    pub split_panes: bool,
    pub sidebar_visible: bool,
    pub sidebar_width: u16,
    pub sidebar_scroll: u16,
    pub focus: Focus,
    pub collapsed: HashSet<PathBuf>,
    pub pane_sizes: std::collections::HashMap<u32, (u16, u16)>,
    pub default_pane_size: (u16, u16),
    pub hit: LayoutHit,
    pub palette: Option<Palette>,
    pub diff_view: Option<DiffView>,
    pub issue_modal: Option<IssueModal>,
    pub agent_modal: Option<AgentModal>,
    pub ask_box: Option<AskBox>,
    pub ask_rendered: Vec<Vec<char>>,
    ask_drag_from: Option<(usize, usize)>,
    pub dictation: Option<Dictation>,
    pub speaker: Speaker,
    pub copy_mode: Option<CopyMode>,
    pub browser_fallback: Option<String>,
    pub brief_view: Option<BriefView>,
    pub translate: Option<TranslateView>,
    pub confirm: Option<ConfirmAction>,
    pub closed_history: Vec<ClosedTerminal>,
    pub log: EventLog,
    pub log_view_scroll: Option<u16>,
    pub removed_history: Vec<(usize, Project, Instant)>,
    pub keys_query: Option<String>,
    pub toast: Option<Toast>,
    pub should_quit: bool,
}

impl App {
    pub fn load(daemon: DaemonClient) -> Self {
        crate::voice::ensure_model_background();
        let mut app = Self {
            host: detect_hostname(),
            projects: store::load(),
            selected: 0,
            selected_home: false,
            selected_term_id: None,
            selected_browser_id: None,
            browsers: Vec::new(),
            next_browser_id: 1,
            metrics: Metrics::new(),
            ai: AiStats::new(),
            git: GitCache::new(),
            daemon,
            sessions: Vec::new(),
            daemon_lost: false,
            layouts: tags::load(),
            links: links::load(),
            selected_tag: None,
            frames: std::collections::HashMap::new(),
            split_panes: false,
            sidebar_visible: true,
            sidebar_width: store::load_sidebar_width()
                .map(|w| w.clamp(SIDEBAR_MIN, SIDEBAR_MAX))
                .unwrap_or(SIDEBAR_DEFAULT),
            sidebar_scroll: 0,
            focus: Focus::Sidebar,
            collapsed: HashSet::new(),
            pane_sizes: std::collections::HashMap::new(),
            default_pane_size: (24, 80),
            hit: LayoutHit::default(),
            palette: None,
            diff_view: None,
            issue_modal: None,
            agent_modal: None,
            ask_box: None,
            ask_rendered: Vec::new(),
            ask_drag_from: None,
            dictation: None,
            speaker: Speaker::new(),
            copy_mode: None,
            browser_fallback: None,
            brief_view: None,
            translate: None,
            confirm: None,
            closed_history: Vec::new(),
            log: EventLog::new(),
            log_view_scroll: None,
            removed_history: Vec::new(),
            keys_query: None,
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
        if let Some(ask) = &mut self.ask_box {
            ask.poll();
        }
        if let Some(brief) = &mut self.brief_view {
            brief.poll();
        }
        if let Some(text) = self.translate.as_mut().and_then(TranslateView::poll) {
            match CopyMode::copy_text(&text) {
                Ok(n) => self.notify_info(format!("translation copied ({n} chars)")),
                Err(e) => self.notify_warn(e),
            }
        }
        if let Some(dict) = &mut self.dictation {
            dict.poll();
            if let Some(result) = dict.finished.take() {
                let target = dict.target;
                self.dictation = None;
                match result {
                    Ok(text) => self.insert_dictated_text(target, text),
                    Err(err) => self.notify_warn(err),
                }
            }
        }
        let mut browser_clips = Vec::new();
        let mut browser_errs = Vec::new();
        for b in &mut self.browsers {
            if let Some(clip) = b.poll() {
                browser_clips.push(clip);
            }
            if let Some(err) = b.error.take() {
                browser_errs.push((b.id, err));
            }
        }
        for clip in browser_clips {
            let _ = CopyMode::copy_text(&clip);
        }
        for (id, err) in browser_errs {
            self.browsers.retain(|b| b.id != id);
            if self.selected_browser_id == Some(id) {
                self.selected_browser_id = None;
                if self.focus == Focus::Browser {
                    self.focus = Focus::Sidebar;
                }
            }
            self.notify_warn(err);
        }
        self.refresh_sessions();
    }

    fn refresh_sessions(&mut self) {
        let listed = self.daemon.list();
        self.daemon_lost = listed.is_none();
        self.sessions = listed.unwrap_or_default();

        if let Some(id) = self.selected_term_id
            && !self.sessions.iter().any(|s| s.id == id)
        {
            self.selected_term_id = None;
        }

        let visible_ids = self.visible_terminal_ids();
        self.frames.retain(|id, _| visible_ids.contains(id));
        self.pane_sizes.retain(|id, _| self.sessions.iter().any(|s| s.id == *id));

        for id in &visible_ids {
            if let Some(frame) = self.daemon.snapshot(*id) {
                self.frames.insert(*id, frame);
            }
        }

        if visible_ids.is_empty() && self.focus == Focus::Terminal {
            self.focus = Focus::Sidebar;
        }
    }

    pub fn visible_terminal_ids(&self) -> Vec<u32> {
        let Some(project) = self.selected_project() else {
            return Vec::new();
        };
        if self.split_panes {
            let ids: Vec<u32> = self
                .sessions
                .iter()
                .filter(|s| s.path == project.path)
                .map(|s| s.id)
                .collect();
            if !ids.is_empty() {
                return ids;
            }
        }
        self.active_terminal_id().into_iter().collect()
    }

    pub fn focus_pane_left(&mut self) {
        if self.split_panes {
            let ids = self.visible_terminal_ids();
            if let Some(active) = self.active_terminal_id()
                && let Some(pos) = ids.iter().position(|&id| id == active)
                && pos > 0
            {
                let prev = ids[pos - 1];
                self.selected_term_id = Some(prev);
                self.daemon.ack(prev);
                return;
            }
        }
        self.sidebar_visible = true;
        self.focus = Focus::Sidebar;
    }

    pub fn focus_pane_right(&mut self) {
        if self.split_panes {
            let ids = self.visible_terminal_ids();
            if let Some(active) = self.active_terminal_id()
                && let Some(pos) = ids.iter().position(|&id| id == active)
                && pos + 1 < ids.len()
            {
                let next = ids[pos + 1];
                self.selected_term_id = Some(next);
                self.daemon.ack(next);
            }
        }
    }

    pub fn sessions_for_project(&self, path: &Path) -> Vec<&SessionSummary> {
        let mut list: Vec<&SessionSummary> =
            self.sessions.iter().filter(|s| s.path == path).collect();
        if self.layouts.contains_key(path) {
            let order = tags::term_ids(&self.project_items(path));
            list.sort_by_key(|s| {
                order
                    .iter()
                    .position(|&id| id == s.id)
                    .unwrap_or(usize::MAX)
            });
        }
        list
    }

    pub fn project_items(&self, path: &Path) -> Vec<tags::Item> {
        let live: Vec<u32> = self
            .sessions
            .iter()
            .filter(|s| s.path == path)
            .map(|s| s.id)
            .collect();
        let saved = self.layouts.get(path).map(Vec::as_slice).unwrap_or(&[]);
        tags::normalized(saved, &live)
    }

    fn update_items<R>(&mut self, path: &Path, change: impl FnOnce(&mut Vec<tags::Item>) -> R) -> R {
        let mut items = if self.daemon_lost {
            self.layouts.get(path).cloned().unwrap_or_default()
        } else {
            self.project_items(path)
        };
        let result = change(&mut items);
        self.layouts.insert(path.to_path_buf(), items);
        tags::save(&self.layouts);
        result
    }

    fn selected_tag_idx(&self) -> Option<(PathBuf, usize)> {
        let (path, idx) = self.selected_tag.as_ref()?;
        let project = self.selected_project()?;
        (!self.selected_home
            && self.selected_term_id.is_none()
            && self.selected_browser_id.is_none()
            && &project.path == path
            && *idx < tags::tag_count(&self.project_items(path)))
        .then(|| (path.clone(), *idx))
    }

    pub fn link_for(&self, id: u32) -> Option<&str> {
        let session = self.sessions.iter().find(|s| s.id == id)?;
        links::get(&self.links, id, &session.path)
    }

    pub fn find_sessions(&self, query: &str) -> Vec<FoundSession> {
        let terms: Vec<String> = query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        let mut found = Vec::new();
        for project in &self.projects {
            let items = self.project_items(&project.path);
            for session in self.sessions_for_project(&project.path) {
                let tag = tags::tag_of(&items, session.id).and_then(|i| tags::tag_name(&items, i));
                let link = self.link_for(session.id).map(str::to_string);
                let haystack = format!(
                    "{} {} {} {} {}",
                    project.name,
                    session.title,
                    session.id,
                    tag.as_deref().unwrap_or(""),
                    link.as_deref().unwrap_or("")
                )
                .to_lowercase();
                let by_thread = link.as_deref().is_some_and(|url| links::same_thread(url, query));
                if by_thread || terms.iter().all(|t| haystack.contains(t)) {
                    found.push(FoundSession {
                        id: session.id,
                        path: project.path.clone(),
                        project: project.name.clone(),
                        title: session.title.clone(),
                        tag,
                        link,
                    });
                }
            }
        }
        found
    }

    pub fn open_find_session(&mut self) {
        self.open_palette();
        self.run_command(CommandId::FindSession);
    }

    fn jump_to_session(&mut self, found: &FoundSession) {
        let Some(idx) = self.projects.iter().position(|p| p.path == found.path) else {
            return;
        };
        self.selected = idx;
        self.collapsed.remove(&found.path);
        let items = self.project_items(&found.path);
        if let Some(tag_idx) = tags::tag_of(&items, found.id) {
            self.update_items(&found.path, |items| tags::set_collapsed(items, tag_idx, Some(false)));
        }
        self.selected_home = false;
        self.selected_tag = None;
        self.selected_browser_id = None;
        self.selected_term_id = Some(found.id);
        self.focus = Focus::Sidebar;
        self.daemon.ack(found.id);
    }

    pub fn open_selected_link(&mut self) {
        let Some(id) = self.active_terminal_id() else {
            self.toast = Some(Toast::warn("no open terminal here"));
            return;
        };
        match self.link_for(id).map(str::to_string) {
            Some(url) => self.open_url(&url),
            None => self.open_link_prompt(),
        }
    }

    pub fn open_link_prompt(&mut self) {
        self.open_palette();
        self.run_command(CommandId::LinkTerminal);
    }

    pub fn open_tag_prompt(&mut self) {
        self.open_palette();
        self.run_command(CommandId::TagTerminal);
    }

    fn remove_selected_tag(&mut self) -> bool {
        let Some((path, idx)) = self.selected_tag_idx() else {
            return false;
        };
        if let Some(name) = self.update_items(&path, |items| tags::remove_tag(items, idx)) {
            self.notify_info(format!("tag {name} removed, its terminals were kept"));
        }
        self.selected_tag = None;
        true
    }

    pub fn browsers_for_project(&self, path: &Path) -> Vec<&BrowserView> {
        self.browsers
            .iter()
            .filter(|b| browser::has_path_match(b, path))
            .collect()
    }

    pub fn active_browser(&self) -> Option<&BrowserView> {
        let id = self.selected_browser_id?;
        self.browsers.iter().find(|b| b.id == id)
    }

    pub fn sidebar_rows(&self) -> Vec<SidebarRow> {
        let mut rows = Vec::new();
        for (idx, project) in self.projects.iter().enumerate() {
            rows.push(SidebarRow::ProjectHome(idx));
            rows.push(SidebarRow::Project(idx));
            if !self.collapsed.contains(&project.path) {
                let mut tag_idx = 0;
                let mut hidden = false;
                for item in self.project_items(&project.path) {
                    match item {
                        tags::Item::Tag { collapsed, .. } => {
                            rows.push(SidebarRow::Tag {
                                project_idx: idx,
                                tag_idx,
                            });
                            tag_idx += 1;
                            hidden = collapsed;
                        }
                        tags::Item::Term(term_id) if !hidden => {
                            rows.push(SidebarRow::Terminal {
                                project_idx: idx,
                                term_id,
                            });
                        }
                        tags::Item::Term(_) => {}
                    }
                }
                for b in self.browsers_for_project(&project.path) {
                    rows.push(SidebarRow::Browser {
                        project_idx: idx,
                        browser_id: b.id,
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
        if self.selected_home {
            Some(SidebarRow::ProjectHome(self.selected))
        } else if let Some(id) = self.selected_browser_id {
            Some(SidebarRow::Browser {
                project_idx: self.selected,
                browser_id: id,
            })
        } else if let Some(id) = self.selected_term_id {
            Some(SidebarRow::Terminal {
                project_idx: self.selected,
                term_id: id,
            })
        } else if let Some((_, tag_idx)) = self.selected_tag_idx() {
            Some(SidebarRow::Tag {
                project_idx: self.selected,
                tag_idx,
            })
        } else {
            Some(SidebarRow::Project(self.selected))
        }
    }

    fn apply_row(&mut self, row: SidebarRow) {
        self.selected_tag = None;
        match row {
            SidebarRow::Tag {
                project_idx,
                tag_idx,
            } => {
                self.selected = project_idx;
                self.selected_home = false;
                self.selected_term_id = None;
                self.selected_browser_id = None;
                self.selected_tag = self
                    .projects
                    .get(project_idx)
                    .map(|p| (p.path.clone(), tag_idx));
            }
            SidebarRow::ProjectHome(idx) => {
                self.selected = idx;
                self.selected_home = true;
                self.selected_term_id = None;
                self.selected_browser_id = None;
                self.sync_home_ask();
            }
            SidebarRow::Project(idx) => {
                self.selected = idx;
                self.selected_home = false;
                self.selected_term_id = None;
                self.selected_browser_id = None;
            }
            SidebarRow::Terminal {
                project_idx,
                term_id,
            } => {
                self.selected = project_idx;
                self.selected_home = false;
                self.selected_term_id = Some(term_id);
                self.selected_browser_id = None;
            }
            SidebarRow::Browser {
                project_idx,
                browser_id,
            } => {
                self.selected = project_idx;
                self.selected_home = false;
                self.selected_term_id = None;
                self.selected_browser_id = Some(browser_id);
            }
        }
    }

    pub fn sync_home_ask(&mut self) {
        let idx = self.selected;
        let name = self
            .projects
            .get(idx)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "workspace".into());
        match &mut self.ask_box {
            Some(ask) if ask.project_index == idx => {}
            Some(ask) => ask.switch_project(idx, &name),
            None => self.ask_box = Some(AskBox::open(idx, &name)),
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

    pub fn sync_pane_size(&mut self, id: u32, rows: u16, cols: u16) {
        self.default_pane_size = (rows, cols);
        let prev = self.pane_sizes.insert(id, (rows, cols));
        if prev != Some((rows, cols)) {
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
        if let Some((path, idx)) = self.selected_tag_idx() {
            self.update_items(&path, |items| tags::set_collapsed(items, idx, None));
            return;
        }
        if self.selected_home {
            self.sync_home_ask();
            self.focus = Focus::Ask;
            return;
        }
        if let Some(bid) = self.selected_browser_id {
            if let Some(b) = self.browsers.iter().find(|b| b.id == bid) {
                b.set_visible(true);
                b.set_focused(true);
            }
            self.focus = Focus::Browser;
            return;
        }
        if let Some(id) = self.active_terminal_id() {
            let (rows, cols) = self.pane_sizes.get(&id).copied().unwrap_or(self.default_pane_size);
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
        let (rows, cols) = self.default_pane_size;
        let items = self.project_items(&path);
        let tag = self
            .selected_tag_idx()
            .map(|(_, idx)| idx)
            .or_else(|| self.selected_term_id.and_then(|id| tags::tag_of(&items, id)))
            .and_then(|idx| tags::tag_name(&items, idx));

        match self.daemon.new_terminal(&path, title, rows, cols) {
            Ok(id) => {
                self.collapsed.remove(&path);
                self.selected_term_id = Some(id);
                self.focus = Focus::Terminal;
                self.refresh_sessions();
                if let Some(name) = tag {
                    self.update_items(&path, |items| tags::assign(items, Some(id), &name));
                }
            }
            Err(err) => {
                self.toast = Some(Toast::warn(format!("terminal failed: {err}")));
            }
        }
    }

    pub fn close_selected_terminal(&mut self) {
        if let Some(bid) = self.selected_browser_id.take() {
            if let Some(pos) = self.browsers.iter().position(|b| b.id == bid) {
                let removed = self.browsers.remove(pos);
                let _ = std::io::Write::write_all(
                    &mut std::io::stdout(),
                    removed.kitty_delete_seq().as_bytes(),
                );
                let _ = std::io::Write::flush(&mut std::io::stdout());
                self.focus = Focus::Sidebar;
                self.notify_info("browser closed");
            }
            return;
        }
        let Some(id) = self.active_terminal_id() else {
            self.toast = Some(Toast::warn("no open terminal here"));
            return;
        };
        let saved = self.sessions.iter().find(|s| s.id == id).map(|s| {
            let items = self.project_items(&s.path);
            ClosedTerminal {
                path: s.path.clone(),
                title: s.title.clone(),
                tag: tags::tag_of(&items, id).and_then(|idx| tags::tag_name(&items, idx)),
                link: self.link_for(id).map(str::to_string),
                closed_at: SystemTime::now(),
                at: Instant::now(),
            }
        });
        let neighbor = saved.as_ref().and_then(|closed| {
            let siblings = self.sessions_for_project(&closed.path);
            let pos = siblings.iter().position(|s| s.id == id)?;
            siblings
                .get(pos + 1)
                .or_else(|| pos.checked_sub(1).and_then(|prev| siblings.get(prev)))
                .map(|s| s.id)
        });
        match self.daemon.close(id) {
            Ok(()) => {
                if let Some(entry) = saved {
                    self.closed_history.push(entry);
                    if self.closed_history.len() > 20 {
                        self.closed_history.remove(0);
                    }
                }
                self.selected_term_id = neighbor;
                self.focus = Focus::Sidebar;
                if self.links.remove(&id).is_some() {
                    links::save(&self.links);
                }
                self.notify_info("terminal closed — press u to reopen it");
                self.refresh_sessions();
            }
            Err(err) => {
                self.notify_warn(err);
            }
        }
    }

    pub fn revive_last_terminal(&mut self) {
        let Some(closed) = self.closed_history.pop() else {
            self.notify_warn("no closed terminal to revive");
            return;
        };
        let ClosedTerminal { path, title, tag, link, closed_at, .. } = closed;
        let (rows, cols) = self.default_pane_size;
        match self.daemon.new_terminal(&path, title.clone(), rows, cols) {
            Ok(id) => {
                let _ = self.daemon.rename(id, title.clone());
                if let Some(name) = tag {
                    self.update_items(&path, |items| tags::assign(items, Some(id), &name));
                }
                if let Some(url) = link {
                    self.links.insert(id, links::Link { url, path: path.clone() });
                    links::save(&self.links);
                }
                let resumed = claude_session_ended_at(&path, closed_at);
                if let Some(session) = &resumed {
                    self.daemon
                        .input(id, format!("claude --resume {session}\r").into_bytes());
                }
                if let Some(idx) = self.projects.iter().position(|p| p.path == path) {
                    self.selected = idx;
                }
                self.collapsed.remove(&path);
                self.selected_home = false;
                self.selected_browser_id = None;
                self.selected_term_id = Some(id);
                self.focus = Focus::Terminal;
                self.refresh_sessions();
                self.notify_info(match resumed {
                    Some(_) => format!("reopened {title} and resumed its Claude conversation"),
                    None => format!("reopened {title} as a new shell (the old process is gone)"),
                });
            }
            Err(err) => self.notify_warn(format!("revive failed: {err}")),
        }
    }

    pub fn open_brief(&mut self, all_sessions: bool) {
        let targets: Vec<SessionSummary> = if all_sessions {
            self.sessions.clone()
        } else if let Some(s) = self.active_session().cloned() {
            vec![s]
        } else {
            Vec::new()
        };

        if targets.is_empty() {
            self.notify_warn("no open sessions to brief");
            return;
        }

        let mut context = String::from(
            "Summarize the current status of these terminal/agent sessions concisely.\n\
             Group by project, highlight which ones need user attention (!), what each one is doing, \
             and the recommended next step. Keep it short and plain text.\n\n",
        );

        for s in &targets {
            let proj_name = self
                .projects
                .iter()
                .find(|p| p.path == s.path)
                .map(|p| p.name.as_str())
                .unwrap_or("project");
            let state = if s.sleeping {
                "asleep since the last restart"
            } else if s.needs_attention {
                "NEEDS ATTENTION (!)"
            } else if s.busy {
                "busy"
            } else {
                "idle"
            };
            context.push_str(&format!(
                "=== Project: {proj_name} | Terminal: {} | State: {state} ({}) ===\n",
                s.title,
                term::format_idle_age(s.idle_secs)
            ));
            if !s.sleeping
                && let Some(frame) = self.daemon.snapshot(s.id)
            {
                let text_lines: Vec<String> = frame
                    .rows
                    .iter()
                    .map(|runs| {
                        runs.iter()
                            .map(|r| r.text.as_str())
                            .collect::<String>()
                            .trim_end()
                            .to_string()
                    })
                    .filter(|l| !l.trim().is_empty())
                    .collect();
                let start = text_lines.len().saturating_sub(25);
                for line in &text_lines[start..] {
                    context.push_str(line);
                    context.push('\n');
                }
            }
            context.push('\n');
        }

        let title = if all_sessions {
            format!("Brief · {} sessions", targets.len())
        } else {
            format!("Brief · {}", targets[0].title)
        };
        self.brief_view = Some(BriefView::start(title, context));
    }

    pub fn send_key_to_terminal(&mut self, key: KeyEvent) {
        let Some(id) = self.active_terminal_id() else {
            return;
        };
        if let Some(bytes) = term::encode_key(key) {
            self.daemon.input(id, bytes);
        }
    }

    pub fn scroll_terminal_center(&mut self, delta: isize) {
        if let Some(id) = self.active_terminal_id() {
            let (rows, cols) = self
                .pane_sizes
                .get(&id)
                .copied()
                .unwrap_or(self.default_pane_size);
            let step = if delta > 0 { 3 } else { -3 };
            let ticks = (delta.unsigned_abs() / 3).clamp(1, 10);
            for _ in 0..ticks {
                self.daemon.scroll(id, step, cols / 2, rows / 2);
            }
        }
    }

    pub fn scroll_copy_mode(&mut self, delta: isize) {
        let Some(cm_term_id) = self.copy_mode.as_ref().map(|cm| cm.term_id) else {
            return;
        };
        let Some(id) = cm_term_id else {
            if let Some(ask) = &mut self.ask_box {
                if delta > 0 {
                    ask.scroll_up(delta as u16);
                } else {
                    ask.scroll_down(delta.unsigned_abs() as u16);
                }
            }
            return;
        };
        let (rows, cols) = self
            .pane_sizes
            .get(&id)
            .copied()
            .unwrap_or(self.default_pane_size);
        let step = if delta > 0 { 3 } else { -3 };
        let ticks = (delta.unsigned_abs() / 3).clamp(1, 10);
        for _ in 0..ticks {
            self.daemon.scroll(id, step, cols / 2, rows / 2);
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
        if let Some(frame) = self.daemon.snapshot(id) {
            if let Some(cm) = &mut self.copy_mode {
                cm.refresh_from_frame(&frame);
            }
            self.frames.insert(id, frame);
        }
    }

    pub fn prompt_close_selected_terminal(&mut self) {
        if let Some(b) = self.active_browser() {
            self.confirm = Some(ConfirmAction::CloseBrowser {
                title: b.title.clone(),
            });
            return;
        }
        if self.remove_selected_tag() {
            return;
        }
        if let Some(s) = self.active_session() {
            self.confirm = Some(ConfirmAction::CloseTerminal {
                title: s.title.clone(),
            });
        } else {
            self.notify_warn("no open terminal here");
        }
    }

    pub fn prompt_remove_selected_project(&mut self) {
        if let Some(p) = self.projects.get(self.selected) {
            self.confirm = Some(ConfirmAction::RemoveProject {
                name: p.name.clone(),
            });
        } else {
            self.notify_warn("no project selected");
        }
    }

    pub fn execute_confirm(&mut self, action: ConfirmAction) {
        match action {
            ConfirmAction::RemoveProject { .. } => self.remove_selected_project(),
            ConfirmAction::CloseTerminal { .. } | ConfirmAction::CloseBrowser { .. } => {
                self.close_selected_terminal();
            }
            ConfirmAction::KillAgent {
                pid,
                name,
                ram,
                force,
                outside_only,
            } => {
                match orphan_agents::kill_agent(pid, force) {
                    Ok(true) => {
                        let verb = if force { "force killed" } else { "killed" };
                        self.notify_info(format!("{verb} {name} (PID {pid}, ~{ram})"));
                    }
                    Ok(false) => {
                        self.notify_warn(format!(
                            "{name} (PID {pid}) ignored SIGTERM — press K to force kill (-9)"
                        ));
                    }
                    Err(e) => self.notify_warn(e),
                }
                self.agent_modal = Some(AgentModal::BackgroundAgents {
                    items: orphan_agents::scan_all_agents(),
                    outside_only,
                    selected: 0,
                });
            }
            ConfirmAction::StopDaemon => {
                self.daemon.close_all();
                self.should_quit = true;
            }
        }
    }

    pub fn remove_selected_project(&mut self) {
        if self.selected < self.projects.len() {
            let idx = self.selected;
            let removed = self.projects.remove(idx);
            let name = removed.name.clone();
            self.collapsed.remove(&removed.path);
            self.removed_history.push((idx, removed, Instant::now()));
            if self.removed_history.len() > 20 {
                self.removed_history.remove(0);
            }
            self.selected_term_id = None;
            if self.selected >= self.projects.len() && self.selected > 0 {
                self.selected -= 1;
            }
            let _ = store::save(&self.projects);
            self.notify_info(format!("removed {name} — press u to undo (terminals kept alive)"));
            self.refresh_sessions();
        } else {
            self.notify_warn("no project selected");
        }
    }

    pub fn undo(&mut self) {
        let closed = self.closed_history.last().map(|c| c.at);
        let removed = self.removed_history.last().map(|r| r.2);
        if closed.is_some() && closed > removed {
            self.revive_last_terminal();
        } else {
            self.undo_remove_project();
        }
    }

    pub fn undo_remove_project(&mut self) {
        let Some((idx, project, _)) = self.removed_history.pop() else {
            self.notify_warn("nothing to undo");
            return;
        };
        let insert_at = idx.min(self.projects.len());
        let name = project.name.clone();
        self.projects.insert(insert_at, project);
        self.selected = insert_at;
        self.selected_term_id = None;
        let _ = store::save(&self.projects);
        self.refresh_sessions();
        self.notify_info(format!("restored {name} with all live terminals"));
    }

    pub fn swap_focus(&mut self) {
        match self.focus {
            Focus::Sidebar => self.open_or_focus_terminal(),
            Focus::Terminal | Focus::Ask | Focus::Browser => {
                if let Some(b) = self.active_browser() {
                    b.set_focused(false);
                }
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

    pub fn select_next_by(&mut self, step: usize) {
        let rows = self.sidebar_rows();
        if rows.is_empty() {
            return;
        }
        let pos = self
            .current_row()
            .and_then(|cur| rows.iter().position(|r| *r == cur))
            .unwrap_or(0);
        let next = (pos + step).min(rows.len() - 1);
        self.apply_row(rows[next]);
    }

    pub fn select_prev_by(&mut self, step: usize) {
        let rows = self.sidebar_rows();
        if rows.is_empty() {
            return;
        }
        let pos = self
            .current_row()
            .and_then(|cur| rows.iter().position(|r| *r == cur))
            .unwrap_or(0);
        let prev = pos.saturating_sub(step);
        self.apply_row(rows[prev]);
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
        if let Some((path, idx)) = self.selected_tag_idx() {
            self.update_items(&path, |items| tags::set_collapsed(items, idx, None));
            return;
        }
        if let Some(path) = self.selected_project().map(|p| p.path.clone()) {
            if !self.collapsed.remove(&path) {
                self.collapsed.insert(path);
                self.selected_term_id = None;
            }
        }
    }

    pub fn set_collapsed_selected(&mut self, collapsed: bool) {
        if let Some((path, idx)) = self.selected_tag_idx() {
            self.update_items(&path, |items| tags::set_collapsed(items, idx, Some(collapsed)));
            return;
        }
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
        if let Some((path, idx)) = self.selected_tag_idx() {
            if let Some(new_idx) = self.update_items(&path, |items| tags::move_tag(items, idx, true)) {
                self.selected_tag = Some((path, new_idx));
            }
            return;
        }
        if let Some(term_id) = self.selected_term_id
            && let Some(path) = self.selected_project().map(|p| p.path.clone())
        {
            self.update_items(&path, |items| tags::move_term(items, term_id, true));
            return;
        }
        if self.selected + 1 < self.projects.len() {
            self.projects.swap(self.selected, self.selected + 1);
            self.selected += 1;
            let _ = store::save(&self.projects);
        }
    }

    pub fn move_up(&mut self) {
        if let Some((path, idx)) = self.selected_tag_idx() {
            if let Some(new_idx) = self.update_items(&path, |items| tags::move_tag(items, idx, false)) {
                self.selected_tag = Some((path, new_idx));
            }
            return;
        }
        if let Some(term_id) = self.selected_term_id
            && let Some(path) = self.selected_project().map(|p| p.path.clone())
        {
            self.update_items(&path, |items| tags::move_term(items, term_id, false));
            return;
        }
        if self.selected > 0 && self.selected < self.projects.len() {
            self.projects.swap(self.selected, self.selected - 1);
            self.selected -= 1;
            let _ = store::save(&self.projects);
        }
    }

    pub fn grow_sidebar(&mut self) {
        self.sidebar_width = (self.sidebar_width + 2).min(SIDEBAR_MAX);
        store::save_sidebar_width(self.sidebar_width);
    }

    pub fn shrink_sidebar(&mut self) {
        self.sidebar_width = self.sidebar_width.saturating_sub(2).max(SIDEBAR_MIN);
        store::save_sidebar_width(self.sidebar_width);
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

    pub fn open_personal_issues(&mut self) {
        if let Some(repo) = issues::load_repo() {
            self.load_issues_list(repo);
        } else {
            self.open_issues_repo_picker();
        }
    }

    pub fn open_issues_repo_picker(&mut self) {
        match issues::list_user_repos() {
            Ok(repos) => {
                self.issue_modal = Some(IssueModal::PickRepo {
                    repos,
                    query: String::new(),
                    selected: 0,
                });
            }
            Err(err) => {
                self.toast = Some(Toast::warn(err));
            }
        }
    }

    pub fn load_issues_list(&mut self, repo: String) {
        match issues::list_issues(&repo) {
            Ok(items) => {
                self.issue_modal = Some(IssueModal::List {
                    repo,
                    items,
                    selected: 0,
                });
            }
            Err(err) => {
                self.toast = Some(Toast::warn(err));
            }
        }
    }

    pub fn open_new_personal_issue(&mut self) {
        if let Some(repo) = issues::load_repo() {
            self.issue_modal = Some(IssueModal::NewIssue {
                repo,
                value: String::new(),
            });
        } else {
            self.open_issues_repo_picker();
        }
    }

    pub fn open_url(&mut self, url: &str) {
        open_url_in_browser(url);
        self.toast = Some(Toast::info(format!("opened {url}")));
    }

    pub fn notify_info(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        self.log.info(msg.clone());
        self.toast = Some(Toast::info(msg));
    }

    pub fn notify_warn(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        self.log.warn(msg.clone());
        self.toast = Some(Toast::warn(msg));
    }

    pub fn open_translate(&mut self) {
        self.translate = Some(TranslateView::open());
    }

    pub fn copy_selected_translation(&mut self) {
        let Some(text) = self
            .translate
            .as_ref()
            .and_then(|t| t.selected_text())
            .map(str::to_string)
        else {
            return;
        };
        match CopyMode::copy_text(&text) {
            Ok(n) => self.notify_info(format!("translation copied ({n} chars)")),
            Err(e) => self.notify_warn(e),
        }
    }

    pub fn open_log(&mut self) {
        let end = self.log.entries.len().saturating_sub(1) as u16;
        self.log_view_scroll = Some(end);
    }

    pub fn read_aloud_current(&mut self) {
        if self.speaker.is_speaking() {
            self.speaker.stop();
            self.notify_info("stopped reading");
            return;
        }
        let text = if let Some(brief) = &self.brief_view
            && !brief.text.is_empty()
        {
            Some(brief.text.clone())
        } else if let Some(reply) = self
            .ask_box
            .as_ref()
            .and_then(|a| a.turns.iter().rev().find(|t| t.role == "assistant"))
            .map(|t| t.text.clone())
            && self.selected_home
        {
            Some(reply)
        } else if let Some(id) = self.active_terminal_id()
            && let Some(frame) = self.frames.get(&id)
        {
            let lines: Vec<String> = frame
                .rows
                .iter()
                .map(|runs| {
                    runs.iter()
                        .map(|r| r.text.as_str())
                        .collect::<String>()
                        .trim_end()
                        .to_string()
                })
                .filter(|l| !l.trim().is_empty())
                .collect();
            let start = lines.len().saturating_sub(15);
            let joined = lines[start..].join("\n");
            if joined.is_empty() { None } else { Some(joined) }
        } else {
            self.ask_box
                .as_ref()
                .and_then(|a| a.turns.iter().rev().find(|t| t.role == "assistant"))
                .map(|t| t.text.clone())
        };

        match text {
            Some(content) => match self.speaker.speak(&content) {
                Ok(()) => self.notify_info("reading aloud..."),
                Err(e) => self.notify_warn(e),
            },
            None => self.notify_warn("nothing to read aloud"),
        }
    }

    pub fn stop_reading(&mut self) {
        self.speaker.stop();
        self.notify_info("stopped reading");
    }

    pub fn start_dictation(&mut self, target: DictateTarget) {
        self.log.info("started dictation");
        self.dictation = Some(Dictation::start(target));
    }

    fn insert_dictated_text(&mut self, target: DictateTarget, text: String) {
        match target {
            DictateTarget::Ask => {
                if let Some(ask) = &mut self.ask_box {
                    if !ask.input.is_empty() && !ask.input.ends_with(' ') {
                        ask.input.push(' ');
                    }
                    ask.input.push_str(&text);
                }
            }
            DictateTarget::Terminal => {
                if self.active_terminal_id().is_none() {
                    self.open_or_focus_terminal();
                }
                if let Some(id) = self.active_terminal_id() {
                    self.daemon.input(id, text.into_bytes());
                    self.focus = Focus::Terminal;
                }
            }
        }
        self.notify_info("dictation inserted");
    }

    pub fn open_browser_prompt(&mut self) {
        self.open_palette();
        if let Some(palette) = &mut self.palette {
            palette.start_prompt(PromptKind::OpenBrowser, "Browser URL", "https://".into());
        }
    }

    pub fn launch_browser_url(&mut self, raw: &str) {
        let url = normalize_url(raw);
        if url.is_empty() {
            self.notify_warn("URL cannot be empty");
            return;
        }
        if browser::is_available() {
            self.browser_fallback = None;
            let host = browser::short_host(&url);
            let Some(project_path) = self.selected_project().map(|p| p.path.clone()) else {
                self.notify_warn("no project selected");
                return;
            };
            let id = self.next_browser_id;
            self.next_browser_id += 1;
            let (rows, cols) = self.default_pane_size;
            match BrowserView::spawn(id, project_path.clone(), url, host.clone(), cols, rows) {
                Ok(view) => {
                    self.browsers.push(view);
                    self.collapsed.remove(&project_path);
                    self.selected_home = false;
                    self.selected_term_id = None;
                    self.selected_browser_id = Some(id);
                    self.focus = Focus::Browser;
                    self.notify_info(format!("opening {host}"));
                }
                Err(e) => self.notify_warn(format!("terminal-browser failed: {e}")),
            }
        } else {
            self.browser_fallback = Some(url);
        }
    }

    pub fn install_terminal_browser_and_open(&mut self, url: &str) {
        self.browser_fallback = None;
        let host = url_short_host(url);
        let escaped = url.replace('\'', "'\\''");
        self.selected_home = false;
        self.new_terminal_in_selected_project();
        if let Some(id) = self.active_terminal_id() {
            let cmd = format!(
                "curl -fsSL https://terminal-browser.sh/install | bash && terminal-browser open '{escaped}'\r"
            );
            self.daemon.input(id, cmd.into_bytes());
            self.notify_info(format!("installing terminal-browser and opening {host}"));
        }
    }

    pub fn enter_ask_copy_mode(&mut self) {
        if self.ask_rendered.is_empty() {
            self.notify_warn("nothing to copy in Ask");
            return;
        }
        self.copy_mode = Some(CopyMode::from_lines(self.ask_rendered.clone()));
    }

    pub fn yank_last_ask_reply(&mut self) {
        let last = self
            .ask_box
            .as_ref()
            .and_then(|a| a.turns.iter().rev().find(|t| t.role == "assistant"))
            .map(|t| t.text.clone());
        match last {
            Some(text) => match CopyMode::copy_text(&text) {
                Ok(n) => self.notify_info(format!("yanked last reply ({n} chars)")),
                Err(e) => self.notify_warn(e),
            },
            None => self.notify_warn("no assistant reply to copy"),
        }
    }

    pub fn enter_copy_mode(&mut self) {
        let Some(id) = self.active_terminal_id() else {
            self.notify_warn("no open terminal here");
            return;
        };
        let Some(frame) = self.frames.get(&id) else {
            self.notify_warn("terminal screen not ready");
            return;
        };
        self.copy_mode = Some(CopyMode::from_frame(id, frame));
        self.focus = Focus::Terminal;
    }

    pub fn open_background_agents(&mut self) {
        let outside_only = matches!(
            self.agent_modal,
            Some(AgentModal::BackgroundAgents { outside_only: true, .. })
        );
        let items = orphan_agents::scan_all_agents();
        self.agent_modal = Some(AgentModal::BackgroundAgents {
            items,
            outside_only,
            selected: 0,
        });
    }

    pub fn open_skills_search(&mut self) {
        let proj = self.selected_project().map(|p| p.path.as_path());
        let items = skills::discover_skills(proj);
        self.agent_modal = Some(AgentModal::Skills {
            items,
            query: String::new(),
            selected: 0,
        });
    }

    pub fn open_agent_switcher(&mut self) {
        let agents = skills::available_agents();
        let current = skills::load_default_agent();
        let selected = agents
            .iter()
            .position(|a| a.command == current)
            .unwrap_or(0);
        self.agent_modal = Some(AgentModal::SwitchAgent {
            agents,
            current,
            selected,
        });
    }

    pub fn launch_agent_with_prompt(&mut self, prompt: &str, label: &str) {
        let cmd = skills::load_default_agent();
        self.selected_home = false;
        self.new_terminal_in_selected_project();
        if let Some(id) = self.active_terminal_id() {
            let escaped = prompt.replace('\'', "'\\''");
            let line = match cmd.as_str() {
                "opencode" => format!("opencode --prompt '{escaped}'\r"),
                _ => format!("{cmd} '{escaped}'\r"),
            };
            self.daemon.input(id, line.into_bytes());
            self.notify_info(format!("ship: {label} ({cmd})"));
        }
    }

    pub fn launch_default_agent(&mut self) {
        let cmd = skills::load_default_agent();
        self.selected_home = false;
        self.new_terminal_in_selected_project();
        if let Some(id) = self.active_terminal_id() {
            let line = format!("{cmd}\r");
            self.daemon.input(id, line.into_bytes());
            self.notify_info(format!("launched {cmd}"));
        }
    }

    pub fn insert_skill_invocation(&mut self, skill_name: &str) {
        let text = format!("/{skill_name} ");
        if self.selected_home {
            self.sync_home_ask();
            if let Some(ask) = &mut self.ask_box {
                ask.input.push_str(&text);
            }
            self.focus = Focus::Ask;
        } else {
            if self.active_terminal_id().is_none() {
                self.open_or_focus_terminal();
            }
            if let Some(id) = self.active_terminal_id() {
                self.daemon.input(id, text.into_bytes());
                self.focus = Focus::Terminal;
            }
        }
        self.notify_info(format!("inserted /{skill_name}"));
    }

    pub fn open_ask(&mut self) {
        self.selected_home = true;
        self.selected_term_id = None;
        self.sync_home_ask();
        self.focus = Focus::Ask;
    }

    pub fn submit_ask(&mut self) {
        let Some(ask) = &mut self.ask_box else {
            return;
        };
        let (name, path) = self
            .projects
            .get(ask.project_index)
            .map(|p| (p.name.clone(), p.path.clone()))
            .unwrap_or_else(|| {
                (
                    "workspace".into(),
                    std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
                )
            });
        if ask.is_busy() {
            if !ask.input.trim().is_empty() {
                self.notify_info("Ask is still answering — Ctrl+C cancels it".to_string());
            }
            return;
        }
        let repo = issues::load_repo();
        ask.submit(name, path, repo);
    }

    pub fn handle_click(&mut self, col: u16, row: u16, open_link: bool) {
        if self.palette.is_some()
            || self.keys_query.is_some()
            || self.diff_view.is_some()
            || self.issue_modal.is_some()
            || self.agent_modal.is_some()
            || self.brief_view.is_some()
            || self.translate.is_some()
            || self.log_view_scroll.is_some()
        {
            return;
        }
        let pos = ratatui::layout::Position::new(col, row);
        if let Some(url) = self
            .hit
            .links
            .iter()
            .find(|(area, _)| area.contains(pos))
            .map(|(_, url)| url.clone())
        {
            self.open_url(&url);
            return;
        }
        if self.selected_home && self.hit.main_area.contains(pos) {
            self.sync_home_ask();
            self.focus = Focus::Ask;
            self.ask_drag_from = self
                .hit
                .ask_history
                .filter(|area| area.contains(pos))
                .map(|area| ((row - area.y) as usize, (col - area.x) as usize));
            return;
        }
        if let Some(inner) = self.hit.browser_inner
            && inner.contains(pos)
            && let Some(b) = self.active_browser()
        {
            b.set_focused(true);
            b.send_mouse(
                "down",
                "left",
                crossterm::event::KeyModifiers::NONE,
                col - inner.x,
                row - inner.y,
            );
            self.focus = Focus::Browser;
            return;
        }
        if let Some((outer, inner, id)) = self
            .hit
            .panes
            .iter()
            .find(|(outer, _, _)| outer.contains(pos))
            .copied()
        {
            if open_link && inner.contains(pos) {
                let rel_row = (row - inner.y) as usize;
                let rel_col = (col - inner.x) as usize;
                if let Some(frame) = self.frames.get(&id)
                    && let Some(url) = term::url_at(frame, rel_row, rel_col)
                {
                    open_url_in_browser(&url);
                    self.toast = Some(Toast::info(format!("opened {url}")));
                    return;
                }
            }
            let _ = outer;
            self.selected_term_id = Some(id);
            self.focus = Focus::Terminal;
            self.daemon.ack(id);
            if inner.contains(pos) {
                let rel_col = col - inner.x;
                let rel_row = row - inner.y;
                self.daemon.mouse(id, 0, rel_col, rel_row, true);
            }
            return;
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
        }
    }

    pub fn handle_mouse_drag(&mut self, col: u16, row: u16) {
        if self.palette.is_some() || self.keys_query.is_some() || self.diff_view.is_some() {
            return;
        }
        if let Some(anchor) = self.ask_drag_from
            && let Some(area) = self.hit.ask_history
            && !self.ask_rendered.is_empty()
        {
            let cur_row = row.clamp(area.y, area.bottom().saturating_sub(1)) - area.y;
            let cur_col = col.clamp(area.x, area.right().saturating_sub(1)) - area.x;
            let mut cm = CopyMode::from_lines(self.ask_rendered.clone());
            cm.visual = VisualMode::Char;
            cm.anchor = anchor;
            cm.row = cur_row as usize;
            cm.col = cur_col as usize;
            self.copy_mode = Some(cm);
            return;
        }
        let pos = ratatui::layout::Position::new(col, row);
        if let Some(inner) = self.hit.browser_inner
            && inner.contains(pos)
            && let Some(b) = self.active_browser()
        {
            b.send_mouse(
                "move",
                "left",
                crossterm::event::KeyModifiers::NONE,
                col - inner.x,
                row - inner.y,
            );
            return;
        }
        if let Some((_, inner, id)) = self
            .hit
            .panes
            .iter()
            .find(|(_, inner, _)| inner.contains(pos))
            .copied()
        {
            let rel_col = col - inner.x;
            let rel_row = row - inner.y;
            self.daemon.mouse(id, 32, rel_col, rel_row, true);
        }
    }

    pub fn handle_mouse_up(&mut self, col: u16, row: u16) {
        if self.palette.is_some() || self.keys_query.is_some() || self.diff_view.is_some() {
            return;
        }
        if self.ask_drag_from.take().is_some() {
            if let Some(cm) = self.copy_mode.take_if(|cm| cm.term_id.is_none()) {
                match cm.yank() {
                    Ok(n) => self.notify_info(format!("copied {n} chars to clipboard")),
                    Err(e) => self.notify_warn(e),
                }
            }
            return;
        }
        let pos = ratatui::layout::Position::new(col, row);
        if let Some(inner) = self.hit.browser_inner
            && inner.contains(pos)
            && let Some(b) = self.active_browser()
        {
            b.send_mouse(
                "up",
                "left",
                crossterm::event::KeyModifiers::NONE,
                col - inner.x,
                row - inner.y,
            );
            return;
        }
        if let Some((_, inner, id)) = self
            .hit
            .panes
            .iter()
            .find(|(_, inner, _)| inner.contains(pos))
            .copied()
        {
            let rel_col = col - inner.x;
            let rel_row = row - inner.y;
            self.daemon.mouse(id, 0, rel_col, rel_row, false);
        }
    }

    pub fn handle_scroll(&mut self, col: u16, row: u16, up: bool) {
        if let Some(scroll) = &mut self.log_view_scroll {
            if up {
                *scroll = scroll.saturating_sub(2);
            } else {
                let max = self.log.entries.len().saturating_sub(1) as u16;
                *scroll = (*scroll + 2).min(max);
            }
            return;
        }
        if self.selected_home
            && self.hit.main_area.contains(ratatui::layout::Position::new(col, row))
            && let Some(ask) = &mut self.ask_box
        {
            if up {
                ask.scroll_up(2);
            } else {
                ask.scroll_down(2);
            }
            return;
        }
        if let Some(brief) = &mut self.brief_view {
            if up {
                brief.scroll = brief.scroll.saturating_sub(2);
            } else {
                brief.scroll = brief.scroll.saturating_add(2);
            }
            return;
        }
        if let Some(diff) = &mut self.diff_view {
            if up {
                diff.scroll = diff.scroll.saturating_sub(3);
            } else {
                let max = diff.max_scroll();
                diff.scroll = (diff.scroll + 3).min(max);
            }
            return;
        }
        if self.palette.is_some()
            || self.keys_query.is_some()
            || self.issue_modal.is_some()
            || self.agent_modal.is_some()
            || self.browser_fallback.is_some()
            || self.dictation.is_some()
        {
            return;
        }
        let pos = ratatui::layout::Position::new(col, row);
        if self.sidebar_visible && self.hit.sidebar_area.contains(pos) {
            if up {
                self.select_prev();
            } else {
                self.select_next();
            }
        } else if let Some(inner) = self.hit.browser_inner
            && inner.contains(pos)
            && let Some(b) = self.active_browser()
        {
            b.send_mouse(
                if up { "wheel_up" } else { "wheel_down" },
                "none",
                crossterm::event::KeyModifiers::NONE,
                col - inner.x,
                row - inner.y,
            );
        } else if let Some((_, inner, id)) = self
            .hit
            .panes
            .iter()
            .find(|(outer, _, _)| outer.contains(pos))
            .copied()
        {
            let rel_col = col.saturating_sub(inner.x);
            let rel_row = row.saturating_sub(inner.y);
            self.daemon.scroll(id, if up { 3 } else { -3 }, rel_col, rel_row);
        }
    }

    pub fn open_rename_selected(&mut self) {
        self.open_palette();
        match self.current_row() {
            Some(SidebarRow::Terminal { .. }) => {
                self.run_command(CommandId::RenameTerminal);
            }
            Some(SidebarRow::Tag { tag_idx, .. }) => {
                let name = self
                    .selected_project()
                    .and_then(|p| tags::tag_name(&self.project_items(&p.path), tag_idx))
                    .unwrap_or_default();
                if let Some(palette) = &mut self.palette {
                    palette.start_prompt(PromptKind::RenameTag, "Tag name", name);
                }
            }
            Some(SidebarRow::Project(_) | SidebarRow::ProjectHome(_)) => {
                self.run_command(CommandId::RenameProject);
            }
            Some(SidebarRow::Browser { .. }) | None => {
                self.palette = None;
            }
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
            CommandId::ReviveTerminal => {
                self.palette = None;
                self.revive_last_terminal();
            }
            CommandId::BriefAll => {
                self.palette = None;
                self.open_brief(true);
            }
            CommandId::BriefCurrent => {
                self.palette = None;
                self.open_brief(false);
            }
            CommandId::CopyMode => {
                self.palette = None;
                self.enter_copy_mode();
            }
            CommandId::CloseTerminal => {
                self.palette = None;
                self.prompt_close_selected_terminal();
            }
            CommandId::TagTerminal => {
                if self.selected_project().is_none() {
                    self.palette = None;
                    self.toast = Some(Toast::warn("no project selected"));
                } else if let Some(palette) = &mut self.palette {
                    palette.start_prompt(
                        PromptKind::AssignTag,
                        "Tag name (existing or new)",
                        String::new(),
                    );
                }
            }
            CommandId::FindSession => {
                if let Some(palette) = &mut self.palette {
                    palette.start_prompt(
                        PromptKind::FindSession,
                        "Find session (title, tag, project or thread link)",
                        String::new(),
                    );
                }
            }
            CommandId::OpenTerminalLink => {
                self.palette = None;
                self.open_selected_link();
            }
            CommandId::LinkTerminal => {
                let current = self
                    .active_terminal_id()
                    .map(|id| self.link_for(id).unwrap_or_default().to_string());
                if let Some(url) = current {
                    if let Some(palette) = &mut self.palette {
                        palette.start_prompt(
                            PromptKind::LinkTerminal,
                            "Link URL (empty removes it)",
                            url,
                        );
                    }
                } else {
                    self.palette = None;
                    self.toast = Some(Toast::warn("no open terminal here"));
                }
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
                        Ok(url) => self.notify_info(format!("copied {url}")),
                        Err(err) => self.notify_warn(err),
                    }
                }
            }
            CommandId::ShipCreatePr => {
                self.palette = None;
                self.launch_agent_with_prompt(
                    "Review git status and git diff, commit the changes cleanly with an English commit message (no AI attribution), push the branch, and open a GitHub pull request using gh pr create.",
                    "create PR",
                );
            }
            CommandId::ShipFixChecks => {
                self.palette = None;
                let checks = self
                    .selected_project()
                    .and_then(|p| git::pr_checks_summary(&p.path).ok())
                    .unwrap_or_default();
                let prompt = if checks.is_empty() {
                    "Inspect failing CI checks on the current pull request using gh pr checks, diagnose the root cause, fix them, run tests, and push the fix.".to_string()
                } else {
                    format!("Fix the failing CI checks on this PR. Current gh pr checks output:\n{checks}\nDiagnose, fix, verify locally, and push.")
                };
                self.launch_agent_with_prompt(&prompt, "fix failing checks");
            }
            CommandId::ShipMergePr => {
                self.palette = None;
                if let Some(p) = self.selected_project() {
                    match git::merge_pr_squash(&p.path) {
                        Ok(msg) => self.notify_info(msg),
                        Err(err) => self.notify_warn(err),
                    }
                }
            }
            CommandId::OpenIssues => {
                self.palette = None;
                self.open_personal_issues();
            }
            CommandId::NewPersonalIssue => {
                self.palette = None;
                self.open_new_personal_issue();
            }
            CommandId::ConfigureIssuesRepo => {
                self.palette = None;
                self.open_issues_repo_picker();
            }
            CommandId::OpenAsk => {
                self.palette = None;
                self.open_ask();
            }
            CommandId::OpenTranslate => {
                self.palette = None;
                self.open_translate();
            }
            CommandId::OpenBrowser => {
                if let Some(palette) = &mut self.palette {
                    palette.start_prompt(PromptKind::OpenBrowser, "Browser URL", "https://".into());
                }
            }
            CommandId::SearchSkills => {
                self.palette = None;
                self.open_skills_search();
            }
            CommandId::SwitchAgent => {
                self.palette = None;
                self.open_agent_switcher();
            }
            CommandId::LaunchAgent => {
                self.palette = None;
                self.launch_default_agent();
            }
            CommandId::BackgroundAgents => {
                self.palette = None;
                self.open_background_agents();
            }
            CommandId::Dictate => {
                self.palette = None;
                let target = if self.ask_box.is_some() {
                    DictateTarget::Ask
                } else {
                    DictateTarget::Terminal
                };
                self.start_dictation(target);
            }
            CommandId::ReadAloud => {
                self.palette = None;
                self.read_aloud_current();
            }
            CommandId::StopReading => {
                self.palette = None;
                self.stop_reading();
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
                self.prompt_remove_selected_project();
            }
            CommandId::UndoRemoveProject => {
                self.palette = None;
                self.undo_remove_project();
            }
            CommandId::MoveProjectUp => {
                self.palette = None;
                self.move_up();
            }
            CommandId::MoveProjectDown => {
                self.palette = None;
                self.move_down();
            }
            CommandId::TogglePanes => {
                self.palette = None;
                self.split_panes = !self.split_panes;
                let msg = if self.split_panes {
                    "panes mode: on"
                } else {
                    "panes mode: off"
                };
                self.toast = Some(Toast::info(msg));
                self.refresh_sessions();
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
            CommandId::OpenLog => {
                self.palette = None;
                self.open_log();
            }
            CommandId::YankLog => {
                self.palette = None;
                match self.log.yank_all() {
                    Ok(n) => self.notify_info(format!("copied {n} log entries")),
                    Err(e) => self.notify_warn(e),
                }
            }
            CommandId::DismissNotice => {
                self.palette = None;
                self.toast = None;
            }
            CommandId::ClearLog => {
                self.palette = None;
                self.log.clear();
                self.notify_info("log cleared");
            }
            CommandId::Detach => {
                self.palette = None;
                self.should_quit = true;
            }
            CommandId::StopDaemon => {
                self.palette = None;
                self.confirm = Some(ConfirmAction::StopDaemon);
            }
        }
    }

    pub fn submit_prompt(&mut self) {
        let Some(palette) = self.palette.take() else {
            return;
        };
        let PaletteMode::Prompt {
            kind,
            input,
            selected,
            ..
        } = palette.mode
        else {
            return;
        };
        let value = input.text();

        match kind {
            PromptKind::AddProject => {
                let candidates = store::complete_folders(&value);
                let target = if let Some(picked) = candidates.get(selected)
                    && !store::expand_tilde(&value).is_dir()
                {
                    picked.clone()
                } else if let Some(picked) = candidates.get(selected)
                    && !value.trim().ends_with('/')
                {
                    picked.clone()
                } else {
                    store::expand_tilde(&value)
                };
                match self.add_and_select(&target) {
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
            PromptKind::OpenBrowser => {
                self.launch_browser_url(&value);
            }
            PromptKind::AssignTag => {
                let name = value.trim().to_string();
                let Some(path) = self.selected_project().map(|p| p.path.clone()) else {
                    return;
                };
                if name.is_empty() {
                    self.toast = Some(Toast::warn("tag name cannot be empty"));
                    return;
                }
                let term = match self.current_row() {
                    Some(SidebarRow::Terminal { term_id, .. }) => Some(term_id),
                    _ => None,
                };
                let idx = self.update_items(&path, |items| tags::assign(items, term, &name));
                self.collapsed.remove(&path);
                if term.is_none() {
                    self.selected_home = false;
                    self.selected_term_id = None;
                    self.selected_browser_id = None;
                    self.selected_tag = Some((path, idx));
                    self.toast = Some(Toast::info(format!("tag {name} created")));
                } else {
                    self.toast = Some(Toast::info(format!("moved to tag {name}")));
                }
            }
            PromptKind::RenameTag => {
                let name = value.trim().to_string();
                if name.is_empty() {
                    self.toast = Some(Toast::warn("tag name cannot be empty"));
                    return;
                }
                if let Some((path, idx)) = self.selected_tag_idx() {
                    self.update_items(&path, |items| tags::rename_tag(items, idx, &name));
                }
            }
            PromptKind::FindSession => {
                let found = self.find_sessions(&value);
                match found.get(selected.min(found.len().saturating_sub(1))) {
                    Some(hit) => self.jump_to_session(hit),
                    None => self.toast = Some(Toast::warn("no session matches")),
                }
            }
            PromptKind::LinkTerminal => {
                let Some(session) = self.active_session() else {
                    return;
                };
                let (id, path) = (session.id, session.path.clone());
                if value.trim().is_empty() {
                    if self.links.remove(&id).is_some() {
                        links::save(&self.links);
                        self.toast = Some(Toast::info("link removed"));
                    }
                } else if let Some(url) = links::normalize(&value) {
                    self.links.insert(id, links::Link { url, path });
                    links::save(&self.links);
                    self.toast = Some(Toast::info("link saved — f or click opens it"));
                } else {
                    self.toast = Some(Toast::warn("not a valid URL"));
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

fn run_brief_cli(prompt: &str) -> Result<String, String> {
    if let Ok(out) = Command::new("claude")
        .args(["-p", prompt, "--output-format", "text"])
        .output()
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !text.is_empty() {
            return Ok(text);
        }
    }
    if let Ok(out) = Command::new("opencode").args(["run", prompt]).output()
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !text.is_empty() {
            return Ok(text);
        }
    }
    Err("could not generate brief (install `claude` or `opencode`)".into())
}

fn normalize_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "https://" || trimmed == "http://" {
        return String::new();
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else if trimmed.starts_with("localhost") || trimmed.starts_with("127.") {
        format!("http://{trimmed}")
    } else {
        format!("https://{trimmed}")
    }
}

fn url_short_host(url: &str) -> String {
    let stripped = url
        .trim_start_matches("https://")
        .trim_start_matches("http://");
    stripped.split('/').next().unwrap_or(stripped).to_string()
}

// Claude Code touches its transcript when it exits, so the one whose last
// write matches the close is the conversation that was in that terminal.
// Returns nothing when more than one matches, rather than guess.
fn claude_session_ended_at(path: &Path, closed_at: SystemTime) -> Option<String> {
    let real = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let slug: String = real
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let home = std::env::var_os("HOME")?;
    let dir = PathBuf::from(home).join(".claude").join("projects").join(slug);
    let from = closed_at.checked_sub(Duration::from_secs(1))?;
    let until = closed_at + Duration::from_secs(4);
    let mut matches = std::fs::read_dir(dir).ok()?.flatten().filter_map(|entry| {
        let file = entry.path();
        if file.extension()? != "jsonl" {
            return None;
        }
        let modified = entry.metadata().ok()?.modified().ok()?;
        (modified >= from && modified <= until)
            .then(|| file.file_stem().map(|s| s.to_string_lossy().into_owned()))?
    });
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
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
