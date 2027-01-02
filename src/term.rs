use std::collections::hash_map::DefaultHasher;
use std::env;
use std::hash::{Hash, Hasher};
use std::io::{self, Read, Write};
use std::num::NonZeroU16;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use serde::{Deserialize, Serialize};

const RESIZE_REDRAW_WINDOW: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TermColor {
    Default,
    Idx(u8),
    Rgb(u8, u8, u8),
}

impl TermColor {
    fn to_ratatui(self) -> Option<Color> {
        match self {
            TermColor::Default => None,
            TermColor::Idx(i) => Some(Color::Indexed(i)),
            TermColor::Rgb(r, g, b) => Some(Color::Rgb(r, g, b)),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunStyle {
    pub fg: TermColor,
    pub bg: TermColor,
    pub bold: bool,
    #[serde(default)]
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
}

impl RunStyle {
    fn to_ratatui(self) -> Style {
        let mut style = Style::new();
        if let Some(c) = self.fg.to_ratatui() {
            style = style.fg(c);
        }
        if let Some(c) = self.bg.to_ratatui() {
            style = style.bg(c);
        }
        if self.bold {
            style = style.add_modifier(Modifier::BOLD);
        }
        if self.dim {
            style = style.add_modifier(Modifier::DIM);
        }
        if self.italic {
            style = style.add_modifier(Modifier::ITALIC);
        }
        if self.underline {
            style = style.add_modifier(Modifier::UNDERLINED);
        }
        style
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct StyledRun {
    pub text: String,
    pub style: RunStyle,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct GraphicChunk {
    pub row: u16,
    pub col: u16,
    pub data: Vec<u8>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct TermFrame {
    pub rows: Vec<Vec<StyledRun>>,
    pub cursor: Option<(u16, u16)>,
    pub scroll_offset: usize,
    #[serde(default)]
    pub graphics: Vec<GraphicChunk>,
}

struct TitleCallbacks {
    osc_title: Arc<Mutex<String>>,
}

impl vt100::Callbacks for TitleCallbacks {
    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        if let Ok(mut guard) = self.osc_title.lock() {
            *guard = String::from_utf8_lossy(title).trim().to_string();
        }
    }
}

pub struct TerminalSession {
    default_title: String,
    custom_title: Option<String>,
    osc_title: Arc<Mutex<String>>,
    parser: Arc<Mutex<vt100::Parser<TitleCallbacks>>>,
    graphics: Arc<Mutex<Vec<GraphicChunk>>>,
    writer: Box<dyn Write + Send>,
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
    alive: Arc<AtomicBool>,
    attention: Arc<AtomicBool>,
    last_activity: Arc<Mutex<Instant>>,
    redraw_until: Arc<Mutex<Instant>>,
    size: (u16, u16),
}

impl TerminalSession {
    pub fn spawn(
        cwd: &Path,
        title: String,
        rows: u16,
        cols: u16,
        pixel_width: u16,
        pixel_height: u16,
    ) -> io::Result<Self> {
        let rows = rows.max(2);
        let cols = cols.max(10);
        let pw = if pixel_width > 0 {
            pixel_width
        } else {
            cols.saturating_mul(9)
        };
        let ph = if pixel_height > 0 {
            pixel_height
        } else {
            rows.saturating_mul(19)
        };

        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: pw,
                pixel_height: ph,
            })
            .map_err(io::Error::other)?;

        let shell = default_shell();
        let mut cmd = CommandBuilder::new(&shell);
        cmd.cwd(cwd);
        cmd.env("TERM", "xterm-ghostty");
        cmd.env("COLORTERM", "truecolor");

        let child = pair.slave.spawn_command(cmd).map_err(io::Error::other)?;
        let mut reader = pair.master.try_clone_reader().map_err(io::Error::other)?;
        let writer = pair.master.take_writer().map_err(io::Error::other)?;

        let osc_title = Arc::new(Mutex::new(String::new()));
        let nz_rows = NonZeroU16::new(rows).unwrap_or(NonZeroU16::MIN);
        let nz_cols = NonZeroU16::new(cols).unwrap_or(NonZeroU16::MIN);
        let parser = Arc::new(Mutex::new(vt100::Parser::new_with_callbacks(
            nz_rows,
            nz_cols,
            5000,
            TitleCallbacks {
                osc_title: Arc::clone(&osc_title),
            },
        )));
        let graphics: Arc<Mutex<Vec<GraphicChunk>>> = Arc::new(Mutex::new(Vec::new()));
        let alive = Arc::new(AtomicBool::new(true));
        let attention = Arc::new(AtomicBool::new(false));
        let last_activity = Arc::new(Mutex::new(Instant::now()));
        let redraw_until = Arc::new(Mutex::new(Instant::now()));

        let parser_bg = Arc::clone(&parser);
        let osc_title_bg = Arc::clone(&osc_title);
        let graphics_bg = Arc::clone(&graphics);
        let alive_bg = Arc::clone(&alive);
        let attention_bg = Arc::clone(&attention);
        let activity_bg = Arc::clone(&last_activity);
        let redraw_until_bg = Arc::clone(&redraw_until);
        let notify_title = title.clone();
        thread::spawn(move || {
            let mut buf = [0u8; 32768];
            let mut apc_acc: Vec<u8> = Vec::new();
            let mut apc_pos: (u16, u16) = (0, 0);
            let mut in_apc = false;
            let mut last_screen: u64 = 0;
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let chunk = &buf[..n];
                        let extracted = process_with_kitty_apc(
                            chunk,
                            &parser_bg,
                            &mut in_apc,
                            &mut apc_acc,
                            &mut apc_pos,
                        );
                        if !extracted.is_empty()
                            && let Ok(mut g) = graphics_bg.lock()
                        {
                            for seq in extracted {
                                if g.len() > 256 {
                                    g.drain(0..128);
                                }
                                g.push(seq);
                            }
                        }
                        // TUIs repaint without changing a single cell (OpenCode redraws every
                        // sibling session's tab strip), and a resize repaints everything.
                        // Neither is the agent doing work.
                        if let Some(screen) = screen_hash(&parser_bg) {
                            let repainting = redraw_until_bg
                                .lock()
                                .map(|until| Instant::now() < *until)
                                .unwrap_or(false);
                            if screen != last_screen
                                && !repainting
                                && let Ok(mut ts) = activity_bg.lock()
                            {
                                *ts = Instant::now();
                            }
                            last_screen = screen;
                        }
                        if let Some(msg) = extract_attention_signal(chunk)
                            && !attention_bg.swap(true, Ordering::Relaxed)
                        {
                            let chat_title = osc_title_bg
                                .lock()
                                .ok()
                                .map(|s| s.clone())
                                .filter(|s| !s.is_empty());
                            send_os_notification(&notify_title, chat_title.as_deref(), msg.as_deref());
                        }
                    }
                }
            }
            alive_bg.store(false, Ordering::Relaxed);
        });

        Ok(Self {
            default_title: title,
            custom_title: None,
            osc_title,
            parser,
            graphics,
            writer,
            master: pair.master,
            child,
            alive,
            attention,
            last_activity,
            redraw_until,
            size: (rows, cols),
        })
    }

    pub fn display_title(&self) -> String {
        if let Some(custom) = &self.custom_title {
            return custom.clone();
        }
        let is_browser = self.default_title.starts_with("🌐 ");
        if let Ok(osc) = self.osc_title.lock()
            && !osc.is_empty()
        {
            if is_browser && !osc.starts_with("🌐 ") {
                return format!("🌐 {osc}");
            }
            return osc.clone();
        }
        self.default_title.clone()
    }

    pub fn set_custom_title(&mut self, title: String) {
        self.custom_title = Some(title);
    }

    pub fn has_custom_title(&self) -> bool {
        self.custom_title.is_some()
    }

    pub fn osc_title(&self) -> String {
        self.osc_title.lock().map(|t| t.clone()).unwrap_or_default()
    }

    pub fn size(&self) -> (u16, u16) {
        self.size
    }

    pub fn foreground_pid(&self) -> Option<u32> {
        #[cfg(unix)]
        {
            self.master.process_group_leader()?.try_into().ok()
        }
        #[cfg(not(unix))]
        {
            None
        }
    }

    pub fn is_busy(&self) -> bool {
        self.last_activity
            .lock()
            .map(|ts| ts.elapsed() < Duration::from_secs(2))
            .unwrap_or(false)
    }

    pub fn idle_secs(&self) -> u64 {
        self.last_activity
            .lock()
            .map(|ts| ts.elapsed().as_secs())
            .unwrap_or(0)
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Relaxed)
    }

    pub fn needs_attention(&self) -> bool {
        self.attention.load(Ordering::Relaxed)
    }

    pub fn clear_attention(&self) {
        self.attention.store(false, Ordering::Relaxed);
    }

    pub fn write_raw(&mut self, bytes: &[u8]) {
        self.reset_scroll();
        self.clear_attention();
        let _ = self.writer.write_all(bytes);
        let _ = self.writer.flush();
        if let Ok(mut ts) = self.last_activity.lock() {
            *ts = Instant::now();
        }
    }

    pub fn mouse_event(&mut self, code: u8, col: u16, row: u16, pressed: bool) {
        let wants_mouse = self
            .parser
            .lock()
            .ok()
            .is_some_and(|p| p.screen().mouse_protocol_mode() != vt100::MouseProtocolMode::None);
        if !wants_mouse {
            return;
        }
        let x = col.saturating_add(1);
        let y = row.saturating_add(1);
        let suffix = if pressed { 'M' } else { 'm' };
        let seq = format!("\x1b[<{code};{x};{y}{suffix}");
        let _ = self.writer.write_all(seq.as_bytes());
        let _ = self.writer.flush();
    }

    pub fn scroll_with_mouse(&mut self, delta: isize, col: u16, row: u16) {
        let mode = self.parser.lock().ok().map(|p| {
            let s = p.screen();
            (s.mouse_protocol_mode(), s.alternate_screen())
        });

        match mode {
            Some((m, _)) if m != vt100::MouseProtocolMode::None => {
                let button = if delta > 0 { 64 } else { 65 };
                let x = col.saturating_add(1);
                let y = row.saturating_add(1);
                let seq = format!("\x1b[<{button};{x};{y}M");
                let ticks = (delta.unsigned_abs() / 3).clamp(1, 12);
                for _ in 0..ticks {
                    let _ = self.writer.write_all(seq.as_bytes());
                }
                let _ = self.writer.flush();
            }
            Some((_, true)) => {
                let arrow = if delta > 0 { b"\x1b[A" } else { b"\x1b[B" };
                for _ in 0..3 {
                    let _ = self.writer.write_all(arrow);
                }
                let _ = self.writer.flush();
            }
            _ => {
                if delta > 0 {
                    self.scroll_up(delta as usize);
                } else if delta < 0 {
                    self.scroll_down(delta.unsigned_abs());
                }
            }
        }
    }

    pub fn scroll_up(&mut self, lines: usize) {
        if let Ok(mut p) = self.parser.lock() {
            let current = p.screen().scrollback();
            p.screen_mut().set_scrollback(current.saturating_add(lines));
        }
    }

    pub fn scroll_down(&mut self, lines: usize) {
        if let Ok(mut p) = self.parser.lock() {
            let current = p.screen().scrollback();
            p.screen_mut().set_scrollback(current.saturating_sub(lines));
        }
    }

    pub fn reset_scroll(&mut self) {
        if let Ok(mut p) = self.parser.lock()
            && p.screen().scrollback() > 0
        {
            p.screen_mut().set_scrollback(0);
        }
    }

    pub fn scroll_offset(&self) -> usize {
        self.parser
            .lock()
            .map(|p| p.screen().scrollback())
            .unwrap_or(0)
    }

    pub fn resize(&mut self, rows: u16, cols: u16, pixel_width: u16, pixel_height: u16) {
        let rows = rows.max(2);
        let cols = cols.max(10);
        if self.size == (rows, cols) {
            return;
        }
        self.size = (rows, cols);
        if let Ok(mut until) = self.redraw_until.lock() {
            *until = Instant::now() + RESIZE_REDRAW_WINDOW;
        }
        let pw = if pixel_width > 0 {
            pixel_width
        } else {
            cols.saturating_mul(9)
        };
        let ph = if pixel_height > 0 {
            pixel_height
        } else {
            rows.saturating_mul(19)
        };
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: pw,
            pixel_height: ph,
        });
        if let Ok(mut p) = self.parser.lock() {
            let nz_rows = NonZeroU16::new(rows).unwrap_or(NonZeroU16::MIN);
            let nz_cols = NonZeroU16::new(cols).unwrap_or(NonZeroU16::MIN);
            p.set_size(nz_rows, nz_cols);
        }
    }

    pub fn snapshot(&self) -> TermFrame {
        let Ok(parser) = self.parser.lock() else {
            return TermFrame {
                rows: Vec::new(),
                cursor: None,
                scroll_offset: 0,
                graphics: Vec::new(),
            };
        };
        let screen = parser.screen();
        let (height, width) = screen.size();
        let height = height.get();
        let width = width.get();
        let mut rows = Vec::with_capacity(height as usize);

        for r in 0..height {
            let mut runs: Vec<StyledRun> = Vec::new();
            for c in 0..width {
                let Some(cell) = screen.cell(r, c) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let style = extract_style(cell);
                let sym = cell.contents();
                let ch = if sym.is_empty() { " " } else { &sym };
                if let Some(last) = runs.last_mut()
                    && last.style == style
                {
                    last.text.push_str(ch);
                } else {
                    runs.push(StyledRun {
                        text: ch.to_string(),
                        style,
                    });
                }
            }
            rows.push(runs);
        }

        let scroll_offset = screen.scrollback();
        let cursor = if scroll_offset == 0 && !screen.hide_cursor() {
            let (cy, cx) = screen.cursor_position();
            Some((cy, cx))
        } else {
            None
        };

        let graphics = self
            .graphics
            .lock()
            .map(|mut g| std::mem::take(&mut *g))
            .unwrap_or_default();

        TermFrame {
            rows,
            cursor,
            scroll_offset,
            graphics,
        }
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

pub fn render_frame(term: &TermFrame, frame: &mut Frame, area: Rect, focused: bool) {
    let buf = frame.buffer_mut();
    for (row_idx, runs) in term.rows.iter().enumerate() {
        if row_idx as u16 >= area.height {
            break;
        }
        let y = area.y + row_idx as u16;
        let mut col: u16 = 0;
        for run in runs {
            let style = run.style.to_ratatui();
            for ch in run.text.chars() {
                if col >= area.width {
                    break;
                }
                let target = &mut buf[(area.x + col, y)];
                let mut tmp = [0u8; 4];
                target.set_symbol(ch.encode_utf8(&mut tmp));
                target.set_style(style);
                col += 1;
            }
        }
    }

    if focused
        && let Some((cy, cx)) = term.cursor
        && cy < area.height
        && cx < area.width
    {
        frame.set_cursor_position(Position::new(area.x + cx, area.y + cy));
    }
}

pub fn url_at(term: &TermFrame, row: usize, col: usize) -> Option<String> {
    let runs = term.rows.get(row)?;
    let line: String = runs.iter().map(|r| r.text.as_str()).collect();
    let chars: Vec<char> = line.chars().collect();
    if col >= chars.len() || chars[col].is_whitespace() {
        return None;
    }

    let mut start = col;
    while start > 0 && !chars[start - 1].is_whitespace() {
        start -= 1;
    }
    let mut end = col;
    while end + 1 < chars.len() && !chars[end + 1].is_whitespace() {
        end += 1;
    }

    let token: String = chars[start..=end].iter().collect();
    let trimmed = token
        .trim_start_matches(|c: char| matches!(c, '(' | '[' | '<' | '"' | '\'' | '`'))
        .trim_end_matches(|c: char| {
            matches!(
                c,
                ')' | ']' | '>' | '"' | '\'' | '`' | ',' | '.' | ';' | ':' | '!'
            )
        });
    if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        Some(trimmed.to_string())
    } else {
        None
    }
}

pub fn format_idle_age(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86400 {
        format!("{}h", secs / 3600)
    } else {
        format!("{}d", secs / 86400)
    }
}

pub fn encode_key(key: KeyEvent) -> Option<Vec<u8>> {
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let super_key = key.modifiers.contains(KeyModifiers::SUPER);

    let bytes = match key.code {
        KeyCode::Enter if shift || alt => b"\x1b\r".to_vec(),
        KeyCode::Enter => vec![b'\r'],
        KeyCode::Backspace if super_key => vec![0x15],
        KeyCode::Backspace if alt => vec![0x1b, 0x7f],
        KeyCode::Backspace => vec![0x7f],
        KeyCode::Tab => vec![b'\t'],
        KeyCode::BackTab => b"\x1b[Z".to_vec(),
        KeyCode::Esc => vec![0x1b],
        KeyCode::Up => b"\x1b[A".to_vec(),
        KeyCode::Down => b"\x1b[B".to_vec(),
        KeyCode::Right => b"\x1b[C".to_vec(),
        KeyCode::Left => b"\x1b[D".to_vec(),
        KeyCode::Home => b"\x1b[H".to_vec(),
        KeyCode::End => b"\x1b[F".to_vec(),
        KeyCode::Delete => b"\x1b[3~".to_vec(),
        KeyCode::PageUp => b"\x1b[5~".to_vec(),
        KeyCode::PageDown => b"\x1b[6~".to_vec(),
        KeyCode::Char(c) if ctrl => {
            let lower = c.to_ascii_lowercase();
            if lower.is_ascii_lowercase() {
                vec![(lower as u8) - b'a' + 1]
            } else {
                return None;
            }
        }
        KeyCode::Char(c) => {
            let mut out = Vec::new();
            if alt {
                out.push(0x1b);
            }
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            out
        }
        _ => return None,
    };

    Some(bytes)
}

/// `None` while the user is scrolled back: the visible rows are history then, not the live screen.
fn screen_hash<C: vt100::Callbacks>(parser: &Arc<Mutex<vt100::Parser<C>>>) -> Option<u64> {
    let parser = parser.lock().ok()?;
    if parser.screen().scrollback() > 0 {
        return None;
    }
    let mut hasher = DefaultHasher::new();
    parser.screen().contents().hash(&mut hasher);
    Some(hasher.finish())
}

/// Feeds non-APC bytes to `vt100::Parser` in order so each Kitty Graphics APC (`ESC _ G ... ESC \`)
/// captures the exact `(row, col)` cursor position at the moment it was emitted.
fn process_with_kitty_apc<C: vt100::Callbacks>(
    chunk: &[u8],
    parser: &Arc<Mutex<vt100::Parser<C>>>,
    in_apc: &mut bool,
    acc: &mut Vec<u8>,
    apc_pos: &mut (u16, u16),
) -> Vec<GraphicChunk> {
    let mut out = Vec::new();
    let mut text_start = 0usize;
    let mut i = 0usize;

    while i < chunk.len() {
        if *in_apc {
            acc.push(chunk[i]);
            if acc.len() >= 2 && acc[acc.len() - 2] == 0x1b && acc[acc.len() - 1] == b'\\' {
                if acc.starts_with(b"\x1b_G") {
                    out.push(GraphicChunk {
                        row: apc_pos.0,
                        col: apc_pos.1,
                        data: std::mem::take(acc),
                    });
                } else {
                    acc.clear();
                }
                *in_apc = false;
                text_start = i + 1;
            } else if acc.len() > 4 * 1024 * 1024 {
                acc.clear();
                *in_apc = false;
                text_start = i + 1;
            }
        } else if chunk[i] == 0x1b && chunk.get(i + 1) == Some(&b'_') {
            if i > text_start
                && let Ok(mut p) = parser.lock()
            {
                p.process(&chunk[text_start..i]);
            }
            *apc_pos = parser
                .lock()
                .ok()
                .map(|p| p.screen().cursor_position())
                .unwrap_or((0, 0));
            *in_apc = true;
            acc.clear();
            acc.push(0x1b);
            acc.push(b'_');
            i += 1;
        }
        i += 1;
    }

    if !*in_apc
        && text_start < chunk.len()
        && let Ok(mut p) = parser.lock()
    {
        p.process(&chunk[text_start..]);
    }

    out
}

/// Returns `Some(optional_message)` when a terminal/agent requests attention via OSC 9/99/777 or BEL.
fn extract_attention_signal(chunk: &[u8]) -> Option<Option<String>> {
    if let Some(msg) = extract_osc_body(chunk, b"\x1b]9;") {
        // Ignore ConEmu / Ghostty / Claude Code OSC 9;4;... progress-bar sequences (e.g. "4;3;").
        if msg == "4" || msg.starts_with("4;") {
            return None;
        }
        return Some(if msg.is_empty() { None } else { Some(msg) });
    }
    if let Some(msg) = extract_osc_body(chunk, b"\x1b]777;notify;") {
        let cleaned = msg.replace(';', " — ");
        return Some(if cleaned.is_empty() {
            None
        } else {
            Some(cleaned)
        });
    }
    if chunk.windows(4).any(|w| w == b"\x1b]99") {
        return Some(None);
    }

    // Walk bytes to distinguish a standalone BEL (0x07) from an OSC terminator (ESC ] ... 0x07).
    let mut in_osc = false;
    let mut i = 0;
    while i < chunk.len() {
        if in_osc {
            if chunk[i] == 0x07 {
                in_osc = false;
            } else if chunk[i] == 0x1b && chunk.get(i + 1) == Some(&b'\\') {
                in_osc = false;
                i += 1;
            }
        } else if chunk[i] == 0x1b && chunk.get(i + 1) == Some(&b']') {
            in_osc = true;
            i += 1;
        } else if chunk[i] == 0x07 {
            return Some(None);
        }
        i += 1;
    }
    None
}

fn extract_osc_body(chunk: &[u8], prefix: &[u8]) -> Option<String> {
    let pos = chunk.windows(prefix.len()).position(|w| w == prefix)?;
    let rest = &chunk[pos + prefix.len()..];
    let end = rest
        .iter()
        .position(|&b| b == 0x07 || b == 0x1b)
        .unwrap_or(rest.len());
    Some(String::from_utf8_lossy(&rest[..end]).trim().to_string())
}

fn send_os_notification(project: &str, chat_title: Option<&str>, message: Option<&str>) {
    let title = format!("paty · {project}");
    let subtitle = chat_title
        .map(|s| {
            s.trim_start_matches(|c: char| {
                matches!(
                    c,
                    '*' | '●' | '✓' | '✳' | '◐' | '◓' | '◑' | '◒' | ' '
                ) || ('\u{2800}'..='\u{28ff}').contains(&c)
            })
            .trim()
            .to_string()
        })
        .filter(|s| !s.is_empty() && s != project)
        .unwrap_or_default();
    let body = message
        .filter(|s| !s.is_empty())
        .unwrap_or("Waiting for your input")
        .to_string();
    let bundle_id = env::var("__CFBundleIdentifier")
        .ok()
        .filter(|s| !s.is_empty());

    thread::spawn(move || {
        #[cfg(target_os = "macos")]
        {
            // Prefer `terminal-notifier` when installed so the notification carries the terminal app icon
            // and activates it on click; fall back cleanly to built-in `osascript`.
            let mut tn = std::process::Command::new("terminal-notifier");
            tn.args(["-title", &title, "-message", &body, "-sound", "Pop"]);
            if !subtitle.is_empty() {
                tn.args(["-subtitle", &subtitle]);
            }
            if let Some(bid) = &bundle_id {
                tn.args(["-sender", bid, "-activate", bid]);
            }
            let sent = tn
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success());

            if !sent {
                let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
                let script = if subtitle.is_empty() {
                    format!(
                        "display notification \"{}\" with title \"{}\" sound name \"Pop\"",
                        esc(&body),
                        esc(&title)
                    )
                } else {
                    format!(
                        "display notification \"{}\" with title \"{}\" subtitle \"{}\" sound name \"Pop\"",
                        esc(&body),
                        esc(&title),
                        esc(&subtitle)
                    )
                };
                let _ = std::process::Command::new("osascript")
                    .args(["-e", &script])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status();
            }
        }
        #[cfg(target_os = "linux")]
        {
            let _ = bundle_id;
            let full_body = if subtitle.is_empty() {
                body
            } else {
                format!("{subtitle}\n{body}")
            };
            let _ = std::process::Command::new("notify-send")
                .args([&title, &full_body])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    });
}

fn default_shell() -> String {
    env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "cmd.exe".into()
            } else {
                "/bin/sh".into()
            }
        })
}

fn extract_style(cell: &vt100::Cell) -> RunStyle {
    let mut fg = map_color(cell.fgcolor());
    let mut bg = map_color(cell.bgcolor());
    if cell.inverse() {
        std::mem::swap(&mut fg, &mut bg);
    }
    RunStyle {
        fg,
        bg,
        bold: cell.bold(),
        dim: cell.dim(),
        italic: cell.italic(),
        underline: cell.underline(),
    }
}

fn map_color(color: vt100::Color) -> TermColor {
    match color {
        vt100::Color::Default => TermColor::Default,
        vt100::Color::Idx(i) => TermColor::Idx(i),
        vt100::Color::Rgb(r, g, b) => TermColor::Rgb(r, g, b),
    }
}
