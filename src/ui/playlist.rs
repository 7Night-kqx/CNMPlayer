use crate::app::{App, PlaylistTrackKind};
use crate::data::config::Language;
use crate::ui::page_lyrics;
use crate::ui::player_bar;
use crate::ui::render_key_hint;
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub fn draw_playlist(frame: &mut Frame, app: &mut App) {
    app.clear_player_bar_hits();
    app.clear_content_hits();

    let size = frame.area();
    frame.render_widget(Block::default().style(base_bg_style(app)), size);

    if size.width < 40 || size.height < 14 {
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

    let main = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(34), Constraint::Percentage(66)])
        .split(content_area);

    draw_playlist_header(frame, app, main[0]);
    draw_playlist_tracks(frame, app, main[1]);
    if app.config.page_lyrics {
        let panel_area = page_lyrics::overlay_panel_area(content_area);
        page_lyrics::draw_page_lyrics_panel(frame, app, panel_area);
    }
    if app.config.show_hints {
        draw_playlist_hint(frame, app, hint_area);
    }
    if app.playlist.collect_confirm {
        let (title, hint) = match app.config.language {
            Language::Zh => (
                format!("收藏歌单：{}？", app.playlist.title),
                "Enter 确认收藏  Esc 取消",
            ),
            Language::En => (
                format!("Collect playlist: {}?", app.playlist.title),
                "Enter confirm  Esc cancel",
            ),
        };
        crate::ui::draw_confirm_dialog(frame, app, rows[0], &title, hint);
    } else if let Some(idx) = app.playlist.delete_confirm {
        let track = app.playlist.tracks.get(idx);
        let track_title = track.map(|t| t.title.as_str()).unwrap_or("");
        let is_cloud = app.playlist.id.as_deref() == Some(crate::app::CLOUD_DISK_PLAYLIST_ID);
        let (title, hint) = match (app.config.language, is_cloud) {
            (Language::Zh, true) => (
                format!("从网盘删除：{}？", track_title),
                "Enter 确认删除  Esc 取消",
            ),
            (Language::En, true) => (
                format!("Delete from cloud: {}?", track_title),
                "Enter confirm  Esc cancel",
            ),
            (Language::Zh, false) => (
                format!("从歌单移出：{}？", track_title),
                "Enter 确认移出  Esc 取消",
            ),
            (Language::En, false) => (
                format!("Remove from playlist: {}?", track_title),
                "Enter confirm  Esc cancel",
            ),
        };
        crate::ui::draw_confirm_dialog(frame, app, rows[0], &title, hint);
    }
    if app.cloud_match.active && !app.cloud_match_above_detail {
        draw_cloud_match_dialog(frame, app, rows[0]);
    }
    player_bar::draw_collapsed_player_bar(frame, app, rows[1]);
}

pub(crate) fn draw_cloud_match_dialog(frame: &mut Frame, app: &mut App, area: Rect) {
    let count = app.cloud_match.results.len();
    let header = match (app.config.language, app.cloud_match.mode) {
        (Language::Zh, crate::app::CloudMatchMode::Upload) => {
            let file_name = app.cloud_match.pending_local_file
                .as_ref()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .unwrap_or("");
            format!("上传到云盘：{file_name}（共 {count} 首）")
        }
        (Language::En, crate::app::CloudMatchMode::Upload) => {
            let file_name = app.cloud_match.pending_local_file
                .as_ref()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .unwrap_or("");
            format!("Upload to Cloud: {file_name} ({count} songs)")
        }
        (Language::Zh, crate::app::CloudMatchMode::Correct) => {
            format!("网盘歌曲信息匹配纠正：{}（共 {count} 首）", app.cloud_match.query)
        }
        (Language::En, crate::app::CloudMatchMode::Correct) => {
            format!("Cloud Song Match: {} ({count} songs)", app.cloud_match.query)
        }
        (Language::Zh, crate::app::CloudMatchMode::MetadataWrite) => {
            format!("选择元数据来源：{}（共 {count} 首）", app.cloud_match.query)
        }
        (Language::En, crate::app::CloudMatchMode::MetadataWrite) => {
            format!("Select metadata source: {} ({count} songs)", app.cloud_match.query)
        }
        (Language::Zh, crate::app::CloudMatchMode::MetadataMatch) => {
            format!("选择网易云歌曲：{}（共 {count} 首）", app.cloud_match.query)
        }
        (Language::En, crate::app::CloudMatchMode::MetadataMatch) => {
            format!("Select Netease song: {} ({count} songs)", app.cloud_match.query)
        }
    };
    let hint = match app.config.language {
        Language::Zh => "Enter 确认  ←/→ 翻页  I 查看详情  Esc 取消",
        Language::En => "Enter confirm  ←/→ scroll  I detail  Esc cancel",
    };
    let status = app.cloud_match.status_line.clone();

    let max_row_w = app
        .cloud_match
        .results
        .iter()
        .map(|r| {
            let left = song_row_left_text(
                app,
                r.title.as_deref().unwrap_or_default(),
                r.artist.as_deref().unwrap_or_default(),
            );
            UnicodeWidthStr::width(
                format!(
                    "{:>2}. {} \u{f0163} \u{f08a} {}",
                    0, left, r.right_label
                )
                .as_str(),
            )
        })
        .max()
        .unwrap_or(0);
    let w = (UnicodeWidthStr::width(header.as_str())
        .max(UnicodeWidthStr::width(hint))
        .max(UnicodeWidthStr::width(status.as_str()))
        .max(max_row_w)
        + 6) as u16;
    let w = w.min(area.width.saturating_sub(2)).max(30);

    let status_rows = if status.is_empty() { 0 } else { 1 };
    let max_list_rows = 10.min(app.cloud_match.results.len());
    let h = (status_rows + 1 + max_list_rows + 1 + 2) as u16;
    let h = h.min(area.height.saturating_sub(2)).max(6);
    let list_rows = h
        .saturating_sub(2)
        .saturating_sub(1)
        .saturating_sub(1)
        .saturating_sub(status_rows as u16) as usize;
    app.cloud_match.set_visible_rows(list_rows);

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
    let scroll = app.cloud_match.effective_scroll_offset();

    frame.render_widget(
        Paragraph::new(Line::styled(
            header,
            Style::default()
                .fg(app.theme.color_text())
                .add_modifier(Modifier::BOLD),
        )),
        Rect {
            x: inner.x,
            y: inner.y,
            width: inner.width,
            height: 1,
        },
    );

    let end = (scroll + list_rows).min(app.cloud_match.results.len());
    for i in scroll..end {
        let item = &app.cloud_match.results[i];
        let focused = i == app.cloud_match.focused_idx;
        let is_now_playing = app.is_now_playing_song(item.song_id.as_deref());
        let is_next_up = app.is_next_up_song(item.song_id.as_deref());
        let next_up_label = if is_next_up { " ▶N " } else { "" };
        render_song_row(
            frame,
            app,
            Rect {
                x: inner.x,
                y: inner.y + 1 + (i - scroll) as u16,
                width: inner.width,
                height: 1,
            },
            i,
            focused,
            is_now_playing,
            is_next_up,
            true,
            format!("{:>2}.{}", i + 1, next_up_label),
            item.title.clone().unwrap_or_default(),
            item.artist.clone().unwrap_or_default(),
            item.song_id.as_deref(),
            item.right_label.clone(),
            item.duration_ms.unwrap_or(0),
            item.album.as_deref().unwrap_or(""),
            item.fee,
        );
    }

    let hint_y = inner.y + inner.height - 1 - status_rows as u16;
    frame.render_widget(
        Paragraph::new(Line::styled(
            hint,
            Style::default().fg(app.theme.color_subtext()),
        )),
        Rect {
            x: inner.x,
            y: hint_y,
            width: inner.width,
            height: 1,
        },
    );
    if !status.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::styled(
                status,
                Style::default().fg(app.theme.color_accent3()),
            )),
            Rect {
                x: inner.x,
                y: inner.y + inner.height - 1,
                width: inner.width,
                height: 1,
            },
        );
    }
}

fn draw_playlist_header(frame: &mut Frame, app: &mut App, area: Rect) {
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

    let mut cover_line_limit = inner.height;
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
            cover_line_limit = cover_area.height;
            let bg_style = surface_bg_style(app);
            let draw_ascii = app.draw_ascii();
            let text_style = Style::default().fg(app.theme.color_text());
            app.playlist.cover.render(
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

    let description_line_limit =
        intro_line_limit(&app.playlist.description, info_area.width, cover_line_limit);
    let available_extra = info_area.height.saturating_sub(3);
    let spacer_height = u16::from(description_line_limit > 0 && available_extra >= 2);
    let description_height = available_extra
        .saturating_sub(spacer_height)
        .min(description_line_limit);

    let mut cursor_y = info_area.y;

    frame.render_widget(
        Paragraph::new(app.playlist.title.as_str()).style(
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
        frame.render_widget(
            Paragraph::new(app.playlist.artist.as_str())
                .style(Style::default().fg(app.theme.color_subtext())),
            Rect {
                x: info_area.x,
                y: cursor_y,
                width: info_area.width,
                height: 1,
            },
        );
        cursor_y = cursor_y.saturating_add(1);
    }

    if spacer_height > 0 && cursor_y < info_area.y + info_area.height {
        cursor_y = cursor_y.saturating_add(1);
    }

    if description_height > 0 && cursor_y < info_area.y + info_area.height {
        frame.render_widget(
            Paragraph::new(app.playlist.description.as_str())
                .style(Style::default().fg(app.theme.color_text()))
                .wrap(Wrap { trim: true }),
            Rect {
                x: info_area.x,
                y: cursor_y,
                width: info_area.width,
                height: description_height,
            },
        );
        cursor_y = cursor_y.saturating_add(description_height);
    }

    if cursor_y < info_area.y + info_area.height {
        let zh = matches!(app.config.language, Language::Zh);
        let total = app.playlist.all_tracks.len();
        let filtered = app.playlist.tracks.len();
        let count_text = if app.playlist.filter_query.is_empty() {
            if zh {
                format!("共 {} 首", filtered)
            } else {
                format!("Total {} tracks", filtered)
            }
        } else if zh {
            format!("共 {}/{} 首", filtered, total)
        } else {
            format!("Total {}/{} tracks", filtered, total)
        };
        let loading_remaining = (app.playlist_detail_fetch_loading
            && app.playlist_detail_fetch_playlist_id.as_deref() == app.playlist.id.as_deref())
            || (app.cloud_disk_loading
                && app.playlist.id.as_deref() == Some(crate::app::CLOUD_DISK_PLAYLIST_ID));
        let count_text = if loading_remaining {
            if zh {
                format!("{count_text}（加载剩余歌曲…）")
            } else {
                format!("{count_text} (loading remaining…)")
            }
        } else {
            count_text
        };
        frame.render_widget(
            Paragraph::new(count_text)
                .style(Style::default().fg(app.theme.color_subtext())),
            Rect {
                x: info_area.x,
                y: cursor_y,
                width: info_area.width,
                height: 1,
            },
        );
        cursor_y = cursor_y.saturating_add(1);

        // Cloud disk capacity display
        if app.playlist.id.as_deref() == Some(crate::app::CLOUD_DISK_PLAYLIST_ID)
            && app.home_sidebar.cloud_total_size > 0
            && cursor_y < info_area.y + info_area.height
        {
            let used = app.home_sidebar.cloud_used_size;
            let total = app.home_sidebar.cloud_total_size;
            let capacity_text = if zh {
                format!("容量: {} / {}", format_bytes(used), format_bytes(total))
            } else {
                format!("Capacity: {} / {}", format_bytes(used), format_bytes(total))
            };
            let capacity_text_width = unicode_width::UnicodeWidthStr::width(capacity_text.as_str());
            frame.render_widget(
                Paragraph::new(capacity_text)
                    .style(Style::default().fg(app.theme.color_subtext())),
                Rect {
                    x: info_area.x,
                    y: cursor_y,
                    width: info_area.width,
                    height: 1,
                },
            );
            cursor_y = cursor_y.saturating_add(1);

            // Progress bar — same width as capacity text
            if cursor_y < info_area.y + info_area.height && info_area.width >= 10 {
                let ratio = if total > 0 {
                    (used as f64 / total as f64).min(1.0)
                } else {
                    0.0
                };
                // bar format: "[<filled><empty>]"  percentage is separate
                // width of [ ] = 2, so inner = capacity_text_width - 2
                let bar_width = capacity_text_width.saturating_sub(2).max(4);
                let filled = (ratio * bar_width as f64) as usize;
                let empty = bar_width.saturating_sub(filled);
                let pct = (ratio * 100.0) as u32;
                let bar = format!("[{}{}] {}%", "█".repeat(filled), "░".repeat(empty), pct);
                frame.render_widget(
                    Paragraph::new(bar).style(Style::default().fg(app.theme.color_accent())),
                    Rect {
                        x: info_area.x,
                        y: cursor_y,
                        width: info_area.width,
                        height: 1,
                    },
                );
            }
        }
    }
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1_073_741_824 {
        format!("{:.1}G", bytes as f64 / 1_073_741_824.0)
    } else if bytes >= 1_048_576 {
        format!("{:.0}M", bytes as f64 / 1_048_576.0)
    } else {
        format!("{}B", bytes)
    }
}

fn song_row_left_text(app: &App, title: &str, artist: &str) -> String {
    match app.config.list_title_format {
        crate::data::config::ListTitleFormat::Title => title.to_string(),
        crate::data::config::ListTitleFormat::ArtistTitle => {
            if artist.is_empty() { title.to_string() } else { format!("{} - {}", artist, title) }
        }
        crate::data::config::ListTitleFormat::TitleArtist => {
            if artist.is_empty() { title.to_string() } else { format!("{} - {}", title, artist) }
        }
    }
}

fn render_song_row(
    frame: &mut Frame,
    app: &App,
    row: Rect,
    idx: usize,
    focused: bool,
    is_now_playing: bool,
    is_next_up: bool,
    is_song: bool,
    index_label: String,
    title: String,
    artist: String,
    song_id: Option<&str>,
    duration: String,
    duration_ms: i64,
    album: &str,
    fee: Option<i64>,
) {
    let is_vip = fee.map_or(false, |f| f == 1 || f == 4) && !app.vip_audio_unlocked;
    let zebra_bg = if app.config.transparent_background {
        None
    } else if idx % 2 == 0 {
        Some(app.theme.color_base())
    } else {
        Some(app.theme.color_surface())
    };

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
        } else if is_vip {
            ratatui::style::Color::Rgb(100, 100, 130)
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

    let left = song_row_left_text(app, &title, &artist);

    let liked = song_id.map_or(false, |id| app.liked_song_ids.contains(id));
    let in_cloud = song_id.map_or(false, |id| app.cloud_song_ids.contains(id));
    let has_local = is_song && app.has_local_copy(&title, &artist, Some(duration_ms), album);
    let heart = if liked { "\u{f004}" } else { "\u{f08a}" };
    let cloud = if is_song && in_cloud { "\u{f0163}" } else { "" };
    let local = if is_song {
        if has_local {
            "\u{f058}"
        } else {
            "\u{f1599}"
        }
    } else {
        ""
    };
    let local_w = display_width(local);
    let cloud_w = display_width(cloud);
    let icon_slots = if is_song {
        local_w + 1 + cloud_w + 1 + display_width(&heart) + 1
    } else {
        display_width(&heart) + 1
    };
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

    let mut spans = vec![
        Span::styled(index_label, index_style),
        Span::styled(" ", style),
        Span::styled(clipped_left, style),
        Span::styled(" ".repeat(space), style),
    ];
    if is_song {
        if cloud.is_empty() {
            spans.push(Span::styled(" ".repeat(cloud_w), style));
        } else {
            spans.push(Span::styled(cloud, cloud_style));
        }
        spans.push(Span::styled(" ", style));
        spans.push(Span::styled(local, local_style));
        spans.push(Span::styled(" ", style));
        spans.push(Span::styled(heart, heart_style));
        spans.push(Span::styled(" ", style));
    } else {
        spans.push(Span::styled(heart, heart_style));
        spans.push(Span::styled(" ", style));
    }
    spans.push(Span::styled(duration, duration_style));

    frame.render_widget(Paragraph::new(Line::from(spans)), row);
}

fn draw_playlist_tracks(frame: &mut Frame, app: &mut App, area: Rect) {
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
    app.playlist.set_visible_rows(visible);
    let offset = app.playlist.effective_scroll_offset();

    for (line_idx, track_idx) in (offset..app.playlist.tracks.len())
        .take(visible)
        .enumerate()
    {
        let y = inner.y + line_idx as u16;
        let row = Rect {
            x: inner.x,
            y,
            width: inner.width,
            height: 1,
        };

        app.push_playlist_track_hit(
            crate::app::HitRect {
                x: row.x,
                y: row.y,
                width: row.width,
                height: row.height,
            },
            track_idx,
        );

        let track = &app.playlist.tracks[track_idx];
        let focused = track_idx == app.playlist.focused_idx;
        let is_now_playing = app.is_now_playing_song(track.id.as_deref());
        let is_next_up = app.is_next_up_song(track.id.as_deref());

        let next_up_label = if is_next_up { " ▶N " } else { "" };
        render_song_row(
            frame,
            app,
            row,
            track_idx,
            focused,
            is_now_playing,
            is_next_up,
            track.kind == PlaylistTrackKind::Song,
            format!("{:>2}.{}", track_idx + 1, next_up_label),
            track.title.clone(),
            track.artist.clone(),
            track.id.as_deref(),
            track.duration.clone(),
            track.duration_ms,
            &track.album,
            track.fee,
        );
    }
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

fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

fn intro_line_limit(text: &str, width: u16, cover_line_limit: u16) -> u16 {
    if width == 0 || cover_line_limit == 0 || text.trim().is_empty() {
        return 0;
    }

    wrapped_line_count(text, width)
        .min(20)
        .min(usize::from(cover_line_limit)) as u16
}

fn wrapped_line_count(text: &str, width: u16) -> usize {
    if width == 0 || text.trim().is_empty() {
        return 0;
    }

    let max_width = usize::from(width);
    text.split('\n')
        .map(|line| display_width(line).max(1).div_ceil(max_width))
        .sum()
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

fn draw_playlist_hint(frame: &mut Frame, app: &App, area: Rect) {
    let sort = app
        .config
        .playlist_sort_mode
        .display(&app.config.language, app.config.playlist_sort_direction);
    let sort_zh = format!("{} {}", app.lang_text("排序", "Sort"), sort);
    render_key_hint(
        frame,
        app,
        area,
        &[
            ("Enter 播放/打开专辑", "Enter play/open album", "Enter"),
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
            (sort_zh.as_str(), sort_zh.as_str(), app.config.keybind_list_sort.as_str()),
            ("刷新", "Refresh", app.config.keybind_list_refresh.as_str()),
            ("←→翻50首", "skip 50", "←→"),
            ("Esc 返回", "Esc back", "Esc"),
            ("搜索", "Search", app.config.keybind_search_box.as_str()),
            ("全屏", "Fullscreen", app.config.keybind_fullscreen.as_str()),
        ],
    );
}
