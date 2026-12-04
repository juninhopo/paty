#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CommandId {
    OpenTerminal,
    CloseTerminal,
    RenameTerminal,
    NewWorktree,
    AddProject,
    RenameProject,
    RemoveProject,
    MoveProjectUp,
    MoveProjectDown,
    GitDiff,
    GitOpenPr,
    GitCopyPrLink,
    ToggleSidebar,
    GrowSidebar,
    ShrinkSidebar,
    SwapFocus,
    Detach,
    StopDaemon,
}

pub struct SubCommand {
    pub id: CommandId,
    pub label: &'static str,
    pub shortcut: &'static str,
}

pub enum GroupKind {
    SubMenu(&'static [SubCommand]),
    #[allow(dead_code)]
    Direct {
        id: CommandId,
        description: &'static str,
        shortcut: &'static str,
    },
}

pub struct CommandGroup {
    pub name: &'static str,
    pub kind: GroupKind,
}

const TERMINAL_COMMANDS: &[SubCommand] = &[
    SubCommand {
        id: CommandId::OpenTerminal,
        label: "New terminal",
        shortcut: "n",
    },
    SubCommand {
        id: CommandId::RenameTerminal,
        label: "Rename...",
        shortcut: "",
    },
    SubCommand {
        id: CommandId::CloseTerminal,
        label: "Close",
        shortcut: "x",
    },
];

const WORKTREE_COMMANDS: &[SubCommand] = &[SubCommand {
    id: CommandId::NewWorktree,
    label: "New worktree...",
    shortcut: "",
}];

const GIT_COMMANDS: &[SubCommand] = &[
    SubCommand {
        id: CommandId::GitDiff,
        label: "Diff panel",
        shortcut: "D",
    },
    SubCommand {
        id: CommandId::GitOpenPr,
        label: "Open PR",
        shortcut: "",
    },
    SubCommand {
        id: CommandId::GitCopyPrLink,
        label: "Yank PR link",
        shortcut: "",
    },
];

const PROJECT_COMMANDS: &[SubCommand] = &[
    SubCommand {
        id: CommandId::AddProject,
        label: "Add folder...",
        shortcut: "",
    },
    SubCommand {
        id: CommandId::RenameProject,
        label: "Rename...",
        shortcut: "",
    },
    SubCommand {
        id: CommandId::RemoveProject,
        label: "Remove from list",
        shortcut: "",
    },
    SubCommand {
        id: CommandId::MoveProjectUp,
        label: "Move up",
        shortcut: "K",
    },
    SubCommand {
        id: CommandId::MoveProjectDown,
        label: "Move down",
        shortcut: "J",
    },
];

const LAYOUT_COMMANDS: &[SubCommand] = &[
    SubCommand {
        id: CommandId::SwapFocus,
        label: "Swap focus",
        shortcut: "Ctrl+A",
    },
    SubCommand {
        id: CommandId::ToggleSidebar,
        label: "Toggle sidebar",
        shortcut: "Ctrl+Q",
    },
    SubCommand {
        id: CommandId::GrowSidebar,
        label: "Grow sidebar",
        shortcut: "Alt+=",
    },
    SubCommand {
        id: CommandId::ShrinkSidebar,
        label: "Shrink sidebar",
        shortcut: "Alt+-",
    },
];

const QUIT_COMMANDS: &[SubCommand] = &[
    SubCommand {
        id: CommandId::Detach,
        label: "Detach (keep terminals running)",
        shortcut: "q",
    },
    SubCommand {
        id: CommandId::StopDaemon,
        label: "Stop daemon (close all terminals)",
        shortcut: "",
    },
];

pub const GROUPS: &[CommandGroup] = &[
    CommandGroup {
        name: "Terminal",
        kind: GroupKind::SubMenu(TERMINAL_COMMANDS),
    },
    CommandGroup {
        name: "Worktree",
        kind: GroupKind::SubMenu(WORKTREE_COMMANDS),
    },
    CommandGroup {
        name: "Project",
        kind: GroupKind::SubMenu(PROJECT_COMMANDS),
    },
    CommandGroup {
        name: "Git",
        kind: GroupKind::SubMenu(GIT_COMMANDS),
    },
    CommandGroup {
        name: "Layout",
        kind: GroupKind::SubMenu(LAYOUT_COMMANDS),
    },
    CommandGroup {
        name: "Quit",
        kind: GroupKind::SubMenu(QUIT_COMMANDS),
    },
];

impl CommandGroup {
    pub fn preview(&self) -> String {
        match self.kind {
            GroupKind::SubMenu(subs) => subs
                .iter()
                .map(|s| s.label.to_ascii_lowercase())
                .collect::<Vec<_>>()
                .join(" · "),
            GroupKind::Direct { description, .. } => description.to_string(),
        }
    }

    pub fn right_hint(&self) -> &'static str {
        match self.kind {
            GroupKind::SubMenu(_) => "▸",
            GroupKind::Direct { shortcut, .. } => shortcut,
        }
    }
}

#[derive(Clone, Copy)]
pub enum PromptKind {
    AddProject,
    RenameProject,
    RenameTerminal,
    NewWorktree,
}

pub enum PaletteMode {
    Groups,
    SubMenu {
        group_index: usize,
    },
    Prompt {
        kind: PromptKind,
        title: &'static str,
        value: String,
    },
}

pub struct Palette {
    pub query: String,
    pub selected: usize,
    pub mode: PaletteMode,
}

impl Palette {
    pub fn open() -> Self {
        Self {
            query: String::new(),
            selected: 0,
            mode: PaletteMode::Groups,
        }
    }

    pub fn filtered_groups(&self) -> Vec<(usize, &'static CommandGroup)> {
        let q = self.query.trim().to_ascii_lowercase();
        GROUPS
            .iter()
            .enumerate()
            .filter(|(_, g)| {
                if q.is_empty() {
                    return true;
                }
                let hay = format!("{} {}", g.name, g.preview()).to_ascii_lowercase();
                q.split_whitespace().all(|word| hay.contains(word))
            })
            .collect()
    }

    pub fn filtered_subcommands(&self, group_index: usize) -> Vec<&'static SubCommand> {
        let Some(group) = GROUPS.get(group_index) else {
            return Vec::new();
        };
        let GroupKind::SubMenu(subs) = group.kind else {
            return Vec::new();
        };
        let q = self.query.trim().to_ascii_lowercase();
        subs.iter()
            .filter(|s| {
                if q.is_empty() {
                    return true;
                }
                let hay = s.label.to_ascii_lowercase();
                q.split_whitespace().all(|word| hay.contains(word))
            })
            .collect()
    }

    pub fn current_len(&self) -> usize {
        match self.mode {
            PaletteMode::Groups => self.filtered_groups().len(),
            PaletteMode::SubMenu { group_index } => self.filtered_subcommands(group_index).len(),
            PaletteMode::Prompt { .. } => 0,
        }
    }

    pub fn move_down(&mut self) {
        let len = self.current_len();
        if len > 0 {
            self.selected = (self.selected + 1) % len;
        }
    }

    pub fn move_up(&mut self) {
        let len = self.current_len();
        if len > 0 {
            self.selected = (self.selected + len - 1) % len;
        }
    }

    pub fn clamp_selection(&mut self) {
        let len = self.current_len();
        if len == 0 {
            self.selected = 0;
        } else if self.selected >= len {
            self.selected = len - 1;
        }
    }

    pub fn enter_submenu(&mut self, group_index: usize) {
        self.query.clear();
        self.selected = 0;
        self.mode = PaletteMode::SubMenu { group_index };
    }

    pub fn back_to_groups(&mut self) {
        self.query.clear();
        self.selected = 0;
        self.mode = PaletteMode::Groups;
    }

    pub fn start_prompt(&mut self, kind: PromptKind, title: &'static str, initial: String) {
        self.mode = PaletteMode::Prompt {
            kind,
            title,
            value: initial,
        };
    }
}
