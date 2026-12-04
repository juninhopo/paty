use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum InputMode {
    Insert,
    Normal,
}

pub enum InputAction {
    Continue,
    Submit,
    Cancel,
}

pub struct VimInput {
    pub chars: Vec<char>,
    pub cursor: usize,
    pub mode: InputMode,
    pending_op: Option<char>,
}

impl VimInput {
    pub fn new(initial: impl Into<String>) -> Self {
        let chars: Vec<char> = initial.into().chars().collect();
        let cursor = chars.len();
        Self {
            chars,
            cursor,
            mode: InputMode::Insert,
            pending_op: None,
        }
    }

    pub fn text(&self) -> String {
        self.chars.iter().collect()
    }

    pub fn set_text(&mut self, text: &str) {
        self.chars = text.chars().collect();
        self.cursor = self.chars.len();
        self.pending_op = None;
    }

    pub fn is_normal(&self) -> bool {
        self.mode == InputMode::Normal
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> InputAction {
        match self.mode {
            InputMode::Insert => self.handle_insert(key),
            InputMode::Normal => self.handle_normal(key),
        }
    }

    fn handle_insert(&mut self, key: KeyEvent) -> InputAction {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => {
                self.mode = InputMode::Normal;
                if self.cursor > 0 && self.cursor >= self.chars.len() {
                    self.cursor = self.chars.len().saturating_sub(1);
                }
                self.pending_op = None;
                InputAction::Continue
            }
            KeyCode::Enter => InputAction::Submit,
            KeyCode::Left => {
                self.cursor = self.cursor.saturating_sub(1);
                InputAction::Continue
            }
            KeyCode::Right => {
                self.cursor = (self.cursor + 1).min(self.chars.len());
                InputAction::Continue
            }
            KeyCode::Home => {
                self.cursor = 0;
                InputAction::Continue
            }
            KeyCode::End => {
                self.cursor = self.chars.len();
                InputAction::Continue
            }
            KeyCode::Backspace if key.modifiers.contains(KeyModifiers::SUPER) => {
                self.chars.drain(0..self.cursor);
                self.cursor = 0;
                InputAction::Continue
            }
            KeyCode::Backspace if key.modifiers.contains(KeyModifiers::ALT) => {
                let start = self.prev_word_pos(self.cursor);
                self.chars.drain(start..self.cursor);
                self.cursor = start;
                InputAction::Continue
            }
            KeyCode::Backspace => {
                if self.cursor > 0 {
                    self.cursor -= 1;
                    self.chars.remove(self.cursor);
                }
                InputAction::Continue
            }
            KeyCode::Delete => {
                if self.cursor < self.chars.len() {
                    self.chars.remove(self.cursor);
                }
                InputAction::Continue
            }
            KeyCode::Char('w') if ctrl => {
                let start = self.prev_word_pos(self.cursor);
                self.chars.drain(start..self.cursor);
                self.cursor = start;
                InputAction::Continue
            }
            KeyCode::Char('u') if ctrl => {
                self.chars.drain(0..self.cursor);
                self.cursor = 0;
                InputAction::Continue
            }
            KeyCode::Char(c) if !ctrl => {
                self.chars.insert(self.cursor, c);
                self.cursor += 1;
                InputAction::Continue
            }
            _ => InputAction::Continue,
        }
    }

    fn handle_normal(&mut self, key: KeyEvent) -> InputAction {
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        if let Some(op) = self.pending_op.take() {
            match (op, key.code) {
                ('d', KeyCode::Char('d')) => {
                    self.chars.clear();
                    self.cursor = 0;
                }
                ('c', KeyCode::Char('c')) => {
                    self.chars.clear();
                    self.cursor = 0;
                    self.mode = InputMode::Insert;
                }
                ('d', KeyCode::Char('w')) => {
                    let end = self.next_word_pos(self.cursor);
                    self.chars.drain(self.cursor..end);
                    self.clamp_normal();
                }
                ('c', KeyCode::Char('w')) => {
                    let end = self.next_word_pos(self.cursor);
                    self.chars.drain(self.cursor..end);
                    self.mode = InputMode::Insert;
                }
                ('d', KeyCode::Char('$')) => {
                    self.chars.truncate(self.cursor);
                    self.clamp_normal();
                }
                ('c', KeyCode::Char('$')) => {
                    self.chars.truncate(self.cursor);
                    self.mode = InputMode::Insert;
                }
                _ => {}
            }
            return InputAction::Continue;
        }

        match key.code {
            KeyCode::Esc => InputAction::Cancel,
            KeyCode::Enter => InputAction::Submit,
            KeyCode::Char('h') | KeyCode::Left => {
                self.cursor = self.cursor.saturating_sub(1);
                InputAction::Continue
            }
            KeyCode::Char('l') | KeyCode::Right => {
                if !self.chars.is_empty() {
                    self.cursor = (self.cursor + 1).min(self.chars.len() - 1);
                }
                InputAction::Continue
            }
            KeyCode::Char('0') | KeyCode::Home => {
                self.cursor = 0;
                InputAction::Continue
            }
            KeyCode::Char('$') | KeyCode::End => {
                self.cursor = self.chars.len().saturating_sub(1);
                InputAction::Continue
            }
            KeyCode::Char('w') => {
                self.cursor = self.next_word_pos(self.cursor);
                self.clamp_normal();
                InputAction::Continue
            }
            KeyCode::Char('b') => {
                self.cursor = self.prev_word_pos(self.cursor);
                InputAction::Continue
            }
            KeyCode::Char('e') => {
                self.cursor = self.word_end_pos(self.cursor);
                InputAction::Continue
            }
            KeyCode::Char('I') => {
                self.cursor = 0;
                self.mode = InputMode::Insert;
                InputAction::Continue
            }
            KeyCode::Char('i') => {
                if shift {
                    self.cursor = 0;
                }
                self.mode = InputMode::Insert;
                InputAction::Continue
            }
            KeyCode::Char('A') => {
                self.cursor = self.chars.len();
                self.mode = InputMode::Insert;
                InputAction::Continue
            }
            KeyCode::Char('a') => {
                if shift {
                    self.cursor = self.chars.len();
                } else if !self.chars.is_empty() {
                    self.cursor = (self.cursor + 1).min(self.chars.len());
                }
                self.mode = InputMode::Insert;
                InputAction::Continue
            }
            KeyCode::Char('x') => {
                if self.cursor < self.chars.len() {
                    self.chars.remove(self.cursor);
                    self.clamp_normal();
                }
                InputAction::Continue
            }
            KeyCode::Char('D') => {
                self.chars.truncate(self.cursor);
                self.clamp_normal();
                InputAction::Continue
            }
            KeyCode::Char('C') => {
                self.chars.truncate(self.cursor);
                self.mode = InputMode::Insert;
                InputAction::Continue
            }
            KeyCode::Char('S') => {
                self.chars.clear();
                self.cursor = 0;
                self.mode = InputMode::Insert;
                InputAction::Continue
            }
            KeyCode::Char('d') => {
                if shift {
                    self.chars.truncate(self.cursor);
                    self.clamp_normal();
                } else {
                    self.pending_op = Some('d');
                }
                InputAction::Continue
            }
            KeyCode::Char('c') => {
                if shift {
                    self.chars.truncate(self.cursor);
                    self.mode = InputMode::Insert;
                } else {
                    self.pending_op = Some('c');
                }
                InputAction::Continue
            }
            _ => InputAction::Continue,
        }
    }

    fn clamp_normal(&mut self) {
        if self.chars.is_empty() {
            self.cursor = 0;
        } else if self.cursor >= self.chars.len() {
            self.cursor = self.chars.len() - 1;
        }
    }

    fn next_word_pos(&self, from: usize) -> usize {
        let len = self.chars.len();
        let mut i = from.min(len);
        while i < len && !self.chars[i].is_whitespace() {
            i += 1;
        }
        while i < len && self.chars[i].is_whitespace() {
            i += 1;
        }
        i
    }

    fn prev_word_pos(&self, from: usize) -> usize {
        let mut i = from.min(self.chars.len());
        if i == 0 {
            return 0;
        }
        i -= 1;
        while i > 0 && self.chars[i].is_whitespace() {
            i -= 1;
        }
        while i > 0 && !self.chars[i - 1].is_whitespace() {
            i -= 1;
        }
        i
    }

    fn word_end_pos(&self, from: usize) -> usize {
        let len = self.chars.len();
        if len == 0 {
            return 0;
        }
        let mut i = (from + 1).min(len - 1);
        while i + 1 < len && self.chars[i].is_whitespace() {
            i += 1;
        }
        while i + 1 < len && !self.chars[i + 1].is_whitespace() {
            i += 1;
        }
        i
    }
}
