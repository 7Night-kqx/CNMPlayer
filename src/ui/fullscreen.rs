use crate::app::{App, FullscreenHitTargets, HitRect};
use crate::data::config::{GraphicsProtocol, VisualizeMode};
use crate::app::state::{Overlay as TmOverlay, PlayMode};
use crate::render::cover_cache::CoverKey;
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect, Alignment};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use ratatui_image::StatefulImage;
use ratatui_image::Resize;
use ratatui_image::picker::Picker;
use unicode_width::{UnicodeWidthStr, UnicodeWidthChar};
use std::time::Duration;

pub fn draw_fullscreen_playback(frame: &mut Frame, app: &mut App) {
    let full = frame.area();
    if full.width < 50 || full.height < 12 {
        let msg = match app.config.language {
            crate::data::config::Language::Zh => "终端窗口过小",
            crate::data::config::Language::En => "Terminal too small",
        };
        frame.render_widget(Paragraph::new(msg).style(Style::default().fg(app.theme.color_subtext())), full);
        return;
    }

    let base_style = if app.config.transparent_background {
        Style::default().fg(app.theme.color_text())
    } else {
        Style::default().fg(app.theme.color_text()).bg(app.theme.color_base())
    };
    frame.render_widget(ratatui::widgets::Clear, full);
    frame.render_widget(Block::default().style(base_style), full);

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(33), Constraint::Percentage(67)])
        .split(full);

    if app.fullscreen_state.is_none() {
        return;
    }

    // Extract lightweight data for visual_panel (no mutable borrow needed)
    let (lyric_display_mode, spectrum_bars, visualize, theme, language, lyrics, local_lyrics, position, osc_left, osc_right, osc_phase_left, osc_phase_right, toast) = {
        let fs = app.fullscreen_state.as_ref().unwrap();
        (
            fs.lyric_display_mode,
            fs.spectrum.bars.clone(),
            fs.config.visualize,
            fs.theme,
            fs.language,
            fs.player.track.lyrics.clone(),
            fs.player.track.local_lyrics.clone(),
            fs.player.position,
            fs.spectrum.stereo_left,
            fs.spectrum.stereo_right,
            fs.spectrum.osc_phase_left,
            fs.spectrum.osc_phase_right,
            fs.toast.clone(),
        )
    };

    // Draw visual panel (immutable data only)
    draw_visual_panel(frame, cols[1], &lyrics, &local_lyrics, position, lyric_display_mode, &spectrum_bars, visualize, &theme, &language, &app.config, &osc_left, &osc_right, &osc_phase_left, &osc_phase_right, &toast);

    // Extract next-up display text (immutable)
    let next_up_label = app.fullscreen_state.as_ref().and_then(|fs| {
        fs.next_up_path.as_ref().and_then(|path| {
            fs.playlist_view.items.iter().find(|i| &i.path == path).map(|item| {
                format!("▶N {}", item.title)
            })
        })
    });

    // Draw info panel (needs mutable fs for kitty protocol cache)
    let drag_ratio = app.drag_progress_ratio();
    let mut hits = FullscreenHitTargets::default();
    {
        let fs = app.fullscreen_state.as_mut().unwrap();
        draw_info_panel(frame, cols[0], fs, &theme, &language, app.config.graphics_protocol, &mut app.graphics_picker, drag_ratio, &mut hits);
    }
    app.fullscreen_hits = hits;

    // Extract EQ overlay data (immutable)
    let eq_data = {
        let fs = app.fullscreen_state.as_ref().unwrap();
        if fs.overlay == TmOverlay::EqModal {
            Some((fs.eq, fs.eq_selected, fs.theme, fs.language))
        } else {
            None
        }
    };
    if let Some((eq, eq_selected, eq_theme, eq_lang)) = eq_data {
        let full = frame.area();
        render_eq_modal(frame, full, eq, eq_selected, &eq_theme, &eq_lang, &app.config);
    }

    // Rename confirm modal
    let rename_data = {
        let fs = app.fullscreen_state.as_ref().unwrap();
        if fs.overlay == TmOverlay::RenameConfirm {
            fs.pending_rename.clone().map(|info| (info, fs.theme, fs.language))
        } else {
            None
        }
    };
    if let Some((info, rename_theme, rename_lang)) = rename_data {
        let full = frame.area();
        render_rename_modal(frame, full, &info, &rename_theme, &rename_lang);
    }

    // Fix 20: Next-up display at bottom of info panel
    if let Some(label) = &next_up_label {
        let area = Rect {
            x: cols[0].x + 1,
            y: cols[0].y + cols[0].height.saturating_sub(2),
            width: cols[0].width.saturating_sub(2),
            height: 1,
        };
        let mut style = Style::default()
            .fg(theme.color_accent3())
            .add_modifier(Modifier::BOLD);
        if !app.config.transparent_background {
            style = style.bg(theme.color_base());
        }
        frame.render_widget(
            Paragraph::new(format!(" {}", label)).style(style),
            area,
        );
    }

    // Global key hint strip (configurable fullscreen keys), hidden when an overlay or toast is up
    if app.config.show_hints && toast.is_none() {
        let show_hint = app.fullscreen_state.as_ref().is_some_and(|fs| {
            fs.overlay == crate::app::state::Overlay::None
        });
        if show_hint {
            let hint_area = Rect {
                x: full.x,
                y: full.y + full.height.saturating_sub(1),
                width: full.width,
                height: 1,
            };
            let items: Vec<(&str, &str, &str)> = vec![
                ("退出", "Exit", "Esc"),
                ("上一首/下一首", "Prev/Next", app.config.keybind_fullscreen_prev.as_str()),
                ("播放/暂停", "Play/Pause", app.config.keybind_fullscreen_toggle_play_pause.as_str()),
                ("模式", "Mode", app.config.keybind_fullscreen_toggle_mode.as_str()),
                ("收藏", "Like", app.config.keybind_toggle_like_fullscreen.as_str()),
                (
                    "歌词显示",
                    "Lyric display",
                    app.config.keybind_fullscreen_lyric_display.as_str(),
                ),
                (
                    "歌词/评论",
                    "Lyrics/Comments",
                    app.config.keybind_fullscreen_lyrics_comments.as_str(),
                ),
                ("EQ", "EQ", app.config.keybind_fullscreen_eq.as_str()),
                ("队列", "Queue", app.config.keybind_playback_queue.as_str()),
                (
                    "重命名",
                    "Rename",
                    app.config.keybind_fullscreen_rename.as_str(),
                ),
            ];
            crate::ui::render_key_hint(frame, app, hint_area, &items);
        }
    }
}

fn draw_info_panel(
    f: &mut Frame,
    area: Rect,
    fs: &mut crate::ui::fullscreen_state::TmplayerUiState,
    theme: &crate::ui::theme::Theme,
    _language: &crate::data::config::Language,
    graphics_protocol: GraphicsProtocol,
    picker: &mut Picker,
    drag_ratio: Option<f32>,
    hits: &mut FullscreenHitTargets,
) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.color_subtext()));
    f.render_widget(block, area);

    let inner = area.inner(ratatui::layout::Margin { horizontal: 2, vertical: 2 });
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let text_style = Style::default().fg(theme.color_text());
    let sub_style = Style::default().fg(theme.color_subtext());

    // Core rows: meta(3) + time(1) + progress(1) + volume(1) + vol_label(1) + controls(1) = 9
    // Time and vol_label are secondary rows that collapse first
    const META_H: u16 = 3;
    const TIME_H: u16 = 1;
    const PROGRESS_H: u16 = 1;
    const VOLUME_H: u16 = 1;
    const VOL_LABEL_H: u16 = 1;
    const CONTROLS_H: u16 = 1;
    const CORE_H: u16 = META_H + TIME_H + PROGRESS_H + VOLUME_H + CONTROLS_H; // = 7
    const CORE_WITH_VOL_LABEL: u16 = CORE_H + VOL_LABEL_H; // = 8

    let has_time_row = inner.height >= CORE_WITH_VOL_LABEL;
    let has_vol_label = inner.height >= CORE_WITH_VOL_LABEL;

    // Cover fills remaining space after core rows + optional secondary rows
    let used_without_cover = CORE_H + if has_time_row { TIME_H } else { 0 } + if has_vol_label { VOL_LABEL_H } else { 0 };
    let cover_h = inner.height.saturating_sub(used_without_cover).min(inner.width / 2);
    let cover_w = if cover_h > 0 { (cover_h * 2).min(inner.width) } else { 0 };

    // Optional gap below cover
    let use_cover_gap = cover_h > 1;

    // Vertical centering
    let content_h = cover_h + if use_cover_gap { 1 } else { 0 } + used_without_cover;
    let top_pad = if content_h < inner.height {
        (inner.height - content_h) / 2
    } else {
        0
    };

    let mut y = inner.y + top_pad;

    // -- Cover art area --
    if cover_h >= 3 && cover_w >= 6 {
        let cover_area_w = cover_w;
        let cover_area_h = cover_h;
        let cover_x = inner.x + (inner.width.saturating_sub(cover_area_w)) / 2;
        let (cover_bytes, cover_hash, dominant_rgb) = {
            let cover_bytes = fs.player.track.cover.clone();
            let cover_hash = fs.player.track.cover_hash;
            let dominant_rgb = cover_hash.and_then(|h| fs.peek_cover_dominant_rgb(h));
            (cover_bytes, cover_hash, dominant_rgb)
        };
        draw_cover_art(f, Rect { x: cover_x, y, width: cover_area_w, height: cover_area_h }, cover_bytes.as_deref().map(|b| b.as_slice()), cover_hash, dominant_rgb, theme, fs, graphics_protocol, picker);
        y += cover_area_h;
    }

    // Cover gap
    if use_cover_gap {
        y += 1;
    }

    // -- Metadata with right-aligned icons --
    if META_H >= 1 {
        let heart = if fs.player.liked { "\u{f004}" } else { "\u{f08a}" };
        let cloud = if fs.player.in_cloud { "\u{f0163}" } else { "" };
        let right = if fs.player.in_cloud {
            format!("{} {}", cloud, heart)
        } else {
            heart.to_string()
        };
        let title_line = compose_left_right_line(&fs.player.track.title, &right, inner.width as usize);
        f.render_widget(Paragraph::new(Line::from(Span::styled(title_line, text_style))), Rect { x: inner.x, y, width: inner.width, height: 1 });
        y += 1;
    }
    if META_H >= 2 {
        let artist = clip_to_display_width(&fs.player.track.artist, inner.width as usize);
        f.render_widget(Paragraph::new(Span::styled(artist, sub_style)), Rect { x: inner.x, y, width: inner.width, height: 1 });
        y += 1;
    }
    if META_H >= 3 {
        let album = clip_to_display_width(&fs.player.track.album, inner.width as usize);
        f.render_widget(Paragraph::new(Span::styled(album, sub_style)), Rect { x: inner.x, y, width: inner.width, height: 1 });
        y += 1;
    }

    // -- Time labels (BEFORE progress bar, like develop) --
    if has_time_row {
        let display_pos = drag_ratio
            .map(|r| {
                Duration::from_secs_f32(
                    fs.player.track.duration.as_secs_f32() * r.clamp(0.0, 1.0),
                )
            })
            .unwrap_or(fs.player.position);
        let left = format_mmss(display_pos);
        let right = format_mmss(fs.player.track.duration);
        let time_line = format!("{}{:>width$}", left, right, width = (inner.width as usize).saturating_sub(left.len()));
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(time_line, sub_style))).alignment(Alignment::Center),
            Rect { x: inner.x, y, width: inner.width, height: 1 },
        );
        y += 1;
    }

    // -- Progress bar (─○─ style) --
    {
        let ratio = drag_ratio
            .map(|r| r.clamp(0.0, 1.0))
            .or_else(|| {
                if fs.player.track.duration.as_millis() > 0 {
                    Some(
                        (fs.player.position.as_millis() as f32
                            / fs.player.track.duration.as_millis() as f32)
                            .clamp(0.0, 1.0),
                    )
                } else {
                    None
                }
            })
            .unwrap_or(0.0);
        let w = inner.width as usize;
        let knob = if w <= 1 {
            0usize
        } else {
            (ratio * (w as f32 - 1.0)).round() as usize
        };
        let left = "\u{2500}".repeat(knob);
        let right = "\u{2500}".repeat(w.saturating_sub(1 + knob));
        let line = Line::from(vec![
            Span::styled(left, Style::default().fg(theme.color_accent2())),
            Span::styled("\u{25CB}", Style::default().fg(theme.color_accent())),
            Span::styled(right, Style::default().fg(theme.color_subtext())),
        ]);
        let progress_rect = Rect { x: inner.x, y, width: inner.width, height: 1 };
        f.render_widget(Paragraph::new(line), progress_rect);
        hits.progress = Some(HitRect { x: progress_rect.x, y: progress_rect.y, width: progress_rect.width, height: 1 });
        y += 1;
    }

    // -- Volume bar [████░░░] --
    {
        let vol = fs.player.volume;
        let w = inner.width as usize;
        if w >= 4 {
            let inner_w = w.saturating_sub(2); // [ ]
            let ratio = vol.clamp(0.0, 1.0);
            let filled = (ratio * inner_w as f32).round() as usize;
            let filled_s = "\u{2588}".repeat(filled.min(inner_w));
            let empty_s = "\u{2591}".repeat(inner_w.saturating_sub(filled.min(inner_w)));
            let line = Line::from(vec![
                Span::styled("[", sub_style),
                Span::styled(filled_s, Style::default().fg(theme.color_accent())),
                Span::styled(empty_s, sub_style),
                Span::styled("]", sub_style),
            ]);
            let vol_rect = Rect { x: inner.x, y, width: inner.width, height: 1 };
            f.render_widget(Paragraph::new(line), vol_rect);
            hits.volume = Some(HitRect { x: vol_rect.x, y: vol_rect.y, width: vol_rect.width, height: 1 });
        }
        y += 1;
    }

    // -- Volume label "Vol XX%" (conditional) --
    if has_vol_label {
        let vol_pct = (fs.player.volume * 100.0).round() as i32;
        let vol_text = format!("Vol {}%", vol_pct);
        f.render_widget(
            Paragraph::new(Span::styled(vol_text, sub_style)).alignment(Alignment::Left),
            Rect { x: inner.x, y, width: inner.width, height: 1 },
        );
        y += 1;
    }

    // -- Controls ([⏮] [▶/⏸] [⏭] repeat) --
    {
        let play_sym = match fs.player.playback {
            crate::app::state::PlaybackState::Playing => "[\u{f04c}]",
            _ => "[\u{f04b}]",
        };
        let repeat_sym = fs.player.repeat_mode.symbol();
        let prev_sym = "[\u{f048}]";
        let next_sym = "[\u{f051}]";

        // Build label for centering calculation (must match spans exactly)
        let label = format!("{} {} {} {}", prev_sym, play_sym, next_sym, repeat_sym);
        let text_w = UnicodeWidthStr::width(label.as_str()) as u16;

        let controls_rect = Rect { x: inner.x, y, width: inner.width, height: 1 };
        let start_x = inner.x + inner.width.saturating_sub(text_w) / 2;

        let w_prev = UnicodeWidthStr::width(prev_sym) as u16;
        let w_play = UnicodeWidthStr::width(play_sym) as u16;
        let w_next = UnicodeWidthStr::width(next_sym) as u16;
        let w_repeat = UnicodeWidthStr::width(repeat_sym) as u16;
        let w_space = 1u16;

        // Spans with trailing spaces (matching develop format)
        let line = Line::from(vec![
            Span::styled(format!("{} ", prev_sym), text_style),
            Span::styled(format!("{} ", play_sym), text_style),
            Span::styled(format!("{} ", next_sym), text_style),
            Span::styled(repeat_sym, sub_style),
        ]);

        // Hit regions (exact positions matching the rendered spans)
        let mut x = start_x;
        hits.prev = Some(HitRect { x, y, width: w_prev, height: 1 });
        x += w_prev + w_space;
        hits.play_pause = Some(HitRect { x, y, width: w_play, height: 1 });
        x += w_play + w_space;
        hits.next = Some(HitRect { x, y, width: w_next, height: 1 });
        x += w_next + w_space;
        hits.repeat = Some(HitRect { x, y, width: w_repeat, height: 1 });

        f.render_widget(
            Paragraph::new(line).alignment(Alignment::Center),
            controls_rect,
        );
    }

    // -- Header with theme + mode label --
    let mode_label = mode_label(fs.player.mode, fs.language);
    let mode_key = match fs.language {
        crate::data::config::Language::Zh => "模式",
        crate::data::config::Language::En => "Mode",
    };
    let header = format!(
        "[{}]  [{}: {}]",
        theme.name.as_label(),
        mode_key,
        mode_label
    );
    f.render_widget(
        Paragraph::new(header)
            .style(sub_style)
            .alignment(Alignment::Right)
            .wrap(Wrap { trim: true }),
        Rect { x: area.x + 2, y: area.y, width: area.width.saturating_sub(4), height: 1 },
    );
}

fn draw_cover_art(
    f: &mut Frame,
    area: Rect,
    cover_bytes: Option<&[u8]>,
    cover_hash: Option<u64>,
    dominant_rgb: Option<(u8, u8, u8)>,
    theme: &crate::ui::theme::Theme,
    fs: &mut crate::ui::fullscreen_state::TmplayerUiState,
    graphics_protocol: GraphicsProtocol,
    picker: &mut Picker,
) {
    if area.width < 3 || area.height < 3 {
        return;
    }

    let border_style = Style::default().fg(theme.color_subtext());
    let show_border = fs.config.album_border;

    if show_border {
        let border_block = Block::default()
            .borders(Borders::ALL)
            .border_style(border_style);
        f.render_widget(border_block, area);
    }

    let inner_w = area.width.saturating_sub(2);
    let inner_h = area.height.saturating_sub(2);
    if inner_w == 0 || inner_h == 0 {
        return;
    }

    let inner_area = Rect {
        x: area.x + 1,
        y: area.y + 1,
        width: inner_w,
        height: inner_h,
    };

    if graphics_protocol != GraphicsProtocol::Off {
        if let (Some(bytes), Some(hash)) = (cover_bytes, cover_hash) {
            if let Some((r, g, b)) = dominant_rgb {
                let bg_style = Style::default().bg(ratatui::style::Color::Rgb(r, g, b));
                f.render_widget(Block::default().style(bg_style), inner_area);
            }

            let cache = &fs.kitty_protocol_cache;
            let needs_recreate = cache.as_ref().map_or(true, |(cached_hash, _)| *cached_hash != hash);
            if needs_recreate {
                if let Ok(img) = image::load_from_memory(bytes) {
                    let (font_w, font_h) = picker.font_size();
                    let target_w = ((inner_w as u32) * (font_w as u32)).max(1);
                    let target_h = ((inner_h as u32) * (font_h as u32)).max(1);
                    let img = img.resize_exact(target_w, target_h, image::imageops::FilterType::Triangle);
                    let protocol = picker.new_resize_protocol(img);
                    fs.kitty_protocol_cache = Some((hash, std::sync::Arc::new(std::sync::Mutex::new(protocol))));
                }
            }
            if let Some((_, ref protocol)) = fs.kitty_protocol_cache {
                let use_crop = matches!(picker.protocol_type(), ratatui_image::picker::ProtocolType::Halfblocks | ratatui_image::picker::ProtocolType::Sixel);
                let widget = if use_crop {
                    StatefulImage::<ratatui_image::protocol::StatefulProtocol>::default()
                        .resize(Resize::Crop(None))
                } else {
                    StatefulImage::<ratatui_image::protocol::StatefulProtocol>::default()
                };
                if let Ok(mut guard) = protocol.lock() {
                    f.render_stateful_widget(widget, inner_area, &mut *guard);
                }
            }
            return;
        }
    }

    let is_animating = fs.cover_anim_started.is_some();
    if is_animating && cover_hash.is_some() {
        if let (Some(prev_bytes), Some(new_bytes), Some(started)) =
            (fs.cover_anim_prev_bytes.as_deref().map(|b| b.as_slice()), cover_bytes, fs.cover_anim_started)
        {
            let elapsed = std::time::Instant::now().duration_since(started);
            let p = (elapsed.as_secs_f64() / 0.22).min(1.0) as f32;
            let offset = (p * inner_w as f32).round() as i16;
            let dir = fs.cover_anim_direction;

            let prev_hash = fs.cover_anim_prev_hash.unwrap_or(0);
            let new_hash_val = cover_hash.unwrap_or(0);

            let prev_key = CoverKey { hash: prev_hash, width: inner_w, height: inner_h };
            let new_key = CoverKey { hash: new_hash_val, width: inner_w, height: inner_h };

            let prev_ascii = get_or_enqueue_ascii(fs, prev_key, prev_bytes);
            let new_ascii = get_or_enqueue_ascii(fs, new_key, new_bytes);

            let composed = compose_slide_cover(inner_w, inner_h, &prev_ascii, &new_ascii, dir, offset);
            if let Some((r, g, b)) = dominant_rgb {
                let bg_style = Style::default().bg(ratatui::style::Color::Rgb(r, g, b));
                f.render_widget(Block::default().style(bg_style), inner_area);
            }
            let lines: Vec<Line> = composed.lines().map(|l| Line::from(Span::styled(l.to_string(), Style::default().fg(theme.color_text())))).collect();
            f.render_widget(Paragraph::new(lines), inner_area);
            return;
        }
    }

    let ascii_art = if let (Some(bytes), Some(hash)) = (cover_bytes, cover_hash) {
        let key = CoverKey { hash, width: inner_w, height: inner_h };
        let mut cache = fs.cover_cache.borrow_mut();
        cache.touch(key);
        if let Some(ascii) = cache.peek(key) {
            if let Some((r, g, b)) = dominant_rgb {
                let bg_style = Style::default().fg(theme.color_text()).bg(ratatui::style::Color::Rgb(r, g, b));
                f.render_widget(Block::default().style(bg_style), inner_area);
            }
            f.render_widget(
                Paragraph::new(Span::styled(ascii, Style::default().fg(theme.color_text()))),
                inner_area,
            );
            return;
        }
        drop(cache);
        fs.queue_cover_ascii_render(key, bytes, '░', None);
        (fill_ascii(inner_w, inner_h, '░'), theme.color_text())
    } else {
        (fill_ascii(inner_w, inner_h, ' '), theme.color_subtext())
    };

    if let Some((r, g, b)) = dominant_rgb {
        let bg_style = Style::default().fg(ascii_art.1).bg(ratatui::style::Color::Rgb(r, g, b));
        f.render_widget(Block::default().style(bg_style), inner_area);
    }

    let lines: Vec<Line> = ascii_art.0.lines().map(|l| Line::from(Span::styled(l.to_string(), Style::default().fg(ascii_art.1)))).collect();
    f.render_widget(Paragraph::new(lines), inner_area);
}

fn fill_ascii(width: u16, height: u16, ch: char) -> String {
    let row = ch.to_string().repeat(width as usize);
    let mut s = String::new();
    for _ in 0..height {
        s.push_str(&row);
        s.push('\n');
    }
    s
}

fn draw_visual_panel(f: &mut Frame, area: Rect, lyrics: &Option<Vec<crate::app::state::LyricLine>>, local_lyrics: &Option<Vec<crate::app::state::LyricLine>>, position: std::time::Duration, lyric_display_mode: crate::app::state::LyricDisplayMode, spectrum_bars: &[f32], visualize: VisualizeMode, theme: &crate::ui::theme::Theme, language: &crate::data::config::Language, config: &crate::data::config::Config, osc_left: &[f32; 64], osc_right: &[f32; 64], osc_phase_left: &[f32; 64], osc_phase_right: &[f32; 64], toast: &Option<(String, std::time::Instant)>) {
    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.color_subtext()));
    if let Some((msg, at)) = toast {
        if at.elapsed() < std::time::Duration::from_millis(1500) {
            block = block.title_bottom(
                ratatui::text::Line::from(format!(" {} ", msg)).alignment(ratatui::layout::Alignment::Center)
            );
        }
    }
    f.render_widget(block, area);

    let inner = area.inner(ratatui::layout::Margin { horizontal: 1, vertical: 1 });
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let has_spectrum = matches!(visualize, VisualizeMode::Bars | VisualizeMode::Oscilloscope);
    let lyric_h = if has_spectrum {
        (inner.height as f32 * config.lyrics_area_ratio as f32 / 100.0) as u16
    } else {
        inner.height
    };
    let spec_h = inner.height.saturating_sub(lyric_h);

    let lyric_area = Rect { height: lyric_h, ..inner };
    let spec_area = Rect { y: inner.y + lyric_h, height: spec_h, ..inner };

    if lyric_area.height > 0 {
        draw_lyrics(f, lyric_area, lyrics, local_lyrics, position, lyric_display_mode, theme, language);
    }

    if spec_area.height > 0 && has_spectrum {
        match visualize {
            VisualizeMode::Oscilloscope => {
                draw_oscilloscope(f, spec_area, osc_left, osc_right, osc_phase_left, osc_phase_right, theme);
            }
            VisualizeMode::Bars => {
                draw_spectrum(f, spec_area, spectrum_bars, theme, config);
            }
            _ => {}
        }
    }
}

fn draw_lyrics(f: &mut Frame, area: Rect, lyrics: &Option<Vec<crate::app::state::LyricLine>>, local_lyrics: &Option<Vec<crate::app::state::LyricLine>>, position: std::time::Duration, lyric_display_mode: crate::app::state::LyricDisplayMode, theme: &crate::ui::theme::Theme, language: &crate::data::config::Language) {
    let lyrics_source = match lyric_display_mode {
        crate::app::state::LyricDisplayMode::Local => {
            local_lyrics.as_ref().or(lyrics.as_ref())
        }
        _ => lyrics.as_ref(),
    };

    let Some(all_lines) = lyrics_source else {
        let msg = match language {
            crate::data::config::Language::Zh => "暂无歌词",
            crate::data::config::Language::En => "No lyrics",
        };
        f.render_widget(Paragraph::new(Line::from(Span::styled(msg, Style::default().fg(theme.color_subtext())))).alignment(Alignment::Center), area);
        return;
    };

    if all_lines.is_empty() {
        let msg = match language {
            crate::data::config::Language::Zh => "暂无歌词",
            crate::data::config::Language::En => "No lyrics",
        };
        f.render_widget(Paragraph::new(Line::from(Span::styled(msg, Style::default().fg(theme.color_subtext())))).alignment(Alignment::Center), area);
        return;
    }

    let pos_ms = position.as_millis() as u64;
    let current = current_lyric_index(all_lines, pos_ms);
    let rows_count = area.height as usize;
    if rows_count == 0 {
        return;
    }

    let accent_style = Style::default().fg(theme.color_accent2()).add_modifier(Modifier::BOLD);
    let sub_style = Style::default().fg(theme.color_subtext());

    let current_row = rows_count / 2;
    let entry_count = (rows_count + 1) / 2;
    let current_entry = entry_count / 2;

    let mut lines: Vec<Line> = vec![Line::from(""); rows_count];

    for e in 0..entry_count {
        let idx = current as isize + e as isize - current_entry as isize;
        if idx < 0 || idx >= all_lines.len() as isize {
            continue;
        }
        let lyric = &all_lines[idx as usize];
        let is_current = idx as usize == current;
        let main_style = if is_current { accent_style } else { sub_style };

        let main_row = e * 2;
        if main_row < rows_count {
            lines[main_row] = Line::from(Span::styled(lyric.text.clone(), main_style));
        }

        let sub_row = main_row + 1;
        let sub = match lyric_display_mode {
            crate::app::state::LyricDisplayMode::Trans => lyric.trans.as_deref(),
            crate::app::state::LyricDisplayMode::Roma => lyric.roma.as_deref(),
            _ => None,
        };
        if let Some(text) = sub {
            if sub_row < rows_count {
                lines[sub_row] = Line::from(Span::styled(
                    text.to_string(),
                    Style::default()
                        .fg(theme.color_subtext())
                        .add_modifier(Modifier::DIM),
                ));
            }
        }
    }

    f.render_widget(Paragraph::new(lines).alignment(Alignment::Center), area);
}

fn draw_spectrum(f: &mut Frame, area: Rect, bars: &[f32], theme: &crate::ui::theme::Theme, config: &crate::data::config::Config) {
    let h = area.height as usize;
    let w = area.width as usize;
    if h == 0 || w == 0 || bars.is_empty() {
        return;
    }

    let bars_h = h.saturating_sub(1);
    if bars_h == 0 {
        return;
    }

    let mono_count = bars.len().max(1);

    let (bar_widths, gap_width, draw_total, x_offset) =
        compute_bar_layout(w, config.bars_gap, mono_count, config.bar_channels);
    if draw_total == 0 || bar_widths.is_empty() {
        return;
    }

    let draw_vals = build_display_vals(bars, draw_total, config.bar_channels);

    let mut grid: Vec<Vec<char>> = vec![vec![' '; w]; bars_h];

    let mut x_cursor = x_offset.min(w);
    for (i, &val) in draw_vals.iter().enumerate() {
        if x_cursor >= w {
            break;
        }
        let bar_width = bar_widths.get(i).copied().unwrap_or(1);
        let val = val.clamp(0.0, 1.0).powf(0.72);

        if config.super_smooth_bar {
            let fill = val * bars_h as f32;
            let full = fill.floor().clamp(0.0, bars_h as f32) as usize;
            let frac = (fill - full as f32).clamp(0.0, 1.0);
            for y in 0..bars_h {
                let row = bars_h - 1 - y;
                let ch = if y < full {
                    '\u{2588}'
                } else if y == full {
                    smooth_char(frac)
                } else {
                    ' '
                };
                if ch != ' ' {
                    for x in x_cursor..(x_cursor + bar_width).min(w) {
                        grid[row][x] = ch;
                    }
                }
            }
        } else {
            let bar_h = (val * bars_h as f32).round() as usize;
            for y in 0..bar_h.min(bars_h) {
                let row = bars_h - 1 - y;
                let ch = density_char(y, bar_h.max(1));
                for x in x_cursor..(x_cursor + bar_width).min(w) {
                    grid[row][x] = ch;
                }
            }
        }

        x_cursor = x_cursor.saturating_add(bar_width);
        if i + 1 < draw_total {
            x_cursor = x_cursor.saturating_add(gap_width);
        }
    }

    let mut lines: Vec<Line> = Vec::with_capacity(bars_h + 1);
    for (row_idx, row) in grid.iter().enumerate() {
        let t = if bars_h <= 1 {
            1.0
        } else {
            row_idx as f32 / (bars_h - 1) as f32
        };
        let fg = vertical_gradient_color(theme, t);
        let s: String = row.iter().collect();
        lines.push(Line::from(Span::styled(s, Style::default().fg(fg))));
    }

    let hint = "\u{2500}".repeat(w);
    let fg = vertical_gradient_color(theme, 1.0);
    lines.push(Line::from(Span::styled(hint, Style::default().fg(fg))));

    f.render_widget(Paragraph::new(lines), area);
}

fn draw_oscilloscope(f: &mut Frame, area: Rect, stereo_left: &[f32; 64], stereo_right: &[f32; 64], phase_left: &[f32; 64], phase_right: &[f32; 64], theme: &crate::ui::theme::Theme) {
    let w_cells = area.width as usize;
    let h_cells = area.height as usize;
    if w_cells == 0 || h_cells == 0 {
        return;
    }

    let w_px = w_cells * 2;
    let h_px = h_cells * 4;
    if w_px == 0 || h_px == 0 {
        return;
    }

    let mid_y = ((h_px as i32) - 1) / 2;
    let (y_left, y_right) = osc_synthesize_waveforms(stereo_left, stereo_right, phase_left, phase_right, w_px, mid_y);

    let cell_bits = osc_rasterize_braille(w_cells, h_cells, &y_left, &y_right);

    let mut lines: Vec<Line> = Vec::with_capacity(h_cells);
    for row in 0..h_cells {
        let t = if h_cells <= 1 {
            1.0
        } else {
            row as f32 / (h_cells - 1) as f32
        };
        let fg = vertical_gradient_color(theme, t);
        let mut s = String::with_capacity(w_cells);
        let base = row * w_cells;
        for col in 0..w_cells {
            let bits = cell_bits[base + col];
            s.push(osc_braille_from_bits(bits));
        }
        lines.push(Line::from(Span::styled(s, Style::default().fg(fg))));
    }

    f.render_widget(Paragraph::new(lines), area);
}

const OSC_BINS: usize = 64;
const OSC_F_MIN_HZ: f32 = 40.0;
const OSC_F_MAX_HZ: f32 = 8000.0;
const OSC_GAMMA: f32 = 1.7;
const OSC_DISPLAY_WINDOW_SEC: f32 = 0.030;

fn osc_freq_for_bin(k: usize) -> f32 {
    let t = k as f32 / (OSC_BINS - 1) as f32;
    OSC_F_MIN_HZ * (OSC_F_MAX_HZ / OSC_F_MIN_HZ).powf(t)
}

fn osc_wrap_tau(mut x: f32) -> f32 {
    const TAU: f32 = std::f32::consts::TAU;
    while x < 0.0 {
        x += TAU;
    }
    while x >= TAU {
        x -= TAU;
    }
    x
}

pub fn osc_advance_phases(phases: &mut [f32; OSC_BINS], dt_sec: f32) {
    if dt_sec <= 0.0 {
        return;
    }
    let dt = dt_sec.clamp(1.0 / 240.0, 1.0 / 5.0);
    for k in 0..OSC_BINS {
        let f = osc_freq_for_bin(k);
        phases[k] = osc_wrap_tau(phases[k] + std::f32::consts::TAU * f * dt);
    }
}

fn osc_synthesize_waveforms(
    stereo_left: &[f32; 64],
    stereo_right: &[f32; 64],
    phase_left: &[f32; 64],
    phase_right: &[f32; 64],
    w_px: usize,
    mid_y: i32,
) -> (Vec<i32>, Vec<i32>) {
    let bin_step = 2usize;
    let mut out_left: Vec<i32> = Vec::with_capacity(w_px);
    let mut out_right: Vec<i32> = Vec::with_capacity(w_px);

    let denom_left = osc_amplitude_denominator(stereo_left, bin_step);
    let denom_right = osc_amplitude_denominator(stereo_right, bin_step);

    for x in 0..w_px {
        let t = (x as f32 / (w_px.saturating_sub(1).max(1) as f32)) * OSC_DISPLAY_WINDOW_SEC;

        let y_l = osc_synth_channel(stereo_left, phase_left, denom_left, t, bin_step);
        let y_r = osc_synth_channel(stereo_right, phase_right, denom_right, t, bin_step);

        out_left.push(osc_map_to_pixel_row(y_l, mid_y));
        out_right.push(osc_map_to_pixel_row(y_r, mid_y));
    }

    (out_left, out_right)
}

fn osc_amplitude_denominator(vals: &[f32; 64], bin_step: usize) -> f32 {
    let mut sum = 0.0f32;
    for k in (0..OSC_BINS).step_by(bin_step) {
        sum += vals[k].clamp(0.0, 1.0).powf(OSC_GAMMA);
    }
    sum.max(1e-3)
}

fn osc_synth_channel(
    vals: &[f32; 64],
    phases: &[f32; 64],
    denom: f32,
    t: f32,
    bin_step: usize,
) -> f32 {
    let mut acc = 0.0f32;
    for k in (0..OSC_BINS).step_by(bin_step) {
        let a = vals[k].clamp(0.0, 1.0).powf(OSC_GAMMA);
        if a <= 0.0 {
            continue;
        }
        let f = osc_freq_for_bin(k);
        let theta = std::f32::consts::TAU * f * t + phases[k];
        acc += a * theta.sin();
    }
    (acc / denom).clamp(-1.0, 1.0)
}

fn osc_map_to_pixel_row(y: f32, mid_y: i32) -> i32 {
    let half = mid_y as f32;
    let px = (y * half).round() as i32;
    (mid_y + px).max(0)
}

fn osc_rasterize_braille(w_cells: usize, h_cells: usize, y_left: &[i32], y_right: &[i32]) -> Vec<u8> {
    let mut bits = vec![0u8; w_cells * h_cells];
    let w_px = w_cells * 2;

    for x_px in 0..w_px {
        let col = x_px / 2;
        if col >= w_cells {
            break;
        }
        if x_px % 2 == 0 {
            let y_l = y_left.get(x_px).copied().unwrap_or(0);
            osc_set_pixel(&mut bits, w_cells, h_cells, col, y_l, true);
        } else {
            let y_r = y_right.get(x_px).copied().unwrap_or(0);
            osc_set_pixel(&mut bits, w_cells, h_cells, col, y_r, false);
        }
    }

    bits
}

fn osc_set_pixel(bits: &mut [u8], w_cells: usize, h_cells: usize, col: usize, y_px: i32, is_left: bool) {
    let cell_y = y_px / 4;
    if cell_y < 0 || cell_y >= h_cells as i32 {
        return;
    }
    let bit_row = (y_px % 4) as u32;
    let cell_idx = cell_y as usize * w_cells + col;
    if cell_idx >= bits.len() {
        return;
    }
    // Braille bit layout:
    // Left column (dots 1-3,7):  0x01  0x08
    //                           0x02  0x10
    //                           0x04  0x20
    //                           0x40  0x80
    // Right column (dots 4-6,8)
    let bit = if is_left {
        [0x01u8, 0x02, 0x04, 0x40]
    } else {
        [0x08u8, 0x10, 0x20, 0x80]
    };
    if (bit_row as usize) < 4 {
        bits[cell_idx] |= bit[bit_row as usize];
    }
}

fn osc_braille_from_bits(bits: u8) -> char {
    std::char::from_u32(0x2800 + bits as u32).unwrap_or(' ')
}

fn compute_bar_layout(
    width: usize,
    gap: bool,
    data_len: usize,
    mode: crate::data::config::BarChannels,
) -> (Vec<usize>, usize, usize, usize) {
    use crate::data::config::BarChannels;
    if width == 0 {
        return (Vec::new(), 0, 0, 0);
    }

    let mut desired_total = match mode {
        BarChannels::Mono => data_len,
        BarChannels::Stereo => data_len.saturating_mul(2),
    };

    let max_total = if gap {
        width.div_ceil(2).max(1)
    } else {
        (width / 2).max(1)
    };
    if desired_total > max_total {
        desired_total = max_total;
    }
    if mode == BarChannels::Stereo && desired_total % 2 == 1 {
        desired_total = desired_total.saturating_sub(1).max(2);
    }

    let mut bars = desired_total.max(1);
    loop {
        if !gap {
            let bar_w = width / bars;
            if bar_w >= 2 {
                let used = bars * bar_w;
                let mut widths = vec![bar_w; bars];
                let mut remainder = width.saturating_sub(used);
                for w in &mut widths {
                    if remainder == 0 {
                        break;
                    }
                    *w += 1;
                    remainder -= 1;
                }
                let used = widths.iter().sum::<usize>();
                let offset = width.saturating_sub(used) / 2;
                return (widths, 0, bars, offset);
            }
        } else {
            let mut bar_w = width / bars;
            while bar_w >= 1 {
                let gap_w = bar_w.div_ceil(2);
                let needed = bars * bar_w + (bars.saturating_sub(1)) * gap_w;
                if needed <= width {
                    let mut widths = vec![bar_w; bars];
                    let mut remainder = width.saturating_sub(needed);
                    for w in &mut widths {
                        if remainder == 0 {
                            break;
                        }
                        *w += 1;
                        remainder -= 1;
                    }
                    let used = widths.iter().sum::<usize>() + (bars.saturating_sub(1)) * gap_w;
                    let offset = width.saturating_sub(used) / 2;
                    return (widths, gap_w, bars, offset);
                }
                if bar_w == 1 {
                    break;
                }
                bar_w -= 1;
            }
        }

        if bars <= 1 {
            let used = width.max(1);
            let offset = width.saturating_sub(used) / 2;
            return (vec![used], 0, 1, offset);
        }
        bars -= 1;
    }
}

fn build_display_vals(
    data: &[f32],
    draw_total: usize,
    mode: crate::data::config::BarChannels,
) -> Vec<f32> {
    use crate::data::config::BarChannels;
    let data_len = data.len().max(1);
    if draw_total == 0 {
        return Vec::new();
    }

    match mode {
        BarChannels::Mono => (0..draw_total)
            .map(|i| sample_val(data, data_len, draw_total, i))
            .collect(),
        BarChannels::Stereo => {
            let per_side = (draw_total / 2).max(1);
            let mut right: Vec<f32> = (0..per_side)
                .map(|i| sample_val(data, data_len, per_side, i))
                .collect();
            let mut left = right.clone();
            left.reverse();
            left.append(&mut right);
            left
        }
    }
}

fn sample_val(data: &[f32], data_len: usize, draw_len: usize, i: usize) -> f32 {
    let idx = ((i as u32) * (data_len as u32) / (draw_len as u32))
        .min((data_len - 1) as u32) as usize;
    data.get(idx).copied().unwrap_or(0.0).clamp(0.0, 1.0)
}

fn smooth_char(frac: f32) -> char {
    if frac <= 0.0 {
        ' '
    } else if frac < 1.0 / 7.0 {
        '\u{2582}'
    } else if frac < 2.0 / 7.0 {
        '\u{2583}'
    } else if frac < 3.0 / 7.0 {
        '\u{2584}'
    } else if frac < 4.0 / 7.0 {
        '\u{2585}'
    } else if frac < 5.0 / 7.0 {
        '\u{2586}'
    } else if frac < 6.0 / 7.0 {
        '\u{2587}'
    } else {
        '\u{2588}'
    }
}

fn density_char(level: usize, height: usize) -> char {
    if height == 0 {
        return ' ';
    }
    if height == 1 {
        return '\u{2591}';
    }
    let ratio = level as f32 / height as f32;
    if ratio < 0.25 {
        '\u{2588}'
    } else if ratio < 0.50 {
        '\u{2593}'
    } else if ratio < 0.75 {
        '\u{2592}'
    } else {
        '\u{2591}'
    }
}

fn vertical_gradient_color(theme: &crate::ui::theme::Theme, t: f32) -> ratatui::style::Color {
    let top = theme.color_accent2();
    let bottom = theme.color_accent3();
    mix_color(top, bottom, t)
}

fn mix_color(a: ratatui::style::Color, b: ratatui::style::Color, t: f32) -> ratatui::style::Color {
    let t = t.clamp(0.0, 1.0);
    match (a, b) {
        (ratatui::style::Color::Rgb(ar, ag, ab), ratatui::style::Color::Rgb(br, bg, bb)) => {
            let r = (ar as f32 + (br as f32 - ar as f32) * t) as u8;
            let g = (ag as f32 + (bg as f32 - ag as f32) * t) as u8;
            let b = (ab as f32 + (bb as f32 - ab as f32) * t) as u8;
            ratatui::style::Color::Rgb(r, g, b)
        }
        _ => a,
    }
}

fn current_lyric_index(lines: &[crate::app::state::LyricLine], pos_ms: u64) -> usize {
    let mut idx = 0;
    for (i, line) in lines.iter().enumerate() {
        if line.start_ms <= pos_ms {
            idx = i;
        } else {
            break;
        }
    }
    idx
}

fn format_mmss(d: std::time::Duration) -> String {
    let total = d.as_secs();
    let m = total / 60;
    let s = total % 60;
    format!("{:02}:{:02}", m, s)
}

fn mode_label(m: PlayMode, lang: crate::data::config::Language) -> String {
    match (m, lang) {
        (PlayMode::Idle, crate::data::config::Language::Zh) => "网络".into(),
        (PlayMode::LocalPlayback, crate::data::config::Language::Zh) => "本地".into(),
        (PlayMode::Idle, crate::data::config::Language::En) => "Network".into(),
        (PlayMode::LocalPlayback, crate::data::config::Language::En) => "Local".into(),
    }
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

fn compose_left_right_line(left: &str, right: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let right_w = right.width().min(width);
    let left_max = width.saturating_sub(right_w + 1);
    let left_text = clip_to_display_width(left, left_max);
    let used = left_text.width() + right_w;
    let pad = width.saturating_sub(used);
    format!("{left_text}{}{right}", " ".repeat(pad))
}

// -- Cover slide animation helpers --

fn compose_slide_cover(width: u16, height: u16, from_ascii: &str, to_ascii: &str, dir: i8, offset: i16) -> String {
    let w = width as i16;
    let h = height as usize;
    let mut grid: Vec<Vec<char>> = vec![vec![' '; width as usize]; h];
    let from_lines = split_lines(from_ascii, h);
    let to_lines = split_lines(to_ascii, h);
    let (from_dx, to_dx) = if dir < 0 {
        (-offset, w - offset)
    } else {
        (offset, -w + offset)
    };
    blit_grid(&mut grid, &from_lines, from_dx);
    blit_grid(&mut grid, &to_lines, to_dx);
    let mut out = String::with_capacity((width as usize + 1) * h);
    for row in grid {
        out.extend(row);
        out.push('\n');
    }
    out
}

fn split_lines(s: &str, expected: usize) -> Vec<Vec<char>> {
    let mut out: Vec<Vec<char>> = Vec::with_capacity(expected);
    for line in s.lines() {
        out.push(line.chars().collect());
        if out.len() >= expected {
            break;
        }
    }
    while out.len() < expected {
        out.push(Vec::new());
    }
    out
}

fn blit_grid(dst: &mut [Vec<char>], src: &[Vec<char>], dx: i16) {
    let h = dst.len().min(src.len());
    for y in 0..h {
        for (x, &ch) in src[y].iter().enumerate() {
            let target_x = x as i16 + dx;
            if target_x >= 0 && (target_x as usize) < dst[y].len() && ch != ' ' {
                dst[y][target_x as usize] = ch;
            }
        }
    }
}

fn get_or_enqueue_ascii(fs: &crate::ui::fullscreen_state::TmplayerUiState, key: CoverKey, bytes: &[u8]) -> String {
    let cached = fs.cover_cache.borrow_mut().get(key);
    match cached {
        Some(s) => s,
        None => {
            fs.queue_cover_ascii_render(key, bytes, '░', None);
            fill_ascii(key.width, key.height, '░')
        }
    }
}

fn render_eq_modal(
    f: &mut ratatui::Frame,
    full_area: Rect,
    eq: crate::app::state::EqSettings,
    eq_selected: usize,
    theme: &crate::ui::theme::Theme,
    language: &crate::data::config::Language,
    config: &crate::data::config::Config,
) {
    use ratatui::layout::Rect;
    use ratatui::style::{Modifier, Style};
    use ratatui::text::{Line, Span};
    use ratatui::widgets::{Block, Borders, Paragraph, Wrap};

    let size = full_area;
    if size.width < 46 || size.height < 33 {
        return;
    }

    let area = centered_rect(size, 44, 31);
    f.render_widget(ratatui::widgets::Clear, area);

    let border_style = Style::default()
        .fg(theme.color_subtext())
        .bg(theme.color_surface());

    let title = match language {
        crate::data::config::Language::Zh => " 均衡器 ",
        crate::data::config::Language::En => " Equalizer ",
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(crate::ui::borders::SOLID_BORDER)
        .title(title)
        .style(border_style);
    f.render_widget(block, area);

    let inner = area.inner(ratatui::layout::Margin {
        horizontal: 1,
        vertical: 1,
    });

    let bg = Style::default().bg(theme.color_surface());
    let sub = Style::default()
        .fg(theme.color_subtext())
        .bg(theme.color_surface());
    let text = Style::default()
        .fg(theme.color_text())
        .bg(theme.color_surface());
    let selected_bg = Style::default()
        .fg(theme.color_base())
        .bg(theme.color_accent())
        .add_modifier(Modifier::BOLD);

    if inner.height < 3 {
        return;
    }

    let hint_rect = Rect {
        x: inner.x,
        y: inner.y,
        width: inner.width,
        height: 1,
    };
    let freq_label_rect = Rect {
        x: inner.x,
        y: inner.y + inner.height - 2,
        width: inner.width,
        height: 1,
    };
    let gain_label_rect = Rect {
        x: inner.x,
        y: inner.y + inner.height - 1,
        width: inner.width,
        height: 1,
    };
    let bars_rect = Rect {
        x: inner.x,
        y: inner.y + 1,
        width: inner.width,
        height: inner.height.saturating_sub(3),
    };

    // Hint line
    let hint = match language {
        crate::data::config::Language::Zh => "↑↓ 调整增益  ←→ 切换频段  Alt+R 重置",
        crate::data::config::Language::En => "↑↓ Adjust gain  ←→ Switch band  Alt+R Reset",
    };
    f.render_widget(Paragraph::new(hint).style(sub).wrap(Wrap { trim: true }), hint_rect);

    const BANDS: usize = crate::app::state::EQ_BANDS;
    const BAR_W: u16 = 2;
    const GAP: u16 = 1;

    fn fmt_db2(v: f32) -> String {
        let i = v.clamp(-12.0, 12.0).round() as i32;
        format!("{:+03}", i)
    }

    fn fmt_freq(freq_hz: f32) -> String {
        let f = freq_hz.round() as i32;
        if f >= 1000 {
            format!("{}k", f / 1000)
        } else {
            format!("{f}")
        }
    }

    let gains = eq.bands_db;
    let freq_labels: Vec<String> = crate::app::state::EQ_FREQS_HZ
        .iter()
        .map(|&f| fmt_freq(f))
        .collect();
    let gain_labels: Vec<String> = gains.iter().map(|&g| fmt_db2(g)).collect();

    let gaps_w = GAP.saturating_mul((BANDS as u16).saturating_sub(1));
    let mut cw = if bars_rect.width > gaps_w {
        (bars_rect.width - gaps_w) / (BANDS as u16)
    } else {
        BAR_W
    };
    cw = cw.clamp(BAR_W, 10);
    let total_w: u16 = cw.saturating_mul(BANDS as u16) + gaps_w;
    let x0 = bars_rect.x + (bars_rect.width.saturating_sub(total_w)) / 2;
    let gap = GAP;

    let want_h: u16 = 25;
    let bars_h = if bars_rect.height >= want_h {
        want_h
    } else {
        bars_rect.height.max(3)
    };
    let y0 = bars_rect.y + (bars_rect.height.saturating_sub(bars_h)) / 2;

    let row_to_db = |r: i32| -> i32 {
        if bars_h == want_h {
            12 - r
        } else {
            let mid = (bars_h as i32) / 2;
            if r == mid {
                0
            } else if r < mid {
                let level = (mid - r) as f32;
                let max = mid.max(1) as f32;
                ((12.0 * (level / max)).round() as i32).clamp(0, 12)
            } else {
                let level = (r - mid) as f32;
                let max = (bars_h as i32 - 1 - mid).max(1) as f32;
                (-(12.0 * (level / max)).round() as i32).clamp(-12, 0)
            }
        }
    };

    let mut lines: Vec<Line> = Vec::with_capacity(bars_h as usize);
    for r in 0..bars_h {
        let rr = r as i32;
        let db_row = row_to_db(rr);

        let mut spans: Vec<Span> = Vec::new();

        if x0 > bars_rect.x {
            spans.push(Span::styled(
                " ".repeat((x0 - bars_rect.x) as usize),
                bg,
            ));
        }

        for b in 0..BANDS {
            let gain = gains[b].clamp(-12.0, 12.0).round() as i32;
            let filled = if db_row == 0 {
                false
            } else if db_row > 0 {
                gain > 0 && db_row <= gain
            } else {
                gain < 0 && db_row >= gain
            };

            let left_pad = cw.saturating_sub(BAR_W) / 2;
            let right_pad = cw.saturating_sub(BAR_W) - left_pad;
            let mut cell = String::new();
            cell.push_str(&" ".repeat(left_pad as usize));
            if db_row == 0 {
                cell.push_str("▓▓");
            } else {
                cell.push_str(if filled { "██" } else { "░░" });
            }
            cell.push_str(&" ".repeat(right_pad as usize));
            if b + 1 < BANDS {
                cell.push_str(&" ".repeat(gap as usize));
            }

            spans.push(Span::styled(cell, text));
        }

        let drawn = (cw.saturating_mul(BANDS as u16)
            + gap.saturating_mul((BANDS as u16).saturating_sub(1)))
            + (x0 - bars_rect.x);
        if drawn < bars_rect.width {
            spans.push(Span::styled(
                " ".repeat((bars_rect.width - drawn) as usize),
                bg,
            ));
        }

        lines.push(Line::from(spans));
    }

    let draw_rect = Rect {
        x: bars_rect.x,
        y: y0,
        width: bars_rect.width,
        height: bars_h,
    };
    f.render_widget(
        Paragraph::new(lines).style(bg).wrap(Wrap { trim: false }),
        draw_rect,
    );

    // bottom labels
    let mut freq_spans: Vec<Span> = Vec::new();
    let mut gain_spans: Vec<Span> = Vec::new();
    if x0 > bars_rect.x {
        let pad = " ".repeat((x0 - bars_rect.x) as usize);
        freq_spans.push(Span::styled(pad.clone(), bg));
        gain_spans.push(Span::styled(pad, bg));
    }
    for b in 0..BANDS {
        let style = if b == eq_selected {
            selected_bg
        } else {
            sub
        };

        let mut ftxt = freq_labels[b].clone();
        if unicode_width::UnicodeWidthStr::width(ftxt.as_str()) as u16 > cw {
            ftxt = ftxt.chars().take(cw as usize).collect();
        }
        let fpad = cw.saturating_sub(unicode_width::UnicodeWidthStr::width(ftxt.as_str()) as u16);
        let fleft = fpad / 2;
        let fright = fpad - fleft;
        let mut fcell = format!(
            "{}{}{}",
            " ".repeat(fleft as usize),
            ftxt,
            " ".repeat(fright as usize)
        );
        if b + 1 < BANDS {
            fcell.push_str(&" ".repeat(gap as usize));
        }
        freq_spans.push(Span::styled(fcell, style));

        let mut gtxt = gain_labels[b].clone();
        if unicode_width::UnicodeWidthStr::width(gtxt.as_str()) as u16 > cw {
            gtxt = gtxt.chars().take(cw as usize).collect();
        }
        let gpad = cw.saturating_sub(unicode_width::UnicodeWidthStr::width(gtxt.as_str()) as u16);
        let gleft = gpad / 2;
        let gright = gpad - gleft;
        let mut gcell = format!(
            "{}{}{}",
            " ".repeat(gleft as usize),
            gtxt,
            " ".repeat(gright as usize)
        );
        if b + 1 < BANDS {
            gcell.push_str(&" ".repeat(gap as usize));
        }
        gain_spans.push(Span::styled(gcell, style));
    }
    f.render_widget(
        Paragraph::new(Line::from(freq_spans)).style(bg),
        freq_label_rect,
    );
    f.render_widget(
        Paragraph::new(Line::from(gain_spans)).style(bg),
        gain_label_rect,
    );
}

fn render_rename_modal(
    f: &mut ratatui::Frame,
    full_area: Rect,
    info: &crate::app::state::PendingRenameInfo,
    theme: &crate::ui::theme::Theme,
    language: &crate::data::config::Language,
) {
    use ratatui::layout::Rect;
    use ratatui::style::Style;
    use ratatui::text::{Line, Span};
    use ratatui::widgets::{Block, Borders, Paragraph};

    let size = full_area;
    if size.width < 54 || size.height < 14 {
        return;
    }

    let area = centered_rect(size, 54, 14);
    f.render_widget(ratatui::widgets::Clear, area);

    let title = match language {
        crate::data::config::Language::Zh => " 重命名文件 ",
        crate::data::config::Language::En => " Rename file ",
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(crate::ui::borders::SOLID_BORDER)
        .title(title)
        .style(
            Style::default()
                .fg(theme.color_accent())
                .bg(theme.color_surface()),
        );
    f.render_widget(block, area);

    let inner = area.inner(ratatui::layout::Margin {
        horizontal: 2,
        vertical: 1,
    });

    let text_style = Style::default().fg(theme.color_text());
    let sub_style = Style::default().fg(theme.color_subtext());
    let accent_style = Style::default().fg(theme.color_accent());
    let accent2_style = Style::default().fg(theme.color_accent2());

    let mut rows: Vec<Line> = Vec::new();
    rows.push(Line::from(vec![
        Span::styled(" current: ", sub_style),
        Span::styled(info.current_filename(), text_style),
    ]));
    rows.push(Line::from(vec![
        Span::styled(" preview: ", sub_style),
        Span::styled(info.new_filename(), accent2_style),
    ]));
    rows.push(Line::from(Span::styled("", text_style)));

    let schemes: [&str; 4] = match language {
        crate::data::config::Language::Zh => ["{艺术家} - {标题}", "{标题} - {艺术家}", "{标题}", "自定义模板"],
        crate::data::config::Language::En => ["{artist} - {title}", "{title} - {artist}", "{title}", "Custom"],
    };

    for (i, label) in schemes.iter().enumerate() {
        let is_selected = i == info.selected_row;
        let is_custom = i == 3;

        let line_content = if is_custom {
            let template = if info.custom_text.is_empty() { "{title}" } else { &info.custom_text };
            if is_selected {
                format!(" > {} [{}]", label, template)
            } else {
                format!("   {} [{}]", label, template)
            }
        } else if is_selected {
            format!(" > {}", label)
        } else {
            format!("   {}", label)
        };

        rows.push(Line::from(Span::styled(
            line_content,
            if is_selected { accent_style } else { text_style },
        )));
    }

    let separator_label = match language {
        crate::data::config::Language::Zh => "分隔符",
        crate::data::config::Language::En => "separator",
    };
    let sep_value = if info.composer_separator.is_empty() { "," } else { &info.composer_separator };
    let is_sep_selected = info.selected_row == 4;
    let sep_content = if is_sep_selected {
        format!(" > {}: {}", separator_label, sep_value)
    } else {
        format!("   {}: {}", separator_label, sep_value)
    };
    rows.push(Line::from(Span::styled(
        sep_content,
        if is_sep_selected { accent_style } else { text_style },
    )));

    let prompt = match language {
        crate::data::config::Language::Zh => " ↑↓ 选择方案  Y 确认  N 取消 ",
        crate::data::config::Language::En => " ↑↓ select  Y confirm  N cancel ",
    };

    f.render_widget(
        Paragraph::new(rows).style(Style::default().bg(theme.color_surface())),
        inner,
    );

    let hint_y = area.y + area.height.saturating_sub(2);
    let hint_area = Rect {
        x: area.x + 1,
        y: hint_y,
        width: area.width.saturating_sub(2),
        height: 1,
    };
    f.render_widget(
        Paragraph::new(prompt)
            .alignment(Alignment::Center)
            .style(Style::default().fg(theme.color_subtext()).bg(theme.color_surface())),
        hint_area,
    );
}

fn centered_rect(size: Rect, width: u16, height: u16) -> Rect {
    let w = width.min(size.width.saturating_sub(4)).max(10);
    let h = height.min(size.height.saturating_sub(4)).max(6);
    Rect {
        x: size.x + (size.width.saturating_sub(w)) / 2,
        y: size.y + (size.height.saturating_sub(h)) / 2,
        width: w,
        height: h,
    }
}
