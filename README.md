# paty

A terminal workspace for running coding agents across many projects: a sidebar
of your projects, the terminals of each one, and what the agent in each terminal
is doing.

Written from scratch in Rust.

![paty workspace](docs/screenshot-main.png)

<details>
<summary>More screenshots — Command Palette &amp; Project Home / Ask</summary>

### Command Palette (`Cmd+K` / `m`)
![paty command palette](docs/screenshot-palette.png)

### Project Home &amp; Ask Assistant (`a` or click project header)
![paty project home and ask](docs/screenshot-ask.png)

</details>

## Install

```sh
cargo install --path .
```

## Usage

```sh
paty                                           # open paty (reattaches to running sessions)
paty .                                         # add the current folder and open paty
paty add ~/path/to/project                     # add one or more folders without opening the TUI
paty list                                      # list projects and running terminals
paty open ~/path/to/dir --title "task" -- cmd  # open a live terminal in paty and run a command
paty stop                                      # stop the background daemon and close all terminals
```

Projects are stored locally on your machine at `~/.config/paty/projects.json`.
Plain folders (including folders that contain multiple git repositories) work
out of the box.

## Features

- **Background daemon:** quitting with `q` detaches without killing running
  shells or agents; reopening `paty` reattaches automatically.
- **Multiple terminals per project & panes:** press `n` to open additional
  terminals in the same folder, navigate them from the sidebar, and press `p`
  to view them side-by-side as panes.
- **Project Home & Ask assistant:** click or select the project header
  (`● name`) or press `a` to open its Project Home with a docked `Ask`
  assistant and persistent per-project history (`~/.config/paty/ask/`).
- **Personal issues (paty exclusive):** press `I` (`Shift+I`) to choose or
  create a private GitHub repository from inside paty and file, comment on,
  open, and close personal issues from any folder.
- **Embedded Browser:** press `o` (or `Browser` in the palette) to open any URL
  natively inside paty using `terminal-browser`'s `PIXEL_EMBED` protocol
  (with 1-key install and OS-browser fallback).
- **Local Speech-to-Text dictation (PT/EN):** press `Ctrl+Space` from anywhere
  (or `v` in sidebar / `Ctrl+V` in Ask) to dictate in Portuguese or English
  using the local `parakeet-tdt-0.6b-v3-Q8_0.gguf` model downloaded
  automatically in the background to `~/.config/paty/models/`.
- **Agent & Skills:** press `S` (or `Agent → Search skills...`) to search local
  skills across `~/.claude/skills`, `~/.config/opencode/skills`, and project
  folders; switch your default agent (`claude`, `opencode`, `codex`, `gemini`,
  `aider`) and launch it in a terminal.
- **Vim Copy Mode:** press `Ctrl+G` or `Alt+V` inside any terminal to navigate
  the screen with Vim motions (`hjkl`, `w/W`, `e/E`, `b/B`, `0/^/$`, `g/G`),
  select with `v`/`V`, yank to the clipboard with `y`, or press `o` to open the
  URL / click under the cursor.
- **Ship workflows:** `Ship → PR (agent)`, `Fix failing checks`, and
  `Merge PR (squash)` right from the command palette.
- **Event log:** press `L` to inspect, yank, or clear internal events and
  notices (`~/.config/paty/paty.log`).
- **Mouse & scrollback:** click projects/panes, forward mouse clicks and wheel
  scroll to full-screen TUI apps (like OpenCode/vim), scroll 5000 lines of
  shell history (`Ctrl+K`/`Ctrl+J` or mouse wheel), and `Cmd+Click` (or
  `Ctrl+Click`) any URL to open it.
- **Git & worktrees:** shows the current branch and dirty marker in the
  sidebar, two-pane diff viewer (`D`), PR open/yank, and sibling worktree
  creation (`Worktree → New worktree...`).
- **Attention alerts:** shows `!` in the sidebar and sends a native OS
  notification (with chat title, message, and optional `terminal-notifier`
  support on macOS) when a terminal or agent requests attention.
- **Status bar telemetry:** live CPU, RAM, and Claude Code model, effort,
  context usage, and 5h/7d rate limits.

## Keybindings

| Key | Action |
| --- | --- |
| `j` / `k` or `↓` / `↑` | Next / previous row |
| `g` / `G` | First / last row |
| `J` / `K` or `Shift+↓` / `Shift+↑` | Reorder project or terminal in sidebar |
| `=` / `+` / `>` or `-` / `<` | Grow / shrink sidebar (persisted) |
| `Space`, `h` / `l` | Fold / unfold project |
| `Enter` | Open or focus terminal / Ask |
| `n` | New terminal in selected project |
| `r` | Rename selected project or terminal |
| `p` | Toggle side-by-side panes |
| `x` / `Cmd+Shift+T` | Close selected terminal / revive last closed |
| `d` / `u` | Remove project from sidebar / undo remove |
| `D` / `B` | Open two-pane git diff viewer / Brief all sessions |
| `I` (`Shift+I`) | Open personal issues |
| `o` | Open URL in embedded browser (`terminal-browser`) |
| `a` | Open Project Home / Ask assistant |
| `Ctrl+Space` / `v` | Dictate PT/EN (speech to text) from anywhere |
| `S` | Search local agent skills |
| `L` | Open internal event log |
| `Ctrl+G` / `Alt+V` (in terminal or Ask) | Enter Vim Copy Mode (`hjkl`, `w/e/b/E`, `Ctrl+U/D/B/F`, `v/V`, `y`, `o`, `s`) |
| `Ctrl+Y` / `Ctrl+R` (in Ask) | Yank last reply / read last reply aloud |
| `Ctrl+C` (in Ask) | Cancel in-flight assistant request |
| `Shift+Enter` / `Alt+Enter` (in Ask) | Insert newline (bracketed paste supported) |
| `Cmd+Backspace` / `Alt+Backspace` | Clear line / delete previous word |
| `Ctrl+A` / `Ctrl+H` / `Ctrl+L` | Swap focus (sidebar ↔ panes) |
| `Ctrl+K` / `Ctrl+J` (in terminal) | Scroll terminal history up / down (10 lines) |
| `Ctrl+N` / `Ctrl+P` (in modals) | Navigate / scroll lists without leaving home row |
| `Ctrl+Q` | Toggle sidebar |
| `Alt+=` / `Alt+-` | Grow / shrink sidebar |
| `Cmd+Click` / `Ctrl+Click` | Open URL under cursor |
| `Cmd+K` / `Ctrl+K` / `m` | Open command palette |
| `?` | Show keybindings |
| `q` | Detach (keep terminals running) |

## License

MIT — see [LICENSE](LICENSE).

## Credits

paty is inspired by [lune](https://github.com/lorenzolfm/lune) by
[lorenzolfm](https://github.com/lorenzolfm). The idea and many of the
interaction details come from there.
