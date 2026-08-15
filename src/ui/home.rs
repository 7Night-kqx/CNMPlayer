use crate::app::{App, HomeSidebarHit, HomeSidebarSection};
use crate::data::config::Language;
use crate::ui::page_lyrics;
use crate::ui::player_bar;
use crate::ui::render_key_hint;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub fn draw_home(frame: &mut Frame, app: &mut App) {
    app.clear_player_bar_hits();
    app.clear_content_hits();

    let size = frame.area();
    frame.render_widget(Block::default().style(base_bg_style(app)), size);

    if size.width < 32 || size.height < 12 {
        frame.render_widget(
            Paragraph::new(match app.config.language {
                Language::Zh => "终端窗口过小",
                Language::En => "Terminal too small",
            })
            .style(Style::default().fg(app.theme.color_subtext())),
            size,
        );
        return;
    }

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(1),
            Constraint::Length(player_bar::PLAYER_BAR_HEIGHT),
        ])
        .split(size);

    let (content_area, hint_area) = if app.config.show_hints {
        let split = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(1), Constraint::Length(1)])
            .split(rows[0]);
        (split[0], split[1])
    } else {
        (rows[0], Rect::default())
    };

    draw_tiles(frame, app, content_area);
    if app.config.page_lyrics {
        let panel_area = page_lyrics::overlay_panel_area(content_area);
        page_lyrics::draw_page_lyrics_panel(frame, app, panel_area);
    }
    if app.config.show_hints {
        draw_home_hint(frame, app, hint_area);
    }
    if app.home_sidebar.is_visible() {
        draw_home_sidebar(frame, app, rows[0]);
    }

    if let Some(ref pinned) = app.home_sidebar.pin_confirm {
        let name = app
            .home_sidebar
            .pin_name_buf
            .clone()
            .unwrap_or_else(|| pinned.title.clone());
        let (title, hint) = match app.config.language {
            Language::Zh => (
                format!("添加到主页：{}", name),
                "输入自定义名称，Enter 确定  Esc 取消",
            ),
            Language::En => (
                format!("Add to home: {}", name),
                "Type a name, Enter Confirm  Esc Cancel",
            ),
        };
        crate::ui::draw_confirm_dialog(frame, app, rows[0], &title, hint);
    } else if let Some(ref dir) = app.home_sidebar.local_delete_confirm {
        let (title, hint) = match app.config.language {
            Language::Zh => (
                format!("删除本地目录：{}？", dir),
                "Enter 确定（主页对应块一并移除）  Esc 取消",
            ),
            Language::En => (
                format!("Remove local directory: {}?", dir),
                "Enter Confirm (also removes its home tile)  Esc Cancel",
            ),
        };
        crate::ui::draw_confirm_dialog(frame, app, rows[0], &title, hint);
    } else if let Some(idx) = app.home_sidebar.collected_unsubscribe_confirm {
        let title = app
            .home_sidebar
            .collected_playlists
            .get(idx)
            .map(|p| p.title.clone())
            .unwrap_or_default();
        let (title, hint) = match app.config.language {
            Language::Zh => (
                format!("取消收藏歌单：{}？", title),
                "Enter 确定（主页对应块一并移除）  Esc 取消",
            ),
            Language::En => (
                format!("Unsubscribe playlist: {}?", title),
                "Enter Confirm (also removes its home tile)  Esc Cancel",
            ),
        };
        crate::ui::draw_confirm_dialog(frame, app, rows[0], &title, hint);
    } else if app.home.delete_confirm.is_some() {
        let (title, hint) = match app.config.language {
            Language::Zh => ("从主页移除该块？", "Enter 确定  Esc 取消"),
            Language::En => ("Remove this tile from home?", "Enter Confirm  Esc Cancel"),
        };
        crate::ui::draw_confirm_dialog(frame, app, rows[0], title, hint);
    } else if app.home.collect_confirm.is_some() {
        let (title, hint) = match app.config.language {
            Language::Zh => ("收藏该歌单？", "Enter 确认收藏并添加主页  Esc 取消"),
            Language::En => (
                "Collect this playlist?",
                "Enter to collect & add to home  Esc Cancel",
            ),
        };
        crate::ui::draw_confirm_dialog(frame, app, rows[0], title, hint);
    }

    player_bar::draw_collapsed_player_bar(frame, app, rows[1]);
}

fn draw_tiles(frame: &mut Frame, app: &mut App, area: Rect) {
    let margin = ratatui::layout::Margin {
        horizontal: 1,
        vertical: 1,
    };
    let inner = area.inner(margin);
    if inner.width < 14 || inner.height < 8 {
        return;
    }

    let tile_h = app
        .config
        .home_tile_height
        .min(inner.height.saturating_sub(1))
        .max(6);
    let tile_w = tile_h.saturating_mul(2).saturating_add(4);
    let col_step = tile_w.saturating_add(2);
    let row_step = tile_h.saturating_add(1);
    let columns = usize::from((inner.width / col_step).max(1));
    app.home.set_columns(columns);

    let visible_rows = usize::from((inner.height / row_step).max(1));
    app.home.set_visible_rows(visible_rows);
    let row_offset = app.home.effective_scroll_row_offset();

    for index in 0..app.home.tiles.len() {
        let virtual_index = home_real_to_virtual_index(index, columns, app.home.pinned_tile_count);
        let row = virtual_index / columns;
        if row < row_offset {
            continue;
        }
        let visual_row = row - row_offset;
        if visual_row >= visible_rows {
            continue;
        }
        let col = virtual_index % columns;
        let x = inner.x + (col as u16) * col_step;
        let y = inner.y + (visual_row as u16) * row_step;
        if x >= inner.x + inner.width || y >= inner.y + inner.height {
            continue;
        }

        let rect = Rect {
            x,
            y,
            width: tile_w.min(inner.x + inner.width - x),
            height: tile_h.min(inner.y + inner.height - y),
        };

        app.push_home_tile_hit(
            crate::app::HitRect {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
            },
            index,
        );

        let focused = index == app.home.focused_idx;
        let tile_bg = if focused {
            app.theme.color_surface()
        } else {
            app.theme.color_base()
        };
        let tile_style = if app.config.transparent_background {
            Style::default()
        } else {
            Style::default().bg(tile_bg)
        };
        let border_style = if focused {
            Style::default()
                .fg(app.theme.color_accent())
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(app.theme.color_surface())
        };

        frame.render_widget(
            Block::default()
                .borders(Borders::ALL)
                .border_style(border_style)
                .style(tile_style),
            rect,
        );

        let inner_rect = rect.inner(ratatui::layout::Margin {
            horizontal: 1,
            vertical: 1,
        });
        if inner_rect.width < 2 || inner_rect.height < 2 {
            continue;
        }

        let text_rows = if inner_rect.height >= 4 { 2 } else { 1 };
        let cover_height = inner_rect.height.saturating_sub(text_rows);
        let cover_rect = Rect {
            x: inner_rect.x,
            y: inner_rect.y,
            width: inner_rect.width,
            height: cover_height,
        };
        let text_rect = Rect {
            x: inner_rect.x,
            y: inner_rect.y + cover_height,
            width: inner_rect.width,
            height: text_rows,
        };

        if !cover_rect.is_empty() {
            let draw_ascii = app.draw_ascii();
            let text_style = if focused {
                Style::default().fg(app.theme.color_accent2())
            } else {
                Style::default().fg(app.theme.color_text())
            };
            app.home.tiles[index].cover.render(
                frame,
                &mut app.graphics_picker,
                cover_rect,
                text_style,
                None,
                draw_ascii,
                false,
            );
        }

        let (title, subtitle) = {
            let tile = &app.home.tiles[index];
            (tile.title.clone(), tile.subtitle.clone())
        };

        let title_style = if focused {
            Style::default()
                .fg(app.theme.color_accent2())
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(app.theme.color_text())
        };
        let subtitle_style = Style::default().fg(app.theme.color_subtext());

        let mut lines = vec![Line::from(Span::styled(title, title_style))];
        if text_rows > 1 {
            lines.push(Line::from(Span::styled(subtitle, subtitle_style)));
        }

        let content = Paragraph::new(lines)
            .wrap(Wrap { trim: true })
            .alignment(Alignment::Center);

        frame.render_widget(content, text_rect);
    }
}

fn home_real_to_virtual_index(index: usize, columns: usize, pinned_count: usize) -> usize {
    let cols = columns.max(1);
    if index < pinned_count {
        index
    } else {
        let pinned_rows_end = pinned_count.div_ceil(cols) * cols;
        pinned_rows_end + (index - pinned_count)
    }
}

fn draw_home_hint(frame: &mut Frame, app: &App, area: Rect) {
    render_key_hint(
        frame,
        app,
        area,
        &[
            ("Enter 打开", "Enter open", "Enter"),
            ("搜索", "Search", app.config.keybind_search_box.as_str()),
            ("刷新", "Refresh", app.config.keybind_list_refresh.as_str()),
            ("设置", "Settings", app.config.keybind_settings.as_str()),
            ("侧边栏", "Sidebar", app.config.keybind_sidebar.as_str()),
            ("全屏", "Fullscreen", app.config.keybind_fullscreen.as_str()),
            ("退出", "Quit", app.config.keybind_quit.as_str()),
        ],
    );
}

fn draw_home_sidebar(frame: &mut Frame, app: &mut App, area: Rect) {
    if area.width < 20 || area.height < 8 {
        return;
    }

    let max_width = (area.width / 3).max(24).min(area.width);
    app.set_home_sidebar_anim_span_cells(max_width);
    let progress = app.home_sidebar.anim_progress.clamp(0.0, 1.0);
    let width = ((max_width as f32) * progress).round() as u16;
    if width < 12 {
        return;
    }

    let sidebar = Rect {
        x: area.x,
        y: area.y,
        width,
        height: area.height,
    };

    frame.render_widget(Clear, sidebar);

    app.set_home_sidebar_panel_hit(Some(crate::app::HitRect {
        x: sidebar.x,
        y: sidebar.y,
        width: sidebar.width,
        height: sidebar.height,
    }));

    let title = match app.config.language {
        Language::Zh => "主页侧边栏",
        Language::En => "Home Sidebar",
    };

    let panel_style = Style::default()
        .fg(app.theme.color_subtext())
        .bg(app.theme.color_surface());

    frame.render_widget(
        Block::default()
            .borders(Borders::ALL)
            .title(Line::from(Span::styled(
                title,
                Style::default().fg(app.theme.color_subtext()),
            )))
            .border_style(Style::default().fg(app.theme.color_subtext()))
            .style(panel_style),
        sidebar,
    );

    let inner = sidebar.inner(ratatui::layout::Margin {
        horizontal: 1,
        vertical: 1,
    });
    if inner.width < 8 || inner.height < 4 {
        return;
    }

    let user_name = if app.home_sidebar.user_name.trim().is_empty() {
        match app.config.language {
            Language::Zh => "未识别用户".to_string(),
            Language::En => "Unknown User".to_string(),
        }
    } else {
        app.home_sidebar.user_name.clone()
    };

    let signature = app.home_sidebar.signature.trim().to_string();
    let has_signature = !signature.is_empty();
    let status_height = 1;
    let has_avatar = app.home_sidebar.avatar_cover.image.is_some();
    let avatar_size: u16 = 3;
    let profile_rows = if has_avatar { avatar_size } else { 1 };
    let header_height = (profile_rows + status_height)
        .min(inner.height.saturating_sub(4).max(1))
        .max(1);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(header_height), Constraint::Min(1)])
        .split(inner);

    let status = if app.home_sidebar.loading {
        match app.config.language {
            Language::Zh => "正在同步歌单...".to_string(),
            Language::En => "Syncing playlists...".to_string(),
        }
    } else if app.home_sidebar.status_line.trim().is_empty() {
        match app.config.language {
            Language::Zh => "Ctrl+上下切换分区 上下选择 Enter进入 d删除本地路径 Esc收起".to_string(),
            Language::En => {
                "Ctrl+Up/Down switch section, Up/Down select, Enter open, d delete local dir, Esc collapse"
                    .to_string()
            }
        }
    } else {
        app.home_sidebar.status_line.clone()
    };

    let text_color = app.theme.color_text();
    let subtext = app.theme.color_subtext();

    if has_avatar {
        let draw_ascii = app.draw_ascii();
        let avatar_area = Rect {
            x: chunks[0].x,
            y: chunks[0].y,
            width: avatar_size.saturating_mul(2).min(chunks[0].width),
            height: avatar_size.min(chunks[0].height),
        };
        let name_area = Rect {
            x: chunks[0].x.saturating_add(avatar_area.width.saturating_add(1)),
            y: chunks[0].y,
            width: chunks[0].width.saturating_sub(avatar_area.width.saturating_add(1)),
            height: chunks[0].height,
        };

        app.home_sidebar.avatar_cover.render(
            frame,
            &mut app.graphics_picker,
            avatar_area,
            Style::default().fg(text_color),
            None,
            draw_ascii,
            false,
        );

        let mut header_lines: Vec<Line> = Vec::new();

        let level_w = if app.home_sidebar.user_level > 0 {
            format!(" Lv.{}", app.home_sidebar.user_level).width()
        } else {
            0
        };
        let vip_w = if app.home_sidebar.vip_type > 0 { 4 } else { 0 };
        let name_w = name_area
            .width
            .saturating_sub((level_w + vip_w) as u16);
        let clipped_name = clip_to_display_width(&user_name, name_w.max(1) as usize);

        let mut name_line = Line::default();
        name_line.spans.push(Span::styled(
            clipped_name,
            Style::default().fg(text_color).add_modifier(Modifier::BOLD),
        ));
        if app.home_sidebar.user_level > 0 {
            name_line.spans.push(Span::styled(
                format!(" Lv.{}", app.home_sidebar.user_level),
                Style::default().fg(app.theme.color_accent3()),
            ));
        }
        if app.home_sidebar.vip_type > 0 {
            name_line.spans.push(Span::styled(
                " VIP",
                Style::default()
                    .fg(app.theme.color_accent2())
                    .add_modifier(Modifier::BOLD),
            ));
        }
        header_lines.push(name_line);

        let mut line_idx = 1usize;
        if has_signature && line_idx < header_height as usize {
            header_lines.push(Line::from(Span::styled(
                signature,
                Style::default().fg(subtext),
            )));
            line_idx += 1;
        }
        if line_idx < header_height as usize {
            header_lines.push(Line::from(Span::styled(status, Style::default().fg(subtext))));
        }

        frame.render_widget(Paragraph::new(header_lines), name_area);
    } else {
        let mut header_lines: Vec<Line> = Vec::new();

        let level_w = if app.home_sidebar.user_level > 0 {
            format!(" Lv.{}", app.home_sidebar.user_level).width()
        } else {
            0
        };
        let vip_w = if app.home_sidebar.vip_type > 0 { 4 } else { 0 };
        let name_w = inner.width.saturating_sub((level_w + vip_w) as u16);
        let clipped_name = clip_to_display_width(&user_name, name_w.max(1) as usize);

        let mut name_line = Line::default();
        name_line.spans.push(Span::styled(
            clipped_name,
            Style::default().fg(text_color).add_modifier(Modifier::BOLD),
        ));
        if app.home_sidebar.user_level > 0 {
            name_line.spans.push(Span::styled(
                format!(" Lv.{}", app.home_sidebar.user_level),
                Style::default().fg(app.theme.color_accent3()),
            ));
        }
        if app.home_sidebar.vip_type > 0 {
            name_line.spans.push(Span::styled(
                " VIP",
                Style::default()
                    .fg(app.theme.color_accent2())
                    .add_modifier(Modifier::BOLD),
            ));
        }
        header_lines.push(name_line);

        let mut line_idx = 1usize;
        if has_signature && line_idx < header_height as usize {
            header_lines.push(Line::from(Span::styled(
                signature,
                Style::default().fg(subtext),
            )));
            line_idx += 1;
        }
        if line_idx < header_height as usize {
            header_lines.push(Line::from(Span::styled(status, Style::default().fg(subtext))));
        }

        frame.render_widget(Paragraph::new(header_lines), chunks[0]);
    }

    let local_library_count = app.local_library.library.len();
    let local_is_empty = local_library_count == 0;

    let section_constraints = if inner.height >= 16 {
        [
            Constraint::Max(10),
            Constraint::Max(10),
            Constraint::Min(3),
        ]
    } else {
        [
            Constraint::Percentage(34),
            Constraint::Percentage(33),
            Constraint::Percentage(33),
        ]
    };
    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints(section_constraints)
        .split(chunks[1]);

    let created_items = app.home_sidebar.created_playlists.clone();
    let collected_items = app.home_sidebar.collected_playlists.clone();

    draw_home_sidebar_section(
        frame,
        app,
        sections[0],
        match app.config.language {
            Language::Zh => "用户创建的歌单",
            Language::En => "Created Playlists",
        },
        &created_items,
        HomeSidebarSection::Created,
    );

    draw_home_sidebar_section(
        frame,
        app,
        sections[1],
        match app.config.language {
            Language::Zh => "用户收藏的歌单",
            Language::En => "Collected Playlists",
        },
        &collected_items,
        HomeSidebarSection::Collected,
    );

    draw_home_sidebar_local_section(frame, app, sections[2], local_library_count, local_is_empty);
}

fn draw_home_sidebar_section(
    frame: &mut Frame,
    app: &mut App,
    area: Rect,
    title: &str,
    items: &[crate::app::HomeSidebarPlaylist],
    section: HomeSidebarSection,
) {
    if area.width < 6 || area.height < 3 {
        return;
    }

    let section_focused = app.home_sidebar.expanded && app.home_sidebar.focused_section == section;
    let section_title_style = if section_focused {
        Style::default()
            .fg(app.theme.color_accent2())
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(app.theme.color_subtext())
    };

    frame.render_widget(
        Block::default().style(Style::default().bg(app.theme.color_surface())),
        area,
    );

    let title_line_area = Rect {
        x: area.x.saturating_sub(1),
        y: area.y,
        width: area.width.saturating_add(2),
        height: 1,
    };
    if title_line_area.width > 2 {
        let line_width = usize::from(title_line_area.width);
        let title_max = line_width.saturating_sub(2);
        let clipped_title = clip_to_display_width(title, title_max.max(1));
        let used = 2 + display_width(&clipped_title);
        let dash_count = line_width.saturating_sub(used);
        let connector_style = Style::default().fg(app.theme.color_subtext());

        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("├", connector_style),
                Span::styled(clipped_title, section_title_style),
                Span::styled("─".repeat(dash_count), connector_style),
                Span::styled("┤", connector_style),
            ]))
            .style(Style::default().bg(app.theme.color_surface())),
            title_line_area,
        );
    }

    let inner = Rect {
        x: area.x.saturating_add(1),
        y: area.y.saturating_add(1),
        width: area.width.saturating_sub(2),
        height: area.height.saturating_sub(1),
    };
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let mut lines = Vec::new();
    if items.is_empty() {
        lines.push(Line::from(Span::styled(
            match app.config.language {
                Language::Zh => "暂无歌单",
                Language::En => "No playlists",
            },
            Style::default().fg(app.theme.color_subtext()),
        )));
    } else {
        let max_rows = inner.height as usize;
        if max_rows == 0 {
            return;
        }
        let total = items.len();
        let focus_idx = if section_focused {
            app.home_sidebar.focused_index.min(total.saturating_sub(1))
        } else {
            0
        };
        let mut start = if total <= max_rows {
            0
        } else {
            app.home_sidebar
                .section_scroll_offset(section)
                .min(total.saturating_sub(max_rows))
        };

        if total > max_rows {
            if focus_idx < start {
                start = focus_idx;
            } else if focus_idx >= start.saturating_add(max_rows) {
                start = focus_idx + 1 - max_rows;
            }
            start = start.min(total.saturating_sub(max_rows));
        }
        app.home_sidebar.set_section_scroll_offset(section, start);

        for (visual_idx, item) in items.iter().skip(start).take(max_rows).enumerate() {
            let idx = start + visual_idx;
            let left = if item.creator.trim().is_empty() {
                format!("{:02}. {}", idx + 1, item.title)
            } else {
                format!("{:02}. {} - {}", idx + 1, item.title, item.creator)
            };
            let right = match app.config.language {
                Language::Zh => format!("{}首", item.track_count),
                Language::En => format!("{}", item.track_count),
            };

            let reserved = display_width(&right) + 1;
            let left_max = usize::from(inner.width).saturating_sub(reserved);
            let clipped_left = clip_to_display_width(&left, left_max);
            let used = display_width(&clipped_left) + display_width(&right);
            let spaces = usize::from(inner.width).saturating_sub(used).max(1);
            let is_focused = section_focused && idx == app.home_sidebar.focused_index;

            app.push_home_sidebar_playlist_hit(
                crate::app::HitRect {
                    x: inner.x,
                    y: inner.y + visual_idx as u16,
                    width: inner.width,
                    height: 1,
                },
                HomeSidebarHit {
                    section,
                    index: idx,
                },
            );

            let text_style = if is_focused {
                Style::default()
                    .fg(app.theme.color_base())
                    .bg(app.theme.color_accent())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(app.theme.color_text())
            };
            let right_style = if is_focused {
                Style::default()
                    .fg(app.theme.color_base())
                    .bg(app.theme.color_accent())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(app.theme.color_subtext())
            };

            lines.push(Line::from(vec![
                Span::styled(clipped_left, text_style),
                Span::styled(" ".repeat(spaces), text_style),
                Span::styled(right, right_style),
            ]));
        }
    }

    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(app.theme.color_surface())),
        inner,
    );
}

fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

fn clip_to_display_width(text: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }

    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let w = ch.width().unwrap_or(0);
        if used + w > max_width {
            break;
        }
        out.push(ch);
        used += w;
    }
    out
}

fn draw_home_sidebar_local_section(
    frame: &mut Frame,
    app: &mut App,
    area: Rect,
    _local_library_count: usize,
    _local_is_empty: bool,
) {
    if area.width < 6 || area.height < 3 {
        return;
    }

    let section_focused = app.home_sidebar.expanded
        && app.home_sidebar.focused_section == HomeSidebarSection::LocalLibrary;
    let section_title_style = if section_focused {
        Style::default()
            .fg(app.theme.color_accent2())
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(app.theme.color_subtext())
    };

    frame.render_widget(
        Block::default().style(Style::default().bg(app.theme.color_surface())),
        area,
    );

    let title_line_area = Rect {
        x: area.x.saturating_sub(1),
        y: area.y,
        width: area.width.saturating_add(2),
        height: 1,
    };
    if title_line_area.width > 2 {
        let line_width = usize::from(title_line_area.width);
        let title = match app.config.language {
            Language::Zh => "本地音乐",
            Language::En => "Local Music",
        };
        let title_max = line_width.saturating_sub(2);
        let clipped_title = clip_to_display_width(title, title_max.max(1));
        let used = 2 + display_width(&clipped_title);
        let dash_count = line_width.saturating_sub(used);
        let connector_style = Style::default().fg(app.theme.color_subtext());

        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("├", connector_style),
                Span::styled(clipped_title, section_title_style),
                Span::styled("─".repeat(dash_count), connector_style),
                Span::styled("┤", connector_style),
            ]))
            .style(Style::default().bg(app.theme.color_surface())),
            title_line_area,
        );
    }

    let inner = Rect {
        x: area.x.saturating_add(1),
        y: area.y.saturating_add(1),
        width: area.width.saturating_sub(2),
        height: area.height.saturating_sub(1),
    };
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let dirs = app.home_sidebar.local_dirs.clone();
    let counts = app.home_sidebar.local_dir_counts.clone();
    let total_count: usize = counts.values().sum();

    let mut lines = Vec::new();
    let total_items = dirs.len() + 2;
    let max_rows = inner.height as usize;
    if max_rows == 0 {
        return;
    }

    let focus_idx = if section_focused {
        app.home_sidebar.focused_index.min(total_items.saturating_sub(1))
    } else {
        0
    };
    let mut start = if total_items <= max_rows {
        0
    } else {
        app.home_sidebar
            .section_scroll_offset(HomeSidebarSection::LocalLibrary)
            .min(total_items.saturating_sub(max_rows))
    };

    if total_items > max_rows {
        if focus_idx < start {
            start = focus_idx;
        } else if focus_idx >= start.saturating_add(max_rows) {
            start = focus_idx + 1 - max_rows;
        }
        start = start.min(total_items.saturating_sub(max_rows));
    }
    app.home_sidebar.set_section_scroll_offset(HomeSidebarSection::LocalLibrary, start);

    for i in start..start.saturating_add(max_rows).min(total_items) {
        let vis_idx = i - start;
        let y = inner.y + vis_idx as u16;
        if y >= inner.y + inner.height {
            break;
        }

        let is_focused = section_focused && i == app.home_sidebar.focused_index;

        app.push_home_sidebar_playlist_hit(
            crate::app::HitRect {
                x: inner.x,
                y,
                width: inner.width,
                height: 1,
            },
            HomeSidebarHit {
                section: HomeSidebarSection::LocalLibrary,
                index: i,
            },
        );

        let (left, right) = if i == 0 {
            let count_str = match app.config.language {
                Language::Zh => format!("{}首", total_count),
                Language::En => format!("{}", total_count),
            };
            let label = match app.config.language {
                Language::Zh => "所有本地音乐".into(),
                Language::En => "All Local Music".into(),
            };
            (label, count_str)
        } else if i <= dirs.len() {
            let dir = &dirs[i - 1];
            let count = counts.get(dir).copied().unwrap_or(0);
            let count_str = match app.config.language {
                Language::Zh => format!("{}首", count),
                Language::En => format!("{}", count),
            };
            (dir.clone(), count_str)
        } else {
            let adding = app.home_sidebar.adding_local_dir.is_some();
            let label = if adding {
                let input = app.home_sidebar.adding_local_dir.as_ref().unwrap();
                if input.is_empty() {
                    match app.config.language {
                        Language::Zh => "输入路径后按 Enter".into(),
                        Language::En => "Type path then Enter".into(),
                    }
                } else {
                    input.clone()
                }
            } else {
                match app.config.language {
                    Language::Zh => "添加路径...".into(),
                    Language::En => "Add path...".into(),
                }
            };
            (label, String::new())
        };

        let reserved = display_width(&right) + 1;
        let left_max = usize::from(inner.width).saturating_sub(reserved);
        let clipped_left = clip_to_display_width(&left, left_max);
        let used = display_width(&clipped_left) + display_width(&right);
        let spaces = usize::from(inner.width).saturating_sub(used).max(1);

        let text_style = if is_focused {
            Style::default()
                .fg(app.theme.color_base())
                .bg(app.theme.color_accent())
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(app.theme.color_text())
        };
        let right_style = if is_focused {
            Style::default()
                .fg(app.theme.color_base())
                .bg(app.theme.color_accent())
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(app.theme.color_subtext())
        };

        let span_left = Span::styled(clipped_left, text_style);
        let span_right = if right.is_empty() {
            Span::styled(String::new(), text_style)
        } else {
            Span::styled(right, right_style)
        };

        lines.push(Line::from(vec![
            span_left,
            Span::styled(" ".repeat(spaces), text_style),
            span_right,
        ]));
    }

    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(app.theme.color_surface())),
        inner,
    );
}

fn base_bg_style(app: &App) -> Style {
    if app.config.transparent_background {
        Style::default()
    } else {
        Style::default().bg(app.theme.color_base())
    }
}
