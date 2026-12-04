use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Wrap};

use crate::app::{App, Focus, SidebarRow};
use crate::daemon::SessionSummary;
use crate::palette::{GROUPS, GroupKind, Palette, PaletteMode};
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

    if let Some(palette) = &app.palette {
        draw_palette(frame, frame.area(), app, palette);
    } else if let Some(diff) = &app.diff_view {
        draw_diff(frame, frame.area(), diff);
    } else if app.show_keys {
        draw_keys(frame, frame.area());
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
        let proj_row = SidebarRow::Project(idx);
        let proj_selected = current == Some(proj_row);
        let color = project.color();
        let display_path = project.display_path();
        let proj_sessions = app.sessions_for_project(&project.path);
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

        let proj_start = lines.len() as u16;

        lines.push(Line::from(vec![
            Span::styled(" ● ", Style::new().fg(color)),
            Span::styled(
                &project.name,
                Style::new().fg(color).add_modifier(Modifier::BOLD),
            ),
        ]));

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

        if !is_collapsed && proj_sessions.is_empty() {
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
            for session in proj_sessions {
                let term_row = SidebarRow::Terminal {
                    project_idx: idx,
                    term_id: session.id,
                };
                let term_selected = current == Some(term_row);
                let t_start = lines.len() as u16;
                lines.push(terminal_status_line(
                    session,
                    row_width,
                    if term_selected {
                        Some((color, SELECT_BG))
                    } else {
                        None
                    },
                ));
                let t_end = lines.len() as u16;
                raw_rows.push((t_start, t_end, term_row));
                if term_selected {
                    selected_span = Some((t_start, t_end));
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
    let [tab_bar, pane] =
        Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(area);

    let (title_text, title_color, subtitle) = match app.selected_project() {
        Some(p) => {
            let sub = if let Some(s) = app.active_session() {
                let all = app.sessions_for_project(&p.path);
                if all.len() > 1 {
                    let pos = all.iter().position(|x| x.id == s.id).unwrap_or(0) + 1;
                    format!("{} [{pos}/{}]", s.title, all.len())
                } else {
                    s.title.clone()
                }
            } else {
                p.display_path()
            };
            (p.name.clone(), p.color(), sub)
        }
        None => ("paty".into(), ACCENT, "No projects yet".into()),
    };

    let pill = Line::from(vec![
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
    ]);
    frame.render_widget(Paragraph::new(pill), tab_bar);

    let border_color = if app.focus == Focus::Terminal {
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

    let scroll_offset = app
        .active_frame
        .as_ref()
        .map(|f| f.scroll_offset)
        .unwrap_or(0);

    if scroll_offset > 0 {
        block = block.title_top(
            Line::from(Span::styled(
                format!(" ↑ {scroll_offset} lines "),
                Style::new().fg(WARN_COLOR).add_modifier(Modifier::BOLD),
            ))
            .right_aligned(),
        );
    } else if app.focus == Focus::Terminal {
        block = block.title_top(
            Line::from(Span::styled(" Ctrl+A sidebar ", Style::new().fg(TEXT_DIM)))
                .right_aligned(),
        );
    }

    let inner = block.inner(pane);
    frame.render_widget(block, pane);

    app.hit.term_inner = inner;
    app.sync_pane_size(inner.height, inner.width);

    let show_cursor = app.focus == Focus::Terminal && app.palette.is_none();
    if let Some(term_frame) = &app.active_frame {
        term::render_frame(term_frame, frame, inner, show_cursor);
    } else {
        let hint = Line::from(vec![
            Span::styled(" Press ", Style::new().fg(TEXT_DIM)),
            Span::styled("Enter", Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)),
            Span::styled(" to open a terminal in this folder", Style::new().fg(TEXT_DIM)),
        ]);
        frame.render_widget(Paragraph::new(hint), inner);
    }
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
        if let Some(s) = session {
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
    let width = 76.min(root.width.saturating_sub(4));
    let height = 16.min(root.height.saturating_sub(4));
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
                let preview = group.preview();
                let right = format!("{} ", group.right_hint());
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
            frame.render_widget(Paragraph::new(rows), list_inner);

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
        PaletteMode::Prompt { title, value, .. } => {
            let prompt_block = Block::bordered()
                .border_style(Style::new().fg(BORDER_DIM))
                .title(Span::styled(
                    format!(" {title} "),
                    Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
                ));
            let prompt_inner = prompt_block.inner(list_area);
            frame.render_widget(prompt_block, list_area);
            frame.render_widget(
                Paragraph::new(Span::styled(
                    " Type below and press Enter to confirm.",
                    Style::new().fg(TEXT_DIM),
                )),
                prompt_inner,
            );

            draw_palette_input(frame, input_area, &format!(" {title} "), value, "<ENTER> Save");

            let hints = Line::from(vec![
                Span::styled(" <ENTER>", Style::new().fg(ACCENT)),
                Span::styled(" - Confirm, ", Style::new().fg(TEXT_DIM)),
                Span::styled("<ESC>", Style::new().fg(ACCENT)),
                Span::styled(" - Back", Style::new().fg(TEXT_DIM)),
            ]);
            frame.render_widget(Paragraph::new(hints), footer_area);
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

fn draw_keys(frame: &mut Frame, root: Rect) {
    let width = 58.min(root.width.saturating_sub(4));
    let height = 24.min(root.height.saturating_sub(4));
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
            " Keys ",
            Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
        ))
        .title_bottom(
            Line::from(Span::styled(" <ESC> Close ", Style::new().fg(TEXT_DIM))).right_aligned(),
        );

    let inner = block.inner(area);
    frame.render_widget(block, area);

    let bindings: &[(&str, &str)] = &[
        ("j / k, ↓ / ↑", "Next / previous project"),
        ("g / G", "First / last project"),
        ("J / K, Shift+↓/↑", "Move project down / up"),
        ("Space, h / l", "Fold / unfold project"),
        ("Enter", "Open or focus terminal"),
        ("n", "New terminal in project"),
        ("x", "Close selected terminal"),
        ("d", "Remove project from sidebar"),
        ("D", "Show git diff panel"),
        ("Ctrl+A / Ctrl+H/L", "Swap focus (sidebar ↔ terminal)"),
        ("Ctrl+Q", "Toggle sidebar"),
        ("Alt+= / Alt+-", "Grow / shrink sidebar"),
        ("Mouse / Shift+PgUp", "Scroll terminal history"),
        ("Cmd+K / Ctrl+K / m", "Command palette"),
        ("?", "Show this keys list"),
        ("q", "Detach (keep terminals alive)"),
    ];

    let mut lines = Vec::new();
    lines.push(Line::from(""));
    for (key, desc) in bindings {
        lines.push(Line::from(vec![
            Span::styled(
                format!("  {key:<20}"),
                Style::new().fg(ACCENT).add_modifier(Modifier::BOLD),
            ),
            Span::styled(*desc, Style::new().fg(Color::White)),
        ]));
    }
    frame.render_widget(Paragraph::new(lines), inner);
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
) -> Line<'static> {
    let bg = selected.map(|(_, b)| b).unwrap_or(Color::Reset);
    let (mark, mark_color) = if session.needs_attention {
        ("!", WARN_COLOR)
    } else if session.busy {
        ("●", OK_COLOR)
    } else {
        ("✓", TEXT_DIM)
    };
    let age = format!("{} ", term::format_idle_age(session.idle_secs));
    let prefix_len = if selected.is_some() { 6 } else { 7 };
    let max_title = row_width.saturating_sub(prefix_len + age.chars().count() + 1);
    let title = truncate_chars(&session.title, max_title);

    let used = prefix_len + title.chars().count() + age.chars().count();
    let pad = " ".repeat(row_width.saturating_sub(used));

    let mut spans = Vec::new();
    if let Some((bar_color, _)) = selected {
        spans.push(Span::styled("▌", Style::new().fg(bar_color).bg(bg)));
        spans.push(Span::styled("  ", Style::new().bg(bg)));
    } else {
        spans.push(Span::styled("    ", Style::new().bg(bg)));
    }
    spans.push(Span::styled(
        format!("{mark} "),
        Style::new().fg(mark_color).bg(bg).add_modifier(Modifier::BOLD),
    ));
    spans.push(Span::styled(format!("{ICON_TERM} "), Style::new().fg(TEXT_DIM).bg(bg)));
    spans.push(Span::styled(title, Style::new().fg(Color::White).bg(bg)));
    spans.push(Span::styled(pad, Style::new().bg(bg)));
    spans.push(Span::styled(age, Style::new().fg(TEXT_DIM).bg(bg)));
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
