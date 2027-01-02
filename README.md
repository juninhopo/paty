<div align="center">

<img src="assets/icon.png" alt="paty icon" width="128" height="128" />

# ☾ paty

**A terminal workspace for running coding agents across all your projects.**

One screen for every project, its terminals, its git state, an embedded browser,
voice dictation, personal issues, and a built-in assistant — written from scratch in Rust.

[![License: MIT](https://img.shields.io/badge/license-MIT-a68ae0.svg)](LICENSE)
[![Built with Rust](https://img.shields.io/badge/rust-2024-e0af68.svg)](https://www.rust-lang.org/)

![paty workspace](docs/screenshot-main.png)

</div>

---

## Why paty?

- **Plain folders work out of the box.** A project does not have to be a single git repo — multi-repo workspace folders work natively alongside git repos and worktrees.
- **Persistent background daemon.** Quitting with `q` detaches without killing running shells or coding agents; reopening `paty` reattaches immediately.
- **Survives a reboot.** Terminals come back with the same title, tag and link. Claude Code and OpenCode conversations stay asleep (`☾`) and resume when you open their terminal. Screen contents and other running commands are not restored.
- **Zero-friction project management.** Run `paty .` in any folder, reorder projects and terminals directly in the sidebar (`Shift+↑/↓`), and undo accidental removals (`u`).
- **Vim everywhere.** Navigate the sidebar, scroll terminals, edit prompts (`INS`/`NOR`), and enter **Vim Copy Mode** (`Ctrl+G`) in any terminal or `Ask` chat to select, yank, open URLs, or read text aloud without touching the mouse.
- **100% local & private.** Projects, config, Ask history, voice models, and logs live on your machine under `~/.config/paty/`.

---

## Screenshots

<details>
<summary><b>Command Palette</b> (<code>Cmd+K</code> / <code>m</code>) &amp; <b>Project Home / Ask</b> (<code>a</code>)</summary>

### Two-level Command Palette
![paty command palette](docs/screenshot-palette.png)

### Project Home &amp; Docked Ask Assistant
![paty project home and ask](docs/screenshot-ask.png)

</details>

---

## Features

### Workspace & Terminals
- **Multiple terminals per project &amp; side-by-side panes:** open additional terminals with `n`, toggle side-by-side panes with `p`, close with `x`, and reopen the last closed terminal with `u` (or `Cmd+Shift+T`); it comes back with its title, tag and link, and resumes its Claude Code conversation when one ended with it.
- **Mouse &amp; TUI passthrough:** click projects/panes, forward mouse clicks, drags, and wheel scroll to full-screen TUIs (OpenCode, Claude Code, vim), scroll 5,000 lines of shell history, and `Cmd+Click` any URL.
- **Attention alerts:** shows `!` in the sidebar and sends a native OS notification (with chat title and optional `terminal-notifier` support on macOS) when an agent waits for input.
- **Status bar telemetry:** live CPU, RAM, and auto-hooked Claude Code model, effort, context usage, and 5h/7d rate limits.

### AI, Voice & Browser
- **Project Home &amp; Ask assistant:** select a project header (`● name`) or press `a` to open its Project Home with a docked `Ask` assistant, persistent per-project history (`~/.config/paty/ask/`), and CLI orchestration (`paty list`, `paty open`).
- **Session Brief:** press `B` (`Shift+B`) to summarize what every open terminal and agent is currently doing.
- **Personal Issues:** press `I` (`Shift+I`) to pick or create a private GitHub repository from inside paty and file, comment on, open, and close personal issues from any folder.
- **Embedded Browser:** press `o` to open any URL natively inside paty via [`terminal-browser`](https://github.com/zenbu-labs/terminal-browser) (`PIXEL_EMBED` protocol, with 1-key install and OS-browser fallback).
- **Link per terminal:** attach a URL to a terminal (`F`), for example the Slack thread that chat is about. It is shown on the bottom border of the pane; `f` or a click opens it. Saved in `~/.config/paty/links.json`.
- **Tags inside a project:** group a project's terminals under named tags (`T`), fold them, reorder them with `J`/`K`, and move a terminal in or out by moving it across the tag row. Saved in `~/.config/paty/tags.json`.
- **Translate with history:** press `t` (or `Translate` in the palette) to translate between two languages (Portuguese/English by default, set `translate_languages` in `~/.config/paty/config.json`); every translation is copied to the clipboard and saved so you can browse it later.
- **Local Speech-to-Text &amp; Read Aloud (PT/EN):** press `Ctrl+Space` from anywhere to dictate in Portuguese or English using the local `parakeet-tdt-0.6b-v3-Q8_0.gguf` model; press `s` (in Brief or Vim Copy) or `Ctrl+R` (in Ask) to hear replies read aloud with automatic PT-BR/English voice detection.
- **Running Agents monitor (RAM &amp; CPU):** press `A` (`Shift+A`) to see every
  coding agent running on your machine (`[ext]` outside paty and `[paty]`
  inside paty) sorted by RAM usage, filter with `Tab`, and terminate stray
  processes (`x` / `K`).
- **Agent &amp; Skills:** search local skills (`S`), switch your default agent (`claude`, `opencode`, `codex`, `gemini`, `aider`), and launch it directly in a terminal.

### Git & Worktrees
- **Live git status:** shows current branch and dirty indicator (`*`) in the sidebar.
- **Two-pane Diff viewer:** press `D` to browse changed files (`+N -M`) alongside their colored patch.
- **Worktrees &amp; Ship workflows:** create sibling worktrees (`Worktree → New worktree...`), open/yank PRs (`Git`), or let your agent create PRs, fix failing CI checks, and squash-merge (`Ship`).

---

## Install

Requires Rust (`cargo`).

```sh
git clone https://github.com/juninhopo/paty.git
cd paty
cargo install --path .
```

Optional tools detected automatically when installed:
- [`gh`](https://cli.github.com/) — Personal Issues, PRs, and Ship workflows
- [`terminal-browser`](https://github.com/zenbu-labs/terminal-browser) — embedded browser tabs (can also be installed from inside paty on first use)
- `terminal-notifier` (`brew install terminal-notifier`) — richer macOS notifications with terminal icon and click-to-focus

---

## Usage

```sh
paty                                           # open paty (reattaches to running sessions)
paty .                                         # add the current folder and open paty
paty add ~/path/to/project                     # add one or more folders without opening the TUI
paty list                                      # list projects and running terminals
paty open ~/path/to/dir --title "task" -- cmd  # open a live terminal in paty and run a command
paty restart                                   # restart the background daemon and restore its terminals
paty stop                                      # stop the background daemon and close all terminals
```

---

## Keybindings

### Sidebar & Layout

| Key | Action |
| --- | --- |
| `j` / `k` or `↓` / `↑` | Next / previous row |
| `Ctrl+D` / `Ctrl+U` | Jump 5 rows down / up in sidebar |
| `g` / `G` | Jump to first / last row |
| `J` / `K` or `Shift+↓` / `Shift+↑` | Reorder project or terminal |
| `Space`, `h` / `l` | Fold / unfold project |
| `Enter` | Open or focus terminal / browser / Ask |
| `n` | New terminal in selected project |
| `r` | Rename selected project or terminal |
| `p` | Toggle side-by-side panes |
| `x` / `u` | Close terminal or browser / undo: reopen the last closed terminal (also `Cmd+Shift+T`) or restore the last removed project, whichever was most recent |
| `d` / `u` | Remove project from sidebar (`[Y]es/[N]o`, keeps terminals alive) / multi-level undo |
| `=` / `+` / `>` or `-` / `<` | Grow / shrink sidebar (persisted) |
| `Ctrl+A` / `Ctrl+H` / `Ctrl+L` | Swap focus (sidebar ↔ panes) |
| `Ctrl+Q` | Toggle sidebar visibility |
| `Cmd+K` / `Ctrl+K` / `m` | Open command palette |
| `/` | Find a session by title, tag, project or linked thread: paste a Slack thread link and it finds the chat it is attached to, even when the link was copied from a reply |
| `?` | Show keybindings |
| `q` | Detach (keep terminals running in background) |

### Features & Tools

| Key | Action |
| --- | --- |
| `a` / `A` | Open Project Home / Ask assistant · Running Agents monitor (RAM/CPU) |
| `t` | Translate (auto-detects direction, copies the result, keeps history in `~/.config/paty/translate/`) |
| `T` | Tag: move the selected terminal into a tag (existing or new), or create an empty tag on a project row. On a tag row: `Space`/`Enter` fold, `J`/`K` move it with its terminals, `r` rename, `x` remove (terminals are kept) |
| `f` / `F` | `f` opens the link attached to the selected terminal (asks for one if there is none); `F` attaches, changes or removes it |
| `B` (`Shift+B`) | Brief every open session |
| `D` (`Shift+D`) | Open two-pane git diff viewer |
| `I` (`Shift+I`) | Open Personal Issues |
| `o` | Open URL in embedded browser |
| `S` (`Shift+S`) | Search local agent skills |
| `L` (`Shift+L`) | Open internal event log |
| `Ctrl+Space` / `v` | Dictate PT/EN (speech to text) from anywhere |
| `Ctrl+G` / `Alt+V` | Vim Copy Mode (`hjkl`, `w/e/b/E`, `Ctrl+U/D/B/F`, `v/V`, `y`, `o`, `s`) |
| `Ctrl+K` / `Ctrl+J` (in terminal) | Scroll terminal history up / down |
| `Ctrl+Y` / `Ctrl+R` (in Ask) | Yank last reply / read last reply aloud |
| `Shift+Enter` / `Alt+Enter` (in Ask) | Insert newline (bracketed paste supported) |
| `Cmd+Backspace` / `Alt+Backspace` | Clear line / delete previous word |
| `Cmd+Click` / `Ctrl+Click` | Open URL under cursor |

---

## Local Data

Everything stays on your machine (respects `XDG_CONFIG_HOME`):

- `~/.config/paty/projects.json` — registered project folders and order
- `~/.config/paty/config.json` — sidebar width, default agent, and personal issues repo
- `~/.config/paty/ask/` — per-project Ask conversation history
- `~/.config/paty/models/` — cached local speech-to-text model (`parakeet-tdt-0.6b-v3-Q8_0.gguf`)
- `~/.config/paty/sessions.json` — open terminals, used to restore them after a reboot
- `~/.config/paty/daemon.sock` — background daemon Unix socket
- `~/.config/paty/paty.log` — internal event log

---

## License

MIT — see [LICENSE](LICENSE).

## Credits

paty is inspired by [lune](https://github.com/lorenzolfm/lune) by
[lorenzolfm](https://github.com/lorenzolfm). The idea and many of the
interaction details come from there.
