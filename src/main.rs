mod ai_stats;
mod app;
mod daemon;
mod git;
mod metrics;
mod palette;
mod store;
mod term;
mod toast;
mod ui;

use std::env;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use app::{App, Focus};
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
    KeyModifiers, KeyboardEnhancementFlags, MouseButton, MouseEventKind,
    PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::supports_keyboard_enhancement;
use palette::{GroupKind, PaletteMode};
use ratatui::DefaultTerminal;

fn main() -> io::Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();

    if args.first().map(String::as_str) == Some("daemon") {
        return daemon::run_server();
    }

    if args.first().map(String::as_str) == Some("stop") {
        if daemon::DaemonClient::stop_if_running()? {
            println!("paty daemon stopped");
        } else {
            println!("paty daemon is not running");
        }
        return Ok(());
    }

    if args.first().map(String::as_str) == Some("statusline-hook") {
        let chain = args
            .iter()
            .position(|a| a == "--chain")
            .and_then(|i| args.get(i + 1))
            .map(String::as_str);
        return ai_stats::run_statusline_hook(chain);
    }

    if args.first().map(String::as_str) == Some("setup-claude") {
        let msg = ai_stats::setup_claude_hook()?;
        println!("{msg}");
        return Ok(());
    }

    if args.first().map(String::as_str) == Some("add") {
        let mut projects = store::load();
        let targets = if args.len() > 1 {
            &args[1..]
        } else {
            &[".".to_string()][..]
        };
        for target in targets {
            let idx = store::add_folder(&mut projects, &PathBuf::from(target))?;
            let project = &projects[idx];
            println!("added {} ({})", project.name, project.display_path());
        }
        return Ok(());
    }

    let client = daemon::DaemonClient::connect_or_spawn()?;
    let mut app = App::load(client);

    if let Some(arg) = args.first() {
        app.add_and_select(&PathBuf::from(arg))?;
    }

    let mut terminal = ratatui::init();
    let _ = execute!(io::stdout(), EnableMouseCapture);
    let enhanced_keys = supports_keyboard_enhancement().unwrap_or(false);
    if enhanced_keys {
        let flags = KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
            | KeyboardEnhancementFlags::REPORT_EVENT_TYPES;
        let _ = execute!(io::stdout(), PushKeyboardEnhancementFlags(flags));
    }

    let result = run(&mut terminal, &mut app);

    if enhanced_keys {
        let _ = execute!(io::stdout(), PopKeyboardEnhancementFlags);
    }
    let _ = execute!(io::stdout(), DisableMouseCapture);
    ratatui::restore();
    result
}

fn run(terminal: &mut DefaultTerminal, app: &mut App) -> io::Result<()> {
    loop {
        app.tick();
        terminal.draw(|frame| ui::draw(frame, app))?;

        if app.should_quit {
            return Ok(());
        }

        let poll_ms = if app.sessions.is_empty() { 200 } else { 16 };
        if !event::poll(Duration::from_millis(poll_ms))? {
            continue;
        }

        match event::read()? {
            Event::Key(key) => {
                if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
                    continue;
                }

                if app.palette.is_some() {
                    handle_palette_key(app, key);
                } else if app.diff_view.is_some() {
                    handle_diff_key(app, key);
                } else if app.show_keys {
                    if matches!(key.code, KeyCode::Esc | KeyCode::Char('?' | 'q')) {
                        app.show_keys = false;
                    }
                } else if app.focus == Focus::Terminal {
                    handle_terminal_key(app, key);
                } else {
                    handle_sidebar_key(app, key);
                }
            }
            Event::Mouse(mouse) => match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    let open_link = mouse.modifiers.contains(KeyModifiers::SUPER)
                        || mouse.modifiers.contains(KeyModifiers::CONTROL);
                    app.handle_click(mouse.column, mouse.row, open_link);
                }
                MouseEventKind::Drag(MouseButton::Left) => {
                    app.handle_mouse_drag(mouse.column, mouse.row);
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    app.handle_mouse_up(mouse.column, mouse.row);
                }
                MouseEventKind::ScrollUp => {
                    app.handle_scroll(mouse.column, mouse.row, true);
                }
                MouseEventKind::ScrollDown => {
                    app.handle_scroll(mouse.column, mouse.row, false);
                }
                _ => {}
            },
            _ => {}
        }
    }
}

fn is_cmd_k(key: KeyEvent) -> bool {
    matches!(key.code, KeyCode::Char('k' | 'K')) && key.modifiers.contains(KeyModifiers::SUPER)
}

fn handle_terminal_key(app: &mut App, key: KeyEvent) {
    if is_cmd_k(key) {
        app.open_palette();
        return;
    }
    match (key.code, key.modifiers) {
        (KeyCode::Char('a'), m) if m.contains(KeyModifiers::CONTROL) => {
            app.swap_focus();
        }
        (KeyCode::Char('h'), m) if m.contains(KeyModifiers::CONTROL) => {
            app.sidebar_visible = true;
            app.focus = Focus::Sidebar;
        }
        (KeyCode::Char('q'), m) if m.contains(KeyModifiers::CONTROL) => {
            app.sidebar_visible = !app.sidebar_visible;
        }
        (KeyCode::Char('=' | '+'), m) if m.contains(KeyModifiers::ALT) => {
            app.grow_sidebar();
        }
        (KeyCode::Char('-'), m) if m.contains(KeyModifiers::ALT) => {
            app.shrink_sidebar();
        }
        (KeyCode::PageUp, m) if m.contains(KeyModifiers::SHIFT) => {
            app.scroll_terminal(10, 0, 0);
        }
        (KeyCode::PageDown, m) if m.contains(KeyModifiers::SHIFT) => {
            app.scroll_terminal(-10, 0, 0);
        }
        _ => {
            app.send_key_to_terminal(key);
        }
    }
}

fn handle_sidebar_key(app: &mut App, key: KeyEvent) {
    if is_cmd_k(key) {
        app.open_palette();
        return;
    }
    match (key.code, key.modifiers) {
        (KeyCode::Char('q'), m) if m.contains(KeyModifiers::CONTROL) => {
            app.sidebar_visible = !app.sidebar_visible;
        }
        (KeyCode::Char('=' | '+'), m) if m.contains(KeyModifiers::ALT) => {
            app.grow_sidebar();
        }
        (KeyCode::Char('-'), m) if m.contains(KeyModifiers::ALT) => {
            app.shrink_sidebar();
        }
        (KeyCode::Char('q'), _) => app.should_quit = true,
        (KeyCode::Char('c'), m) if m.contains(KeyModifiers::CONTROL) => app.should_quit = true,
        (KeyCode::Enter, _) => app.open_or_focus_terminal(),
        (KeyCode::Char('n'), _) => app.new_terminal_in_selected_project(),
        (KeyCode::Char('x'), _) => app.close_selected_terminal(),
        (KeyCode::Char('D'), _) => app.open_diff(),
        (KeyCode::Char('d'), m) if m.contains(KeyModifiers::SHIFT) => app.open_diff(),
        (KeyCode::Char('d'), _) => app.remove_selected_project(),
        (KeyCode::Char(' '), _) => app.toggle_collapse_selected(),
        (KeyCode::Char('l'), m) if m.contains(KeyModifiers::CONTROL) => {
            app.open_or_focus_terminal();
        }
        (KeyCode::Char('h'), _) => app.set_collapsed_selected(true),
        (KeyCode::Char('l'), _) => app.set_collapsed_selected(false),
        (KeyCode::Char('G'), _) => app.select_last(),
        (KeyCode::Char('g'), m) if m.contains(KeyModifiers::SHIFT) => app.select_last(),
        (KeyCode::Char('g'), _) => app.select_first(),
        (KeyCode::Char('?'), _) => app.show_keys = true,
        (KeyCode::Char('/'), m) if m.contains(KeyModifiers::SHIFT) => app.show_keys = true,
        (KeyCode::Char('a'), m) if m.contains(KeyModifiers::CONTROL) => app.swap_focus(),
        (KeyCode::Char('m'), _) | (KeyCode::Char('/'), _) => app.open_palette(),
        (KeyCode::Char('k'), m) if m.contains(KeyModifiers::CONTROL) => app.open_palette(),
        (KeyCode::Char('J'), _) => app.move_down(),
        (KeyCode::Char('j'), m) if m.contains(KeyModifiers::SHIFT) => app.move_down(),
        (KeyCode::Char('K'), _) => app.move_up(),
        (KeyCode::Char('k'), m) if m.contains(KeyModifiers::SHIFT) => app.move_up(),
        (KeyCode::Down, m) if m.contains(KeyModifiers::SHIFT) => app.move_down(),
        (KeyCode::Up, m) if m.contains(KeyModifiers::SHIFT) => app.move_up(),
        (KeyCode::Down, _) | (KeyCode::Char('j'), _) => app.select_next(),
        (KeyCode::Up, _) | (KeyCode::Char('k'), _) => app.select_prev(),
        _ => {}
    }
}

fn handle_diff_key(app: &mut App, key: KeyEvent) {
    let Some(diff) = &mut app.diff_view else {
        return;
    };
    let max = diff.max_scroll();
    match key.code {
        KeyCode::Esc | KeyCode::Char('q' | 'D') => app.diff_view = None,
        KeyCode::Tab => diff.focus_files = !diff.focus_files,
        KeyCode::Char('h') | KeyCode::Left => diff.focus_files = true,
        KeyCode::Char('l') | KeyCode::Right | KeyCode::Enter => diff.focus_files = false,
        KeyCode::Down | KeyCode::Char('j') => {
            if diff.focus_files {
                diff.next_file();
            } else {
                diff.scroll = (diff.scroll + 1).min(max);
            }
        }
        KeyCode::Up | KeyCode::Char('k') => {
            if diff.focus_files {
                diff.prev_file();
            } else {
                diff.scroll = diff.scroll.saturating_sub(1);
            }
        }
        KeyCode::PageDown => diff.scroll = (diff.scroll + 15).min(max),
        KeyCode::PageUp => diff.scroll = diff.scroll.saturating_sub(15),
        KeyCode::Char('g') => diff.scroll = 0,
        KeyCode::Char('G') => diff.scroll = max,
        _ => {}
    }
}

fn handle_palette_key(app: &mut App, key: KeyEvent) {
    if is_cmd_k(key)
        || (key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL))
    {
        app.palette = None;
        return;
    }

    let mode_tag = match app.palette.as_ref().map(|p| &p.mode) {
        Some(PaletteMode::Groups) => 0,
        Some(PaletteMode::SubMenu { .. }) => 1,
        Some(PaletteMode::Prompt { .. }) => 2,
        None => return,
    };

    if mode_tag == 2 {
        match key.code {
            KeyCode::Esc => {
                if let Some(palette) = &mut app.palette {
                    palette.back_to_groups();
                }
            }
            KeyCode::Enter => app.submit_prompt(),
            KeyCode::Backspace => {
                if let Some(palette) = &mut app.palette
                    && let PaletteMode::Prompt { value, .. } = &mut palette.mode
                {
                    value.pop();
                }
            }
            KeyCode::Char(c) => {
                if let Some(palette) = &mut app.palette
                    && let PaletteMode::Prompt { value, .. } = &mut palette.mode
                {
                    value.push(c);
                }
            }
            _ => {}
        }
        return;
    }

    match key.code {
        KeyCode::Esc => {
            if mode_tag == 1 {
                if let Some(palette) = &mut app.palette {
                    palette.back_to_groups();
                }
            } else {
                app.palette = None;
            }
        }
        KeyCode::Down => {
            if let Some(palette) = &mut app.palette {
                palette.move_down();
            }
        }
        KeyCode::Up => {
            if let Some(palette) = &mut app.palette {
                palette.move_up();
            }
        }
        KeyCode::Enter => {
            if mode_tag == 0 {
                let picked = app.palette.as_ref().and_then(|p| {
                    p.filtered_groups()
                        .get(p.selected)
                        .map(|(idx, g)| (*idx, &g.kind))
                });
                match picked {
                    Some((group_index, GroupKind::SubMenu(_))) => {
                        if let Some(palette) = &mut app.palette {
                            palette.enter_submenu(group_index);
                        }
                    }
                    Some((_, GroupKind::Direct { id, .. })) => {
                        app.run_command(*id);
                    }
                    None => {}
                }
            } else if let Some(PaletteMode::SubMenu { group_index }) =
                app.palette.as_ref().map(|p| &p.mode)
            {
                let group_index = *group_index;
                let cmd = app.palette.as_ref().and_then(|p| {
                    p.filtered_subcommands(group_index)
                        .get(p.selected)
                        .map(|c| c.id)
                });
                if let Some(id) = cmd {
                    app.run_command(id);
                }
            }
        }
        KeyCode::Backspace => {
            if let Some(palette) = &mut app.palette {
                palette.query.pop();
                palette.clamp_selection();
            }
        }
        KeyCode::Char(c) => {
            if let Some(palette) = &mut app.palette {
                palette.query.push(c);
                palette.clamp_selection();
            }
        }
        _ => {}
    }
}
