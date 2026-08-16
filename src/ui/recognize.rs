use crate::app::state::LyricLine;
use crate::app::{format_duration, App, HitRect, RecognitionPhase};
use crate::data::config::Language;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Margin, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use std::time::Duration;
use unicode_width::UnicodeWidthStr;

const MAX_DIALOG_W: u16 = 96;

/// 弹窗内容：单栏消息（Capturing/Error）或双栏结果（歌曲信息 | 歌词 + 底部控制区）。
enum RecognizeDialog {
    Message {
        title: String,
        lines: Vec<Line<'static>>,
    },
    Result {
        title: String,
        /// 左栏（1/3）：歌曲信息。
        song_info: Vec<Line<'static>>,
        /// 底部全宽：进度条 + 状态 + hint。
        controls: Vec<Line<'static>>,
        /// 进度条在 controls 中的行下标 + 条宽（供命中区计算）。
        progress_row: Option<(usize, u16)>,
    },
}

/// 听歌识曲结果覆盖层。仅在 app.recognition.active() 时由 ui::mod::draw 调用。
pub fn draw_recognize_overlay(frame: &mut Frame, app: &mut App) {
    let full = frame.area();
    if full.width == 0 || full.height == 0 {
        return;
    }

    let w = (MAX_DIALOG_W.min(full.width.saturating_sub(2))) as usize;
    let inner_w = w.saturating_sub(2) as u16;

    let dialog = match app.recognition.phase {
        RecognitionPhase::Capturing => build_capturing(app),
        RecognitionPhase::Result => build_result(app, inner_w),
        RecognitionPhase::Error => build_error(app),
        RecognitionPhase::Idle => return,
    };

    let mask_style = if app.config.transparent_background {
        Style::default()
    } else {
        Style::default().bg(app.theme.color_base())
    };
    frame.render_widget(Block::default().style(mask_style), full);

    let h = match &dialog {
        RecognizeDialog::Message { lines, .. } => {
            lines.len().max(4).min(full.height.saturating_sub(2) as usize) as u16
        }
        RecognizeDialog::Result { song_info, controls, .. } => {
            let cover_w: u16 = 8;
            let song_info_col_w = (inner_w * 33 / 100).saturating_sub(cover_w);
            let rows = info_rows(song_info, song_info_col_w);
            (rows as u16 + controls.len() as u16 + 2)
                .max(5)
                .min(full.height.saturating_sub(2))
        }
    };
    let area = Rect {
        x: full.x + (full.width.saturating_sub(w as u16)) / 2,
        y: full.y + (full.height.saturating_sub(h)) / 2,
        width: w as u16,
        height: h,
    };

    frame.render_widget(Clear, area);

    let panel_style = Style::default()
        .fg(app.theme.color_subtext())
        .bg(app.theme.color_surface());

    let title = match &dialog {
        RecognizeDialog::Message { title, .. } => title.clone(),
        RecognizeDialog::Result { title, .. } => title.clone(),
    };
    frame.render_widget(
        Block::default()
            .borders(Borders::ALL)
            .title(Line::from(Span::styled(
                title,
                Style::default()
                    .fg(app.theme.color_subtext())
                    .add_modifier(Modifier::BOLD),
            )))
            .border_style(Style::default().fg(app.theme.color_subtext()))
            .style(panel_style),
        area,
    );

    let inner = area.inner(Margin {
        horizontal: 1,
        vertical: 1,
    });

    let text_style = Style::default().fg(app.theme.color_text());

    match dialog {
        RecognizeDialog::Message { lines, .. } => {
            frame.render_widget(Paragraph::new(lines).style(text_style), inner);
            app.recognize_progress_hit = None;
        }
        RecognizeDialog::Result {
            song_info,
            controls,
            progress_row,
            ..
        } => {
            let controls_h = (controls.len() as u16).min(inner.height);
            let top = Rect {
                x: inner.x,
                y: inner.y,
                width: inner.width,
                height: inner.height.saturating_sub(controls_h),
            };
            let controls_rect = Rect {
                x: inner.x,
                y: inner.y + top.height,
                width: inner.width,
                height: controls_h,
            };

            let areas = Layout::horizontal([
                Constraint::Percentage(33),
                Constraint::Percentage(67),
            ])
            .split(top);
            let left_third = areas[0];
            let lyrics_rect = areas[1];

            let cover_w: u16 = 8;
            let song_info_col_w = left_third.width.saturating_sub(cover_w);
            let info_rows: usize = info_rows(&song_info, song_info_col_w);
            let cover_h = (info_rows as u16).min(left_third.height).max(1);
            let cover_rect = Rect {
                x: left_third.x,
                y: left_third.y,
                width: cover_w.min(left_third.width),
                height: cover_h,
            };
            let song_info_rect = Rect {
                x: left_third.x + cover_w.min(left_third.width),
                y: left_third.y,
                width: song_info_col_w,
                height: left_third.height,
            };

            let bg_style = if app.config.transparent_background {
                None
            } else {
                Some(Style::default().bg(app.theme.color_surface()))
            };
            let draw_ascii = app.draw_ascii();
            let cover_gap = Rect {
                x: cover_rect.x,
                y: cover_rect.y,
                width: cover_rect.width.saturating_sub(1),
                height: cover_rect.height,
            };
            app.recognize_cover.render(
                frame,
                &mut app.graphics_picker,
                cover_gap,
                text_style,
                bg_style,
                draw_ascii,
                false,
            );

            frame.render_widget(
                Paragraph::new(song_info)
                    .wrap(Wrap { trim: false })
                    .style(text_style),
                song_info_rect,
            );

            frame.render_widget(
                build_lyrics_paragraph(app, lyrics_rect),
                lyrics_rect,
            );

            frame.render_widget(Paragraph::new(controls).style(text_style), controls_rect);

            match progress_row {
                Some((row, bar_w)) => {
                    app.recognize_progress_hit = Some(HitRect {
                        x: inner.x,
                        y: controls_rect.y + row as u16,
                        width: bar_w.min(controls_rect.width),
                        height: 1,
                    });
                }
                None => app.recognize_progress_hit = None,
            }
        }
    }

    if app.recognition.cloud_rewrite.is_some() {
        draw_cloud_rewrite_confirm(frame, app);
    }
}

/// 网盘改写横向比较确认框：左列原网盘音乐，右列识别歌曲，Enter 确认 / Esc 取消。
fn draw_cloud_rewrite_confirm(frame: &mut Frame, app: &mut App) {
    let Some(confirm) = app.recognition.cloud_rewrite.clone() else {
        return;
    };
    let Some(res) = app.recognition.result.clone() else {
        return;
    };

    let full = frame.area();
    let width: u16 = 72.min(full.width.saturating_sub(2));
    let height: u16 = 13.min(full.height.saturating_sub(2));
    let v = Layout::default()
        .direction(ratatui::layout::Direction::Vertical)
        .constraints([
            Constraint::Length((full.height.saturating_sub(height)) / 2),
            Constraint::Length(height),
            Constraint::Min(0),
        ])
        .split(full);
    let area = Rect {
        x: v[1].x + (v[1].width.saturating_sub(width)) / 2,
        y: v[1].y,
        width,
        height: v[1].height,
    };

    frame.render_widget(Clear, area);

    frame.render_widget(
        Block::default()
            .borders(Borders::ALL)
            .border_set(crate::ui::borders::SOLID_BORDER)
            .title(Line::from(Span::styled(
                app.lang_text(
                    " 改写网盘音乐数据 ",
                    " Rewrite Cloud Disk Data ",
                ),
                Style::default().fg(app.theme.color_accent()),
            )))
            .style(Style::default().bg(app.theme.color_surface())),
        area,
    );

    let inner = area.inner(Margin { horizontal: 2, vertical: 1 });

    let mut rows: Vec<Line> = Vec::new();
    let header_style = Style::default().fg(app.theme.color_accent3());
    let file_style = Style::default().fg(app.theme.color_subtext());
    let matched_style = Style::default().fg(app.theme.color_accent2());

    rows.push(Line::from(vec![
        Span::styled(format!("{:<10}", app.lang_text("字段", "Field")), header_style),
        Span::styled(
            format!("{:<22}", app.lang_text("原网盘音乐", "Current Cloud")),
            header_style,
        ),
        Span::raw(" "),
        Span::styled(app.lang_text("识别歌曲", "Recognized"), header_style),
    ]));

    macro_rules! cmp_row {
        ($label:expr, $cloud:expr, $rec:expr) => {{
            let changed = $cloud != $rec;
            let cw = UnicodeWidthStr::width($cloud.as_str());
            rows.push(Line::from(vec![
                Span::raw(format!("{:<10}", $label)),
                Span::styled(
                    format!("{}{}", $cloud, " ".repeat(22usize.saturating_sub(cw))),
                    file_style,
                ),
                Span::raw(" "),
                Span::styled(
                    $rec,
                    if changed { matched_style } else { file_style },
                ),
            ]));
        }};
    }

    cmp_row!("Title", confirm.cloud_title, res.song_name);
    cmp_row!("Artist", confirm.cloud_artist, res.artist);
    cmp_row!("Album", confirm.cloud_album, res.album);
    cmp_row!("ID", confirm.cloud_song_id, res.song_id);
    cmp_row!(
        app.lang_text("时长", "Duration"),
        format_duration(confirm.cloud_duration_ms),
        format_duration(res.duration_ms)
    );

    frame.render_widget(Paragraph::new(rows), inner);

    let hint = app.lang_text("  Enter 确认   Esc 取消  ", "  Enter confirm   Esc cancel  ");
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            hint,
            Style::default().fg(app.theme.color_subtext()),
        ))),
        Rect {
            x: inner.x,
            y: inner.y + inner.height.saturating_sub(1),
            width: inner.width,
            height: 1,
        },
    );
}

/// 歌词区 Paragraph：两行（当前激活行 + 下一行），水平+垂直居中，随播放进度自动滚动。
fn build_lyrics_paragraph(app: &App, area: Rect) -> Paragraph<'static> {
    let pos_ms = app
        .recognize_player
        .as_ref()
        .map(|rp| rp.position().as_millis() as u64)
        .unwrap_or(0);

    let mut lines: Vec<Line<'static>> = Vec::new();
    if app.recognize_lyrics_loading {
        lines.push(Line::from(Span::styled(
            match app.config.language {
                Language::Zh => "歌词加载中…",
                Language::En => "Loading lyrics...",
            },
            Style::default().fg(app.theme.color_subtext()),
        )));
        lines.push(Line::from(""));
    } else if app.recognize_lyrics.is_empty() {
        lines.push(Line::from(Span::styled(
            match app.config.language {
                Language::Zh => "无歌词",
                Language::En => "No lyrics",
            },
            Style::default().fg(app.theme.color_subtext()),
        )));
        lines.push(Line::from(""));
    } else {
        let idx = current_lyric_index(&app.recognize_lyrics, pos_ms);
        lines.push(Line::from(Span::styled(
            app.recognize_lyrics[idx].text.clone(),
            Style::default()
                .fg(app.theme.color_accent2())
                .add_modifier(Modifier::BOLD),
        )));
        if let Some(next) = app.recognize_lyrics.get(idx + 1) {
            lines.push(Line::from(Span::styled(
                next.text.clone(),
                Style::default().fg(app.theme.color_subtext()),
            )));
        } else {
            lines.push(Line::from(""));
        }
    }

    let pad_top = area.height.saturating_sub(lines.len() as u16) / 2;
    let mut padded = Vec::new();
    for _ in 0..pad_top {
        padded.push(Line::from(""));
    }
    padded.extend(lines);

    Paragraph::new(padded)
        .alignment(Alignment::Center)
        .style(Style::default().fg(app.theme.color_text()))
}

/// 歌曲信息在指定列宽下换行后的总行数。
fn info_rows(song_info: &[Line<'static>], col_w: u16) -> usize {
    song_info
        .iter()
        .map(|l| {
            if col_w == 0 {
                1
            } else {
                ((l.width() as f64) / (col_w as f64))
                    .ceil()
                    .max(1.0) as usize
            }
        })
        .sum()
}

/// 当前歌词行下标（行按 start_ms 升序，线性扫描）。
fn current_lyric_index(lyrics: &[LyricLine], pos_ms: u64) -> usize {
    let mut idx = 0usize;
    for (i, line) in lyrics.iter().enumerate() {
        if line.start_ms <= pos_ms {
            idx = i;
        } else {
            break;
        }
    }
    idx
}

fn build_capturing(app: &App) -> RecognizeDialog {
    let title = match app.config.language {
        Language::Zh => "听歌识曲",
        Language::En => "Song Recognition",
    }
    .to_string();
    let mut lines = Vec::new();
    lines.push(Line::from(Span::styled(
        match app.config.language {
            Language::Zh => "正在捕获并识别当前播放的歌曲…",
            Language::En => "Capturing and identifying the currently playing song...",
        },
        Style::default().fg(app.theme.color_text()),
    )));
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        match app.config.language {
            Language::Zh => "按 Esc 取消 / Press Esc to cancel",
            Language::En => "Press Esc to cancel",
        },
        Style::default().fg(app.theme.color_subtext()),
    )));
    RecognizeDialog::Message { title, lines }
}

fn build_result(app: &mut App, inner_w: u16) -> RecognizeDialog {
    let title = match app.config.language {
        Language::Zh => "识别结果",
        Language::En => "Recognition Result",
    }
    .to_string();
    let mut song_info = Vec::new();
    let mut controls = Vec::new();
    let mut progress_row = None;
    let Some(res) = &app.recognition.result else {
        return RecognizeDialog::Result {
            title,
            song_info: vec![Line::from(Span::styled(
                match app.config.language {
                    Language::Zh => "无结果",
                    Language::En => "No result",
                },
                Style::default().fg(app.theme.color_text()),
            ))],
            controls,
            progress_row: None,
        };
    };

    song_info.push(Line::from(Span::styled(
        res.song_name.clone(),
        Style::default()
            .fg(app.theme.color_accent())
            .add_modifier(Modifier::BOLD),
    )));
    if !res.artist.is_empty() {
        song_info.push(Line::from(Span::styled(
            res.artist.clone(),
            Style::default().fg(app.theme.color_text()),
        )));
    }
    if !res.album.is_empty() {
        song_info.push(Line::from(Span::styled(
            res.album.clone(),
            Style::default().fg(app.theme.color_subtext()),
        )));
    }
    let liked = app.liked_song_ids.contains(&res.song_id);
    let in_cloud = app.cloud_song_ids.contains(&res.song_id);
    let mut heart_spans = vec![Span::styled(
        if liked { "\u{f004}" } else { "\u{f08a}" },
        Style::default()
            .fg(if liked {
                app.theme.color_accent3()
            } else {
                app.theme.color_subtext()
            })
            .add_modifier(Modifier::BOLD),
    )];
    if in_cloud {
        heart_spans.push(Span::styled(
            " \u{f0163}",
            Style::default()
                .fg(app.theme.color_subtext())
                .add_modifier(Modifier::BOLD),
        ));
    }
    song_info.push(Line::from(heart_spans));

    let (pos, total, playing) = app
        .recognize_player
        .as_ref()
        .map(|rp| {
            (
                rp.position(),
                rp.total_duration(),
                rp.state() == crate::app::player::AudioPlayerState::Playing,
            )
        })
        .unwrap_or((Duration::ZERO, Duration::ZERO, false));

    // 与主折叠栏一致的进度条（▁ 块 + 三色缓冲 + 右侧时间），底部全宽。
    if !total.is_zero() {
        let time_text = format!("{}/{}", format_mmss(pos), format_mmss(total));
        let time_w = display_width(&time_text) as u16;
        let bar_w = inner_w.saturating_sub(time_w.saturating_add(1));
        if bar_w > 0 {
            let ratio = app
                .recognize_drag_progress_ratio()
                .unwrap_or_else(|| {
                    (pos.as_secs_f32() / total.as_secs_f32()).clamp(0.0, 1.0)
                });
            let filled = ((ratio * bar_w as f32).round() as u16).min(bar_w);

            let buffer_ratio = app
                .recognize_player
                .as_mut()
                .and_then(|rp| rp.buffer_progress())
                .and_then(|(downloaded, total)| {
                    if total > 0 {
                        Some((downloaded as f32 / total as f32).min(1.0))
                    } else {
                        None
                    }
                });
            let buffer_filled = buffer_ratio
                .map(|r| ((r * bar_w as f32).round() as u16).min(bar_w))
                .unwrap_or(0);

            let mut spans = Vec::new();
            if buffer_filled == 0 {
                if filled > 0 {
                    spans.push(Span::styled(
                        "▁".repeat(filled as usize),
                        Style::default()
                            .fg(app.theme.color_accent3())
                            .add_modifier(Modifier::BOLD),
                    ));
                }
                let remaining = bar_w.saturating_sub(filled);
                if remaining > 0 {
                    spans.push(Span::styled(
                        "▁".repeat(remaining as usize),
                        Style::default().fg(app.theme.color_buff()),
                    ));
                }
            } else {
                let accent_len = filled.min(buffer_filled);
                if accent_len > 0 {
                    spans.push(Span::styled(
                        "▁".repeat(accent_len as usize),
                        Style::default()
                            .fg(app.theme.color_accent3())
                            .add_modifier(Modifier::BOLD),
                    ));
                }
                let buffered_not_played = buffer_filled.saturating_sub(filled);
                if buffered_not_played > 0 {
                    spans.push(Span::styled(
                        "▁".repeat(buffered_not_played as usize),
                        Style::default().fg(app.theme.color_buff()),
                    ));
                }
                let unbuffered = bar_w.saturating_sub(buffer_filled);
                if unbuffered > 0 {
                    spans.push(Span::styled(
                        "▁".repeat(unbuffered as usize),
                        Style::default().fg(app.theme.color_surface()),
                    ));
                }
            }
            spans.push(Span::styled(" ".to_string(), Style::default()));
            spans.push(Span::styled(
                time_text,
                Style::default().fg(app.theme.color_subtext()),
            ));

            progress_row = Some((controls.len(), bar_w));
            controls.push(Line::from(spans));
        }
    }

    if let Some(err) = app.recognize_player.as_ref().and_then(|rp| rp.error()) {
        controls.push(Line::from(Span::styled(
            format!(
                "{}: {}",
                match app.config.language {
                    Language::Zh => "加载失败",
                    Language::En => "Load failed",
                },
                err
            ),
            Style::default().fg(app.theme.color_subtext()),
        )));
    } else if pos.is_zero() {
        controls.push(Line::from(Span::styled(
            match app.config.language {
                Language::Zh => "正在加载…",
                Language::En => "Loading...",
            },
            Style::default().fg(app.theme.color_subtext()),
        )));
    } else {
        let state_txt = if playing {
            match app.config.language {
                Language::Zh => "正在播放",
                Language::En => "Playing",
            }
        } else {
            match app.config.language {
                Language::Zh => "已暂停",
                Language::En => "Paused",
            }
        };
        controls.push(Line::from(Span::styled(
            state_txt,
            Style::default().fg(app.theme.color_accent3()),
        )));
    }

    let detail_key = &app.config.keybind_open_track_detail;
    let download_key = &app.config.keybind_download_song;
    let save_key = &app.config.keybind_save_metadata_focused;
    let next_key = &app.config.keybind_list_next_up;
    let cloud_key = &app.config.keybind_cloud_song_match;
    let hint = match app.config.language {
        Language::Zh => format!(
            "空格 播放/暂停   L 收藏/取消收藏   {next_key} 下一首   {download_key} 下载   {save_key} 写入元数据   {detail_key} 详情   {cloud_key} 云盘改数据   Esc 关闭"
        ),
        Language::En => format!(
            "Space Play/Pause   L Like/Unlike   {next_key} Next   {download_key} Download   {save_key} Save Metadata   {detail_key} Detail   {cloud_key} Cloud Match   Esc Close"
        ),
    };
    controls.push(Line::from(Span::styled(
        hint,
        Style::default().fg(app.theme.color_subtext()),
    )));

    RecognizeDialog::Result {
        title,
        song_info,
        controls,
        progress_row,
    }
}

fn build_error(app: &App) -> RecognizeDialog {
    let title = match app.config.language {
        Language::Zh => "识别失败",
        Language::En => "Recognition Failed",
    }
    .to_string();
    let msg = app.recognition.error.clone().unwrap_or_default();
    let mut lines = vec![Line::from(Span::styled(
        if msg.is_empty() {
            match app.config.language {
                Language::Zh => "无法识别歌曲",
                Language::En => "Unable to identify song",
            }
            .to_string()
        } else {
            msg
        },
        Style::default().fg(app.theme.color_text()),
    ))];
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        match app.config.language {
            Language::Zh => "按 Enter 或 Esc 关闭 / Press Enter or Esc to close",
            Language::En => "Press Enter or Esc to close",
        },
        Style::default().fg(app.theme.color_subtext()),
    )));
    RecognizeDialog::Message {
        title,
        lines,
    }
}

fn format_mmss(value: Duration) -> String {
    let secs = value.as_secs();
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}