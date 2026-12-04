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
paty                         # open paty
paty .                       # add the current folder and open paty
paty add ~/path/to/project   # add one or more folders without opening the TUI
```

Projects are stored locally on your machine at `~/.config/paty/projects.json`.
Plain folders (including folders that contain multiple git repositories) work
out of the box.

## Keybindings

| Key | Action |
| --- | --- |
| `j` / `k` or `↓` / `↑` | Next / previous project |
| `g` / `G` | First / last project |
| `J` / `K` or `Shift+↓` / `Shift+↑` | Reorder project in sidebar |
| `Space`, `h` / `l` | Fold / unfold project |
| `Enter` | Open or focus project terminal |
| `x` | Close project terminal |
| `d` | Remove project from sidebar |
| `Ctrl+A` | Swap focus (sidebar ↔ terminal) |
| `Ctrl+Q` | Toggle sidebar |
| `Cmd+K` / `Ctrl+K` / `m` | Open command palette |
| `?` | Show keybindings |
| `q` | Quit (from sidebar) |

## Credits

paty is inspired by [lune](https://github.com/lorenzolfm/lune) by
[lorenzolfm](https://github.com/lorenzolfm). The idea and many of the
interaction details come from there.
