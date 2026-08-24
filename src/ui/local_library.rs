use crate::app::App;
use crate::ui::build_key_hint_text;
use crate::ui::page_lyrics;
use crate::ui::player_bar;
use crate::ui::render_key_hint;
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use unicode_width::UnicodeWidthChar;
use unicode_width::UnicodeWidthStr;

pub fn draw_local_library(frame: &mut Frame, app: &mut App) {
    app.clear_player_bar_hits();
    app.clear_content_hits();

    let size = frame.area();
    frame.render_widget(Block::default().style(base_bg_style(app)), size);

    if size.width < 40 || size.height < 14 {
        frame.render_widget(
            Paragraph::new(match app.config.language {
                crate::data::config::Language::Zh => "终端窗口过小",
                crate::data::config::Language::En => "Terminal too small",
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

    let main = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(34), Constraint::Percentage(66)])
        .split(content_area);

    draw_local_library_header(frame, app, main[0]);
    draw_local_library_tracks(frame, app, main[1]);
    if app.config.page_lyrics {
        let panel_area = page_lyrics::overlay_panel_area(content_area);
        page_lyrics::draw_page_lyrics_panel(frame, app, panel_area);
    }
    if app.config.show_hints {
        draw_local_library_hint(frame, app, hint_area);
    }
    if app.cloud_match.active && !app.cloud_match_above_detail {
        crate::ui::playlist::draw_cloud_match_dialog(frame, app, rows[0]);
    } else if let Some(vis_idx) = app.local_library.delete_confirm {
        let track_title = app
            .local_library
            .actual_index(vis_idx)
            .and_then(|i| app.local_library.library.tracks.get(i))
            .map(|t| t.title.as_str())
            .unwrap_or("");
        let (title, hint) = match app.config.language {
            crate::data::config::Language::Zh => (
                format!("删除本地文件：{}？", track_title),
                "Enter 确认删除  Esc 取消",
            ),
            crate::data::config::Language::En => (
                format!("Delete local file: {}?", track_title),
                "Enter confirm  Esc cancel",
            ),
        };
        crate::ui::draw_confirm_dialog(frame, app, rows[0], &title, hint);
    }
    player_bar::draw_collapsed_player_bar(frame, app, rows[1]);
}

fn draw_local_library_header(frame: &mut Frame, app: &mut App, area: Rect) {
    let inner = area.inner(ratatui::layout::Margin {
        horizontal: 1,
        vertical: 1,
    });
    if inner.width < 6 || inner.height < 3 {
        return;
    }

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length((inner.height * 2).min(26)),
            Constraint::Min(1),
        ])
        .split(inner);

    let cover_block = centered_visual_square_block(cols[0]);
    if !cover_block.is_empty() {
        frame.render_widget(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(app.theme.color_surface())),
            cover_block,
        );

        let cover_area = cover_block.inner(ratatui::layout::Margin {
            horizontal: 1,
            vertical: 1,
        });
        if !cover_area.is_empty() {
            let bg_style = surface_bg_style(app);
            let text_style = Style::default().fg(app.theme.color_text());
            let draw_ascii = app.draw_ascii();
            app.local_library.cover.render(
                frame,
                &mut app.graphics_picker,
                cover_area,
                text_style,
                Some(bg_style),
                draw_ascii,
                false,
            );
        }
    }

    let info_area = cols[1].inner(ratatui::layout::Margin {
        horizontal: 1,
        vertical: 0,
    });
    if info_area.width == 0 || info_area.height == 0 {
        return;
    }

    let title = if let Some(dir) = &app.local_library.library_dir {
        dir.file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| dir.display().to_string())
    } else {
        app.lang_text("所有本地音乐", "All Local Music").to_string()
    };

    let mut cursor_y = info_area.y;
    frame.render_widget(
        Paragraph::new(title.as_str()).style(
            Style::default()
                .fg(app.theme.color_text())
                .add_modifier(Modifier::BOLD),
        ),
        Rect {
            x: info_area.x,
            y: cursor_y,
            width: info_area.width,
            height: 1,
        },
    );
    cursor_y = cursor_y.saturating_add(1);

    if cursor_y < info_area.y + info_area.height {
        let sub = app
            .local_library
            .library_dir
            .as_ref()
            .map(|d| d.display().to_string())
            .unwrap_or_default();
        frame.render_widget(
            Paragraph::new(sub.as_str()).style(Style::default().fg(app.theme.color_subtext())),
            Rect {
                x: info_area.x,
                y: cursor_y,
                width: info_area.width,
                height: 1,
            },
        );
        cursor_y = cursor_y.saturating_add(1);
    }

    if cursor_y < info_area.y + info_area.height {
        let zh = matches!(app.config.language, crate::data::config::Language::Zh);
        let count = app.local_library.visible_len();
        let count_text = if zh {
            format!("共 {} 首", count)
        } else {
            format!("Total {} tracks", count)
        };
        frame.render_widget(
            Paragraph::new(count_text).style(Style::default().fg(app.theme.color_subtext())),
            Rect {
                x: info_area.x,
                y: cursor_y,
                width: info_area.width,
                height: 1,
            },
        );
    }
}

fn draw_local_library_hint(frame: &mut Frame, app: &App, area: Rect) {
    if app.local_library.search_active {
        let text = format!(
            "{} \"{}\" ({} {})  {}",
            app.lang_text("搜索结果", "Search results for"),
            &app.local_library.search_query,
            app.local_library.visible_len(),
            app.lang_text("条结果", "matches"),
            app.lang_text("↑↓选择 Enter播放  [Esc]清除", "↑↓ Select  Enter Play  [Esc] Clear"),
        );
        frame.render_widget(
            Paragraph::new(text).style(Style::default().fg(app.theme.color_subtext())),
            area,
        );
        return;
    }
    if area.width == 0 || area.height == 0 {
        return;
    }
    let sort = app
        .config
        .local_sort_mode
        .display(&app.config.language, app.config.local_sort_direction);
    let sort_zh = format!("{} {}", app.lang_text("排序", "Sort"), sort);
    let items: Vec<(&str, &str, &str)> = vec![
        ("↑↓选择", "Navigate", "↑↓"),
        ("Enter 播放", "Enter play", "Enter"),
        ("详情", "Detail", app.config.keybind_open_track_detail.as_str()),
        (
            "设为下一首",
            "Set next-up",
            app.config.keybind_list_next_up.as_str(),
        ),
        (
            "加入队列",
            "Add to queue",
            app.config.keybind_list_add_to_queue.as_str(),
        ),
        (
            "保存元数据",
            "Save metadata",
            app.config.keybind_save_metadata_focused.as_str(),
        ),
        (sort_zh.as_str(), sort_zh.as_str(), app.config.keybind_list_sort.as_str()),
        ("扫描", "Scan", app.config.keybind_list_refresh.as_str()),
        ("←→翻50首", "skip 50", "←→"),
        ("Esc 返回", "Esc back", "Esc"),
    ];
    let status = app.local_library.status_line.clone();
    if status.is_empty() {
        render_key_hint(frame, app, area, &items);
    } else {
        let base_w = area.width.saturating_sub(3) as usize;
        let hint_text = build_key_hint_text(app, &items, base_w);
        let combined = format!("{} | {}", status, hint_text);
        frame.render_widget(
            Paragraph::new(combined).style(Style::default().fg(app.theme.color_subtext())),
            area,
        );
    }
}

fn draw_local_library_tracks(frame: &mut Frame, app: &mut App, area: Rect) {
    let total = app.local_library.visible_len();
    if total == 0 {
        let msg = if app.local_library.search_active {
            app.lang_text("未找到匹配的歌曲", "No matching tracks found")
        } else {
            app.lang_text(
                "按 Enter 扫描当前目录，或按 R 选择目录",
                "Press Enter to scan current directory, or press R to choose directory",
            )
        };
        frame.render_widget(
            Paragraph::new(msg).style(Style::default().fg(app.theme.color_subtext())),
            area,
        );
        return;
    }

    let inner = Rect {
        x: area.x.saturating_add(1),
        y: area.y.saturating_add(1),
        width: area.width.saturating_sub(2),
        height: area.height.saturating_sub(1),
    };
    if inner.width < 8 || inner.height < 3 {
        return;
    }

    frame.render_widget(
        Block::default()
            .borders(Borders::TOP)
            .border_style(Style::default().fg(app.theme.color_surface())),
        area,
    );

    let visible = inner.height as usize;
    app.local_library.set_visible_rows(visible);
    let offset = app.local_library.effective_scroll_offset();

    for (line_idx, vis_idx) in (offset..total)
        .take(visible)
        .enumerate()
    {
        let Some(actual_idx) = app.local_library.actual_index(vis_idx) else { continue };
        let y = inner.y + line_idx as u16;
        let row = Rect {
            x: inner.x,
            y,
            width: inner.width,
            height: 1,
        };

        app.push_local_library_track_hit(
            crate::app::HitRect {
                x: row.x,
                y: row.y,
                width: row.width,
                height: row.height,
            },
            actual_idx,
        );

        let track = &app.local_library.library.tracks[actual_idx];
        let focused = vis_idx == app.local_library.focused_idx;
        let is_now_playing = app.is_now_playing_local_track(&track.song_id, &track.file_path.to_string_lossy());
        let is_next_up = app.is_next_up_song(Some(&track.song_id));
        let zebra_bg = if app.config.transparent_background {
            None
        } else if vis_idx % 2 == 0 {
            Some(app.theme.color_base())
        } else {
            Some(app.theme.color_surface())
        };

        let next_up_label = if is_next_up { " ▶N " } else { "" };
        let style = if focused {
            Style::default()
                .fg(app.theme.color_base())
                .bg(app.theme.color_accent())
                .add_modifier(Modifier::BOLD)
        } else {
            let mut style = Style::default().fg(if is_now_playing {
                app.theme.color_accent3()
            } else if is_next_up {
                app.theme.color_accent()
            } else {
                app.theme.color_text()
            });
            if is_now_playing {
                style = style.add_modifier(Modifier::BOLD);
            }
            if let Some(bg) = zebra_bg {
                style = style.bg(bg);
            }
            style
        };

        let index_label = format!("{:>2}.{}", vis_idx + 1, next_up_label);
        let left = match app.config.list_title_format {
            crate::data::config::ListTitleFormat::Title => track.title.clone(),
            crate::data::config::ListTitleFormat::ArtistTitle => {
                if track.artist.is_empty() { track.title.clone() }
                else { format!("{} - {}", track.artist, track.title) }
            }
            crate::data::config::ListTitleFormat::TitleArtist => {
                if track.artist.is_empty() { track.title.clone() }
                else { format!("{} - {}", track.title, track.artist) }
            }
        };
        let duration = format_duration(track.duration_ms);
        let matched_song_id = app.local_track_matched_song_id(track);
        let liked = matched_song_id
            .as_deref()
            .is_some_and(|id| app.liked_song_ids.contains(id));
        let in_cloud = matched_song_id
            .as_deref()
            .is_some_and(|id| app.cloud_song_ids.contains(id));
        let heart = if liked { "\u{f004}" } else { "\u{f08a}" };
        let cloud = if in_cloud { "\u{f0163}" } else { "" };
        let local = "\u{f058}";
        let quality_label = compute_quality_label(track);
        let quality_w = display_width(quality_label) + 1;
        let local_w = display_width(local);
        let cloud_w = display_width(cloud);
        let icon_slots = quality_w + local_w + 1 + cloud_w + 1 + display_width(heart) + 1;
        let reserved = display_width(&index_label)
            + 1
            + icon_slots
            + display_width(&duration)
            + 1;
        let max_left = usize::from(row.width).saturating_sub(reserved);
        let clipped_left = clip_to_display_width(&left, max_left);
        let used = display_width(&index_label)
            + 1
            + display_width(&clipped_left)
            + icon_slots
            + display_width(&duration);
        let space = usize::from(row.width).saturating_sub(used).max(1);

        let index_style = if focused {
            style
        } else if is_now_playing {
            style.fg(app.theme.color_accent3())
        } else {
            style.fg(app.theme.color_subtext())
        };
        let duration_style = if focused {
            style
        } else if is_now_playing {
            style.fg(app.theme.color_accent3())
        } else {
            style.fg(app.theme.color_subtext())
        };
        let heart_style = if focused {
            style
        } else if liked {
            style.fg(app.theme.color_accent3())
        } else {
            style.fg(app.theme.color_subtext())
        };
        let cloud_style = if focused {
            style
        } else {
            style.fg(app.theme.color_subtext())
        };
        let local_style = if focused {
            style
        } else {
            style.fg(app.theme.color_subtext())
        };
        let quality_style = if focused {
            style
        } else {
            match quality_label {
                "HR" => style.fg(app.theme.color_accent3()),
                "SQ" => style.fg(app.theme.color_accent()),
                "HQ" => style.fg(app.theme.color_accent2()),
                _   => style.fg(app.theme.color_subtext()),
            }
        };

        let mut spans = vec![
            Span::styled(index_label, index_style),
            Span::styled(" ", style),
            Span::styled(clipped_left, style),
            Span::styled(" ".repeat(space), style),
        ];
        if cloud.is_empty() {
            spans.push(Span::styled(" ".repeat(cloud_w), style));
        } else {
            spans.push(Span::styled(cloud, cloud_style));
        }
        spans.push(Span::styled(" ", style));
        spans.push(Span::styled(quality_label, quality_style));
        spans.push(Span::styled(" ", style));
        spans.push(Span::styled(local, local_style));
        spans.push(Span::styled(" ", style));
        spans.push(Span::styled(heart, heart_style));
        spans.push(Span::styled(" ", style));
        spans.push(Span::styled(duration, duration_style));

        frame.render_widget(Paragraph::new(Line::from(spans)), row);
    }
}

fn compute_quality_label(track: &crate::local_library::LocalTrack) -> &'static str {
    match track.bitrate_kbps {
        Some(br) if br >= 900 => "HR",
        Some(br) if br >= 600 => "SQ",
        Some(br) if br >= 256 => "HQ",
        _ => "LQ",
    }
}

fn format_duration(ms: i64) -> String {
    if ms <= 0 {
        return String::new();
    }
    let secs = ms / 1000;
    format!("{:02}:{:02}", secs / 60, secs % 60)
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

fn centered_visual_square_block(area: Rect) -> Rect {
    if area.width < 4 || area.height < 3 {
        return Rect::default();
    }

    let content_width = area.width.saturating_sub(2);
    let content_height = area.height.saturating_sub(2);
    let side = content_height.min(content_width / 2);
    if side == 0 {
        return Rect::default();
    }

    let width = side.saturating_mul(2).saturating_add(2);
    let height = side.saturating_add(2);
    Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    }
}

fn base_bg_style(app: &App) -> Style {
    if app.config.transparent_background {
        Style::default()
    } else {
        Style::default().bg(app.theme.color_base())
    }
}

fn surface_bg_style(app: &App) -> Style {
    if app.config.transparent_background {
        Style::default()
    } else {
        Style::default().bg(app.theme.color_surface())
    }
}
