use crate::app::App;
use crate::data::config::Language;
use crate::ui::render_key_hint;
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub fn draw_queue_panel(frame: &mut Frame, app: &mut App, area: Rect) {
    if area.width < 20 || area.height < 8 {
        return;
    }

    let max_width = (area.width / 3).max(24).min(area.width);
    app.queue_panel_anim_span_cells = max_width;
    let progress = app.queue_panel.anim_progress.clamp(0.0, 1.0);
    let width = ((max_width as f32) * progress).round() as u16;
    if width < 12 {
        return;
    }

    let panel = Rect {
        x: area.x,
        y: area.y,
        width,
        height: area.height,
    };

    frame.render_widget(Clear, panel);

    let total = app.queue_lock().tracks.len();
    let frozen = app.queue_lock().filter_frozen;
    let original = if frozen {
        app.queue_lock().filter_backup.len()
    } else {
        total
    };
    let (filtered, original) = (total, original);
    let title = if filtered < original {
        match app.config.language {
            Language::Zh => format!("播放队列 ({}/{})", filtered, original),
            Language::En => format!("Playlist ({}/{})", filtered, original),
        }
    } else {
        match app.config.language {
            Language::Zh => format!("播放队列 ({})", total),
            Language::En => format!("Playlist ({})", total),
        }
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
        panel,
    );

    let inner = panel.inner(ratatui::layout::Margin {
        horizontal: 1,
        vertical: 1,
    });
    if inner.width < 8 || inner.height < 4 {
        return;
    }

    let show_cover = app.queue_panel_cover.image.is_some();
    let (cover_area, separator_area, list_area) = if show_cover && inner.height >= 10 {
        let cover_h = ((inner.height as f32) / 3.0).round() as u16;
        let cover_h = cover_h.clamp(3, inner.height.saturating_sub(5));
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(cover_h), Constraint::Length(1), Constraint::Min(1)])
            .split(inner);
        (chunks[0], chunks[1], chunks[2])
    } else {
        (Rect::default(), Rect::default(), inner)
    };

    if !cover_area.is_empty() {
        // Square cover centered like the tmplayer playlist panel.
        let cover_rect = cover_rect_in_area(cover_area);
        if !cover_rect.is_empty() {
            let text_style = Style::default().fg(app.theme.color_text());
            let bg = if app.config.transparent_background {
                None
            } else {
                Some(Style::default().bg(app.theme.color_surface()))
            };
            let draw_ascii = app.draw_ascii();
            let animating = app.queue_panel.anim_progress > 0.01 && app.queue_panel.anim_progress < 0.999;
            app.queue_panel_cover.render(
                frame,
                &mut app.graphics_picker,
                cover_rect,
                text_style,
                bg,
                draw_ascii,
                animating,
            );
        }
    }

    if !separator_area.is_empty() {
        let line = "─".repeat(separator_area.width as usize);
        frame.render_widget(
            Paragraph::new(line).style(
                Style::default()
                    .fg(app.theme.color_subtext())
                    .bg(app.theme.color_surface()),
            ),
            separator_area,
        );
    }

    draw_queue_list(frame, app, list_area);

    if app.queue_panel.confirm_restore {
        draw_restore_confirm(frame, app, panel);
    }
}

/// Visual-square cover region (terminal glyphs are ~2:1 wide/tall), matching the
/// tmplayer playlist panel's `cover_rect_in_area`.
fn cover_rect_in_area(area: Rect) -> Rect {
    let pad_h = 2u16;
    let avail_w = area.width.saturating_sub(pad_h.saturating_mul(2));
    let avail_h = area.height;

    let max_h_by_w = (avail_w / 2).max(1);
    let cover_h = avail_h.min(max_h_by_w).max(1);
    let cover_w = (cover_h.saturating_mul(2)).min(avail_w).max(2);

    let x = area.x + (area.width.saturating_sub(cover_w)) / 2;
    let y = area.y + (area.height.saturating_sub(cover_h)) / 2;
    Rect {
        x,
        y,
        width: cover_w,
        height: cover_h,
    }
}

fn draw_restore_confirm(frame: &mut Frame, app: &mut App, area: Rect) {
    let (title, hint) = match app.config.language {
        Language::Zh => ("返回原来的播放列表？", "Enter 确定  Esc 取消"),
        Language::En => ("Return to the original playlist?", "Enter Confirm  Esc Cancel"),
    };
    let title_w = title.chars().count() as u16;
    let hint_w = hint.chars().count() as u16;
    let w = (title_w.max(hint_w) + 4).min(area.width.saturating_sub(2));
    if w < 10 {
        return;
    }
    let h = 4u16;
    let x = area.x + (area.width.saturating_sub(w)) / 2;
    let y = area.y + (area.height.saturating_sub(h)) / 2;
    let dialog = Rect { x, y, width: w, height: h };

    let dialog_style = Style::default()
        .fg(app.theme.color_text())
        .bg(app.theme.color_surface());
    frame.render_widget(Clear, dialog);
    frame.render_widget(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(app.theme.color_accent()))
            .style(dialog_style),
        dialog,
    );

    let inner = dialog.inner(ratatui::layout::Margin {
        horizontal: 2,
        vertical: 1,
    });
    let lines = [
        Line::styled(
            title,
            Style::default()
                .fg(app.theme.color_text())
                .add_modifier(Modifier::BOLD),
        ),
        Line::styled(
            hint,
            Style::default().fg(app.theme.color_subtext()),
        ),
    ];
    frame.render_widget(Paragraph::new(lines.to_vec()).style(dialog_style), inner);
}

fn draw_queue_list(frame: &mut Frame, app: &mut App, list_area: Rect) {
    if list_area.width < 6 || list_area.height < 1 {
        return;
    }

    let indices = app.queue_panel_visible_indices();
    let total = indices.len();

    let search_rows: u16 = 1;
    let footer_rows: u16 = 2;
    let list_rows = list_area.height.saturating_sub(footer_rows + search_rows);
    if list_rows == 0 {
        return;
    }

    if total == 0 {
        let text = match app.config.language {
            Language::Zh => "(空)",
            Language::En => "(empty)",
        };
        frame.render_widget(
            Paragraph::new(text).style(Style::default().fg(app.theme.color_subtext())),
            Rect {
                x: list_area.x,
                y: list_area.y,
                width: list_area.width,
                height: list_rows,
            },
        );
    } else {
        let sel_pos = indices
            .iter()
            .position(|&i| i == app.queue_panel.selected)
            .unwrap_or(0);
        let visible = list_rows as usize;
        let mut start = 0usize;
        if visible > 0 && total > visible {
            if sel_pos >= visible {
                start = sel_pos + 1 - visible;
            }
            start = start.min(total - visible);
        }
        let end = if visible == 0 {
            0
        } else {
            (start + visible).min(total)
        };
        app.queue_panel.scroll_offset = start;

        let width = list_area.width as usize;
        for (row, idx) in (start..end).enumerate() {
            let orig = indices[idx];
            let (title, is_current, is_next_up) = {
                let queue = app.queue_lock();
                let Some(track) = queue.tracks.get(orig) else {
                    continue;
                };
                (
                    track.title.clone(),
                    queue.index == Some(orig),
                    queue.next_up_song_id.as_deref() == Some(track.song_id.as_str()),
                )
            };
            let tag = if is_next_up { " ▶N " } else { "" };
            let raw = format!("{:02}.{}{}", orig + 1, tag, title);
            let label = clip_with_ellipsis(&raw, width);

            let mut style = Style::default()
                .fg(app.theme.color_text())
                .bg(app.theme.color_surface());
            if idx == sel_pos {
                style = Style::default()
                    .fg(app.theme.color_base())
                    .bg(app.theme.color_accent())
                    .add_modifier(Modifier::BOLD);
            } else if is_next_up {
                style = style
                    .fg(app.theme.color_accent3())
                    .add_modifier(Modifier::BOLD);
            } else if is_current {
                style = style
                    .fg(app.theme.color_accent3())
                    .add_modifier(Modifier::BOLD);
            }

            let row_rect = Rect {
                x: list_area.x,
                y: list_area.y + row as u16,
                width: list_area.width,
                height: 1,
            };
            frame.render_widget(Paragraph::new(Line::from(label)).style(style), row_rect);
        }
    }

    if app.queue_panel.search_active {
        let search_area = Rect {
            x: list_area.x,
            y: list_area.y + list_rows,
            width: list_area.width,
            height: search_rows,
        };
        let text = match app.config.language {
            Language::Zh => format!("搜索: {}", app.queue_panel.search),
            Language::En => format!("Search: {}", app.queue_panel.search),
        };
        frame.render_widget(
            Paragraph::new(text).style(Style::default().fg(app.theme.color_text())),
            search_area,
        );
    }

    let hint_area = Rect {
        x: list_area.x,
        y: list_area.y + list_rows + search_rows,
        width: list_area.width,
        height: footer_rows,
    };
    if app.queue_panel.search_active {
        render_key_hint(
            frame,
            app,
            hint_area,
            &[
                ("Enter 过滤", "Enter filter", "Enter"),
                ("Esc 取消", "Esc cancel", "Esc"),
            ],
        );
    } else {
        render_key_hint(
            frame,
            app,
            hint_area,
            &[
                ("Enter 播放", "Enter play", "Enter"),
                (
                    "设为下一首",
                    "Set next-up",
                    app.config.keybind_list_next_up.as_str(),
                ),
                ("移除", "Remove", "d"),
                ("搜索", "Search", "/"),
                ("Esc 关闭/还原", "Esc close/restore", "Esc"),
            ],
        );
    }
}

fn clip_with_ellipsis(text: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    if UnicodeWidthStr::width(text) <= max_width {
        return text.to_string();
    }
    if max_width <= 3 {
        return ".".repeat(max_width);
    }
    let budget = max_width - 3;
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let w = ch.width().unwrap_or(0);
        if used + w > budget {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push_str("...");
    out
}
