mod ai_stats;
mod app;
mod ask;
mod browser;
mod copy_mode;
mod daemon;
mod git;
mod input;
mod issues;
mod log;
mod metrics;
mod orphan_agents;
mod palette;
mod restore;
mod skills;
mod store;
mod links;
mod tags;
mod term;
mod toast;
mod translate;
mod ui;
mod voice;

use std::env;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use app::{App, Focus};
use crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, KeyboardEnhancementFlags, MouseButton,
    MouseEventKind, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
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
        if daemon::DaemonClient::stop_if_running(false)? {
            println!("paty daemon stopped");
        } else {
            println!("paty daemon is not running");
        }
        return Ok(());
    }

    if args.first().map(String::as_str) == Some("restart") {
        daemon::DaemonClient::stop_if_running(true)?;
        let restored = daemon::DaemonClient::connect_or_spawn()?.list().unwrap_or_default().len();
        println!("paty daemon restarted with {restored} terminals");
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

    if args.first().map(String::as_str) == Some("transcribe") {
        let Some(file) = args.get(1) else {
            eprintln!("usage: paty transcribe <pcm16-16khz-mono-file>");
            std::process::exit(2);
        };
        match voice::transcribe_pcm16_file(std::path::Path::new(file)) {
            Ok(text) => println!("{text}"),
            Err(err) => {
                eprintln!("{err}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }

    if args.first().map(String::as_str) == Some("list") {
        let projects = store::load();
        let sessions = daemon::DaemonClient::connect_or_spawn()
            .ok()
            .and_then(|mut c| c.list())
            .unwrap_or_default();
        for p in &projects {
            println!("project: {} ({})", p.name, p.path.display());
            for s in sessions.iter().filter(|s| s.path == p.path) {
                let state = if s.sleeping {
                    "asleep"
                } else if s.needs_attention {
                    "attention"
                } else if s.busy {
                    "busy"
                } else {
                    "idle"
                };
                println!("  terminal #{}: {} [{}]", s.id, s.title, state);
            }
        }
        return Ok(());
    }

    if args.first().map(String::as_str) == Some("open") {
        let rest = &args[1..];
        let mut dir_arg: Option<String> = None;
        let mut title_arg: Option<String> = None;
        let mut cmd_parts: Vec<String> = Vec::new();
        let mut i = 0;
        while i < rest.len() {
            if rest[i] == "--" {
                cmd_parts.extend(rest[i + 1..].iter().cloned());
                break;
            } else if rest[i] == "--title" && i + 1 < rest.len() {
                title_arg = Some(rest[i + 1].clone());
                i += 2;
            } else if dir_arg.is_none() {
                dir_arg = Some(rest[i].clone());
                i += 1;
            } else {
                cmd_parts.push(rest[i].clone());
                i += 1;
            }
        }
        let target = dir_arg.unwrap_or_else(|| ".".into());
        let mut projects = store::load();
        let idx = store::add_folder(&mut projects, &PathBuf::from(&target))?;
        let project = &projects[idx];
        let title = title_arg
            .clone()
            .unwrap_or_else(|| project.name.clone());
        let mut client = daemon::DaemonClient::connect_or_spawn()?;
        let id = client
            .new_terminal(&project.path, title.clone(), 36, 120)
            .map_err(io::Error::other)?;
        if let Some(custom) = title_arg {
            let _ = client.rename(id, custom);
        }
        if !cmd_parts.is_empty() {
            let line = format!("{}\r", cmd_parts.join(" "));
            client.input(id, line.into_bytes());
        }
        println!("opened terminal #{id} ({title}) in {}", project.path.display());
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
    let _ = execute!(io::stdout(), EnableMouseCapture, EnableBracketedPaste);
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
    let _ = execute!(io::stdout(), DisableMouseCapture, DisableBracketedPaste);
    ratatui::restore();
    result
}

fn run(terminal: &mut DefaultTerminal, app: &mut App) -> io::Result<()> {
    let mut last_graphics_panes: Vec<u32> = Vec::new();
    let mut last_browser_id: Option<u32> = None;

    loop {
        app.tick();
        terminal.draw(|frame| ui::draw(frame, app))?;
        flush_kitty_graphics(app, &mut last_graphics_panes, &mut last_browser_id);

        if app.should_quit {
            clear_kitty_graphics();
            return Ok(());
        }

        let poll_ms = if app.sessions.is_empty() && app.browsers.is_empty() {
            200
        } else {
            16
        };
        if !event::poll(Duration::from_millis(poll_ms))? {
            continue;
        }

        match event::read()? {
            Event::Key(key) => {
                if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
                    continue;
                }

                if app.dictation.is_some() {
                    handle_dictation_key(app, key);
                } else if app.confirm.is_some() {
                    match key.code {
                        KeyCode::Char('y' | 'Y') | KeyCode::Enter => {
                            if let Some(action) = app.confirm.take() {
                                app.execute_confirm(action);
                            }
                        }
                        KeyCode::Char('n' | 'N') | KeyCode::Esc => {
                            app.confirm = None;
                        }
                        _ => {}
                    }
                } else if app.copy_mode.is_some() {
                    handle_copy_mode_key(app, key);
                } else if app.palette.is_some() {
                    handle_palette_key(app, key);
                } else if app.translate.is_some() {
                    handle_translate_key(app, key);
                } else if app.brief_view.is_some() {
                    handle_brief_key(app, key);
                } else if app.browser_fallback.is_some() {
                    handle_browser_fallback_key(app, key);
                } else if app.agent_modal.is_some() {
                    handle_agent_key(app, key);
                } else if app.issue_modal.is_some() {
                    handle_issue_key(app, key);
                } else if app.log_view_scroll.is_some() {
                    handle_log_key(app, key);
                } else if app.diff_view.is_some() {
                    handle_diff_key(app, key);
                } else if let Some(query) = &mut app.keys_query {
                    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                    match key.code {
                        KeyCode::Esc => app.keys_query = None,
                        KeyCode::Char('?') if query.is_empty() => app.keys_query = None,
                        KeyCode::Backspace => {
                            query.pop();
                        }
                        KeyCode::Char(c) if !ctrl => {
                            query.push(c);
                        }
                        _ => {}
                    }
                } else if app.focus == Focus::Ask {
                    handle_ask_key(app, key);
                } else if app.focus == Focus::Browser {
                    handle_browser_key(app, key);
                } else if app.focus == Focus::Terminal {
                    handle_terminal_key(app, key);
                } else {
                    handle_sidebar_key(app, key);
                }
            }
            Event::Paste(text) => {
                if let Some(palette) = &mut app.palette {
                    if let PaletteMode::Prompt { input, .. } = &mut palette.mode {
                        let pasted: String = text.chars().filter(|c| !c.is_control()).collect();
                        let at = input.cursor.min(input.chars.len());
                        input.chars.splice(at..at, pasted.chars());
                        input.cursor = at + pasted.chars().count();
                    }
                } else if let Some(translate) = &mut app.translate {
                    if app.palette.is_none() {
                        translate
                            .input
                            .push_str(&text.replace("\r\n", "\n").replace('\r', "\n"));
                    }
                } else if app.focus == Focus::Ask
                    && app.palette.is_none()
                    && let Some(ask) = &mut app.ask_box
                {
                    ask.input.push_str(&text.replace("\r\n", "\n").replace('\r', "\n"));
                } else if app.focus == Focus::Browser
                    && app.palette.is_none()
                    && let Some(b) = app.active_browser()
                {
                    b.send_paste(text);
                } else if app.focus == Focus::Terminal
                    && app.palette.is_none()
                    && app.copy_mode.is_none()
                    && let Some(id) = app.active_terminal_id()
                {
                    app.daemon.input(id, text.into_bytes());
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

fn flush_kitty_graphics(
    app: &mut App,
    last_panes: &mut Vec<u32>,
    last_browser: &mut Option<u32>,
) {
    use std::io::Write;

    let overlay_open = app.palette.is_some()
        || app.confirm.is_some()
        || app.brief_view.is_some()
        || app.translate.is_some()
        || app.browser_fallback.is_some()
        || app.agent_modal.is_some()
        || app.issue_modal.is_some()
        || app.diff_view.is_some()
        || app.log_view_scroll.is_some()
        || app.dictation.is_some()
        || app.keys_query.is_some()
        || app.selected_home;

    let current_browser = if overlay_open {
        None
    } else {
        app.selected_browser_id
    };

    if *last_browser != current_browser {
        if let Some(prev_id) = *last_browser {
            if let Some(b) = app.browsers.iter_mut().find(|b| b.id == prev_id) {
                b.set_visible(false);
                b.displayed_gen = None;
            }
            clear_kitty_graphics();
        }
        if let Some(next_id) = current_browser
            && let Some(b) = app.browsers.iter_mut().find(|b| b.id == next_id)
        {
            b.set_visible(true);
            b.displayed_gen = None;
        }
        *last_browser = current_browser;
    }

    if let Some(bid) = current_browser
        && let Some(inner) = app.hit.browser_inner
        && let Some(b) = app.browsers.iter_mut().find(|b| b.id == bid)
        && let Some((frame_gen, seq)) = b.kitty_display_seq(inner.x, inner.y)
        && Some(frame_gen) != b.displayed_gen
    {
        let mut out = io::stdout();
        let _ = out.write_all(seq.as_bytes());
        let _ = out.flush();
        b.displayed_gen = Some(frame_gen);
    }

    let current_panes: Vec<u32> = app.hit.panes.iter().map(|(_, _, id)| *id).collect();
    if overlay_open || *last_panes != current_panes {
        if !last_panes.is_empty() {
            clear_kitty_graphics();
        }
        *last_panes = if overlay_open {
            Vec::new()
        } else {
            current_panes
        };
    }
    if overlay_open {
        return;
    }

    let mut out = io::stdout();
    let mut wrote = false;
    for &(_, inner, id) in &app.hit.panes {
        if let Some(frame) = app.frames.get_mut(&id)
            && !frame.graphics.is_empty()
        {
            let chunks = std::mem::take(&mut frame.graphics);
            let _ = write!(out, "\x1b[s");
            for chunk in chunks {
                let y = inner.y.saturating_add(chunk.row).saturating_add(1);
                let x = inner.x.saturating_add(chunk.col).saturating_add(1);
                let _ = write!(out, "\x1b[{y};{x}H");
                let _ = out.write_all(&chunk.data);
            }
            let _ = write!(out, "\x1b[u");
            wrote = true;
        }
    }
    if wrote {
        let _ = out.flush();
    }
}

fn handle_browser_key(app: &mut App, key: KeyEvent) {
    if is_cmd_k(key) {
        app.open_palette();
        return;
    }
    if is_dictate_key(key) {
        app.start_dictation(voice::DictateTarget::Terminal);
        return;
    }
    match (key.code, key.modifiers) {
        (KeyCode::Char('a' | 'h'), m) if m.contains(KeyModifiers::CONTROL) => {
            app.swap_focus();
        }
        (KeyCode::Char('q'), m) if m.contains(KeyModifiers::CONTROL) => {
            app.sidebar_visible = !app.sidebar_visible;
        }
        _ => {
            if let Some(b) = app.active_browser() {
                b.send_key(key);
            }
        }
    }
}

fn clear_kitty_graphics() {
    use std::io::Write;
    let mut out = io::stdout();
    let _ = out.write_all(b"\x1b_Ga=d,d=A\x1b\\");
    let _ = out.flush();
}

fn is_dictate_key(key: KeyEvent) -> bool {
    matches!(key.code, KeyCode::Char(' ' | '\0') | KeyCode::Null)
        && key.modifiers.contains(KeyModifiers::CONTROL)
}

fn is_revive_key(key: KeyEvent) -> bool {
    let super_shift = KeyModifiers::SUPER | KeyModifiers::SHIFT;
    matches!(key.code, KeyCode::Char('t' | 'T')) && key.modifiers.contains(super_shift)
        || (key.code == KeyCode::Char('T') && key.modifiers.contains(KeyModifiers::SUPER))
}

fn is_cmd_k(key: KeyEvent) -> bool {
    matches!(key.code, KeyCode::Char('k' | 'K')) && key.modifiers.contains(KeyModifiers::SUPER)
}

fn handle_terminal_key(app: &mut App, key: KeyEvent) {
    if is_cmd_k(key) {
        app.open_palette();
        return;
    }
    if is_revive_key(key) {
        app.revive_last_terminal();
        return;
    }
    if is_dictate_key(key) {
        app.start_dictation(voice::DictateTarget::Terminal);
        return;
    }
    match (key.code, key.modifiers) {
        (KeyCode::Char('a'), m) if m.contains(KeyModifiers::CONTROL) => {
            app.swap_focus();
        }
        (KeyCode::Char('g'), m) if m.contains(KeyModifiers::CONTROL) => {
            app.enter_copy_mode();
        }
        (KeyCode::Char('v'), m) if m.contains(KeyModifiers::ALT) => {
            app.enter_copy_mode();
        }
        (KeyCode::Char('h'), m) if m.contains(KeyModifiers::CONTROL) => {
            app.focus_pane_left();
        }
        (KeyCode::Char('l'), m) if m.contains(KeyModifiers::CONTROL) => {
            app.focus_pane_right();
        }
        (KeyCode::Char('k'), m) if m.contains(KeyModifiers::CONTROL) => {
            app.scroll_terminal_center(10);
        }
        (KeyCode::Char('j'), m) if m.contains(KeyModifiers::CONTROL) => {
            app.scroll_terminal_center(-10);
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
            app.scroll_terminal_center(10);
        }
        (KeyCode::PageDown, m) if m.contains(KeyModifiers::SHIFT) => {
            app.scroll_terminal_center(-10);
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
    if is_revive_key(key) {
        app.revive_last_terminal();
        return;
    }
    if is_dictate_key(key) {
        app.start_dictation(voice::DictateTarget::Terminal);
        return;
    }
    match (key.code, key.modifiers) {
        (KeyCode::Char('q'), m) if m.contains(KeyModifiers::CONTROL) => {
            app.sidebar_visible = !app.sidebar_visible;
        }
        (KeyCode::Char('=' | '+' | '>'), _) => {
            app.grow_sidebar();
        }
        (KeyCode::Char('-' | '<'), _) => {
            app.shrink_sidebar();
        }
        (KeyCode::Char('q'), _) => app.should_quit = true,
        (KeyCode::Char('c'), m) if m.contains(KeyModifiers::CONTROL) => app.should_quit = true,
        (KeyCode::Enter, _) => app.open_or_focus_terminal(),
        (KeyCode::Char('n'), _) => app.new_terminal_in_selected_project(),
        (KeyCode::Char('r'), _) => app.open_rename_selected(),
        (KeyCode::Char('p'), _) => app.run_command(palette::CommandId::TogglePanes),
        (KeyCode::Char('x'), _) => app.prompt_close_selected_terminal(),
        (KeyCode::Char('D'), _) => app.open_diff(),
        (KeyCode::Char('d'), m) if m.contains(KeyModifiers::SHIFT) => app.open_diff(),
        (KeyCode::Char('B'), _) => app.open_brief(true),
        (KeyCode::Char('b'), m) if m.contains(KeyModifiers::SHIFT) => app.open_brief(true),
        (KeyCode::Char('I'), _) => app.open_personal_issues(),
        (KeyCode::Char('i'), m) if m.contains(KeyModifiers::SHIFT) => app.open_personal_issues(),
        (KeyCode::Char('o'), _) => app.open_browser_prompt(),
        (KeyCode::Char('A'), _) => app.open_background_agents(),
        (KeyCode::Char('a'), m) if m.contains(KeyModifiers::SHIFT) => app.open_background_agents(),
        (KeyCode::Char('a'), m) if !m.contains(KeyModifiers::CONTROL) => app.open_ask(),
        (KeyCode::Char('v'), m) if !m.contains(KeyModifiers::CONTROL) => {
            app.start_dictation(voice::DictateTarget::Terminal);
        }
        (KeyCode::Char('d'), m) if m.contains(KeyModifiers::CONTROL) => app.select_next_by(5),
        (KeyCode::Char('u'), m) if m.contains(KeyModifiers::CONTROL) => app.select_prev_by(5),
        (KeyCode::Char('d'), m) if !m.contains(KeyModifiers::CONTROL) => {
            app.prompt_remove_selected_project();
        }
        (KeyCode::Char('u'), m) if !m.contains(KeyModifiers::CONTROL) => {
            app.undo();
        }
        (KeyCode::Char(' '), _) => app.toggle_collapse_selected(),
        (KeyCode::Char('l'), m) if m.contains(KeyModifiers::CONTROL) => {
            app.open_or_focus_terminal();
        }
        (KeyCode::Char('f'), m) if !m.contains(KeyModifiers::CONTROL) => app.open_selected_link(),
        (KeyCode::Char('F'), _) => app.open_link_prompt(),
        (KeyCode::Char('T'), _) => app.open_tag_prompt(),
        (KeyCode::Char('t'), m) if m.contains(KeyModifiers::SHIFT) => app.open_tag_prompt(),
        (KeyCode::Char('t'), _) => app.open_translate(),
        (KeyCode::Char('L'), _) => app.open_log(),
        (KeyCode::Char('l'), m) if m.contains(KeyModifiers::SHIFT) => app.open_log(),
        (KeyCode::Char('S'), _) => app.open_skills_search(),
        (KeyCode::Char('s'), m) if m.contains(KeyModifiers::SHIFT) => app.open_skills_search(),
        (KeyCode::Char('h'), _) => app.set_collapsed_selected(true),
        (KeyCode::Char('l'), _) => app.set_collapsed_selected(false),
        (KeyCode::Char('G'), _) => app.select_last(),
        (KeyCode::Char('g'), m) if m.contains(KeyModifiers::SHIFT) => app.select_last(),
        (KeyCode::Char('g'), _) => app.select_first(),
        (KeyCode::Char('?'), _) => app.keys_query = Some(String::new()),
        (KeyCode::Char('/'), m) if m.contains(KeyModifiers::SHIFT) => {
            app.keys_query = Some(String::new());
        }
        (KeyCode::Char('a'), m) if m.contains(KeyModifiers::CONTROL) => app.swap_focus(),
        (KeyCode::Char('/'), _) => app.open_find_session(),
        (KeyCode::Char('m'), _) => app.open_palette(),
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

fn handle_copy_mode_key(app: &mut App, key: KeyEvent) {
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);

    if ctrl {
        match key.code {
            KeyCode::Char('u' | 'k') => {
                app.scroll_copy_mode(12);
                return;
            }
            KeyCode::Char('d' | 'j') => {
                app.scroll_copy_mode(-12);
                return;
            }
            KeyCode::Char('b') => {
                app.scroll_copy_mode(24);
                return;
            }
            KeyCode::Char('f') => {
                app.scroll_copy_mode(-24);
                return;
            }
            _ => {}
        }
    }
    if matches!(key.code, KeyCode::Char('u')) {
        app.scroll_copy_mode(12);
        return;
    }
    if matches!(key.code, KeyCode::Char('d')) {
        app.scroll_copy_mode(-12);
        return;
    }
    if key.code == KeyCode::PageUp {
        app.scroll_copy_mode(10);
        return;
    }
    if key.code == KeyCode::PageDown {
        app.scroll_copy_mode(-10);
        return;
    }

    let at_top = app.copy_mode.as_ref().is_some_and(|cm| cm.at_top());
    let at_bottom = app.copy_mode.as_ref().is_some_and(|cm| cm.at_bottom());
    if matches!(key.code, KeyCode::Char('k') | KeyCode::Up) && at_top {
        app.scroll_copy_mode(3);
        return;
    }
    if matches!(key.code, KeyCode::Char('j') | KeyCode::Down) && at_bottom {
        app.scroll_copy_mode(-3);
        return;
    }

    let Some(cm) = &mut app.copy_mode else {
        return;
    };
    match key.code {
        KeyCode::Esc | KeyCode::Char('q') => {
            app.copy_mode = None;
        }
        KeyCode::Char('h') | KeyCode::Left => cm.move_left(),
        KeyCode::Char('l') | KeyCode::Right => cm.move_right(),
        KeyCode::Char('k') | KeyCode::Up => cm.move_up(),
        KeyCode::Char('j') | KeyCode::Down => cm.move_down(),
        KeyCode::Char('W') => cm.move_word_next(true),
        KeyCode::Char('w') => cm.move_word_next(shift),
        KeyCode::Char('E') => cm.move_word_end(true),
        KeyCode::Char('e') => cm.move_word_end(shift),
        KeyCode::Char('B') => cm.move_word_prev(true),
        KeyCode::Char('b') => cm.move_word_prev(shift),
        KeyCode::Char('0') | KeyCode::Home => cm.move_line_start(),
        KeyCode::Char('^') => cm.move_first_non_blank(),
        KeyCode::Char('$') | KeyCode::End => cm.move_line_end(),
        KeyCode::Char('G') => cm.move_bottom(),
        KeyCode::Char('g') => {
            if shift {
                cm.move_bottom();
            } else {
                cm.move_top();
            }
        }
        KeyCode::Char('V') => cm.toggle_visual_line(),
        KeyCode::Char('v') => {
            if shift {
                cm.toggle_visual_line();
            } else {
                cm.toggle_visual_char();
            }
        }
        KeyCode::Char('s') => {
            let text = cm.selected_text();
            app.copy_mode = None;
            if app.speaker.is_speaking() {
                app.stop_reading();
            } else {
                match app.speaker.speak(&text) {
                    Ok(()) => app.notify_info("reading selection..."),
                    Err(e) => app.notify_warn(e),
                }
            }
        }
        KeyCode::Char('o') => {
            let term_id = cm.term_id;
            let url = cm.url_under_cursor();
            let col = cm.col as u16;
            let row = cm.row as u16;
            if let Some(url) = url {
                app.open_url(&url);
            } else if let Some(id) = term_id {
                app.copy_mode = None;
                app.daemon.mouse(id, 0, col, row, true);
                app.daemon.mouse(id, 0, col, row, false);
                app.notify_info(format!("clicked ({col}, {row})"));
            }
        }
        KeyCode::Char('y') | KeyCode::Enter => {
            let res = cm.yank();
            app.copy_mode = None;
            match res {
                Ok(n) => app.notify_info(format!("yanked {n} chars to clipboard")),
                Err(e) => app.notify_warn(e),
            }
        }
        _ => {}
    }
}

fn handle_translate_key(app: &mut App, key: KeyEvent) {
    let Some(translate) = &mut app.translate else {
        return;
    };
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let newline = key.modifiers.intersects(KeyModifiers::SHIFT | KeyModifiers::ALT);
    match key.code {
        KeyCode::Esc => app.translate = None,
        KeyCode::Enter if newline => translate.input.push('\n'),
        KeyCode::Enter if translate.input.trim().is_empty() => app.copy_selected_translation(),
        KeyCode::Enter => translate.submit(),
        KeyCode::Tab => translate.cycle_direction(),
        KeyCode::Up => translate.select_newer(),
        KeyCode::Down => translate.select_older(),
        KeyCode::Char('p' | 'k') if ctrl => translate.scroll_by(-2),
        KeyCode::Char('n' | 'j') if ctrl => translate.scroll_by(2),
        KeyCode::PageUp => translate.scroll_by(-12),
        KeyCode::PageDown => translate.scroll_by(12),
        KeyCode::Char('y') if ctrl => app.copy_selected_translation(),
        KeyCode::Char('d') if ctrl => translate.delete_selected(),
        KeyCode::Char('u') if ctrl => translate.input.clear(),
        KeyCode::Backspace => {
            translate.input.pop();
        }
        KeyCode::Char(c) if !ctrl => translate.input.push(c),
        _ => {}
    }
}

fn handle_brief_key(app: &mut App, key: KeyEvent) {
    let Some(brief) = &mut app.brief_view else {
        return;
    };
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    match key.code {
        KeyCode::Esc | KeyCode::Char('q' | 'B') => app.brief_view = None,
        KeyCode::Down | KeyCode::Char('j') => brief.scroll = brief.scroll.saturating_add(1),
        KeyCode::Char('n') if ctrl => brief.scroll = brief.scroll.saturating_add(2),
        KeyCode::Up | KeyCode::Char('k') => brief.scroll = brief.scroll.saturating_sub(1),
        KeyCode::Char('p') if ctrl => brief.scroll = brief.scroll.saturating_sub(2),
        KeyCode::PageDown => brief.scroll = brief.scroll.saturating_add(12),
        KeyCode::PageUp => brief.scroll = brief.scroll.saturating_sub(12),
        KeyCode::Char('g') => brief.scroll = 0,
        KeyCode::Char('s') => app.read_aloud_current(),
        KeyCode::Char('y') => {
            let text = brief.text.clone();
            if !text.is_empty() {
                match copy_mode::CopyMode::copy_text(&text) {
                    Ok(n) => app.notify_info(format!("copied brief ({n} chars)")),
                    Err(e) => app.notify_warn(e),
                }
            }
        }
        _ => {}
    }
}

fn handle_browser_fallback_key(app: &mut App, key: KeyEvent) {
    let Some(url) = app.browser_fallback.clone() else {
        return;
    };
    match key.code {
        KeyCode::Esc | KeyCode::Char('q') => app.browser_fallback = None,
        KeyCode::Char('i') => {
            app.install_terminal_browser_and_open(&url);
        }
        KeyCode::Char('o') | KeyCode::Enter => {
            app.browser_fallback = None;
            app.open_url(&url);
        }
        KeyCode::Char('y') => {
            app.browser_fallback = None;
            match copy_mode::CopyMode::copy_text(&url) {
                Ok(_) => app.notify_info(format!("copied {url}")),
                Err(e) => app.notify_warn(e),
            }
        }
        KeyCode::Char('r') => {
            app.launch_browser_url(&url);
        }
        _ => {}
    }
}

fn handle_agent_key(app: &mut App, key: KeyEvent) {
    use app::AgentModal;

    let Some(modal) = app.agent_modal.take() else {
        return;
    };
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);

    match modal {
        AgentModal::Skills {
            items,
            mut query,
            mut selected,
        } => {
            let filter_indices = |q: &str| -> Vec<usize> {
                let low = q.trim().to_ascii_lowercase();
                items
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| {
                        if low.is_empty() {
                            return true;
                        }
                        let hay = format!("{} {}", s.name, s.description).to_ascii_lowercase();
                        low.split_whitespace().all(|w| hay.contains(w))
                    })
                    .map(|(i, _)| i)
                    .collect()
            };
            let matches = filter_indices(&query);
            let total = matches.len();
            match key.code {
                KeyCode::Esc => return,
                KeyCode::Down => {
                    if total > 0 {
                        selected = (selected + 1) % total;
                    }
                    app.agent_modal = Some(AgentModal::Skills {
                        items,
                        query,
                        selected,
                    });
                }
                KeyCode::Char('n' | 'j') if ctrl => {
                    if total > 0 {
                        selected = (selected + 1) % total;
                    }
                    app.agent_modal = Some(AgentModal::Skills {
                        items,
                        query,
                        selected,
                    });
                }
                KeyCode::Up => {
                    if total > 0 {
                        selected = (selected + total - 1) % total;
                    }
                    app.agent_modal = Some(AgentModal::Skills {
                        items,
                        query,
                        selected,
                    });
                }
                KeyCode::Char('p' | 'k') if ctrl => {
                    if total > 0 {
                        selected = (selected + total - 1) % total;
                    }
                    app.agent_modal = Some(AgentModal::Skills {
                        items,
                        query,
                        selected,
                    });
                }
                KeyCode::Backspace => {
                    query.pop();
                    let new_total = filter_indices(&query).len();
                    selected = selected.min(new_total.saturating_sub(1));
                    app.agent_modal = Some(AgentModal::Skills {
                        items,
                        query,
                        selected,
                    });
                }
                KeyCode::Char(c) if !ctrl => {
                    query.push(c);
                    selected = 0;
                    app.agent_modal = Some(AgentModal::Skills {
                        items,
                        query,
                        selected,
                    });
                }
                KeyCode::Enter => {
                    if let Some(&orig) = matches.get(selected)
                        && let Some(skill) = items.get(orig)
                    {
                        let name = skill.name.clone();
                        app.insert_skill_invocation(&name);
                    }
                }
                _ => {
                    app.agent_modal = Some(AgentModal::Skills {
                        items,
                        query,
                        selected,
                    });
                }
            }
        }
        AgentModal::SwitchAgent {
            agents,
            current,
            mut selected,
        } => {
            let total = agents.len();
            match key.code {
                KeyCode::Esc | KeyCode::Char('q') => return,
                KeyCode::Down | KeyCode::Char('j') => {
                    if total > 0 {
                        selected = (selected + 1) % total;
                    }
                    app.agent_modal = Some(AgentModal::SwitchAgent {
                        agents,
                        current,
                        selected,
                    });
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    if total > 0 {
                        selected = (selected + total - 1) % total;
                    }
                    app.agent_modal = Some(AgentModal::SwitchAgent {
                        agents,
                        current,
                        selected,
                    });
                }
                KeyCode::Enter => {
                    if let Some(agent) = agents.get(selected) {
                        match skills::save_default_agent(agent.command) {
                            Ok(()) => {
                                app.notify_info(format!("default agent set to {}", agent.command));
                            }
                            Err(e) => app.notify_warn(e),
                        }
                    }
                }
                _ => {
                    app.agent_modal = Some(AgentModal::SwitchAgent {
                        agents,
                        current,
                        selected,
                    });
                }
            }
        }
        AgentModal::BackgroundAgents {
            items,
            mut outside_only,
            mut selected,
        } => {
            let visible_indices: Vec<usize> = items
                .iter()
                .enumerate()
                .filter(|(_, a)| !outside_only || !a.inside_paty)
                .map(|(i, _)| i)
                .collect();
            let total = visible_indices.len();
            let shift = key.modifiers.contains(KeyModifiers::SHIFT);
            match key.code {
                KeyCode::Esc | KeyCode::Char('q') => return,
                KeyCode::Tab => {
                    outside_only = !outside_only;
                    selected = 0;
                    app.agent_modal = Some(AgentModal::BackgroundAgents {
                        items,
                        outside_only,
                        selected,
                    });
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if total > 0 {
                        selected = (selected + 1) % total;
                    }
                    app.agent_modal = Some(AgentModal::BackgroundAgents {
                        items,
                        outside_only,
                        selected,
                    });
                }
                KeyCode::Up | KeyCode::Char('k') if !shift => {
                    if total > 0 {
                        selected = (selected + total - 1) % total;
                    }
                    app.agent_modal = Some(AgentModal::BackgroundAgents {
                        items,
                        outside_only,
                        selected,
                    });
                }
                KeyCode::Char('r') => {
                    app.agent_modal = Some(AgentModal::BackgroundAgents {
                        items: orphan_agents::scan_all_agents(),
                        outside_only,
                        selected: 0,
                    });
                }
                KeyCode::Char('x') => {
                    if let Some(&orig) = visible_indices.get(selected)
                        && let Some(target) = items.get(orig)
                    {
                        app.confirm = Some(app::ConfirmAction::KillAgent {
                            pid: target.pid,
                            name: target.name.clone(),
                            ram: orphan_agents::format_ram(target.ram_mb),
                            force: false,
                            outside_only,
                        });
                    }
                    app.agent_modal = Some(AgentModal::BackgroundAgents {
                        items,
                        outside_only,
                        selected,
                    });
                }
                KeyCode::Char('K') | KeyCode::Char('k') if shift => {
                    if let Some(&orig) = visible_indices.get(selected)
                        && let Some(target) = items.get(orig)
                    {
                        app.confirm = Some(app::ConfirmAction::KillAgent {
                            pid: target.pid,
                            name: target.name.clone(),
                            ram: orphan_agents::format_ram(target.ram_mb),
                            force: true,
                            outside_only,
                        });
                    }
                    app.agent_modal = Some(AgentModal::BackgroundAgents {
                        items,
                        outside_only,
                        selected,
                    });
                }
                _ => {
                    app.agent_modal = Some(AgentModal::BackgroundAgents {
                        items,
                        outside_only,
                        selected,
                    });
                }
            }
        }
    }
}

fn handle_log_key(app: &mut App, key: KeyEvent) {
    let Some(scroll) = &mut app.log_view_scroll else {
        return;
    };
    let max = app.log.entries.len().saturating_sub(1) as u16;
    match key.code {
        KeyCode::Esc | KeyCode::Char('q' | 'L') => app.log_view_scroll = None,
        KeyCode::Down | KeyCode::Char('j') => *scroll = (*scroll + 1).min(max),
        KeyCode::Up | KeyCode::Char('k') => *scroll = scroll.saturating_sub(1),
        KeyCode::Char('n') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            *scroll = (*scroll + 1).min(max);
        }
        KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            *scroll = scroll.saturating_sub(1);
        }
        KeyCode::Char('g') => *scroll = 0,
        KeyCode::Char('G') => *scroll = max,
        KeyCode::Char('y') => match app.log.yank_all() {
            Ok(n) => app.notify_info(format!("copied {n} log entries")),
            Err(e) => app.notify_warn(e),
        },
        KeyCode::Char('c') => {
            app.log.clear();
            *scroll = 0;
        }
        _ => {}
    }
}

fn handle_dictation_key(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Esc => {
            if let Some(dict) = app.dictation.take() {
                dict.cancel();
            }
        }
        KeyCode::Enter => {
            if let Some(dict) = &mut app.dictation {
                dict.request_stop();
            }
        }
        _ => {}
    }
}

fn handle_ask_key(app: &mut App, key: KeyEvent) {
    if is_cmd_k(key) {
        app.open_palette();
        return;
    }
    if is_dictate_key(key) {
        app.start_dictation(voice::DictateTarget::Ask);
        return;
    }
    match (key.code, key.modifiers) {
        (KeyCode::Esc, _) => {
            app.sidebar_visible = true;
            app.focus = Focus::Sidebar;
        }
        (KeyCode::Char('a' | 'h'), m) if m.contains(KeyModifiers::CONTROL) => {
            app.sidebar_visible = true;
            app.focus = Focus::Sidebar;
        }
        (KeyCode::Char('q'), m) if m.contains(KeyModifiers::CONTROL) => {
            app.sidebar_visible = !app.sidebar_visible;
        }
        (KeyCode::Char('c'), m) if m.contains(KeyModifiers::CONTROL) => {
            if let Some(ask) = &mut app.ask_box {
                ask.cancel_pending();
            }
        }
        (KeyCode::Char('g'), m) if m.contains(KeyModifiers::CONTROL) => {
            app.enter_ask_copy_mode();
        }
        (KeyCode::Char('v'), m) if m.contains(KeyModifiers::ALT) => {
            app.enter_ask_copy_mode();
        }
        (KeyCode::Char('y'), m) if m.contains(KeyModifiers::CONTROL) => {
            app.yank_last_ask_reply();
        }
        (KeyCode::Char('r'), m) if m.contains(KeyModifiers::CONTROL) => {
            app.read_aloud_current();
        }
        (KeyCode::Char('l'), m) if m.contains(KeyModifiers::CONTROL) => {
            if let Some(ask) = &mut app.ask_box {
                ask.clear_history();
            }
        }
        (KeyCode::Char('v'), m) if m.contains(KeyModifiers::CONTROL) => {
            app.start_dictation(voice::DictateTarget::Ask);
        }
        (KeyCode::Up, _) => {
            if let Some(ask) = &mut app.ask_box {
                ask.scroll_up(2);
            }
        }
        (KeyCode::Char('p' | 'k'), m) if m.contains(KeyModifiers::CONTROL) => {
            if let Some(ask) = &mut app.ask_box {
                ask.scroll_up(2);
            }
        }
        (KeyCode::Down, _) => {
            if let Some(ask) = &mut app.ask_box {
                ask.scroll_down(2);
            }
        }
        (KeyCode::Char('n' | 'j'), m) if m.contains(KeyModifiers::CONTROL) => {
            if let Some(ask) = &mut app.ask_box {
                ask.scroll_down(2);
            }
        }
        (KeyCode::Enter, m)
            if m.contains(KeyModifiers::SHIFT)
                || m.contains(KeyModifiers::ALT)
                || m.contains(KeyModifiers::CONTROL) =>
        {
            if let Some(ask) = &mut app.ask_box {
                ask.input.push('\n');
            }
        }
        (KeyCode::Enter, _) => app.submit_ask(),
        (KeyCode::Backspace, m) if m.contains(KeyModifiers::SUPER) => {
            if let Some(ask) = &mut app.ask_box {
                if let Some(pos) = ask.input.rfind('\n') {
                    ask.input.truncate(pos + 1);
                } else {
                    ask.input.clear();
                }
            }
        }
        (KeyCode::Backspace, m) if m.contains(KeyModifiers::ALT) => {
            if let Some(ask) = &mut app.ask_box {
                while ask.input.ends_with(' ') {
                    ask.input.pop();
                }
                while let Some(c) = ask.input.chars().last() {
                    if c == ' ' || c == '\n' {
                        break;
                    }
                    ask.input.pop();
                }
            }
        }
        (KeyCode::Backspace, _) => {
            if let Some(ask) = &mut app.ask_box {
                ask.input.pop();
            }
        }
        (KeyCode::Char(c), m) if !m.contains(KeyModifiers::CONTROL) => {
            if let Some(ask) = &mut app.ask_box {
                ask.input.push(c);
            }
        }
        _ => {}
    }
}

fn handle_issue_key(app: &mut App, key: KeyEvent) {
    use app::IssueModal;
    use toast::Toast;

    let Some(modal) = app.issue_modal.take() else {
        return;
    };

    match modal {
        IssueModal::PickRepo {
            repos,
            mut query,
            mut selected,
        } => {
            let filter_indices = |q: &str| -> Vec<usize> {
                let low = q.trim().to_ascii_lowercase();
                repos
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| {
                        low.is_empty()
                            || low
                                .split_whitespace()
                                .all(|w| r.name_with_owner.to_ascii_lowercase().contains(w))
                    })
                    .map(|(i, _)| i)
                    .collect()
            };
            let matches = filter_indices(&query);
            let total = matches.len() + 1;
            let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
            match key.code {
                KeyCode::Esc => return,
                KeyCode::Down => {
                    selected = (selected + 1) % total;
                    app.issue_modal = Some(IssueModal::PickRepo {
                        repos,
                        query,
                        selected,
                    });
                }
                KeyCode::Char('n' | 'j') if ctrl => {
                    selected = (selected + 1) % total;
                    app.issue_modal = Some(IssueModal::PickRepo {
                        repos,
                        query,
                        selected,
                    });
                }
                KeyCode::Up => {
                    selected = (selected + total - 1) % total;
                    app.issue_modal = Some(IssueModal::PickRepo {
                        repos,
                        query,
                        selected,
                    });
                }
                KeyCode::Char('p' | 'k') if ctrl => {
                    selected = (selected + total - 1) % total;
                    app.issue_modal = Some(IssueModal::PickRepo {
                        repos,
                        query,
                        selected,
                    });
                }
                KeyCode::Backspace => {
                    query.pop();
                    let new_total = filter_indices(&query).len() + 1;
                    selected = selected.min(new_total.saturating_sub(1));
                    app.issue_modal = Some(IssueModal::PickRepo {
                        repos,
                        query,
                        selected,
                    });
                }
                KeyCode::Char(c) if !ctrl => {
                    query.push(c);
                    let new_matches = filter_indices(&query);
                    selected = if new_matches.is_empty() { 0 } else { 1 };
                    app.issue_modal = Some(IssueModal::PickRepo {
                        repos,
                        query,
                        selected,
                    });
                }
                KeyCode::Enter => {
                    if selected == 0 {
                        app.issue_modal = Some(IssueModal::CreateRepo {
                            value: if query.trim().is_empty() {
                                "personal-issues".into()
                            } else {
                                query.trim().to_string()
                            },
                        });
                    } else if let Some(&orig_idx) = matches.get(selected - 1)
                        && let Some(repo) = repos.get(orig_idx)
                    {
                        let name = repo.name_with_owner.clone();
                        match issues::save_repo(&name) {
                            Ok(()) => {
                                app.toast = Some(Toast::info(format!("issues repo set: {name}")));
                                app.load_issues_list(name);
                            }
                            Err(e) => app.toast = Some(Toast::warn(e.to_string())),
                        }
                    }
                }
                _ => {
                    app.issue_modal = Some(IssueModal::PickRepo {
                        repos,
                        query,
                        selected,
                    });
                }
            }
        }
        IssueModal::CreateRepo { mut value } => match key.code {
            KeyCode::Esc => app.open_issues_repo_picker(),
            KeyCode::Enter => match issues::create_private_repo(&value) {
                Ok(repo) => {
                    app.toast = Some(Toast::info(format!("created private repo {repo}")));
                    app.load_issues_list(repo);
                }
                Err(err) => {
                    app.toast = Some(Toast::warn(err));
                    app.issue_modal = Some(IssueModal::CreateRepo { value });
                }
            },
            KeyCode::Backspace => {
                value.pop();
                app.issue_modal = Some(IssueModal::CreateRepo { value });
            }
            KeyCode::Char(c) => {
                value.push(c);
                app.issue_modal = Some(IssueModal::CreateRepo { value });
            }
            _ => app.issue_modal = Some(IssueModal::CreateRepo { value }),
        },
        IssueModal::List {
            repo,
            items,
            mut selected,
        } => match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {}
            KeyCode::Down | KeyCode::Char('j') => {
                if !items.is_empty() {
                    selected = (selected + 1) % items.len();
                }
                app.issue_modal = Some(IssueModal::List {
                    repo,
                    items,
                    selected,
                });
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if !items.is_empty() {
                    selected = (selected + items.len() - 1) % items.len();
                }
                app.issue_modal = Some(IssueModal::List {
                    repo,
                    items,
                    selected,
                });
            }
            KeyCode::Char('n') => {
                app.issue_modal = Some(IssueModal::NewIssue {
                    repo,
                    value: String::new(),
                });
            }
            KeyCode::Char('c') => {
                if let Some(item) = items.get(selected) {
                    app.issue_modal = Some(IssueModal::Comment {
                        repo,
                        number: item.number,
                        title: item.title.clone(),
                        value: String::new(),
                    });
                } else {
                    app.issue_modal = Some(IssueModal::List {
                        repo,
                        items,
                        selected,
                    });
                }
            }
            KeyCode::Char('x') => {
                if let Some(item) = items.get(selected) {
                    let num = item.number;
                    match issues::close_issue(&repo, num) {
                        Ok(()) => {
                            app.toast = Some(Toast::info(format!("closed #{num}")));
                            app.load_issues_list(repo);
                        }
                        Err(err) => {
                            app.toast = Some(Toast::warn(err));
                            app.issue_modal = Some(IssueModal::List {
                                repo,
                                items,
                                selected,
                            });
                        }
                    }
                } else {
                    app.issue_modal = Some(IssueModal::List {
                        repo,
                        items,
                        selected,
                    });
                }
            }
            KeyCode::Char('o') | KeyCode::Enter => {
                if let Some(item) = items.get(selected) {
                    let url = item.url.clone();
                    app.open_url(&url);
                }
                app.issue_modal = Some(IssueModal::List {
                    repo,
                    items,
                    selected,
                });
            }
            KeyCode::Char('s') => app.open_issues_repo_picker(),
            KeyCode::Char('r') => app.load_issues_list(repo),
            _ => {
                app.issue_modal = Some(IssueModal::List {
                    repo,
                    items,
                    selected,
                });
            }
        },
        IssueModal::NewIssue { repo, mut value } => match key.code {
            KeyCode::Esc => app.load_issues_list(repo),
            KeyCode::Enter => {
                let ctx = app.selected_project().map(|p| p.name.clone());
                match issues::create_issue(&repo, &value, ctx.as_deref()) {
                    Ok(url) => {
                        app.toast = Some(Toast::info(format!("created {url}")));
                        app.load_issues_list(repo);
                    }
                    Err(err) => {
                        app.toast = Some(Toast::warn(err));
                        app.issue_modal = Some(IssueModal::NewIssue { repo, value });
                    }
                }
            }
            KeyCode::Backspace => {
                value.pop();
                app.issue_modal = Some(IssueModal::NewIssue { repo, value });
            }
            KeyCode::Char(c) => {
                value.push(c);
                app.issue_modal = Some(IssueModal::NewIssue { repo, value });
            }
            _ => app.issue_modal = Some(IssueModal::NewIssue { repo, value }),
        },
        IssueModal::Comment {
            repo,
            number,
            title,
            mut value,
        } => match key.code {
            KeyCode::Esc => app.load_issues_list(repo),
            KeyCode::Enter => match issues::comment_issue(&repo, number, &value) {
                Ok(()) => {
                    app.toast = Some(Toast::info(format!("commented on #{number}")));
                    app.load_issues_list(repo);
                }
                Err(err) => {
                    app.toast = Some(Toast::warn(err));
                    app.issue_modal = Some(IssueModal::Comment {
                        repo,
                        number,
                        title,
                        value,
                    });
                }
            },
            KeyCode::Backspace => {
                value.pop();
                app.issue_modal = Some(IssueModal::Comment {
                    repo,
                    number,
                    title,
                    value,
                });
            }
            KeyCode::Char(c) => {
                value.push(c);
                app.issue_modal = Some(IssueModal::Comment {
                    repo,
                    number,
                    title,
                    value,
                });
            }
            _ => {
                app.issue_modal = Some(IssueModal::Comment {
                    repo,
                    number,
                    title,
                    value,
                });
            }
        },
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

    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);

    if mode_tag == 2 {
        let step = match key.code {
            KeyCode::Down => Some(1),
            KeyCode::Up => Some(-1),
            KeyCode::Char('n' | 'j') if ctrl => Some(1),
            KeyCode::Char('p' | 'k') if ctrl => Some(-1),
            _ => None,
        };
        let find_query = match app.palette.as_ref().map(|p| &p.mode) {
            Some(PaletteMode::Prompt {
                kind: palette::PromptKind::FindSession,
                input,
                ..
            }) => Some(input.text()),
            _ => None,
        };
        if let (Some(step), Some(query)) = (step, find_query) {
            let len = app.find_sessions(&query).len() as i32;
            if len > 0
                && let Some(palette) = &mut app.palette
                && let PaletteMode::Prompt { selected, .. } = &mut palette.mode
            {
                *selected = (*selected as i32 + step).rem_euclid(len) as usize;
            }
            return;
        }
        match key.code {
            KeyCode::Down => {
                if let Some(palette) = &mut app.palette
                    && let PaletteMode::Prompt {
                        kind: palette::PromptKind::AddProject,
                        input,
                        selected,
                        ..
                    } = &mut palette.mode
                {
                    let len = store::complete_folders(&input.text()).len();
                    if len > 0 {
                        *selected = (*selected + 1) % len;
                    }
                    return;
                }
            }
            KeyCode::Char('n' | 'j') if ctrl => {
                if let Some(palette) = &mut app.palette
                    && let PaletteMode::Prompt {
                        kind: palette::PromptKind::AddProject,
                        input,
                        selected,
                        ..
                    } = &mut palette.mode
                {
                    let len = store::complete_folders(&input.text()).len();
                    if len > 0 {
                        *selected = (*selected + 1) % len;
                    }
                    return;
                }
            }
            KeyCode::Up => {
                if let Some(palette) = &mut app.palette
                    && let PaletteMode::Prompt {
                        kind: palette::PromptKind::AddProject,
                        input,
                        selected,
                        ..
                    } = &mut palette.mode
                {
                    let len = store::complete_folders(&input.text()).len();
                    if len > 0 {
                        *selected = (*selected + len - 1) % len;
                    }
                    return;
                }
            }
            KeyCode::Char('p' | 'k') if ctrl => {
                if let Some(palette) = &mut app.palette
                    && let PaletteMode::Prompt {
                        kind: palette::PromptKind::AddProject,
                        input,
                        selected,
                        ..
                    } = &mut palette.mode
                {
                    let len = store::complete_folders(&input.text()).len();
                    if len > 0 {
                        *selected = (*selected + len - 1) % len;
                    }
                    return;
                }
            }
            KeyCode::Tab => {
                if let Some(palette) = &mut app.palette
                    && let PaletteMode::Prompt {
                        kind: palette::PromptKind::AddProject,
                        input,
                        selected,
                        ..
                    } = &mut palette.mode
                {
                    let matches = store::complete_folders(&input.text());
                    if let Some(dir) = matches.get(*selected) {
                        input.set_text(&format!("{}/", store::format_with_tilde(dir)));
                        *selected = 0;
                    }
                    return;
                }
            }
            _ => {}
        }

        let action = if let Some(palette) = &mut app.palette
            && let PaletteMode::Prompt {
                input, selected, ..
            } = &mut palette.mode
        {
            let before = input.text();
            let act = input.handle_key(key);
            if input.text() != before {
                *selected = 0;
            }
            act
        } else {
            return;
        };

        match action {
            input::InputAction::Submit => app.submit_prompt(),
            input::InputAction::Cancel => {
                if let Some(palette) = &mut app.palette {
                    palette.back_to_groups();
                }
            }
            input::InputAction::Continue => {}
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
        KeyCode::Char('n' | 'j') if ctrl => {
            if let Some(palette) = &mut app.palette {
                palette.move_down();
            }
        }
        KeyCode::Up => {
            if let Some(palette) = &mut app.palette {
                palette.move_up();
            }
        }
        KeyCode::Char('p' | 'k') if ctrl => {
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
        KeyCode::Char(c) if !ctrl => {
            if let Some(palette) = &mut app.palette {
                palette.query.push(c);
                palette.clamp_selection();
            }
        }
        _ => {}
    }
}
