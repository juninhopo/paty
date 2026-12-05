use std::io::Write;
use std::process::{Command, Stdio};

use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Style};

use crate::term::TermFrame;

const SEL_BG: Color = Color::Rgb(106, 90, 168);
const SEL_FG: Color = Color::Rgb(255, 255, 255);
const CUR_BG: Color = Color::Rgb(224, 175, 104);
const CUR_FG: Color = Color::Rgb(24, 24, 32);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum VisualMode {
    None,
    Char,
    Line,
}

pub struct CopyMode {
    pub term_id: Option<u32>,
    pub lines: Vec<Vec<char>>,
    pub row: usize,
    pub col: usize,
    pub visual: VisualMode,
    pub anchor: (usize, usize),
}

impl CopyMode {
    pub fn from_frame(term_id: u32, frame: &TermFrame) -> Self {
        let mut lines: Vec<Vec<char>> = frame
            .rows
            .iter()
            .map(|runs| {
                runs.iter()
                    .flat_map(|r| r.text.chars())
                    .collect::<Vec<char>>()
            })
            .collect();
        if lines.is_empty() {
            lines.push(vec![' ']);
        }

        let (row, col) = frame
            .cursor
            .map(|(r, c)| (r as usize, c as usize))
            .unwrap_or((lines.len() / 2, 0));
        let row = row.min(lines.len().saturating_sub(1));
        let col = col.min(lines[row].len().saturating_sub(1));

        Self {
            term_id: Some(term_id),
            lines,
            row,
            col,
            visual: VisualMode::None,
            anchor: (row, col),
        }
    }

    pub fn from_lines(mut lines: Vec<Vec<char>>) -> Self {
        if lines.is_empty() {
            lines.push(vec![' ']);
        }
        let row = lines.len() / 2;
        Self {
            term_id: None,
            lines,
            row,
            col: 0,
            visual: VisualMode::None,
            anchor: (row, 0),
        }
    }

    pub fn copy_text(text: &str) -> Result<usize, String> {
        copy_to_clipboard(text)?;
        Ok(text.chars().count())
    }

    pub fn refresh_from_frame(&mut self, frame: &TermFrame) {
        let mut lines: Vec<Vec<char>> = frame
            .rows
            .iter()
            .map(|runs| {
                runs.iter()
                    .flat_map(|r| r.text.chars())
                    .collect::<Vec<char>>()
            })
            .collect();
        if lines.is_empty() {
            lines.push(vec![' ']);
        }
        self.lines = lines;
        self.row = self.row.min(self.lines.len().saturating_sub(1));
        self.clamp_col();
    }

    pub fn at_top(&self) -> bool {
        self.row == 0
    }

    pub fn at_bottom(&self) -> bool {
        self.row + 1 >= self.lines.len()
    }

    pub fn move_left(&mut self) {
        self.col = self.col.saturating_sub(1);
    }

    pub fn move_right(&mut self) {
        let max_col = self.line_len(self.row).saturating_sub(1);
        self.col = (self.col + 1).min(max_col);
    }

    pub fn move_up(&mut self) {
        self.row = self.row.saturating_sub(1);
        self.clamp_col();
    }

    pub fn move_down(&mut self) {
        let max_row = self.lines.len().saturating_sub(1);
        self.row = (self.row + 1).min(max_row);
        self.clamp_col();
    }

    pub fn move_line_start(&mut self) {
        self.col = 0;
    }

    pub fn move_line_end(&mut self) {
        let line = &self.lines[self.row];
        let trimmed_end = line
            .iter()
            .rposition(|c| !c.is_whitespace())
            .unwrap_or(0);
        self.col = trimmed_end;
    }

    pub fn move_top(&mut self) {
        self.row = 0;
        self.clamp_col();
    }

    pub fn move_bottom(&mut self) {
        self.row = self.lines.len().saturating_sub(1);
        self.clamp_col();
    }

    pub fn move_first_non_blank(&mut self) {
        let line = &self.lines[self.row];
        self.col = line
            .iter()
            .position(|c| !c.is_whitespace())
            .unwrap_or(0);
    }

    pub fn move_word_next(&mut self, big_word: bool) {
        let line = &self.lines[self.row];
        let len = line.len();
        let mut c = self.col;
        if c < len {
            if big_word {
                while c < len && !line[c].is_whitespace() {
                    c += 1;
                }
            } else {
                let kind = char_kind(line[c]);
                while c < len && char_kind(line[c]) == kind {
                    c += 1;
                }
            }
            while c < len && line[c].is_whitespace() {
                c += 1;
            }
        }
        if c < len {
            self.col = c;
        } else if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.move_first_non_blank();
        }
    }

    pub fn move_word_end(&mut self, big_word: bool) {
        let line = &self.lines[self.row];
        let len = line.len();
        let mut c = (self.col + 1).min(len);
        while c < len && line[c].is_whitespace() {
            c += 1;
        }
        if c >= len {
            if self.row + 1 < self.lines.len() {
                self.row += 1;
                self.col = 0;
                self.move_word_end(big_word);
            }
            return;
        }
        if big_word {
            while c + 1 < len && !line[c + 1].is_whitespace() {
                c += 1;
            }
        } else {
            let kind = char_kind(line[c]);
            while c + 1 < len && char_kind(line[c + 1]) == kind {
                c += 1;
            }
        }
        self.col = c;
    }

    pub fn move_word_prev(&mut self, big_word: bool) {
        let line = &self.lines[self.row];
        let mut c = self.col;
        if c == 0 {
            if self.row > 0 {
                self.row -= 1;
                self.move_line_end();
            }
            return;
        }
        c = c.saturating_sub(1);
        while c > 0 && line[c].is_whitespace() {
            c -= 1;
        }
        if big_word {
            while c > 0 && !line[c - 1].is_whitespace() {
                c -= 1;
            }
        } else {
            let kind = char_kind(line[c]);
            while c > 0 && char_kind(line[c - 1]) == kind {
                c -= 1;
            }
        }
        self.col = c;
    }

    pub fn toggle_visual_char(&mut self) {
        if self.visual == VisualMode::Char {
            self.visual = VisualMode::None;
        } else {
            self.visual = VisualMode::Char;
            self.anchor = (self.row, self.col);
        }
    }

    pub fn toggle_visual_line(&mut self) {
        if self.visual == VisualMode::Line {
            self.visual = VisualMode::None;
        } else {
            self.visual = VisualMode::Line;
            self.anchor = (self.row, self.col);
        }
    }

    pub fn yank(&self) -> Result<usize, String> {
        let text = self.selected_text();
        copy_to_clipboard(&text)?;
        Ok(text.chars().count())
    }

    pub fn url_under_cursor(&self) -> Option<String> {
        let chars = self.lines.get(self.row)?;
        if self.col >= chars.len() || chars[self.col].is_whitespace() {
            return None;
        }
        let mut start = self.col;
        while start > 0 && !chars[start - 1].is_whitespace() {
            start -= 1;
        }
        let mut end = self.col;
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

    pub fn selected_text(&self) -> String {
        match self.visual {
            VisualMode::None => self.lines[self.row]
                .iter()
                .collect::<String>()
                .trim_end()
                .to_string(),
            VisualMode::Line => {
                let (r0, r1) = if self.anchor.0 <= self.row {
                    (self.anchor.0, self.row)
                } else {
                    (self.row, self.anchor.0)
                };
                (r0..=r1)
                    .map(|r| {
                        self.lines[r]
                            .iter()
                            .collect::<String>()
                            .trim_end()
                            .to_string()
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            VisualMode::Char => {
                let ((r0, c0), (r1, c1)) = self.ordered_bounds();
                if r0 == r1 {
                    let end = (c1 + 1).min(self.lines[r0].len());
                    return self.lines[r0][c0.min(end)..end]
                        .iter()
                        .collect::<String>()
                        .trim_end()
                        .to_string();
                }
                let mut out = Vec::new();
                for r in r0..=r1 {
                    let line = &self.lines[r];
                    let slice = if r == r0 {
                        &line[c0.min(line.len())..]
                    } else if r == r1 {
                        let end = (c1 + 1).min(line.len());
                        &line[..end]
                    } else {
                        &line[..]
                    };
                    out.push(slice.iter().collect::<String>().trim_end().to_string());
                }
                out.join("\n")
            }
        }
    }

    fn ordered_bounds(&self) -> ((usize, usize), (usize, usize)) {
        let a = self.anchor;
        let b = (self.row, self.col);
        if a <= b { (a, b) } else { (b, a) }
    }

    fn is_selected(&self, r: usize, c: usize) -> bool {
        match self.visual {
            VisualMode::None => false,
            VisualMode::Line => {
                let (r0, r1) = if self.anchor.0 <= self.row {
                    (self.anchor.0, self.row)
                } else {
                    (self.row, self.anchor.0)
                };
                r >= r0 && r <= r1
            }
            VisualMode::Char => {
                let ((r0, c0), (r1, c1)) = self.ordered_bounds();
                if r < r0 || r > r1 {
                    false
                } else if r0 == r1 {
                    c >= c0 && c <= c1
                } else if r == r0 {
                    c >= c0
                } else if r == r1 {
                    c <= c1
                } else {
                    true
                }
            }
        }
    }

    pub fn render_overlay(&self, frame: &mut Frame, area: Rect) {
        let buf = frame.buffer_mut();
        for r in 0..area.height as usize {
            if r >= self.lines.len() {
                break;
            }
            for c in 0..area.width as usize {
                let x = area.x + c as u16;
                let y = area.y + r as u16;
                if r == self.row && c == self.col {
                    buf[(x, y)].set_style(Style::new().bg(CUR_BG).fg(CUR_FG));
                } else if self.is_selected(r, c) {
                    buf[(x, y)].set_style(Style::new().bg(SEL_BG).fg(SEL_FG));
                }
            }
        }

        if (self.row as u16) < area.height && (self.col as u16) < area.width {
            frame.set_cursor_position(Position::new(
                area.x + self.col as u16,
                area.y + self.row as u16,
            ));
        }
    }

    fn line_len(&self, row: usize) -> usize {
        self.lines.get(row).map_or(1, |l| l.len().max(1))
    }

    fn clamp_col(&mut self) {
        let max_col = self.line_len(self.row).saturating_sub(1);
        self.col = self.col.min(max_col);
    }
}

fn char_kind(c: char) -> u8 {
    if c.is_whitespace() {
        0
    } else if c.is_alphanumeric() || c == '_' {
        1
    } else {
        2
    }
}

fn copy_to_clipboard(text: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let mut cmd = Command::new("pbcopy");
    #[cfg(target_os = "linux")]
    let mut cmd = Command::new("wl-copy");
    #[cfg(target_os = "windows")]
    let mut cmd = Command::new("clip");

    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("clipboard failed: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| e.to_string())?;
    }
    let _ = child.wait();
    Ok(())
}
