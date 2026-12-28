# paty — handoff and working agreement

Read this whole file before doing anything. It is the full context of the
project so far. Talk to the user in Brazilian Portuguese; write code, comments,
commit messages and the README in English.

## What paty is

A terminal app (TUI) to run coding agents across many projects at once: a
sidebar with every project, the terminals of the selected project on the right,
and a status bar at the bottom. One screen instead of many terminal tabs.

It is the user's own take on [lune](https://github.com/lorenzolfm/lune) (MIT).
He uses lune daily, likes almost everything about it, and wants a tool he owns
and can bend to his workflow.

## How we work

- **Written from scratch.** No lune code is copied wholesale. We read lune to
  see how it solved something, then write our own version. The README credits
  lune; keep that section.
- **Together, in small steps.** The user wants to learn while building. One
  small piece at a time, run it, look at it, then the next. Explain what each
  piece does. Do not generate the whole app in one go.
- **Reference clone:** `~/Developer/lune` is a read-only clone of lune (push is
  disabled). Read it freely. Never edit it, never push to it.
- **This repo:** `~/Developer/paty`, GitHub `juninhopo/paty`, public. Right now
  it holds only `README.md` and this file. Commit or push only when the user
  asks.

## Where the reference lives in lune

lune is a Rust workspace under `~/Developer/lune/crates/`:

| What | Where in lune |
|------|---------------|
| Sidebar (projects, worktrees, agent rows) | `crates/lune/src/sidebar.rs` (very large) |
| Status bar at the bottom | `crates/lune/src/statusbar.rs` |
| Command palette / pickers | `crates/lune/src/picker.rs`, `menu.rs`, `actions.rs` |
| Toasts (top-right notices) | `crates/lune/src/toasts.rs`, `notices.rs` |
| Terminal multiplexer (ptys, screens) | `crates/mux/` |
| Daemon (state, git, GitHub, agents) | `crates/luned/` |
| Protocol between them | `proto/lune/v1/daemon.proto` |
| Architecture overview | `docs/architecture.md` |

lune splits into three processes (`lune` TUI, `luned` daemon, `lune-mux`
multiplexer). paty does **not** have to start that way; start with one process
and split only when something forces it.

## The screen we are building first

This is the target of the first milestone, taken from how lune looks today.

```
┌ sidebar ─────────────┐┌ tab: crm-espeto ──────────────────────────┐ ┌ toast ──────┐
│ ☾ paty   8 projects  ││ ● Card Lucro do mês em Financeiro.tsx      │ │ warn: ...   │
│ ▾ 🖥 MACHINE-NAME     ││                                            │ └─────────────┘
│                      ││   (the terminal of the selected view:      │
│ ● blindpay           ││    a shell or an agent running in it)      │
│   ▾ blindpay         ││                                            │
│     ▪ Developer/blindpay                                           │
│ ● usecaiu            ││                                            │
│   ▾ usecaiu          ││                                            │
│     ▪ Developer/usecaiu                                            │
│ ● crm-espeto         ││                                            │
│ ▌ ▾ crm-espeto       ││                                            │
│   ✓ ◆ Card Lucro… 12m││                                            │
│ ● ai-knowledge     ! ││                                            │
│                      ││                                            │
│ m cmd · / find · ? keys                                            │
└──────────────────────┘└────────────────────────────────────────────┘
 ☾ › ◆ model · effort › project › worktree › ✓ ◆ title 12m     cpu 39% · mem 73% › ctx 29%/1M › 5h 16% · 7d 87%
```

Parts, all of them wanted from the start:

1. **Sidebar (left).**
   - Header: app name and project count.
   - A machine row (the host name), foldable.
   - One block per project: a colored status dot and the project name; under it
     the worktree row (foldable) and a dim row with the folder path.
   - Rows for each terminal/agent inside a worktree: a state mark, the title of
     what the agent is doing, and how long ago it changed.
   - The selected row is highlighted, with a colored bar on its left edge.
   - A `!` at the right of a row that needs the user's attention.
   - Footer with the key hints: `m cmd · / find · ? keys`.
2. **Main pane (right).** A tab label with the project name, a title line, and
   the live terminal of the selected view.
3. **Status bar (bottom, full width).** Left: breadcrumb of model, effort,
   project, worktree and current title. Right: cpu, memory, context usage and
   the agent usage limits (5h and 7d windows). The user calls this "the configs
   down there" and wants it.
4. **Toasts (top right).** Small boxes for warnings and notices.
5. **Command palette.** A centered box with a list, a text input and the hints
   `<↓↑> Move, <ENTER> Run, <ESC> Back`.

## Where paty must differ from lune

These are the things that do not fit the user's workflow in lune:

1. **A project is a whole folder,** often one that is not a git repository and
   holds several repositories (for example `~/Developer/blindpay`). Everything
   must work for a plain folder.
2. **Adding projects must be easy.** lune showed "no projects" until each one
   was registered by hand, and `lune .` fails because `.` is not accepted as a
   name. In paty, `paty .` adds the current folder.
3. **The sidebar order is the user's to set.** lune keeps the order projects
   were added in and offers no way to reorder.
4. **Personal issues (later milestone).** One GitHub repository of the user's
   own, chosen from inside paty (not by editing a file), where his personal
   issues go. The screen that sets it shows a tip to prefer a private repository
   and offers to create one. Issues can then be filed from any folder, and the
   built-in assistant may create, comment on, edit and close issues only in that
   repository.

## Open decisions (ask the user, do not assume)

1. **Language.** Not chosen yet. The options discussed:
   - Rust: same as lune, so its code can be read side by side; hardest for the
     user to edit alone.
   - TypeScript with Bun: what the user writes every day; embedding a terminal
     emulator in a TUI is harder there.
   - Go: simple to read, single binary, strong TUI libraries.
2. **License** for paty. No LICENSE file yet.
3. **Where projects are stored** (a config file the user can edit, or state the
   app owns). He wants to configure things from inside the app.

## First milestone (DONE)

1. [x] Language settled (Rust + Ratatui + Crossterm) and full-screen TUI scaffold.
2. [x] Three regions: sidebar, main pane, status bar.
3. [x] Sidebar with projects, navigation (`j`/`k`, arrows, `g`/`G`), highlight, left bar, fold/unfold (`Space`, `h`/`l`).
4. [x] Local persistence (`~/.config/paty/projects.json`), `paty .`, `paty add <dir...>`, reorder (`J`/`K`, `Shift+↓`/`↑`), remove (`d`).
5. [x] Real PTY terminal in main pane (`portable-pty` + `vt100`), live status/title/age in sidebar, `x` closes terminal, `Ctrl+A` / `Ctrl+H` / `Ctrl+L` focus swap.
6. [x] Status bar with live CPU, RAM, and auto-hooked Claude Code telemetry (`model`, `effort`, `ctx`, `5h`, `7d`).
7. [x] Two-level command palette (`Cmd+K` / `Ctrl+K` / `m` / `/`), `?` Keys modal, toasts, mouse click + 5000-line scrollback + sidebar resize (`Alt+=` / `Alt+-`).

## Next milestones / Backlog (mapped from lune + paty exclusives)

### Core workspace
- [x] **Multiple terminals per project + panes:** open multiple terminals under one project, list them in sidebar, split side-by-side (`p` / `Layout → Show as panes`).
- [x] **Sidebar scroll:** scroll sidebar smoothly when projects/terminals exceed terminal height.
- [x] **Agent attention (`!`) & notifications:** detect when an agent waits for input/permission, show `!` badge in sidebar, send OS notification.
- [x] **Daemon / Detach (`q`):** keep terminals/agents alive in the background when quitting `paty` and reattach on reopen.
- [x] **License:** choose and add `LICENSE` file (e.g. MIT) to the public repo.

### Git, Worktrees & Reviews
- [x] **Worktrees:** detect git repos (while keeping plain multi-repo folders working), show branch, create new worktrees (`Worktree → New worktree...`).
- [x] **Review & Git:** scrollable diff panel (`D` / `Git → Diff panel`), open PR (`Git → Open PR`), yank PR link (`Git → Yank PR link`).

### AI Assistant, Issues & Voice
- [x] **Personal issues (paty exclusive):** pick/create a private GitHub repo from inside `paty` (`i` / `Issue → Personal issues`), file/comment/close/open issues from any folder.
- [x] **Ask (built-in assistant):** chat box inside `paty` (`a` / `Ask`) with project selector (`Tab`) and strict personal-issues repo guardrail.
- [x] **Speech-to-Text (dictation):** local `parakeet-unified-en-0.6b-Q8_0.gguf` model via `cpal` + `transcribe-cpp` (`v` in sidebar, `Ctrl+V` in Ask, `Voice → Dictate`).
- [x] **Agent & Skills:** switch default agent (`Agent → Switch default agent...`), launch agent in terminal, search local skills (`S` / `Agent → Search skills...`).

### Later / Optional (from lune)
- [x] **Browser:** open URL via `terminal-browser` when on PATH (`o` / `Browser`), with fallback screen (`o` OS browser, `y` copy URL, `r` retry).
- [ ] **Machine:** watch/connect to remote machines over SSH.
- [x] **Ship:** PR & CI workflows (`Ship → PR (agent)`, `Ship → Fix failing checks`, `Ship → Merge PR (squash)`).
- [x] **Log:** in-app event log (`L` / `Log → Open`, `y` yank, `c` clear, persisted to `~/.config/paty/paty.log`) and dismiss notices.

## Rules for code in this repo

- Few comments. Comment only to explain a non-obvious "why".
- No AI attribution in commits or pull requests.
- README is always in English.
- Keep each step small enough for the user to read in full.
