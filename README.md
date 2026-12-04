# paty

A terminal workspace for running coding agents across many projects: a sidebar
of your projects, the terminals of each one, and what the agent in each terminal
is doing.

Work in progress, written from scratch in Rust.

## Install

```sh
cargo install --path .
```

## Usage

```sh
paty                         # open paty (reattaches to running sessions)
paty .                       # add the current folder and open paty
paty add ~/path/to/project   # add one or more folders without opening the TUI
paty stop                    # stop the background daemon and close all terminals
```

Projects are stored locally on your machine at `~/.config/paty/projects.json`.
Plain folders (including folders that contain multiple git repositories) work
out of the box.

## Features

- **Background daemon:** quitting with `q` detaches without killing running
  shells or agents; reopening `paty` reattaches automatically.
- **Multiple terminals per project:** press `n` to open additional terminals in
  the same folder and navigate them directly from the sidebar.
- **Mouse & scrollback:** click projects/panes, forward mouse clicks and wheel
  scroll to full-screen TUI apps (like OpenCode/vim), scroll 5000 lines of
  shell history, and `Cmd+Click` (or `Ctrl+Click`) any URL to open it.
- **Git & worktrees:** shows the current branch and dirty marker in the
  sidebar, two-pane diff viewer (`D`), PR open/yank, and sibling worktree
  creation (`Worktree → New worktree...`).
- **Attention alerts:** shows `!` in the sidebar and sends a native OS
  notification when a terminal or agent requests attention.
- **Status bar telemetry:** live CPU, RAM, and Claude Code model, effort,
  context usage, and 5h/7d rate limits.

## Keybindings

| Key | Action |
| --- | --- |
| `j` / `k` or `↓` / `↑` | Next / previous row |
| `g` / `G` | First / last row |
| `J` / `K` or `Shift+↓` / `Shift+↑` | Reorder project in sidebar |
| `Space`, `h` / `l` | Fold / unfold project |
| `Enter` | Open or focus terminal |
| `n` | New terminal in selected project |
| `x` | Close selected terminal |
| `d` | Remove project from sidebar |
| `D` | Open two-pane git diff viewer |
| `Ctrl+A` / `Ctrl+H` / `Ctrl+L` | Swap focus (sidebar ↔ terminal) |
| `Ctrl+Q` | Toggle sidebar |
| `Alt+=` / `Alt+-` | Grow / shrink sidebar |
| `Mouse wheel` / `Shift+PgUp/PgDn` | Scroll terminal history |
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
