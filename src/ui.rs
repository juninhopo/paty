use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Wrap};

use crate::app::{App, Focus, SidebarRow};
use crate::daemon::SessionSummary;
use crate::palette::{GROUPS, GroupKind, Palette, PaletteMode};
use crate::tags;
use crate::term;
use crate::toast::{Toast, ToastLevel};

const ACCENT: Color = Color::Rgb(166, 138, 224);
const BORDER_DIM: Color = Color::Rgb(90, 90, 114);
const TEXT_DIM: Color = Color::Rgb(130, 130, 150);
const SELECT_BG: Color = Color::Rgb(42, 40, 58);
const TAB_FG: Color = Color::Rgb(24, 24, 32);
const WARN_COLOR: Color = Color::Rgb(224, 175, 104);
const OK_COLOR: Color = Color::Rgb(158, 224, 158);
const CYAN: Color = Color::Rgb(125, 207, 255);

const ICON_HOST: &str = "\u{f108}";
const ICON_TERM: &str = "\u{f120}";
const PILL_LEFT: &str = "\u{e0b6}";
const PILL_RIGHT: &str = "\u{e0b4}";

pub fn draw(frame: &mut Frame, app: &mut App) {
    let [body, status] =
        Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(frame.area());

    app.hit.rows.clear();
    app.hit.links.clear();
    app.hit.panes.clear();
    app.hit.browser_inner = None;
    app.hit.ask_history = None;

    let main_area = if app.sidebar_visible {
        let width = app.sidebar_width.min(body.width.saturating_sub(20));
        let [sidebar, main] =
            Layout::horizontal([Constraint::Length(width), Constraint::Fill(1)]).areas(body);
        app.hit.sidebar_area = sidebar;
        draw_sidebar(frame, sidebar, app);
        main
    } else {
        app.hit.sidebar_area = Rect::default();
        body
    };

    app.hit.main_area = main_area;
    draw_main(frame, main_area, app);
    draw_status_bar(frame, status, app);

    if let Some(toast) = &app.toast {
        draw_toast(frame, frame.area(), toast);
    }

    if let Some(dict) = &app.dictation {
        draw_dictation(frame, frame.area(), dict);
    } else if let Some(action) = &app.confirm {
        draw_confirm(frame, frame.area(), action);
    } else if let Some(palette) = &app.palette {
        draw_palette(frame, frame.area(), app, palette);
    } else if let Some(translate) = &mut app.translate {
        draw_translate(frame, frame.area(), translate);
    } else if let Some(brief) = &app.brief_view {
        draw_brief(frame, frame.area(), brief);
    } else if let Some(url) = &app.browser_fallback {
        draw_browser_fallback(frame, frame.area(), url);
    } else if let Some(agent) = &app.agent_modal {
        draw_agent_modal(frame, frame.area(), agent);
    } else if let Some(modal) = &app.issue_modal {
        draw_issues_modal(frame, frame.area(), modal);
    } else if let Some(scroll) = app.log_view_scroll {
        draw_log(frame, frame.area(), &app.log, scroll);
    } else if let Some(diff) = &app.diff_view {
        draw_diff(frame, frame.area(), diff);
    } else if let Some(query) = &app.keys_query {
        draw_keys(frame, frame.area(), query);
    }
}

fn draw_sidebar(frame: &mut Frame, area: Rect, app: &mut App) {
    let border_color = if app.focus == Focus::Sidebar {
        ACCENT
    } else {
        BORDER_DIM
    };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(border_color));

    let inner = block.inner(area);
    frame.render_widget(block, area);

    let [header, list, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
    ])
    .areas(inner);

    let count_label = if app.projects.len() == 1 {
        "  1 project".to_string()
    } else {
        format!("  {} projects", app.projects.len())
    };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(" ☾ ", Style::new().fg(ACCENT)),
            Span::styled(
                "paty",
                Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
            ),
            Span::styled(count_label, Style::new().fg(TEXT_DIM)),
        ])),
        header,
    );

    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled(format!(" ▾ {ICON_HOST}  "), Style::new().fg(TEXT_DIM)),
        Span::styled(
            &app.host,
            Style::new().fg(TEXT_DIM).add_modifier(Modifier::BOLD),
        ),
    ]));
    lines.push(Line::from(""));

    let row_width = list.width as usize;

    if app.projects.is_empty() {
        lines.push(Line::from(Span::styled(
            "  No projects yet",
            Style::new().fg(TEXT_DIM),
        )));
        lines.push(Line::from(vec![
            Span::styled("  Press ", Style::new().fg(TEXT_DIM)),
            Span::styled("m", Style::new().fg(ACCENT)),
            Span::styled(" or run ", Style::new().fg(TEXT_DIM)),
            Span::styled("paty .", Style::new().fg(ACCENT)),
        ]));
    }

    let mut raw_rows: Vec<(u16, u16, SidebarRow)> = Vec::new();
    let mut selected_span: Option<(u16, u16)> = None;
    let current = app.current_row();

    for (idx, project) in app.projects.iter().enumerate() {
        let home_row = SidebarRow::ProjectHome(idx);
        let proj_row = SidebarRow::Project(idx);
        let home_selected = current == Some(home_row);
        let proj_selected = current == Some(proj_row);
        let color = project.color();
        let display_path = project.display_path();
        let proj_sessions = app.sessions_for_project(&project.path);
        let proj_browsers = app.browsers_for_project(&project.path);
        let has_children = !proj_sessions.is_empty() || !proj_browsers.is_empty();
        let is_collapsed = app.collapsed.contains(&project.path);
        let caret = if is_collapsed { "▸" } else { "▾" };
        let git_info = app.git.get(&project.path);
        let folder_label = match &git_info {
            Some(g) if g.dirty => format!("{} *", g.branch),
            Some(g) => g.branch.clone(),
            None => project.name.clone(),
        };
        let any_attention = proj_sessions.iter().any(|s| s.needs_attention);
        let proj_bang = if is_collapsed && any_attention {
            "! "
        } else {
            ""
        };

        let home_start = lines.len() as u16;
        if home_selected {
            let used = 4 + project.name.chars().count();
            let pad = " ".repeat(row_width.saturating_sub(used));
            lines.push(Line::from(vec![
                Span::styled("▌", Style::new().fg(color).bg(SELECT_BG)),
                Span::styled(" ● ", Style::new().fg(color).bg(SELECT_BG)),
                Span::styled(
                    format!("{}{pad}", project.name),
                    Style::new()
                        .fg(color)
                        .bg(SELECT_BG)
                        .add_modifier(Modifier::BOLD),
                ),
            ]));
        } else {
            lines.push(Line::from(vec![
                Span::styled(" ● ", Style::new().fg(color)),
                Span::styled(
                    &project.name,
                    Style::new().fg(color).add_modifier(Modifier::BOLD),
                ),
            ]));
        }
        let home_end = lines.len() as u16;
        raw_rows.push((home_start, home_end, home_row));
        if home_selected {
            selected_span = Some((home_start, home_end));
        }

        let proj_start = lines.len() as u16;

        if proj_selected {
            let folder_prefix = format!("  {caret} ");
            let used = 1
                + folder_prefix.chars().count()
                + folder_label.chars().count()
                + proj_bang.chars().count();
            let folder_pad = " ".repeat(row_width.saturating_sub(used));
            let mut spans = vec![
                Span::styled("▌", Style::new().fg(color).bg(SELECT_BG)),
                Span::styled(folder_prefix, Style::new().fg(color).bg(SELECT_BG)),
                Span::styled(
                    format!("{folder_label}{folder_pad}"),
                    Style::new().fg(Color::White).bg(SELECT_BG),
                ),
            ];
            if !proj_bang.is_empty() {
                spans.push(Span::styled(
                    proj_bang,
                    Style::new()
                        .fg(WARN_COLOR)
                        .bg(SELECT_BG)
                        .add_modifier(Modifier::BOLD),
                ));
            }
            lines.push(Line::from(spans));
        } else {
            let folder_prefix = format!("   {caret} ");
            let used = folder_prefix.chars().count()
                + folder_label.chars().count()
                + proj_bang.chars().count();
            let folder_pad = " ".repeat(row_width.saturating_sub(used));
            let mut spans = vec![
                Span::styled(folder_prefix, Style::new().fg(color)),
                Span::styled(folder_label, Style::new().fg(Color::White)),
            ];
            if !proj_bang.is_empty() {
                spans.push(Span::raw(folder_pad));
                spans.push(Span::styled(
                    proj_bang,
                    Style::new().fg(WARN_COLOR).add_modifier(Modifier::BOLD),
                ));
            }
            lines.push(Line::from(spans));
        }

        if !is_collapsed && !has_children {
            if proj_selected {
                let path_text = format!("    {ICON_TERM}  {display_path}");
                let path_pad = " ".repeat(row_width.saturating_sub(path_text.chars().count() + 1));
                lines.push(Line::from(vec![
                    Span::styled("▌", Style::new().fg(color).bg(SELECT_BG)),
                    Span::styled(
                        format!("{path_text}{path_pad}"),
                        Style::new().fg(TEXT_DIM).bg(SELECT_BG),
                    ),
                ]));
            } else {
                lines.push(Line::from(vec![
                    Span::styled(format!("     {ICON_TERM}  "), Style::new().fg(TEXT_DIM)),
                    Span::styled(display_path, Style::new().fg(TEXT_DIM)),
                ]));
            }
        }

        let proj_end = lines.len() as u16;
        raw_rows.push((proj_start, proj_end, proj_row));
        if proj_selected {
            selected_span = Some((proj_start, proj_end));
        }

        if !is_collapsed {
            let items = app.project_items(&project.path);
            let mut tag_idx = 0;
            let mut in_tag = false;
            let mut hidden = false;
            for (pos, item) in items.iter().enumerate() {
                let (row, line) = match item {
                    tags::Item::Tag { name, collapsed } => {
                        let row = SidebarRow::Tag {
                            project_idx: idx,
                            tag_idx,
                        };
                        tag_idx += 1;
                        in_tag = true;
                        hidden = *collapsed;
                        let members: Vec<&SessionSummary> = items[pos + 1..]
                            .iter()
                            .map_while(|i| match i {
                                tags::Item::Term(id) => Some(*id),
                                tags::Item::Tag { .. } => None,
                            })
                            .filter_map(|id| proj_sessions.iter().find(|s| s.id == id).copied())
                            .collect();
                        let line = tag_line(
                            name,
                            *collapsed,
                            members.len(),
                            members.iter().any(|s| s.needs_attention),
                            members.iter().any(|s| s.busy),
                            row_width,
                            (current == Some(row)).then_some(color),
                        );
                        (row, line)
                    }
                    tags::Item::Term(_) if hidden => continue,
                    tags::Item::Term(id) => {
                        let Some(session) = proj_sessions.iter().find(|s| s.id == *id) else {
                            continue;
                        };
                        let row = SidebarRow::Terminal {
                            project_idx: idx,
                            term_id: session.id,
                        };
                        let line = terminal_status_line(
                            session,
                            row_width,
                            (current == Some(row)).then_some((color, SELECT_BG)),
                            if in_tag { 2 } else { 0 },
                        );
                        (row, line)
                    }
                };
                let t_start = lines.len() as u16;
                lines.push(line);
                let t_end = lines.len() as u16;
                raw_rows.push((t_start, t_end, row));
                if current == Some(row) {
                    selected_span = Some((t_start, t_end));
                }
            }
            for b in proj_browsers {
                let b_row = SidebarRow::Browser {
                    project_idx: idx,
                    browser_id: b.id,
                };
                let b_selected = current == Some(b_row);
                let b_start = lines.len() as u16;
                let bg = if b_selected { SELECT_BG } else { Color::Reset };
                let max_t = row_width.saturating_sub(9);
                let title = truncate_chars(&b.title, max_t);
                let pad = " ".repeat(row_width.saturating_sub(8 + title.chars().count()));
                let mut spans = Vec::new();
                if b_selected {
                    spans.push(Span::styled("▌", Style::new().fg(color).bg(bg)));
                    spans.push(Span::styled("    🌐 ", Style::new().fg(CYAN).bg(bg)));
                } else {
                    spans.push(Span::styled("     🌐 ", Style::new().fg(CYAN).bg(bg)));
                }
                spans.push(Span::styled(title, Style::new().fg(Color::White).bg(bg)));
                spans.push(Span::styled(pad, Style::new().bg(bg)));
                lines.push(Line::from(spans));
                let b_end = lines.len() as u16;
                raw_rows.push((b_start, b_end, b_row));
                if b_selected {
                    selected_span = Some((b_start, b_end));
                }
            }
        }

        lines.push(Line::from(""));
    }

    let total_lines = lines.len() as u16;
    let visible = list.height;
    let max_scroll = total_lines.saturating_sub(visible);
    if let Some((sel_start, sel_end)) = selected_span {
        if sel_start < app.sidebar_scroll {
            app.sidebar_scroll = sel_start;
        } else if sel_end > app.sidebar_scroll.saturating_add(visible) {
            app.sidebar_scroll = sel_end.saturating_sub(visible);
        }
    }
    app.sidebar_scroll = app.sidebar_scroll.min(max_scroll);

    for (line_start, line_end, row_kind) in raw_rows {
        if line_end <= app.sidebar_scroll {
            continue;
        }
        let vis_start = line_start.saturating_sub(app.sidebar_scroll);
        let vis_end = line_end.saturating_sub(app.sidebar_scroll);
        if vis_start >= visible {
            continue;
        }
        app.hit.rows.push((
            list.y + vis_start,
            list.y + vis_end.min(visible),
            row_kind,
        ));
    }

    frame.render_widget(Paragraph::new(lines).scroll((app.sidebar_scroll, 0)), list);

    let hints = Line::from(vec![
        Span::styled(" m", Style::new().fg(ACCENT)),
        Span::styled(" cmd · ", Style::new().fg(TEXT_DIM)),
        Span::styled("/", Style::new().fg(ACCENT)),
        Span::styled(" find · ", Style::new().fg(TEXT_DIM)),
        Span::styled("?", Style::new().fg(ACCENT)),
        Span::styled(" keys", Style::new().fg(TEXT_DIM)),
    ]);
    frame.render_widget(Paragraph::new(hints), footer);
}

fn draw_main(frame: &mut Frame, area: Rect, app: &mut App) {
    if app.selected_home {
        draw_project_home(frame, area, app);
        return;
    }

    let [tab_bar, panes_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(area);

    let (title_text, title_color, fallback_sub) = match app.selected_project() {
        Some(p) => (p.name.clone(), p.color(), p.display_path()),
        None => ("paty".into(), ACCENT, "No projects yet".into()),
    };

    let mut pill_spans = vec![
        Span::raw(" "),
        Span::styled(PILL_LEFT, Style::new().fg(title_color)),
        Span::styled(
            format!(" {title_text} "),
            Style::new()
                .bg(title_color)
                .fg(TAB_FG)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(PILL_RIGHT, Style::new().fg(title_color)),
    ];
    if app.split_panes && app.selected_browser_id.is_none() {
        pill_spans.push(Span::styled("  panes", Style::new().fg(TEXT_DIM)));
    }
    frame.render_widget(Paragraph::new(Line::from(pill_spans)), tab_bar);

    if let Some(bid) = app.selected_browser_id {
        let is_focused = app.focus == Focus::Browser;
        let border_color = if is_focused { ACCENT } else { BORDER_DIM };
        let b_title = app
            .browsers
            .iter()
            .find(|b| b.id == bid)
            .map(|b| b.title.clone())
            .unwrap_or_else(|| "Browser".into());
        let has_frame = app
            .browsers
            .iter()
            .find(|b| b.id == bid)
            .is_some_and(|b| b.latest_frame.is_some());

        let mut block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(border_color))
            .title(Line::from(vec![
                Span::styled(" 🌐 ", Style::new().fg(CYAN)),
                Span::styled(
                    format!("{b_title} "),
                    Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
                ),
            ]));
        if is_focused {
            block = block.title_top(
                Line::from(Span::styled(" Ctrl+A sidebar ", Style::new().fg(TEXT_DIM)))
                    .right_aligned(),
            );
        }
        let inner = block.inner(panes_area);
        frame.render_widget(block, panes_area);
        app.hit.browser_inner = Some(inner);
        app.default_pane_size = (inner.height, inner.width);

        if let Some(b) = app.browsers.iter_mut().find(|b| b.id == bid) {
            b.sync_size(inner.width, inner.height);
        }
        if !has_frame {
            frame.render_widget(
                Paragraph::new(Span::styled(
                    " Loading terminal-browser...",
                    Style::new().fg(TEXT_DIM),
                )),
                inner,
            );
        }
        return;
    }

    let visible_ids = app.visible_terminal_ids();
    if visible_ids.is_empty() {
        let pane_title = Line::from(vec![
            Span::styled(" ● ", Style::new().fg(title_color)),
            Span::styled(
                format!("{fallback_sub} "),
                Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
            ),
        ]);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(BORDER_DIM))
            .title(pane_title);
        let inner = block.inner(panes_area);
        frame.render_widget(block, panes_area);
        app.default_pane_size = (inner.height, inner.width);

        let hint = Line::from(vec![
            Span::styled(" Press ", Style::new().fg(TEXT_DIM)),
            Span::styled(
                "Enter",
                Style::new().fg(ACCENT).add_modifier(Modifier::BOLD),
            ),
            Span::styled(" to open a terminal in this folder", Style::new().fg(TEXT_DIM)),
        ]);
        frame.render_widget(Paragraph::new(hint), inner);
        return;
    }

    let constraints: Vec<Constraint> = visible_ids
        .iter()
        .map(|_| Constraint::Ratio(1, visible_ids.len() as u32))
        .collect();
    let rects = Layout::horizontal(constraints).split(panes_area);
    let active_id = app.active_terminal_id();
    let total_in_project = app
        .selected_project()
        .map(|p| app.sessions_for_project(&p.path).len())
        .unwrap_or(0);

    for (idx, &id) in visible_ids.iter().enumerate() {
        let pane_rect = rects[idx];
        let is_active = Some(id) == active_id;
        let is_focused = app.focus == Focus::Terminal && is_active;

        let subtitle = app
            .sessions
            .iter()
            .find(|s| s.id == id)
            .map(|s| {
                if !app.split_panes && total_in_project > 1 {
                    let pos = app
                        .selected_project()
                        .map(|p| {
                            app.sessions_for_project(&p.path)
                                .iter()
                                .position(|x| x.id == id)
                                .unwrap_or(0)
                                + 1
                        })
                        .unwrap_or(1);
                    format!("{} [{pos}/{total_in_project}]", s.title)
                } else {
                    s.title.clone()
                }
            })
            .unwrap_or_else(|| fallback_sub.clone());

        let is_copying = app.copy_mode.as_ref().is_some_and(|cm| cm.term_id == Some(id));
        let border_color = if is_copying {
            WARN_COLOR
        } else if is_focused {
            ACCENT
        } else {
            BORDER_DIM
        };
        let pane_title = Line::from(vec![
            Span::styled(" ● ", Style::new().fg(title_color)),
            Span::styled(
                format!("{subtitle} "),
                Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
            ),
        ]);

        let mut block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(border_color))
            .title(pane_title);

        let scroll_offset = app.frames.get(&id).map(|f| f.scroll_offset).unwrap_or(0);
        if is_copying {
            block = block.title_top(
                Line::from(Span::styled(
                    " VIM COPY (hjkl · w/E · v/V · y yank · o open/click · Esc) ",
                    Style::new().fg(WARN_COLOR).add_modifier(Modifier::BOLD),
                ))
                .right_aligned(),
            );
        } else if scroll_offset > 0 {
            block = block.title_top(
                Line::from(Span::styled(
                    format!(" ↑ {scroll_offset} lines "),
                    Style::new().fg(WARN_COLOR).add_modifier(Modifier::BOLD),
                ))
                .right_aligned(),
            );
        } else if is_focused {
            let hint = if visible_ids.len() > 1 {
                " Ctrl+H/L switch "
            } else {
                " Ctrl+A sidebar · Alt+V vim copy "
            };
            block = block.title_top(
                Line::from(Span::styled(hint, Style::new().fg(TEXT_DIM))).right_aligned(),
            );
        }

        let link = app.link_for(id).map(str::to_string);
        if let Some(url) = &link {
            let room = (pane_rect.width as usize).saturating_sub(20);
            let shown = truncate_chars(url, room);
            let label_width = shown.chars().count() as u16 + 4;
            block = block.title_bottom(Line::from(vec![
                Span::styled(" ↗ ", Style::new().fg(CYAN).add_modifier(Modifier::BOLD)),
                Span::styled(
                    format!("{shown} "),
                    Style::new().fg(CYAN).add_modifier(Modifier::UNDERLINED),
                ),
                Span::styled("click · f ", Style::new().fg(TEXT_DIM)),
            ]));
            app.hit.links.push((
                Rect::new(
                    pane_rect.x + 1,
                    pane_rect.bottom().saturating_sub(1),
                    label_width.min(pane_rect.width.saturating_sub(2)),
                    1,
                ),
                url.clone(),
            ));
        }

        let inner = block.inner(pane_rect);
        frame.render_widget(block, pane_rect);

        app.hit.panes.push((pane_rect, inner, id));
        app.sync_pane_size(id, inner.height, inner.width);

        let show_cursor =
            is_focused && !is_copying && app.palette.is_none() && app.diff_view.is_none();
        if let Some(term_frame) = app.frames.get(&id) {
            term::render_frame(term_frame, frame, inner, show_cursor);
        }
        if let Some(cm) = &app.copy_mode
            && cm.term_id == Some(id)
        {
            cm.render_overlay(frame, inner);
        }
    }
}

fn draw_project_home(frame: &mut Frame, area: Rect, app: &mut App) {
    app.sync_home_ask();

    let (proj_name, proj_path, proj_color, git_branch, term_count) = match app.selected_project() {
        Some(p) => {
            let branch = app.git.get(&p.path).map(|g| {
                if g.dirty {
                    format!("{} *", g.branch)
                } else {
                    g.branch
                }
            });
            let count = app.sessions_for_project(&p.path).len();
            (p.name.clone(), p.display_path(), p.color(), branch, count)
        }
        None => ("paty".into(), String::new(), ACCENT, None, 0),
    };

    let has_turns = app
        .ask_box
        .as_ref()
        .is_some_and(|a| !a.turns.is_empty() || a.is_busy());
    let ask_pct = if has_turns { 58 } else { 32 };
    let [top_area, ask_area] =
        Layout::vertical([Constraint::Fill(1), Constraint::Percentage(ask_pct)]).areas(area);

    let mut top_lines = vec![
        Line::from(vec![
            Span::styled(
                format!(" {proj_name}"),
                Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!("  {proj_path}"), Style::new().fg(TEXT_DIM)),
        ]),
        Line::from(""),
    ];

    if let Some(branch) = git_branch {
        top_lines.push(Line::from(vec![
            Span::styled(" branch: ", Style::new().fg(TEXT_DIM)),
            Span::styled(branch, Style::new().fg(proj_color)),
        ]));
    } else {
        top_lines.push(Line::from(Span::styled(
            " plain workspace folder (multi-repo supported)",
            Style::new().fg(TEXT_DIM),
        )));
    }
    top_lines.push(Line::from(vec![
        Span::styled(" terminals: ", Style::new().fg(TEXT_DIM)),
        Span::styled(format!("{term_count} open"), Style::new().fg(Color::White)),
        Span::styled("   (press n in sidebar to open a new one)", Style::new().fg(TEXT_DIM)),
    ]));
    if let Some(repo) = crate::issues::load_repo() {
        top_lines.push(Line::from(vec![
            Span::styled(" personal issues: ", Style::new().fg(TEXT_DIM)),
            Span::styled(repo, Style::new().fg(OK_COLOR)),
            Span::styled("   (press i in sidebar)", Style::new().fg(TEXT_DIM)),
        ]));
    }

    frame.render_widget(Paragraph::new(top_lines), top_area);

    let is_ask_copy = app.copy_mode.as_ref().is_some_and(|cm| cm.term_id.is_none());
    let ask_busy = app.ask_box.as_ref().is_some_and(|a| a.is_busy());
    let ask_border = if is_ask_copy {
        WARN_COLOR
    } else if app.focus == Focus::Ask {
        ACCENT
    } else {
        BORDER_DIM
    };
    let ask_right_title = if is_ask_copy {
        " VIM COPY (hjkl · w/E · v/V · y yank · o open · Esc) ".to_string()
    } else if ask_busy {
        format!(" ● thinking... (Ctrl+C cancel) · {proj_path} ")
    } else {
        format!(" {proj_path} ")
    };
    let ask_right_color = if ask_busy && !is_ask_copy {
        CYAN
    } else {
        WARN_COLOR
    };
    let ask_block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(ask_border))
        .title(Span::styled(
            " Ask ",
            Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
        ))
        .title_top(
            Line::from(Span::styled(ask_right_title, Style::new().fg(ask_right_color)))
                .right_aligned(),
        );
    let ask_inner = ask_block.inner(ask_area);
    frame.render_widget(ask_block, ask_area);

    let input_w = ask_inner.width.saturating_sub(4).max(1) as usize;
    let total_input_rows = app
        .ask_box
        .as_ref()
        .map(|ask| {
            let mut total = 0usize;
            for line in ask.input.split('\n') {
                total += (line.chars().count() + 2) / input_w + 1;
            }
            total.max(1) as u16
        })
        .unwrap_or(1);
    let input_rows = total_input_rows.clamp(1, 5);

    let [history_area, input_line, hint_line] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(input_rows),
        Constraint::Length(1),
    ])
    .areas(ask_inner);

    app.hit.ask_history = Some(history_area);
    if let Some(ask) = &mut app.ask_box {
        let mut lines: Vec<Line> = Vec::new();
        if ask.turns.is_empty() {
            lines.push(Line::from(Span::styled(
                format!(" Ask anything about `{proj_name}` or manage your personal issues."),
                Style::new().fg(TEXT_DIM),
            )));
        } else {
            let badge = |label: &'static str, color: Color| {
                Line::from(vec![
                    Span::raw(" "),
                    Span::styled(
                        label,
                        Style::new().fg(Color::Black).bg(color).add_modifier(Modifier::BOLD),
                    ),
                ])
            };
            for (i, turn) in ask.turns.iter().enumerate() {
                if i > 0 {
                    lines.push(Line::default());
                }
                match turn.role.as_str() {
                    "you" => {
                        lines.push(badge(" YOU ", ACCENT));
                        for tl in turn.text.lines() {
                            lines.push(Line::from(vec![
                                Span::styled(" ▌ ", Style::new().fg(ACCENT)),
                                Span::styled(tl, Style::new().fg(ACCENT)),
                            ]));
                        }
                    }
                    "error" => {
                        lines.push(Line::from(Span::styled(
                            format!(" {}", turn.text),
                            Style::new().fg(WARN_COLOR),
                        )));
                    }
                    _ => {
                        lines.push(badge(" ASK ", CYAN));
                        for tl in turn.text.lines() {
                            lines.push(Line::from(Span::styled(
                                format!(" {tl}"),
                                Style::new().fg(Color::White),
                            )));
                        }
                    }
                }
            }
        }
        if ask.is_busy() {
            lines.push(Line::from(Span::styled(
                " thinking...",
                Style::new().fg(CYAN).add_modifier(Modifier::ITALIC),
            )));
        }
        let hist_w = history_area.width.max(1) as usize;
        let wrapped_total: u16 = lines
            .iter()
            .map(|l| l.width().max(1).div_ceil(hist_w))
            .sum::<usize>() as u16;
        let max_scroll = wrapped_total.saturating_sub(history_area.height);
        ask.max_scroll = max_scroll;
        if ask.follow_bottom {
            ask.scroll = max_scroll;
        } else {
            ask.scroll = ask.scroll.min(max_scroll);
        }
        let para = Paragraph::new(lines).wrap(Wrap { trim: false });
        frame.render_widget(para.scroll((ask.scroll, 0)), history_area);

        // Snapshot rendered Ask history cells so Vim Copy Mode works directly on Ask too.
        let buf = frame.buffer_mut();
        let mut rendered = Vec::with_capacity(history_area.height as usize);
        for r in 0..history_area.height {
            let mut row_chars = Vec::with_capacity(history_area.width as usize);
            for c in 0..history_area.width {
                let sym = buf[(history_area.x + c, history_area.y + r)].symbol();
                row_chars.push(sym.chars().next().unwrap_or(' '));
            }
            rendered.push(row_chars);
        }
        app.ask_rendered = rendered;

        if let Some(cm) = &mut app.copy_mode
            && cm.term_id.is_none()
        {
            cm.lines = app.ask_rendered.clone();
            cm.render_overlay(frame, history_area);
        }

        let cursor = if app.focus == Focus::Ask { "_" } else { "" };
        let input_lines: Vec<Line> = ask
            .input
            .split('\n')
            .enumerate()
            .map(|(i, part)| {
                let prefix = if i == 0 { " > " } else { "   " };
                let is_last = i + 1 == ask.input.split('\n').count();
                let mut spans = vec![
                    Span::styled(prefix, Style::new().fg(TEXT_DIM)),
                    Span::styled(part, Style::new().fg(Color::White)),
                ];
                if is_last && !cursor.is_empty() {
                    spans.push(Span::styled(cursor, Style::new().fg(ACCENT)));
                }
                Line::from(spans)
            })
            .collect();
        let input_scroll = total_input_rows.saturating_sub(input_rows);
        frame.render_widget(
            Paragraph::new(input_lines)
                .wrap(Wrap { trim: false })
                .scroll((input_scroll, 0)),
            input_line,
        );
    }

    if let Some(secs) = app.ask_box.as_ref().and_then(|a| a.busy_secs()) {
        const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
        let millis = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let frame_char = FRAMES[(millis / 100) as usize % FRAMES.len()];
        let busy = Line::from(vec![
            Span::styled(
                format!(" {frame_char} Answering · {} ", term::format_idle_age(secs)),
                Style::new().fg(Color::Black).bg(WARN_COLOR).add_modifier(Modifier::BOLD),
            ),
            Span::styled(" Enter is blocked until it finishes · ", Style::new().fg(WARN_COLOR)),
            Span::styled("<Ctrl+C>", Style::new().fg(ACCENT)),
            Span::styled(" Cancel", Style::new().fg(TEXT_DIM)),
        ]);
        frame.render_widget(Paragraph::new(busy), hint_line);
        return;
    }

    let hints = Line::from(vec![
        Span::styled(" <ENTER>", Style::new().fg(ACCENT)),
        Span::styled(" Send · ", Style::new().fg(TEXT_DIM)),
        Span::styled("<Ctrl+N/P>", Style::new().fg(ACCENT)),
        Span::styled(" Scroll · ", Style::new().fg(TEXT_DIM)),
        Span::styled("<Ctrl+V>", Style::new().fg(ACCENT)),
        Span::styled(" Dictate · ", Style::new().fg(TEXT_DIM)),
        Span::styled("<Ctrl+G>", Style::new().fg(ACCENT)),
        Span::styled(" Vim copy · ", Style::new().fg(TEXT_DIM)),
        Span::styled("<Ctrl+Y>", Style::new().fg(ACCENT)),
        Span::styled(" Yank · ", Style::new().fg(TEXT_DIM)),
        Span::styled("<Ctrl+L>", Style::new().fg(ACCENT)),
        Span::styled(" Clear · ", Style::new().fg(TEXT_DIM)),
        Span::styled("<ESC>", Style::new().fg(ACCENT)),
        Span::styled(" Sidebar", Style::new().fg(TEXT_DIM)),
    ]);
    frame.render_widget(Paragraph::new(hints), hint_line);
}

fn draw_status_bar(frame: &mut Frame, area: Rect, app: &App) {
    let project = app.selected_project();
    let ai = app.ai.snapshot_for(project.map(|p| p.path.as_path()));
    let session = app.active_session();

    let mut left_spans = vec![Span::styled(" ☾", Style::new().fg(ACCENT))];

    if let Some(model) = &ai.model {
        left_spans.push(Span::styled(" › ", Style::new().fg(TEXT_DIM)));
        left_spans.push(Span::styled(
            format!("◆ {model}"),
            Style::new().fg(CYAN).add_modifier(Modifier::BOLD),
        ));
        if let Some(effort) = &ai.effort {
            left_spans.push(Span::styled(" · ", Style::new().fg(TEXT_DIM)));
            left_spans.push(Span::styled(effort.clone(), Style::new().fg(WARN_COLOR)));
        }
    } else if let Some(effort) = &ai.effort {
        left_spans.push(Span::styled(" › ", Style::new().fg(TEXT_DIM)));
        left_spans.push(Span::styled(effort.clone(), Style::new().fg(WARN_COLOR)));
    }

    if let Some(p) = project {
        left_spans.push(Span::styled(" › ", Style::new().fg(TEXT_DIM)));
        left_spans.push(Span::styled(
            p.name.clone(),
            Style::new().fg(p.color()).add_modifier(Modifier::BOLD),
        ));
        left_spans.push(Span::styled(" › ", Style::new().fg(TEXT_DIM)));
        if app.selected_home {
            left_spans.push(Span::styled("home", Style::new().fg(TEXT_DIM)));
        } else if let Some(s) = session {
            let (mark, mark_color) = if s.busy {
                ("●", OK_COLOR)
            } else {
                ("✓", TEXT_DIM)
            };
            left_spans.push(Span::styled(format!("{mark} "), Style::new().fg(mark_color)));
            left_spans.push(Span::styled(s.title.clone(), Style::new().fg(Color::White)));
            left_spans.push(Span::styled(
                format!(" {}", term::format_idle_age(s.idle_secs)),
                Style::new().fg(TEXT_DIM),
            ));
        } else {
            left_spans.push(Span::styled(p.display_path(), Style::new().fg(TEXT_DIM)));
        }
    } else {
        left_spans.push(Span::styled(" › ", Style::new().fg(TEXT_DIM)));
        left_spans.push(Span::styled("no project", Style::new().fg(TEXT_DIM)));
    }

    let cpu = app.metrics.cpu_percent;
    let mem = app.metrics.mem_percent;

    let mut right_spans = vec![
        Span::styled("cpu ", Style::new().fg(TEXT_DIM)),
        Span::styled(
            format!("{cpu}%"),
            Style::new().fg(usage_color(cpu)).add_modifier(Modifier::BOLD),
        ),
        Span::styled(" · mem ", Style::new().fg(TEXT_DIM)),
        Span::styled(
            format!("{mem}%"),
            Style::new().fg(usage_color(mem)).add_modifier(Modifier::BOLD),
        ),
    ];

    if let Some(ctx) = &ai.context {
        right_spans.push(Span::styled(" › ", Style::new().fg(TEXT_DIM)));
        right_spans.push(Span::styled(
            ctx.label(),
            Style::new()
                .fg(usage_color(ctx.used_pct))
                .add_modifier(Modifier::BOLD),
        ));
    }

    if ai.five_hour.is_some() || ai.seven_day.is_some() {
        right_spans.push(Span::styled(" › ", Style::new().fg(TEXT_DIM)));
        if let Some(w5) = &ai.five_hour {
            right_spans.push(Span::styled("5h ", Style::new().fg(TEXT_DIM)));
            right_spans.push(Span::styled(
                format!("{}%", w5.used_pct),
                Style::new()
                    .fg(usage_color(w5.used_pct))
                    .add_modifier(Modifier::BOLD),
            ));
            if let Some(rem) = w5.remaining_label() {
                right_spans.push(Span::styled(format!(" {rem}"), Style::new().fg(TEXT_DIM)));
            }
        }
        if ai.five_hour.is_some() && ai.seven_day.is_some() {
            right_spans.push(Span::styled(" · ", Style::new().fg(TEXT_DIM)));
        }
        if let Some(w7) = &ai.seven_day {
            right_spans.push(Span::styled("7d ", Style::new().fg(TEXT_DIM)));
            right_spans.push(Span::styled(
                format!("{}%", w7.used_pct),
                Style::new()
                    .fg(usage_color(w7.used_pct))
                    .add_modifier(Modifier::BOLD),
            ));
            if let Some(rem) = w7.remaining_label() {
                right_spans.push(Span::styled(format!(" {rem}"), Style::new().fg(TEXT_DIM)));
            }
        }
    }
    right_spans.push(Span::raw(" "));

    let left_line = Line::from(left_spans);
    let right_line = Line::from(right_spans);
    let right_width = (right_line.width() as u16).min(area.width);
    let left_width = (left_line.width() as u16).min(area.width.saturating_sub(right_width));
    let rule_width = area
        .width
        .saturating_sub(left_width)
        .saturating_sub(right_width);

    let [left_area, rule_area, right_area] = Layout::horizontal([
        Constraint::Length(left_width),
        Constraint::Length(rule_width),
        Constraint::Length(right_width),
    ])
    .areas(area);

    frame.render_widget(Paragraph::new(left_line), left_area);
    if rule_width > 2 {
        let rule = format!(" {} ", "─".repeat((rule_width - 2) as usize));
        frame.render_widget(
            Paragraph::new(Span::styled(rule, Style::new().fg(BORDER_DIM))),
            rule_area,
        );
    }
    frame.render_widget(Paragraph::new(right_line), right_area);
}

fn draw_toast(frame: &mut Frame, root: Rect, toast: &Toast) {
    let width = 42.min(root.width.saturating_sub(2));
    let height = 4.min(root.height.saturating_sub(2));
    let area = Rect {
        x: root.x + root.width.saturating_sub(width + 1),
        y: root.y + 1,
        width,
        height,
    };

    let (label, color) = match toast.level {
        ToastLevel::Info => (" info ", OK_COLOR),
        ToastLevel::Warn => (" warn ", WARN_COLOR),
    };

    let block = Block::bordered()
        .border_style(Style::new().fg(BORDER_DIM))
        .title(Span::styled(
            label,
            Style::new().fg(color).add_modifier(Modifier::BOLD),
        ));

    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(toast.message.as_str())
            .style(Style::new().fg(Color::White))
            .wrap(Wrap { trim: true })
            .block(block),
        area,
    );
}

fn draw_palette(frame: &mut Frame, root: Rect, app: &App, palette: &Palette) {
    let width = 92.min(root.width.saturating_sub(4));
    let height = 24.min(root.height.saturating_sub(4));
    let area = Rect {
        x: root.x + (root.width.saturating_sub(width)) / 2,
        y: root.y + (root.height.saturating_sub(height)) / 2,
        width,
        height,
    };

    frame.render_widget(Clear, area);

    let outer = Block::bordered()
        .border_style(Style::new().fg(BORDER_DIM))
        .title(Span::styled(
            " paty ",
            Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
        ));
    let inner = outer.inner(area);
    frame.render_widget(outer, area);

    let [list_area, input_area, footer_area] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(3),
        Constraint::Length(1),
    ])
    .areas(inner);

    let ctx = app
        .selected_project()
        .map(|p| format!("{} › {}", p.name, p.display_path()))
        .unwrap_or_else(|| "paty".into());

    match &palette.mode {
        PaletteMode::Groups => {
            let items = palette.filtered_groups();
            let count = if items.is_empty() {
                " 0/0 ".to_string()
            } else {
                format!(" {}/{} ", palette.selected + 1, items.len())
            };

            let list_block = Block::bordered()
                .border_style(Style::new().fg(BORDER_DIM))
                .title(Span::styled(
                    " Commands ",
                    Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
                ))
                .title_top(
                    Line::from(Span::styled(count, Style::new().fg(WARN_COLOR))).right_aligned(),
                );
            let list_inner = list_block.inner(list_area);
            frame.render_widget(list_block, list_area);

            let row_w = list_inner.width as usize;
            let mut rows = Vec::new();
            for (idx, (_, group)) in items.iter().enumerate() {
                let selected = idx == palette.selected;
                let bg = if selected { SELECT_BG } else { Color::Reset };

                let name_col = format!(" {:<11}", group.name);
                let right = format!(" {} ", group.right_hint());
                let max_preview =
                    row_w.saturating_sub(name_col.chars().count() + right.chars().count());
                let preview = truncate_chars(&group.preview(), max_preview);
                let used =
                    name_col.chars().count() + preview.chars().count() + right.chars().count();
                let pad = " ".repeat(row_w.saturating_sub(used));

                rows.push(Line::from(vec![
                    Span::styled(
                        name_col,
                        Style::new().fg(ACCENT).bg(bg).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(preview, Style::new().fg(TEXT_DIM).bg(bg)),
                    Span::styled(pad, Style::new().bg(bg)),
                    Span::styled(right, Style::new().fg(TEXT_DIM).bg(bg)),
                ]));
            }
            let scroll = (palette.selected as u16)
                .saturating_sub(list_inner.height.saturating_sub(2));
            frame.render_widget(Paragraph::new(rows).scroll((scroll, 0)), list_inner);

            let enter_label = items
                .get(palette.selected)
                .map(|(_, g)| match g.kind {
                    GroupKind::SubMenu(_) => "<ENTER> Open",
                    GroupKind::Direct { .. } => "<ENTER> Run",
                })
                .unwrap_or("<ENTER> Open");
            draw_palette_input(frame, input_area, &format!(" {ctx} "), &palette.query, enter_label);

            let hints = Line::from(vec![
                Span::styled(" <↓↑>", Style::new().fg(ACCENT)),
                Span::styled(" - Move, ", Style::new().fg(TEXT_DIM)),
                Span::styled("<ENTER>", Style::new().fg(ACCENT)),
                Span::styled(" - Open, ", Style::new().fg(TEXT_DIM)),
                Span::styled("<ESC>", Style::new().fg(ACCENT)),
                Span::styled(" - Close", Style::new().fg(TEXT_DIM)),
            ]);
            frame.render_widget(Paragraph::new(hints), footer_area);
        }
        PaletteMode::SubMenu { group_index } => {
            let group_name = GROUPS.get(*group_index).map(|g| g.name).unwrap_or("Commands");
            let items = palette.filtered_subcommands(*group_index);
            let count = if items.is_empty() {
                " 0/0 ".to_string()
            } else {
                format!(" {}/{} ", palette.selected + 1, items.len())
            };

            let list_block = Block::bordered()
                .border_style(Style::new().fg(BORDER_DIM))
                .title(Span::styled(
                    format!(" {group_name} · {ctx} "),
                    Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
                ))
                .title_top(
                    Line::from(Span::styled(count, Style::new().fg(WARN_COLOR))).right_aligned(),
                );
            let list_inner = list_block.inner(list_area);
            frame.render_widget(list_block, list_area);

            let row_w = list_inner.width as usize;
            let mut rows = Vec::new();
            for (idx, cmd) in items.iter().enumerate() {
                let selected = idx == palette.selected;
                let bg = if selected { SELECT_BG } else { Color::Reset };

                let label = format!(" {}", cmd.label);
                let shortcut = if cmd.shortcut.is_empty() {
                    " ".to_string()
                } else {
                    format!("{} ", cmd.shortcut)
                };
                let used = label.chars().count() + shortcut.chars().count();
                let pad = " ".repeat(row_w.saturating_sub(used));

                rows.push(Line::from(vec![
                    Span::styled(
                        label,
                        Style::new().fg(ACCENT).bg(bg).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(pad, Style::new().bg(bg)),
                    Span::styled(shortcut, Style::new().fg(TEXT_DIM).bg(bg)),
                ]));
            }
            frame.render_widget(Paragraph::new(rows), list_inner);

            draw_palette_input(
                frame,
                input_area,
                &format!(" {group_name} "),
                &palette.query,
                "<ENTER> Run",
            );

            let hints = Line::from(vec![
                Span::styled(" <↓↑>", Style::new().fg(ACCENT)),
                Span::styled(" - Move, ", Style::new().fg(TEXT_DIM)),
                Span::styled("<ENTER>", Style::new().fg(ACCENT)),
                Span::styled(" - Run, ", Style::new().fg(TEXT_DIM)),
                Span::styled("<ESC>", Style::new().fg(ACCENT)),
                Span::styled(" - Back", Style::new().fg(TEXT_DIM)),
            ]);
            frame.render_widget(Paragraph::new(hints), footer_area);
        }
        PaletteMode::Prompt {
            kind,
            title,
            input,
            selected,
        } => {
            let value = input.text();
            let prompt_block = Block::bordered()
                .border_style(Style::new().fg(BORDER_DIM))
                .title(Span::styled(
                    format!(" {title} "),
                    Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
                ));
            let prompt_inner = prompt_block.inner(list_area);
            frame.render_widget(prompt_block, list_area);

            if *kind == crate::palette::PromptKind::AddProject {
                let matches = crate::store::complete_folders(&value);
                if matches.is_empty() {
                    frame.render_widget(
                        Paragraph::new(Span::styled(
                            " No matching folders found.",
                            Style::new().fg(TEXT_DIM),
                        )),
                        prompt_inner,
                    );
                } else {
                    let row_w = prompt_inner.width as usize;
                    let mut rows = Vec::new();
                    for (idx, dir) in matches.iter().enumerate() {
                        let is_sel = idx == *selected;
                        let bg = if is_sel { SELECT_BG } else { Color::Reset };
                        let label = format!(" {}", crate::store::format_with_tilde(dir));
                        let pad = " ".repeat(row_w.saturating_sub(label.chars().count() + 1));
                        rows.push(Line::from(vec![
                            Span::styled(
                                if is_sel { "▌" } else { " " },
                                Style::new().fg(ACCENT).bg(bg),
                            ),
                            Span::styled(
                                format!("{label}{pad}"),
                                Style::new()
                                    .fg(if is_sel { Color::White } else { TEXT_DIM })
                                    .bg(bg),
                            ),
                        ]));
                    }
                    let scroll = (*selected as u16)
                        .saturating_sub(prompt_inner.height.saturating_sub(2));
                    frame.render_widget(Paragraph::new(rows).scroll((scroll, 0)), prompt_inner);
                }

                draw_vim_input(frame, input_area, &format!(" {title} "), input, "<ENTER> Add");

                let hints = Line::from(vec![
                    Span::styled(" <↓↑>", Style::new().fg(ACCENT)),
                    Span::styled(" Move · ", Style::new().fg(TEXT_DIM)),
                    Span::styled("<TAB>", Style::new().fg(ACCENT)),
                    Span::styled(" Open dir · ", Style::new().fg(TEXT_DIM)),
                    Span::styled("<ESC>", Style::new().fg(ACCENT)),
                    Span::styled(" Normal/Back", Style::new().fg(TEXT_DIM)),
                ]);
                frame.render_widget(Paragraph::new(hints), footer_area);
            } else if *kind == crate::palette::PromptKind::FindSession {
                let found = app.find_sessions(&value);
                let row_w = prompt_inner.width as usize;
                let mut rows = Vec::new();
                if found.is_empty() {
                    rows.push(Line::from(Span::styled(
                        " No session matches.",
                        Style::new().fg(TEXT_DIM),
                    )));
                }
                for (idx, hit) in found.iter().enumerate() {
                    let is_sel = idx == (*selected).min(found.len() - 1);
                    let bg = if is_sel { SELECT_BG } else { Color::Reset };
                    let place = match &hit.tag {
                        Some(tag) => format!(" {} › #{tag} › ", hit.project),
                        None => format!(" {} › ", hit.project),
                    };
                    let link = hit
                        .link
                        .as_deref()
                        .map(|url| {
                            let short = url.trim_start_matches("https://").trim_start_matches("http://");
                            format!("  ↗ {short}")
                        })
                        .unwrap_or_default();
                    let head = format!("{} {}", hit.id, hit.title);
                    let fixed = 1 + place.chars().count();
                    let head = truncate_chars(&head, row_w.saturating_sub(fixed + 12).max(12));
                    let used = fixed + head.chars().count();
                    let link = truncate_chars(&link, row_w.saturating_sub(used));
                    let pad = " ".repeat(row_w.saturating_sub(used + link.chars().count()));
                    rows.push(Line::from(vec![
                        Span::styled(if is_sel { "▌" } else { " " }, Style::new().fg(ACCENT).bg(bg)),
                        Span::styled(place, Style::new().fg(TEXT_DIM).bg(bg)),
                        Span::styled(
                            head,
                            Style::new()
                                .fg(Color::White)
                                .bg(bg)
                                .add_modifier(if is_sel { Modifier::BOLD } else { Modifier::empty() }),
                        ),
                        Span::styled(link, Style::new().fg(CYAN).bg(bg)),
                        Span::styled(pad, Style::new().bg(bg)),
                    ]));
                }
                let scroll = (*selected as u16).saturating_sub(prompt_inner.height.saturating_sub(2));
                frame.render_widget(Paragraph::new(rows).scroll((scroll, 0)), prompt_inner);

                draw_vim_input(frame, input_area, &format!(" {title} "), input, "<ENTER> Go");

                let hints = Line::from(vec![
                    Span::styled(" <↓↑>", Style::new().fg(ACCENT)),
                    Span::styled(" Move · ", Style::new().fg(TEXT_DIM)),
                    Span::styled("<ENTER>", Style::new().fg(ACCENT)),
                    Span::styled(" Go to session · ", Style::new().fg(TEXT_DIM)),
                    Span::styled("paste a Slack thread link to find its chat", Style::new().fg(TEXT_DIM)),
                ]);
                frame.render_widget(Paragraph::new(hints), footer_area);
            } else {
                frame.render_widget(
                    Paragraph::new(Span::styled(
                        " Vim keys: Esc for Normal (h/l/w/b/e/x/dw/cw/C/S/0/$), i/a for Insert.",
                        Style::new().fg(TEXT_DIM),
                    )),
                    prompt_inner,
                );

                draw_vim_input(frame, input_area, &format!(" {title} "), input, "<ENTER> Save");

                let hints = Line::from(vec![
                    Span::styled(" <ENTER>", Style::new().fg(ACCENT)),
                    Span::styled(" Confirm · ", Style::new().fg(TEXT_DIM)),
                    Span::styled("<ESC>", Style::new().fg(ACCENT)),
                    Span::styled(" Normal / Back", Style::new().fg(TEXT_DIM)),
                ]);
                frame.render_widget(Paragraph::new(hints), footer_area);
            }
        }
    }
}

fn draw_confirm(frame: &mut Frame, root: Rect, action: &crate::app::ConfirmAction) {
    use crate::app::ConfirmAction;

    let (title, question, note) = match action {
        ConfirmAction::RemoveProject { name } => (
            " Remove Project ",
            format!("Remove {name} from the sidebar?"),
            "Files on disk and running terminals stay safe (u to undo).".to_string(),
        ),
        ConfirmAction::CloseTerminal { title } => (
            " Close Terminal ",
            format!("Close terminal `{title}`?"),
            "The running process inside it will be terminated (u reopens the terminal).".to_string(),
        ),
        ConfirmAction::CloseBrowser { title } => (
            " Close Browser ",
            format!("Close browser tab `{title}`?"),
            "Closes the embedded terminal-browser instance.".to_string(),
        ),
        ConfirmAction::KillAgent {
            pid,
            name,
            ram,
            force,
            ..
        } => {
            let kind = if *force { "Force kill (-9)" } else { "Kill" };
            (
                if *force {
                    " Force Kill Agent "
                } else {
                    " Kill Agent "
                },
                format!("{kind} {name} (PID {pid}, {ram})?"),
                "Sends signal to terminate this background agent process.".to_string(),
            )
        }
        ConfirmAction::StopDaemon => (
            " Stop Daemon ",
            "Stop paty daemon and close ALL running terminals?".to_string(),
            "Every background shell and agent managed by paty will exit.".to_string(),
        ),
    };

    let width = 62.min(root.width.saturating_sub(4));
    let height = 9.min(root.height.saturating_sub(4));
    let area = Rect {
        x: root.x + (root.width.saturating_sub(width)) / 2,
        y: root.y + (root.height.saturating_sub(height)) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, area);

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(WARN_COLOR))
        .title(Span::styled(
            title,
            Style::new().fg(WARN_COLOR).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let lines = vec![
        Line::from(""),
        Line::from(Span::styled(
            format!("  {question}"),
            Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(format!("  {note}"), Style::new().fg(TEXT_DIM))),
        Line::from(""),
        Line::from(vec![
            Span::styled("  [Y]", Style::new().fg(OK_COLOR).add_modifier(Modifier::BOLD)),
            Span::styled("es     ", Style::new().fg(Color::White)),
            Span::styled(
                "[N]",
                Style::new()
                    .fg(Color::Rgb(247, 118, 142))
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("o", Style::new().fg(Color::White)),
        ]),
    ];
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn draw_brief(frame: &mut Frame, root: Rect, brief: &crate::app::BriefView) {
    let width = 92.min(root.width.saturating_sub(4));
    let height = 26.min(root.height.saturating_sub(4));
    let area = Rect {
        x: root.x + (root.width.saturating_sub(width)) / 2,
        y: root.y + (root.height.saturating_sub(height)) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, area);

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(ACCENT))
        .title(Span::styled(
            format!(" {} ", brief.title),
            Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
        ))
        .title_bottom(
            Line::from(Span::styled(
                " j/k scroll · s Read aloud · y Copy · <ESC> Close ",
                Style::new().fg(TEXT_DIM),
            ))
            .right_aligned(),
        );
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if brief.busy {
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(""),
                Line::from(Span::styled(
                    "  Summarizing open sessions...",
                    Style::new().fg(CYAN).add_modifier(Modifier::ITALIC),
                )),
            ]),
            inner,
        );
        return;
    }

    let lines: Vec<Line> = brief
        .text
        .lines()
        .map(|l| Line::from(Span::styled(format!(" {l}"), Style::new().fg(Color::White))))
        .collect();
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((brief.scroll, 0)),
        inner,
    );
}

fn draw_translate(frame: &mut Frame, root: Rect, view: &mut crate::translate::TranslateView) {
    let width = 100.min(root.width.saturating_sub(4));
    let height = 32.min(root.height.saturating_sub(2));
    let area = Rect {
        x: root.x + (root.width.saturating_sub(width)) / 2,
        y: root.y + (root.height.saturating_sub(height)) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, area);

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(ACCENT))
        .title(Span::styled(
            " Translate ",
            Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
        ))
        .title_top(
            Line::from(Span::styled(
                format!(" {} (Tab) ", view.direction_label()),
                Style::new().fg(WARN_COLOR),
            ))
            .right_aligned(),
        )
        .title_bottom(
            Line::from(Span::styled(
                " <ENTER> Translate / copy · ↑↓ Select · Ctrl+J/K Scroll · Ctrl+Y Copy · Ctrl+D Delete · <ESC> Close ",
                Style::new().fg(TEXT_DIM),
            ))
            .right_aligned(),
        );
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let text_w = inner.width.saturating_sub(4).max(1) as usize;
    let input_rows = view
        .input
        .split('\n')
        .map(|l| (l.chars().count() + 1) / text_w + 1)
        .sum::<usize>()
        .clamp(1, 6) as u16;
    let [input_area, status_area, history_area] = Layout::vertical([
        Constraint::Length(input_rows),
        Constraint::Length(2),
        Constraint::Fill(1),
    ])
    .areas(inner);

    let last = view.input.split('\n').count().saturating_sub(1);
    let input_lines: Vec<Line> = view
        .input
        .split('\n')
        .enumerate()
        .map(|(i, part)| {
            let mut spans = vec![
                Span::styled(if i == 0 { " > " } else { "   " }, Style::new().fg(TEXT_DIM)),
                Span::styled(part, Style::new().fg(Color::White)),
            ];
            if i == last {
                spans.push(Span::styled("_", Style::new().fg(ACCENT)));
            }
            Line::from(spans)
        })
        .collect();
    let total_rows: usize = view
        .input
        .split('\n')
        .map(|l| (l.chars().count() + 1) / text_w + 1)
        .sum();
    frame.render_widget(
        Paragraph::new(input_lines)
            .wrap(Wrap { trim: false })
            .scroll(((total_rows as u16).saturating_sub(input_rows), 0)),
        input_area,
    );

    let status = if let Some(secs) = view.busy_secs() {
        Line::from(Span::styled(
            format!(" Translating · {} ", term::format_idle_age(secs)),
            Style::new().fg(Color::Black).bg(WARN_COLOR).add_modifier(Modifier::BOLD),
        ))
    } else if let Some(err) = &view.error {
        Line::from(Span::styled(format!(" {err}"), Style::new().fg(WARN_COLOR)))
    } else {
        Line::from(Span::styled(
            format!(" History · {} saved", view.history.len()),
            Style::new().fg(TEXT_DIM),
        ))
    };
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(Span::styled(
                "─".repeat(inner.width as usize),
                Style::new().fg(BORDER_DIM),
            )),
            status,
        ]),
        status_area,
    );

    let text_w = (history_area.width as usize).saturating_sub(4);
    let now = crate::translate::now_secs();
    let mut lines: Vec<Line> = Vec::new();
    let mut selected_rows = (0u16, 0u16);
    for (i, entry) in view.history.iter().enumerate() {
        let selected = i == view.selected;
        let start = lines.len() as u16;
        let bar = if selected { " ▌ " } else { "   " };
        let row = |text: String, color: Color| {
            Line::from(vec![
                Span::styled(bar, Style::new().fg(ACCENT)),
                Span::styled(text, Style::new().fg(color)),
            ])
        };
        let age = term::format_idle_age(now.saturating_sub(entry.at));
        let target = if entry.target.is_empty() {
            String::new()
        } else {
            format!(" · → {}", entry.target)
        };
        lines.push(Line::from(vec![
            Span::styled(bar, Style::new().fg(ACCENT)),
            Span::styled(
                format!("{age} ago{target}"),
                Style::new().fg(WARN_COLOR).add_modifier(Modifier::BOLD),
            ),
        ]));
        for text in crate::translate::wrap_indented(&entry.source, text_w) {
            lines.push(row(text, TEXT_DIM));
        }
        lines.push(row(String::new(), TEXT_DIM));
        for text in crate::translate::wrap_indented(&entry.text, text_w) {
            lines.push(row(text, Color::White));
        }
        if selected {
            selected_rows = (start, lines.len() as u16);
        }
        lines.push(Line::default());
        lines.push(Line::default());
    }
    if lines.is_empty() {
        lines.push(Line::from(Span::styled(
            " Type or paste text and press Enter. The translation is copied to the clipboard.",
            Style::new().fg(TEXT_DIM),
        )));
    }
    let max_scroll = (lines.len() as u16).saturating_sub(history_area.height);
    if view.reveal_selected {
        view.reveal_selected = false;
        if selected_rows.0 < view.scroll || selected_rows.1 > view.scroll + history_area.height {
            view.scroll = selected_rows.0;
        }
    }
    view.scroll = view.scroll.min(max_scroll);
    frame.render_widget(Paragraph::new(lines).scroll((view.scroll, 0)), history_area);
}

fn draw_browser_fallback(frame: &mut Frame, root: Rect, url: &str) {
    let width = 76.min(root.width.saturating_sub(4));
    let height = 11.min(root.height.saturating_sub(4));
    let area = Rect {
        x: root.x + (root.width.saturating_sub(width)) / 2,
        y: root.y + (root.height.saturating_sub(height)) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, area);

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(ACCENT))
        .title(Span::styled(
            " Browser ",
            Style::new().fg(OK_COLOR).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let lines = vec![
        Line::from(""),
        Line::from(Span::styled(
            format!("  {url}"),
            Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(Span::styled(
            "  terminal-browser is not on PATH (github.com/zenbu-labs/terminal-browser)",
            Style::new().fg(TEXT_DIM),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled("  i", Style::new().fg(OK_COLOR).add_modifier(Modifier::BOLD)),
            Span::styled(" install   ", Style::new().fg(TEXT_DIM)),
            Span::styled("o", Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)),
            Span::styled(" OS browser   ", Style::new().fg(TEXT_DIM)),
            Span::styled("y", Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)),
            Span::styled(" copy URL   ", Style::new().fg(TEXT_DIM)),
            Span::styled("r", Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)),
            Span::styled(" retry   ", Style::new().fg(TEXT_DIM)),
            Span::styled("<ESC>", Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)),
            Span::styled(" close", Style::new().fg(TEXT_DIM)),
        ]),
    ];
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn draw_agent_modal(frame: &mut Frame, root: Rect, modal: &crate::app::AgentModal) {
    use crate::app::AgentModal;

    let width = 94.min(root.width.saturating_sub(4));
    let height = 24.min(root.height.saturating_sub(4));
    let area = Rect {
        x: root.x + (root.width.saturating_sub(width)) / 2,
        y: root.y + (root.height.saturating_sub(height)) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, area);

    match modal {
        AgentModal::Skills {
            items,
            query,
            selected,
        } => {
            let q = query.trim().to_ascii_lowercase();
            let filtered: Vec<&crate::skills::SkillEntry> = items
                .iter()
                .filter(|s| {
                    if q.is_empty() {
                        return true;
                    }
                    let hay = format!("{} {}", s.name, s.description).to_ascii_lowercase();
                    q.split_whitespace().all(|w| hay.contains(w))
                })
                .collect();

            let block = Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::new().fg(ACCENT))
                .title(Span::styled(
                    format!(" Skills ({}/{}) ", filtered.len(), items.len()),
                    Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
                ))
                .title_bottom(
                    Line::from(Span::styled(
                        " Type to filter · Ctrl+N/P move · <ENTER> Insert /skill · <ESC> Close ",
                        Style::new().fg(TEXT_DIM),
                    ))
                    .right_aligned(),
                );
            let inner = block.inner(area);
            frame.render_widget(block, area);

            let [list_area, input_area] =
                Layout::vertical([Constraint::Fill(1), Constraint::Length(3)]).areas(inner);

            if filtered.is_empty() {
                frame.render_widget(
                    Paragraph::new(Span::styled(
                        "  No matching skills found in ~/.claude/skills or ~/.config/opencode/skills.",
                        Style::new().fg(TEXT_DIM),
                    )),
                    list_area,
                );
            } else {
                let row_w = list_area.width as usize;
                let mut lines = Vec::new();
                for (idx, skill) in filtered.iter().enumerate() {
                    let is_sel = idx == *selected;
                    let bg = if is_sel { SELECT_BG } else { Color::Reset };
                    let name = format!("/{}", skill.name);
                    let name_col = format!("{:<22}", truncate_chars(&name, 21));
                    let desc_max = row_w.saturating_sub(name_col.chars().count() + 3);
                    let desc = truncate_chars(&skill.description, desc_max);
                    let pad = " ".repeat(
                        row_w.saturating_sub(2 + name_col.chars().count() + desc.chars().count()),
                    );
                    lines.push(Line::from(vec![
                        Span::styled(
                            if is_sel { "▌ " } else { "  " },
                            Style::new().fg(ACCENT).bg(bg),
                        ),
                        Span::styled(
                            name_col,
                            Style::new().fg(ACCENT).bg(bg).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(desc, Style::new().fg(TEXT_DIM).bg(bg)),
                        Span::styled(pad, Style::new().bg(bg)),
                    ]));
                }
                let scroll = (*selected as u16).saturating_sub(list_area.height.saturating_sub(2));
                frame.render_widget(Paragraph::new(lines).scroll((scroll, 0)), list_area);
            }

            draw_palette_input(frame, input_area, " Search skills ", query, "<ENTER> Insert");
        }
        AgentModal::SwitchAgent {
            agents,
            current,
            selected,
        } => {
            let block = Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::new().fg(ACCENT))
                .title(Span::styled(
                    " Switch Default Agent ",
                    Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
                ))
                .title_bottom(
                    Line::from(Span::styled(
                        " j/k move · <ENTER> Set default · <ESC> Close ",
                        Style::new().fg(TEXT_DIM),
                    ))
                    .right_aligned(),
                );
            let inner = block.inner(area);
            frame.render_widget(block, area);

            let mut lines = vec![Line::from("")];
            for (idx, agent) in agents.iter().enumerate() {
                let is_sel = idx == *selected;
                let bg = if is_sel { SELECT_BG } else { Color::Reset };
                let active_mark = if agent.command == current { " ✓" } else { "" };
                let status = if agent.installed {
                    "installed"
                } else {
                    "not found on PATH"
                };
                let status_color = if agent.installed { OK_COLOR } else { TEXT_DIM };
                lines.push(Line::from(vec![
                    Span::styled(
                        if is_sel { "▌ " } else { "  " },
                        Style::new().fg(ACCENT).bg(bg),
                    ),
                    Span::styled(
                        format!("{:<12}", agent.command),
                        Style::new().fg(ACCENT).bg(bg).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("{:<16}", agent.label),
                        Style::new().fg(Color::White).bg(bg),
                    ),
                    Span::styled(format!("[{status}]"), Style::new().fg(status_color).bg(bg)),
                    Span::styled(
                        active_mark,
                        Style::new().fg(OK_COLOR).bg(bg).add_modifier(Modifier::BOLD),
                    ),
                ]));
            }
            frame.render_widget(Paragraph::new(lines), inner);
        }
        AgentModal::BackgroundAgents {
            items,
            outside_only,
            selected,
        } => {
            let visible: Vec<&crate::orphan_agents::AgentProcess> = items
                .iter()
                .filter(|a| !*outside_only || !a.inside_paty)
                .collect();
            let total_mb: u64 = items.iter().map(|i| i.ram_mb).sum();
            let outside_count = items.iter().filter(|i| !i.inside_paty).count();
            let outside_mb: u64 = items
                .iter()
                .filter(|i| !i.inside_paty)
                .map(|i| i.ram_mb)
                .sum();
            let filter_tag = if *outside_only { "outside" } else { "all" };
            let summary = format!(
                " {} total ({}) · {} outside ({}) ",
                items.len(),
                crate::orphan_agents::format_ram(total_mb),
                outside_count,
                crate::orphan_agents::format_ram(outside_mb),
            );
            let block = Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::new().fg(ACCENT))
                .title(Span::styled(
                    format!(" Running Agents [{filter_tag}] "),
                    Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
                ))
                .title_top(
                    Line::from(Span::styled(
                        summary,
                        Style::new().fg(WARN_COLOR).add_modifier(Modifier::BOLD),
                    ))
                    .right_aligned(),
                )
                .title_bottom(
                    Line::from(Span::styled(
                        " Tab filter · j/k move · x Kill · K Force (-9) · r Refresh · <ESC> Close ",
                        Style::new().fg(TEXT_DIM),
                    ))
                    .right_aligned(),
                );
            let inner = block.inner(area);
            frame.render_widget(block, area);

            if visible.is_empty() {
                frame.render_widget(
                    Paragraph::new(vec![
                        Line::from(""),
                        Line::from(Span::styled(
                            "  No matching coding agents running.",
                            Style::new().fg(OK_COLOR),
                        )),
                    ]),
                    inner,
                );
                return;
            }

            let [header_area, rows_area] =
                Layout::vertical([Constraint::Length(2), Constraint::Fill(1)]).areas(inner);

            let header_text = format!(
                "  {:<7}{:<7}{:<10}{:>7} {:>5}  {}",
                "WHERE", "PID", "AGENT", "RAM", "CPU", "FOLDER · COMMAND"
            );
            let divider = "─".repeat(header_area.width as usize);
            frame.render_widget(
                Paragraph::new(vec![
                    Line::from(Span::styled(
                        header_text,
                        Style::new().fg(TEXT_DIM).add_modifier(Modifier::BOLD),
                    )),
                    Line::from(Span::styled(divider, Style::new().fg(BORDER_DIM))),
                ]),
                header_area,
            );

            let row_w = rows_area.width as usize;
            let mut lines = Vec::new();
            for (idx, item) in visible.iter().enumerate() {
                let is_sel = idx == *selected;
                let bg = if is_sel { SELECT_BG } else { Color::Reset };
                let ram = crate::orphan_agents::format_ram(item.ram_mb);
                let cpu = format!("{:>4.1}%", item.cpu_pct);
                let (tag, tag_color) = if item.inside_paty {
                    ("[paty] ", OK_COLOR)
                } else {
                    ("[ext]  ", WARN_COLOR)
                };
                let ram_color = if item.ram_mb >= 512 {
                    Color::Rgb(247, 118, 142)
                } else if item.ram_mb >= 200 {
                    WARN_COLOR
                } else {
                    OK_COLOR
                };
                let prefix = format!(
                    "{tag}{:<6} {:<9} {:>7} {cpu}  ",
                    item.pid, item.name, ram
                );
                let rem = row_w.saturating_sub(2 + prefix.chars().count());
                let detail = format!("{} · {}", item.cwd, item.command);
                let detail_trunc = truncate_chars(&detail, rem);
                let pad = " ".repeat(
                    row_w.saturating_sub(2 + prefix.chars().count() + detail_trunc.chars().count()),
                );
                lines.push(Line::from(vec![
                    Span::styled(
                        if is_sel { "▌ " } else { "  " },
                        Style::new().fg(ACCENT).bg(bg),
                    ),
                    Span::styled(tag, Style::new().fg(tag_color).bg(bg).add_modifier(Modifier::BOLD)),
                    Span::styled(format!("{:<6} ", item.pid), Style::new().fg(TEXT_DIM).bg(bg)),
                    Span::styled(
                        format!("{:<9} ", item.name),
                        Style::new().fg(ACCENT).bg(bg).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("{:>7} ", ram),
                        Style::new().fg(ram_color).bg(bg).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(format!("{cpu}  "), Style::new().fg(TEXT_DIM).bg(bg)),
                    Span::styled(detail_trunc, Style::new().fg(Color::White).bg(bg)),
                    Span::styled(pad, Style::new().bg(bg)),
                ]));
            }
            let scroll = (*selected as u16).saturating_sub(rows_area.height.saturating_sub(2));
            frame.render_widget(Paragraph::new(lines).scroll((scroll, 0)), rows_area);
        }
    }
}

fn draw_log(frame: &mut Frame, root: Rect, log: &crate::log::EventLog, scroll: u16) {
    let width = 84.min(root.width.saturating_sub(4));
    let height = 22.min(root.height.saturating_sub(4));
    let area = Rect {
        x: root.x + (root.width.saturating_sub(width)) / 2,
        y: root.y + (root.height.saturating_sub(height)) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, area);

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(ACCENT))
        .title(Span::styled(
            format!(" Log ({}) ", log.entries.len()),
            Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
        ))
        .title_top(
            Line::from(Span::styled(" ~/.config/paty/paty.log ", Style::new().fg(TEXT_DIM)))
                .right_aligned(),
        )
        .title_bottom(
            Line::from(Span::styled(
                " j/k scroll · y Yank · c Clear · <ESC> Close ",
                Style::new().fg(TEXT_DIM),
            ))
            .right_aligned(),
        );
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if log.entries.is_empty() {
        frame.render_widget(
            Paragraph::new(Span::styled("  No log entries yet.", Style::new().fg(TEXT_DIM))),
            inner,
        );
        return;
    }

    let lines: Vec<Line> = log
        .entries
        .iter()
        .map(|e| {
            let lvl_color = if e.level == "WARN" { WARN_COLOR } else { OK_COLOR };
            Line::from(vec![
                Span::styled(format!(" {} ", e.time), Style::new().fg(TEXT_DIM)),
                Span::styled(
                    format!("{:<4} ", e.level),
                    Style::new().fg(lvl_color).add_modifier(Modifier::BOLD),
                ),
                Span::styled(e.message.as_str(), Style::new().fg(Color::White)),
            ])
        })
        .collect();

    let visible = inner.height;
    let clamped = scroll.min(lines.len().saturating_sub(visible as usize) as u16);
    frame.render_widget(Paragraph::new(lines).scroll((clamped, 0)), inner);
}

fn draw_dictation(frame: &mut Frame, root: Rect, dict: &crate::voice::Dictation) {
    let width = 70.min(root.width.saturating_sub(4));
    let height = 10.min(root.height.saturating_sub(4));
    let area = Rect {
        x: root.x + (root.width.saturating_sub(width)) / 2,
        y: root.y + (root.height.saturating_sub(height)) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, area);

    let secs = dict.started.elapsed().as_secs();
    let timer = format!("{}:{:02}", secs / 60, secs % 60);
    let bars = level_bars(dict.level);

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(ACCENT))
        .title(Span::styled(
            " Dictate (Parakeet v3 · PT/EN) ",
            Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
        ))
        .title_top(
            Line::from(vec![
                Span::styled(" ● ", Style::new().fg(Color::Rgb(247, 118, 142))),
                Span::styled(format!("{timer} {bars} "), Style::new().fg(OK_COLOR)),
            ])
            .right_aligned(),
        )
        .title_bottom(
            Line::from(Span::styled(
                " <ENTER> Stop & Insert · <ESC> Cancel ",
                Style::new().fg(TEXT_DIM),
            ))
            .right_aligned(),
        );
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let mut lines = vec![
        Line::from(Span::styled(
            format!(" {}", dict.status),
            Style::new().fg(TEXT_DIM),
        )),
        Line::from(""),
    ];
    if !dict.words.is_empty() {
        lines.push(Line::from(Span::styled(
            format!(" {}", dict.words),
            Style::new().fg(Color::White),
        )));
    }
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn level_bars(level: f32) -> String {
    let scaled = (level * 12.0).clamp(0.0, 1.0);
    let glyphs = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let idx = ((scaled * (glyphs.len() - 1) as f32).round() as usize).min(glyphs.len() - 1);
    let mut out = String::new();
    for i in 0..4 {
        let step = idx.saturating_sub(3 - i);
        out.push(glyphs[step]);
    }
    out
}

fn draw_issues_modal(frame: &mut Frame, root: Rect, modal: &crate::app::IssueModal) {
    use crate::app::IssueModal;

    let width = 76.min(root.width.saturating_sub(4));
    let height = 20.min(root.height.saturating_sub(4));
    let area = Rect {
        x: root.x + (root.width.saturating_sub(width)) / 2,
        y: root.y + (root.height.saturating_sub(height)) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, area);

    match modal {
        IssueModal::PickRepo {
            repos,
            query,
            selected,
        } => {
            let block = Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::new().fg(ACCENT))
                .title(Span::styled(
                    " Personal Issues — Choose Repository ",
                    Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
                ))
                .title_bottom(
                    Line::from(Span::styled(
                        " Type to filter · ↑/↓ move · <ENTER> Select · <ESC> Close ",
                        Style::new().fg(TEXT_DIM),
                    ))
                    .right_aligned(),
                );
            let inner = block.inner(area);
            frame.render_widget(block, area);

            let [tip_area, list_area, input_area] = Layout::vertical([
                Constraint::Length(2),
                Constraint::Fill(1),
                Constraint::Length(3),
            ])
            .areas(inner);

            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(
                        " Tip: ",
                        Style::new().fg(WARN_COLOR).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        "prefer a private repository so your personal issues stay private.",
                        Style::new().fg(TEXT_DIM),
                    ),
                ])),
                tip_area,
            );

            let q = query.trim().to_ascii_lowercase();
            let filtered: Vec<&crate::issues::RepoEntry> = repos
                .iter()
                .filter(|r| {
                    q.is_empty()
                        || q.split_whitespace()
                            .all(|w| r.name_with_owner.to_ascii_lowercase().contains(w))
                })
                .collect();

            let mut lines = Vec::new();
            let create_sel = *selected == 0;
            let bg0 = if create_sel { SELECT_BG } else { Color::Reset };
            lines.push(Line::from(vec![
                Span::styled(
                    if create_sel { "▌ " } else { "  " },
                    Style::new().fg(OK_COLOR).bg(bg0),
                ),
                Span::styled(
                    "+ Create new private repository...",
                    Style::new().fg(OK_COLOR).bg(bg0).add_modifier(Modifier::BOLD),
                ),
            ]));

            for (i, repo) in filtered.iter().enumerate() {
                let row_idx = i + 1;
                let is_sel = *selected == row_idx;
                let bg = if is_sel { SELECT_BG } else { Color::Reset };
                let badge = if repo.is_private { "private" } else { "public" };
                let badge_color = if repo.is_private { OK_COLOR } else { WARN_COLOR };
                lines.push(Line::from(vec![
                    Span::styled(
                        if is_sel { "▌ " } else { "  " },
                        Style::new().fg(ACCENT).bg(bg),
                    ),
                    Span::styled(
                        &repo.name_with_owner,
                        Style::new().fg(Color::White).bg(bg),
                    ),
                    Span::styled(format!("  [{badge}]"), Style::new().fg(badge_color).bg(bg)),
                ]));
            }

            let scroll = (*selected as u16).saturating_sub(list_area.height.saturating_sub(2));
            frame.render_widget(Paragraph::new(lines).scroll((scroll, 0)), list_area);

            draw_palette_input(
                frame,
                input_area,
                &format!(" Search ({}/{}) ", filtered.len(), repos.len()),
                query,
                "<ENTER> Select",
            );
        }
        IssueModal::CreateRepo { value } => {
            let block = Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::new().fg(ACCENT))
                .title(Span::styled(
                    " Create Private Repository ",
                    Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
                ))
                .title_bottom(
                    Line::from(Span::styled(
                        " <ENTER> Create private repo · <ESC> Back ",
                        Style::new().fg(TEXT_DIM),
                    ))
                    .right_aligned(),
                );
            let inner = block.inner(area);
            frame.render_widget(block, area);

            let [info, input] =
                Layout::vertical([Constraint::Fill(1), Constraint::Length(3)]).areas(inner);
            frame.render_widget(
                Paragraph::new(vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        " Creates a new PRIVATE GitHub repo under your account for personal issues.",
                        Style::new().fg(TEXT_DIM),
                    )),
                    Line::from(Span::styled(
                        " Example: personal-issues",
                        Style::new().fg(TEXT_DIM),
                    )),
                ]),
                info,
            );
            draw_palette_input(frame, input, " Repository name ", value, "<ENTER> Create");
        }
        IssueModal::List {
            repo,
            items,
            selected,
        } => {
            let block = Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::new().fg(ACCENT))
                .title(Span::styled(
                    format!(" Personal Issues · {repo} "),
                    Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
                ))
                .title_top(
                    Line::from(Span::styled(
                        format!(" {} open ", items.len()),
                        Style::new().fg(OK_COLOR),
                    ))
                    .right_aligned(),
                )
                .title_bottom(
                    Line::from(Span::styled(
                        " n New · c Comment · x Close · o Open · s Repo · r Refresh · <ESC> Close ",
                        Style::new().fg(TEXT_DIM),
                    ))
                    .right_aligned(),
                );
            let inner = block.inner(area);
            frame.render_widget(block, area);

            if items.is_empty() {
                frame.render_widget(
                    Paragraph::new(vec![
                        Line::from(""),
                        Line::from(vec![
                            Span::styled("  No open issues yet. Press ", Style::new().fg(TEXT_DIM)),
                            Span::styled("n", Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)),
                            Span::styled(" to create one.", Style::new().fg(TEXT_DIM)),
                        ]),
                    ]),
                    inner,
                );
                return;
            }

            let mut lines = Vec::new();
            for (idx, item) in items.iter().enumerate() {
                let is_sel = idx == *selected;
                let bg = if is_sel { SELECT_BG } else { Color::Reset };
                lines.push(Line::from(vec![
                    Span::styled(
                        if is_sel { "▌ " } else { "  " },
                        Style::new().fg(ACCENT).bg(bg),
                    ),
                    Span::styled(
                        format!("#{:<4} ", item.number),
                        Style::new().fg(WARN_COLOR).bg(bg).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(&item.title, Style::new().fg(Color::White).bg(bg)),
                ]));
            }
            let scroll = (*selected as u16).saturating_sub(inner.height.saturating_sub(2));
            frame.render_widget(Paragraph::new(lines).scroll((scroll, 0)), inner);
        }
        IssueModal::NewIssue { repo, value } => {
            let block = Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::new().fg(ACCENT))
                .title(Span::styled(
                    format!(" New Issue · {repo} "),
                    Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
                ))
                .title_bottom(
                    Line::from(Span::styled(
                        " <ENTER> Create · <ESC> Back ",
                        Style::new().fg(TEXT_DIM),
                    ))
                    .right_aligned(),
                );
            let inner = block.inner(area);
            frame.render_widget(block, area);

            let [info, input] =
                Layout::vertical([Constraint::Fill(1), Constraint::Length(3)]).areas(inner);
            frame.render_widget(
                Paragraph::new(vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        " Filed in your personal issues repo with the current project tagged.",
                        Style::new().fg(TEXT_DIM),
                    )),
                ]),
                info,
            );
            draw_palette_input(frame, input, " Issue title ", value, "<ENTER> Create");
        }
        IssueModal::Comment {
            repo,
            number,
            title,
            value,
        } => {
            let block = Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::new().fg(ACCENT))
                .title(Span::styled(
                    format!(" Comment on #{number} · {repo} "),
                    Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
                ))
                .title_bottom(
                    Line::from(Span::styled(
                        " <ENTER> Post · <ESC> Back ",
                        Style::new().fg(TEXT_DIM),
                    ))
                    .right_aligned(),
                );
            let inner = block.inner(area);
            frame.render_widget(block, area);

            let [info, input] =
                Layout::vertical([Constraint::Fill(1), Constraint::Length(3)]).areas(inner);
            frame.render_widget(
                Paragraph::new(vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        format!(" #{number} {title}"),
                        Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
                    )),
                ]),
                info,
            );
            draw_palette_input(frame, input, " Comment ", value, "<ENTER> Post");
        }
    }
}

fn draw_diff(frame: &mut Frame, root: Rect, diff: &crate::app::DiffView) {
    let width = root.width.saturating_sub(6).max(40);
    let height = root.height.saturating_sub(4).max(12);
    let area = Rect {
        x: root.x + (root.width.saturating_sub(width)) / 2,
        y: root.y + (root.height.saturating_sub(height)) / 2,
        width,
        height,
    };

    frame.render_widget(Clear, area);

    let outer = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(BORDER_DIM))
        .title(Span::styled(
            format!(" {} ", diff.title),
            Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
        ))
        .title_bottom(
            Line::from(Span::styled(
                " Tab / h l switch pane · j/k move/scroll · <ESC> Close ",
                Style::new().fg(TEXT_DIM),
            ))
            .right_aligned(),
        );
    let inner = outer.inner(area);
    frame.render_widget(outer, area);

    let sidebar_w = 32.min(inner.width / 3).max(18);
    let [files_area, patch_area] =
        Layout::horizontal([Constraint::Length(sidebar_w), Constraint::Fill(1)]).areas(inner);

    let files_border = if diff.focus_files { ACCENT } else { BORDER_DIM };
    let files_block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(files_border))
        .title(Span::styled(
            format!(" Files ({}) ", diff.files.len()),
            Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
        ));
    let files_inner = files_block.inner(files_area);
    frame.render_widget(files_block, files_area);

    let fw = files_inner.width as usize;
    let mut file_lines = Vec::new();
    for (idx, f) in diff.files.iter().enumerate() {
        let selected = idx == diff.selected_file;
        let bg = if selected { SELECT_BG } else { Color::Reset };
        let stats = format!(" +{} -{}", f.added, f.removed);
        let max_name = fw.saturating_sub(stats.chars().count() + 2);
        let name = truncate_chars(&f.path, max_name);
        let pad = " ".repeat(fw.saturating_sub(1 + name.chars().count() + stats.chars().count()));
        file_lines.push(Line::from(vec![
            Span::styled(
                if selected { "▌" } else { " " },
                Style::new().fg(ACCENT).bg(bg),
            ),
            Span::styled(
                name,
                Style::new()
                    .fg(if selected { Color::White } else { TEXT_DIM })
                    .bg(bg),
            ),
            Span::styled(pad, Style::new().bg(bg)),
            Span::styled(format!(" +{}", f.added), Style::new().fg(OK_COLOR).bg(bg)),
            Span::styled(
                format!(" -{}", f.removed),
                Style::new().fg(Color::Rgb(247, 118, 142)).bg(bg),
            ),
        ]));
    }
    frame.render_widget(Paragraph::new(file_lines), files_inner);

    let patch_border = if !diff.focus_files { ACCENT } else { BORDER_DIM };
    let patch_title = diff
        .current_file()
        .map(|f| format!(" {} ", f.path))
        .unwrap_or_else(|| " Patch ".into());
    let patch_block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(patch_border))
        .title(Span::styled(
            patch_title,
            Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
        ));
    let patch_inner = patch_block.inner(patch_area);
    frame.render_widget(patch_block, patch_area);

    if let Some(file) = diff.current_file() {
        let styled: Vec<Line> = file
            .lines
            .iter()
            .map(|l| {
                let style =
                    if l.starts_with("+++") || l.starts_with("---") || l.starts_with("diff ") {
                        Style::new().fg(Color::White).add_modifier(Modifier::BOLD)
                    } else if l.starts_with("@@") {
                        Style::new().fg(CYAN)
                    } else if l.starts_with('+') {
                        Style::new().fg(OK_COLOR)
                    } else if l.starts_with('-') {
                        Style::new().fg(Color::Rgb(247, 118, 142))
                    } else {
                        Style::new().fg(TEXT_DIM)
                    };
                Line::from(Span::styled(l.as_str(), style))
            })
            .collect();
        frame.render_widget(Paragraph::new(styled).scroll((diff.scroll, 0)), patch_inner);
    }
}

fn draw_keys(frame: &mut Frame, root: Rect, query: &str) {
    let bindings: &[(&str, &str)] = &[
        ("j / k, ↓ / ↑", "Next / previous row"),
        ("Ctrl+D / Ctrl+U", "Jump 5 rows down / up in sidebar"),
        ("g / G", "First / last row"),
        ("J / K, Shift+↓/↑", "Reorder project or terminal"),
        ("Space, h / l", "Fold / unfold project"),
        ("Enter", "Open or focus terminal / browser / Ask"),
        ("n", "New terminal in project"),
        ("r", "Rename selected project / terminal"),
        ("p", "Toggle side-by-side panes"),
        ("x / u", "Close terminal / reopen it (resumes its Claude conversation when found)"),
        ("d / u", "Remove project ([Y]es/[N]o) / undo the last removal or close"),
        ("D / B", "Git diff panel / Brief all sessions"),
        ("I", "Open personal issues"),
        ("o", "Open URL in embedded browser"),
        ("a / A", "Ask assistant / Running Agents (RAM/CPU)"),
        ("v / Ctrl+Space", "Dictate PT/EN (works anywhere)"),
        ("Ctrl+G / Alt+V", "Vim Copy Mode (hjkl, E, v/V, y, o, s)"),
        ("Ctrl+K / Ctrl+J", "Scroll terminal up / down"),
        ("Ctrl+Y / Ctrl+R", "Ask: yank reply / read aloud"),
        ("S", "Search local agent skills"),
        ("t", "Translate text and browse translation history"),
        ("T", "Tag: move the selected terminal into a tag, or create a tag"),
        ("/", "Find a session by title, tag, project or linked thread (paste the Slack link)"),
        ("f", "Open the link attached to the selected terminal (asks for one if none)"),
        ("F", "Link: attach, change or remove the terminal's URL (e.g. a Slack thread)"),
        ("L", "Open internal event log"),
        ("Ctrl+A / Ctrl+H/L", "Swap focus (sidebar ↔ panes)"),
        ("Ctrl+Q", "Toggle sidebar"),
        ("= / + / > or - / <", "Grow / shrink sidebar (saved)"),
        ("Cmd+K / Ctrl+K / m", "Command palette"),
        ("?", "Show & search keybindings"),
        ("q", "Detach (keep terminals alive)"),
    ];

    let q = query.trim().to_ascii_lowercase();
    let filtered: Vec<&(&str, &str)> = bindings
        .iter()
        .filter(|(k, d)| {
            if q.is_empty() {
                return true;
            }
            let hay = format!("{k} {d}").to_ascii_lowercase();
            q.split_whitespace().all(|w| hay.contains(w))
        })
        .collect();

    let width = 68.min(root.width.saturating_sub(4));
    let height = 28.min(root.height.saturating_sub(4));
    let area = Rect {
        x: root.x + (root.width.saturating_sub(width)) / 2,
        y: root.y + (root.height.saturating_sub(height)) / 2,
        width,
        height,
    };

    frame.render_widget(Clear, area);

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(ACCENT))
        .title(Span::styled(
            format!(" Keys ({}/{}) ", filtered.len(), bindings.len()),
            Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
        ))
        .title_bottom(
            Line::from(Span::styled(
                " Type to filter · <ESC> Close ",
                Style::new().fg(TEXT_DIM),
            ))
            .right_aligned(),
        );

    let inner = block.inner(area);
    frame.render_widget(block, area);

    let [list_area, input_area] =
        Layout::vertical([Constraint::Fill(1), Constraint::Length(3)]).areas(inner);

    let mut lines = Vec::new();
    if filtered.is_empty() {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "  No matching keybindings.",
            Style::new().fg(TEXT_DIM),
        )));
    } else {
        for (key, desc) in filtered {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {key:<20}"),
                    Style::new().fg(ACCENT).add_modifier(Modifier::BOLD),
                ),
                Span::styled(*desc, Style::new().fg(Color::White)),
            ]));
        }
    }
    frame.render_widget(Paragraph::new(lines), list_area);

    draw_palette_input(frame, input_area, " Search keys ", query, "<ESC> Close");
}

fn draw_vim_input(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    input: &crate::input::VimInput,
    enter_hint: &str,
) {
    let (badge, badge_color) = if input.is_normal() {
        (" NOR ", WARN_COLOR)
    } else {
        (" INS ", OK_COLOR)
    };
    let border_color = if input.is_normal() {
        WARN_COLOR
    } else {
        BORDER_DIM
    };
    let block = Block::bordered()
        .border_style(Style::new().fg(border_color))
        .title(Span::styled(
            title,
            Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
        ))
        .title_top(
            Line::from(Span::styled(
                badge,
                Style::new().fg(badge_color).add_modifier(Modifier::BOLD),
            ))
            .right_aligned(),
        );
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let [left, right] =
        Layout::horizontal([Constraint::Fill(1), Constraint::Length(14)]).areas(inner);

    let before: String = input.chars[..input.cursor.min(input.chars.len())]
        .iter()
        .collect();
    let mut spans = vec![Span::styled(
        format!(" {before}"),
        Style::new().fg(Color::White),
    )];

    if input.is_normal() {
        if let Some(&ch) = input.chars.get(input.cursor) {
            let after: String = input.chars[input.cursor + 1..].iter().collect();
            spans.push(Span::styled(
                ch.to_string(),
                Style::new().bg(WARN_COLOR).fg(TAB_FG),
            ));
            spans.push(Span::styled(after, Style::new().fg(Color::White)));
        } else {
            spans.push(Span::styled(" ", Style::new().bg(WARN_COLOR).fg(TAB_FG)));
        }
    } else {
        let after: String = input.chars[input.cursor.min(input.chars.len())..]
            .iter()
            .collect();
        spans.push(Span::styled("_", Style::new().fg(ACCENT)));
        spans.push(Span::styled(after, Style::new().fg(Color::White)));
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), left);
    frame.render_widget(
        Paragraph::new(
            Line::from(Span::styled(
                format!("{enter_hint} "),
                Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
            ))
            .right_aligned(),
        ),
        right,
    );
}

fn draw_palette_input(frame: &mut Frame, area: Rect, title: &str, value: &str, enter_hint: &str) {
    let block = Block::bordered()
        .border_style(Style::new().fg(BORDER_DIM))
        .title(Span::styled(
            title,
            Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let [left, right] =
        Layout::horizontal([Constraint::Fill(1), Constraint::Length(14)]).areas(inner);

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(format!(" {value}"), Style::new().fg(Color::White)),
            Span::styled("_", Style::new().fg(ACCENT)),
        ])),
        left,
    );
    frame.render_widget(
        Paragraph::new(
            Line::from(Span::styled(
                format!("{enter_hint} "),
                Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
            ))
            .right_aligned(),
        ),
        right,
    );
}

fn terminal_status_line(
    session: &SessionSummary,
    row_width: usize,
    selected: Option<(Color, Color)>,
    indent: usize,
) -> Line<'static> {
    let bg = selected.map(|(_, b)| b).unwrap_or(Color::Reset);
    let is_browser = session.title.starts_with("🌐 ");
    let raw_title = session.title.strip_prefix("🌐 ").unwrap_or(&session.title);
    let (mark, mark_color) = if session.sleeping {
        ("☾", TEXT_DIM)
    } else if session.needs_attention {
        ("!", WARN_COLOR)
    } else if session.busy {
        ("●", OK_COLOR)
    } else {
        ("✓", TEXT_DIM)
    };
    let age = if is_browser {
        String::new()
    } else {
        format!("{} ", term::format_idle_age(session.idle_secs))
    };
    let number = if is_browser {
        String::new()
    } else {
        format!("{} ", session.id)
    };
    let prefix_len = if selected.is_some() { 6 } else { 7 } + indent + number.chars().count();
    let max_title = row_width.saturating_sub(prefix_len + age.chars().count() + 1);
    let title = truncate_chars(raw_title, max_title);

    let used = prefix_len + title.chars().count() + age.chars().count();
    let pad = " ".repeat(row_width.saturating_sub(used));

    let mut spans = Vec::new();
    if let Some((bar_color, _)) = selected {
        spans.push(Span::styled("▌", Style::new().fg(bar_color).bg(bg)));
        spans.push(Span::styled("  ", Style::new().bg(bg)));
    } else {
        spans.push(Span::styled("    ", Style::new().bg(bg)));
    }
    spans.push(Span::styled(" ".repeat(indent), Style::new().bg(bg)));
    if is_browser {
        spans.push(Span::styled("  🌐 ", Style::new().fg(CYAN).bg(bg)));
    } else {
        spans.push(Span::styled(
            format!("{mark} "),
            Style::new().fg(mark_color).bg(bg).add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            format!("{ICON_TERM} "),
            Style::new().fg(TEXT_DIM).bg(bg),
        ));
    }
    spans.push(Span::styled(
        number,
        Style::new().fg(CYAN).bg(bg).add_modifier(Modifier::BOLD),
    ));
    spans.push(Span::styled(title, Style::new().fg(Color::White).bg(bg)));
    spans.push(Span::styled(pad, Style::new().bg(bg)));
    spans.push(Span::styled(age, Style::new().fg(TEXT_DIM).bg(bg)));
    Line::from(spans)
}

fn tag_line(
    name: &str,
    collapsed: bool,
    count: usize,
    attention: bool,
    busy: bool,
    row_width: usize,
    selected: Option<Color>,
) -> Line<'static> {
    let bg = if selected.is_some() { SELECT_BG } else { Color::Reset };
    let caret = if collapsed { "▸" } else { "▾" };
    let (mark, mark_color) = if !collapsed {
        ("", TEXT_DIM)
    } else if attention {
        ("! ", WARN_COLOR)
    } else if busy {
        ("● ", OK_COLOR)
    } else {
        ("", TEXT_DIM)
    };
    let count_text = format!("{count} ");
    let prefix_len = if selected.is_some() { 3 } else { 4 } + 4;
    let max_name = row_width.saturating_sub(prefix_len + mark.chars().count() + count_text.chars().count() + 1);
    let label = truncate_chars(name, max_name);
    let used = prefix_len + label.chars().count() + mark.chars().count() + count_text.chars().count();
    let pad = " ".repeat(row_width.saturating_sub(used));

    let mut spans = Vec::new();
    if let Some(bar_color) = selected {
        spans.push(Span::styled("▌", Style::new().fg(bar_color).bg(bg)));
        spans.push(Span::styled("  ", Style::new().bg(bg)));
    } else {
        spans.push(Span::styled("    ", Style::new().bg(bg)));
    }
    spans.push(Span::styled(format!("{caret} # "), Style::new().fg(CYAN).bg(bg)));
    spans.push(Span::styled(
        label,
        Style::new().fg(CYAN).bg(bg).add_modifier(Modifier::BOLD),
    ));
    spans.push(Span::styled(pad, Style::new().bg(bg)));
    spans.push(Span::styled(
        mark,
        Style::new().fg(mark_color).bg(bg).add_modifier(Modifier::BOLD),
    ));
    spans.push(Span::styled(count_text, Style::new().fg(TEXT_DIM).bg(bg)));
    Line::from(spans)
}

fn truncate_chars(text: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    let keep = max.saturating_sub(1);
    let mut out: String = text.chars().take(keep).collect();
    out.push('…');
    out
}

fn usage_color(percent: u8) -> Color {
    if percent >= 85 {
        Color::Rgb(247, 118, 142)
    } else if percent >= 60 {
        WARN_COLOR
    } else {
        OK_COLOR
    }
}
