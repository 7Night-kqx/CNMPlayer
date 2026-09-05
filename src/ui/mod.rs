use crate::app::{App, Overlay, Page};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use unicode_width::UnicodeWidthStr;

static DRAW_FRAME: AtomicU64 = AtomicU64::new(0);

pub(crate) fn bump_draw_frame() {
    DRAW_FRAME.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn draw_frame_index() -> u64 {
    DRAW_FRAME.load(Ordering::Relaxed)
}

static COVER_FORCE_RETX: AtomicU64 = AtomicU64::new(0);
static LAST_OVERLAY_SIG: AtomicU64 = AtomicU64::new(u64::MAX);

pub(crate) fn cover_force_retx_index() -> u64 {
    COVER_FORCE_RETX.load(Ordering::Relaxed)
}

pub(crate) fn bump_cover_force_retx() {
    COVER_FORCE_RETX.fetch_add(1, Ordering::Relaxed);
}

pub mod author;
pub mod borders;
pub mod cloud_upload;
pub mod compare;
pub mod fullscreen;
pub mod fullscreen_state;
pub mod home;
pub mod loading;
pub mod local_library;
pub mod login;
pub mod page_lyrics;
pub mod player_bar;
pub mod playlist;
pub mod queue_panel;
pub mod recognize;
pub mod save_metadata;
pub mod search;
pub mod search_box;
pub mod settings;
pub mod spectrogram;
pub mod theme;
pub mod track_detail;

pub fn draw_settings(frame: &mut Frame, app: &mut App) {
    if matches!(
        app.overlay,
        Some(Overlay::Settings)
            | Some(Overlay::SettingsGeneral)
            | Some(Overlay::SettingsHome)
            | Some(Overlay::SettingsDownloadNetwork)
            | Some(Overlay::SettingsPlayback)
            | Some(Overlay::SettingsAdvanced)
            | Some(Overlay::SettingsKeybinds)
            | Some(Overlay::SettingsAbout)
            | Some(Overlay::SettingsAccount)
            | Some(Overlay::SettingsAccountPick)
    ) {
        settings::draw_settings_modal(frame, app);
    }
    if matches!(app.overlay, Some(Overlay::SearchBox)) {
        search_box::draw_search_box_overlay(frame, app);
    }
}

pub fn draw(frame: &mut Frame, app: &mut App) {
    bump_draw_frame();
    frame.render_widget(Clear, frame.area());

    let save_phase_key = if !app.save_metadata_active {
        0
    } else {
        match app.save_metadata_phase {
            crate::app::SaveMetadataPhase::SourceSelect => 1,
            crate::app::SaveMetadataPhase::Fetching => 2,
            crate::app::SaveMetadataPhase::SaveConfirm => 3,
            crate::app::SaveMetadataPhase::MatchFailed => 4,
        }
    };
    let host_overlay_sig = (
        app.cloud_match.active,
        save_phase_key,
        app.track_detail.is_some(),
        app.download_confirm.is_some(),
        app.queue_panel.is_visible(),
        app.cloud_upload_panel.is_visible(),
        app.toast.is_some(),
        app.overlay.is_some(),
        app.fullscreen_state
            .as_ref()
            .map_or(false, |fs| {
                fs.overlay != crate::app::state::Overlay::None
            }),
        app.recognition.active(),
    );

    {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let mut h = DefaultHasher::new();
        host_overlay_sig.hash(&mut h);
        (
            app.home.delete_confirm.is_some(),
            app.home.collect_confirm.is_some(),
            app.home_sidebar.pin_confirm.is_some(),
            app.home_sidebar.local_delete_confirm.is_some(),
            app.home_sidebar.collected_unsubscribe_confirm.is_some(),
        )
            .hash(&mut h);
        let force_sig = h.finish();
        let prev = LAST_OVERLAY_SIG.swap(force_sig, Ordering::Relaxed);
        if prev != u64::MAX && prev != force_sig {
            COVER_FORCE_RETX.fetch_add(1, Ordering::Relaxed);
        }
    }

    if app.page == Page::FullscreenPlayback {
        if let Some(fs) = app.fullscreen_state.as_mut() {
            if fs.last_host_overlay_sig != Some(host_overlay_sig) {
                fs.kitty_protocol_cache = None;
                fs.last_host_overlay_sig = Some(host_overlay_sig);
            }
        }
    }

    match app.page {
        Page::Login => login::draw_login(frame, app),
        Page::Loading => loading::draw_loading(frame, app),
        Page::Home => home::draw_home(frame, app),
        Page::Playlist => playlist::draw_playlist(frame, app),
        Page::Author => author::draw_author(frame, app),
        Page::Search => search::draw_search(frame, app),
        Page::LocalLibrary => local_library::draw_local_library(frame, app),
        Page::FullscreenPlayback => fullscreen::draw_fullscreen_playback(frame, app),
    }

    if app.queue_panel.is_visible() {
        let full = frame.area();
        let content_h = if app.page == Page::FullscreenPlayback {
            full.height
        } else {
            full.height.saturating_sub(crate::ui::player_bar::PLAYER_BAR_HEIGHT)
        };
        let panel_area = Rect {
            x: full.x,
            y: full.y,
            width: full.width,
            height: content_h,
        };
        queue_panel::draw_queue_panel(frame, app, panel_area);
    }

    if app.cloud_upload_panel.is_visible() {
        let full = frame.area();
        cloud_upload::draw_cloud_upload_panel(frame, app, full);
    }

    let cloud_match_global =
        app.cloud_match.active
            && (app.cloud_match_above_detail
                || !matches!(app.page, Page::Playlist | Page::LocalLibrary));

    if cloud_match_global && !app.cloud_match_above_detail {
        crate::ui::playlist::draw_cloud_match_dialog(frame, app, frame.area());
    }

    if app.track_detail.is_some() {
        track_detail::draw_track_detail_overlay(frame, app);
    }

    if app.download_confirm.is_some() && !cloud_match_global {
        draw_download_confirm_dialog(frame, app);
    }

    if cloud_match_global && app.cloud_match_above_detail {
        crate::ui::playlist::draw_cloud_match_dialog(frame, app, frame.area());
    }

    if app.save_metadata_active
        && !(app.cloud_match.active
            && app.cloud_match.mode == crate::app::CloudMatchMode::MetadataMatch)
    {
        crate::ui::save_metadata::draw_save_metadata_overlay(frame, app);
    }

    if app.recognition.active()
        && app.track_detail.is_none()
        && app.download_confirm.is_none()
        && !app.save_metadata_active
        && !app.cloud_upload_panel.is_visible()
    {
        crate::ui::recognize::draw_recognize_overlay(frame, app);
    }

    if app.spectrogram.is_some()
        && app.track_detail.is_none()
        && app.download_confirm.is_none()
        && !app.save_metadata_active
    {
        crate::ui::spectrogram::draw_spectrogram_overlay(frame, app);
    }

    draw_u_match_dialog(frame, app);

    draw_toast(frame, app);
    draw_fullscreen_transition(frame, app);
}

fn draw_fullscreen_transition(frame: &mut Frame, app: &mut App) {
    let Some(t) = &app.fullscreen_transition else {
        return;
    };
    let p = (t.started_at.elapsed().as_secs_f32() / crate::app::FULLSCREEN_TRANSITION_SECS)
        .clamp(0.0, 1.0);
    let progress = if t.opening { p } else { 1.0 - p };

    let full = frame.area();
    if full.width == 0 || full.height == 0 {
        return;
    }
    let bar_h = 5_u16.min(full.height);
    let span = full.height.saturating_sub(bar_h);
    let animated = bar_h + (span as f32 * progress) as u16;
    let overlay = Rect {
        x: full.x,
        y: full.y + full.height.saturating_sub(animated),
        width: full.width,
        height: animated,
    };

    frame.render_widget(Clear, overlay);
    frame.render_widget(
        Block::default()
            .borders(Borders::TOP)
            .border_style(Style::default().fg(app.theme.color_surface()))
            .style(Style::default().bg(app.theme.color_base())),
        overlay,
    );
}

fn draw_toast(frame: &mut Frame, app: &mut App) {
    const DURATION: Duration = Duration::from_millis(2500);
    let Some((msg, at)) = &app.toast else {
        return;
    };
    if at.elapsed() > DURATION {
        return;
    }
    let full = frame.area();
    if full.width == 0 || full.height == 0 {
        return;
    }
    let text = format!(" {} ", msg);
    let w = text.width() as u16;
    let x = full.x + full.width.saturating_sub(w) / 2;
    let y = full.y + full
        .height
        .saturating_sub(crate::ui::player_bar::PLAYER_BAR_HEIGHT + 1);
    let area = Rect {
        x,
        y,
        width: w.min(full.width),
        height: 1,
    };
    let style = Style::default()
        .fg(app.theme.color_text())
        .bg(app.theme.color_accent())
        .add_modifier(Modifier::BOLD);
    frame.render_widget(Paragraph::new(Line::from(Span::styled(text, style))), area);
}

pub fn draw_confirm_dialog(frame: &mut Frame, app: &mut App, area: Rect, title: &str, hint: &str) {
    let title_w = UnicodeWidthStr::width(title) as u16;
    let hint_w = UnicodeWidthStr::width(hint) as u16;
    let w = (title_w.max(hint_w) + 6).min(area.width.saturating_sub(2));
    if w < 12 {
        return;
    }
    let h = 5u16;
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
        Line::styled(hint, Style::default().fg(app.theme.color_subtext())),
    ];
    frame.render_widget(Paragraph::new(lines.to_vec()).style(dialog_style), inner);
}

pub fn draw_download_confirm_dialog(frame: &mut Frame, app: &mut App) {
    let Some(confirm) = &app.download_confirm else {
        return;
    };
    let full = frame.area();
    if full.width == 0 || full.height == 0 {
        return;
    }

    let lang = |zh: &str, en: &str| app.lang_text(zh, en).to_string();

    let title = lang("确认下载", "Confirm Download");
    let file_line = format!("{}: {}", lang("文件名", "File Name"), confirm.file_name);
    let quality_label =
        settings::audio_quality_label(app, confirm.selected_quality);
    let size_suffix = if confirm.file_size == 0 {
        format!(" ({})", lang("未知", "Unknown"))
    } else {
        format!(" ({})", format_file_size(confirm.file_size))
    };
    let quality_line = format!("{}: {}{}", lang("音质", "Quality"), quality_label, size_suffix);
    let meta_mode_label = app
        .config
        .write_metadata_after_download
        .label(&app.config.language);
    let meta_line = format!("{}: {}", lang("写入元数据", "Write Metadata"), meta_mode_label);
    let action_label = confirm.download_action.label(&app.config.language);
    let action_line = format!("{}: {}", lang("操作", "Action"), action_label);
    let hint = format!(
        "{}     {}     {}     {}",
        lang("↑↓ 选择", "↑↓ select"),
        lang("←→ 切换", "←→ switch"),
        lang("Enter 确认", "Enter confirm"),
        lang("Esc 取消", "Esc cancel"),
    );

    let w = ((title
        .width()
        .max(file_line.width())
        .max(quality_line.width())
        .max(meta_line.width())
        .max(action_line.width())
        .max(hint.width())
        + 6) as u16)
        .min(full.width.saturating_sub(2));
    if w < 12 {
        return;
    }
    let h = 8u16;
    let x = full.x + (full.width.saturating_sub(w)) / 2;
    let y = full.y + (full.height.saturating_sub(h)) / 2;
    let dialog = Rect {
        x,
        y,
        width: w,
        height: h,
    };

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
    let focused = confirm.focused_config;
    let config_style = |is_focused: bool| {
        if is_focused {
            Style::default()
                .fg(app.theme.color_accent())
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(app.theme.color_subtext())
        }
    };
    let quality_style = config_style(focused == 0);
    let meta_style = config_style(focused == 1);
    let action_style = config_style(focused == 2);
    let lines = [
        Line::styled(
            title,
            Style::default()
                .fg(app.theme.color_text())
                .add_modifier(Modifier::BOLD),
        ),
        Line::styled(file_line, Style::default().fg(app.theme.color_text())),
        Line::styled(quality_line, quality_style),
        Line::styled(meta_line, meta_style),
        Line::styled(action_line, action_style),
        Line::styled(hint, Style::default().fg(app.theme.color_subtext())),
    ];
    frame.render_widget(Paragraph::new(lines.to_vec()).style(dialog_style), inner);
}

/// 全屏弹窗遮罩样式。halfblocks 下图片=文本单元格，遮罩会把它涂成黑块
/// （halfblocks 无独立图形层、无法压暗图片），故与 transparent_background 一样跳过。
pub(crate) fn dim_mask_style(app: &App) -> Style {
    if app.config.transparent_background
        || app.graphics_picker.protocol_type()
            == ratatui_image::picker::ProtocolType::Halfblocks
    {
        Style::default()
    } else {
        Style::default().bg(app.theme.color_base())
    }
}

pub fn format_file_size(bytes: u64) -> String {
    if bytes >= 1_073_741_824 {
        format!("{:.1} GB", bytes as f64 / 1_073_741_824.0)
    } else if bytes >= 1_048_576 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{} B", bytes)
    }
}

/// Builds the hint line text (respecting language) without rendering.
/// Low-priority items drop first when `max_width` is exceeded.
pub fn build_key_hint_text(app: &App, items: &[(&str, &str, &str)], max_width: usize) -> String {
    let zh = matches!(app.config.language, crate::data::config::Language::Zh);
    let mut text = String::new();
    for (zh_label, en_label, key) in items {
        let label = if zh { zh_label } else { en_label };
        let piece = if text.is_empty() {
            format!("{key} {label}")
        } else {
            format!("  {key} {label}")
        };
        let candidate = format!("{text}{piece}");
        if candidate.width() > max_width {
            break;
        }
        text = candidate;
    }
    text
}

/// Renders a single-line key hint from a list of `(zh, en, keycode)` triples.
/// Respects `show_hints`, orders items by priority, and truncates to fit
/// `area.width` (so low-priority keys drop first when space runs out).
pub fn render_key_hint(
    frame: &mut Frame,
    app: &App,
    area: Rect,
    items: &[(&str, &str, &str)],
) {
    if !app.config.show_hints || area.width == 0 || area.height == 0 {
        return;
    }
    let text = build_key_hint_text(app, items, area.width as usize);
    frame.render_widget(
        Paragraph::new(text)
            .style(Style::default().fg(app.theme.color_subtext()))
            .alignment(ratatui::layout::Alignment::Left),
        area,
    );
}

/// 从 PlaybackTrack 构造比较字段。
fn compare_fields_from_track(track: &crate::app::PlaybackTrack) -> crate::ui::compare::CompareFields {
    crate::ui::compare::CompareFields {
        title: track.title.clone(),
        artist: track.artist.clone(),
        album: track.album.clone(),
        song_id: track.song_id.clone(),
        duration_ms: track.duration_ms,
    }
}

/// 渲染 U 键「按歌曲ID匹配」菜单 / ID输入 / 比较确认弹窗。
fn draw_u_match_dialog(frame: &mut Frame, app: &mut App) {
    use crate::app::UTarget;
    use crate::ui::compare::{draw_compare_dialog, CompareFields};

    if app.u_choice.is_some() {
        let c = app.u_choice.as_ref().unwrap();
        let is_cloud = matches!(c.target, UTarget::Cloud(_));
        let focused = c.focused;
        let (zh, en) = if is_cloud {
            ("云盘匹配纠正", "Cloud Match Correct")
        } else {
            ("云盘上传", "Cloud Upload")
        };
        draw_u_match_menu(frame, app, zh, en, focused);
        return;
    }
    if app.u_id_input.is_some() {
        let buf = app.u_id_input.as_ref().unwrap().buf.clone();
        draw_u_id_input(frame, app, &buf);
        return;
    }
    if app.u_compare.is_some() {
        let c = app.u_compare.as_ref().unwrap();
        let original = match &c.target {
            UTarget::Cloud(t) => compare_fields_from_track(&t.track),
            UTarget::Local(t) => {
                let mut f = compare_fields_from_track(&t.track);
                if let Some(fp) = &t.track.file_path {
                    if let Some(id) = app
                        .local_library
                        .library
                        .tracks
                        .iter()
                        .find(|lt| &lt.file_path == fp)
                        .and_then(|lt| {
                            if !lt.song_id.starts_with("local_") {
                                Some(lt.song_id.clone())
                            } else {
                                None
                            }
                        })
                    {
                        f.song_id = id;
                    }
                }
                f
            }
        };
        let matched = CompareFields {
            title: c.matched.title.clone().unwrap_or_default(),
            artist: c.matched.artist.clone().unwrap_or_default(),
            album: c.matched.album.clone().unwrap_or_default(),
            song_id: c.matched.song_id.clone().unwrap_or_default(),
            duration_ms: c.matched.duration_ms.unwrap_or(0),
        };
        let is_cloud = matches!(c.target, UTarget::Cloud(_));
        let (zh, en) = if is_cloud {
            ("确认云盘匹配", "Confirm Cloud Match")
        } else {
            ("确认上传", "Confirm Upload")
        };
        draw_compare_dialog(frame, app, zh, en, &original, &matched);
    }
}

/// U 键二选一菜单弹窗。
fn draw_u_match_menu(
    frame: &mut Frame,
    app: &mut App,
    title_zh: &str,
    title_en: &str,
    focused: usize,
) {
    let full = frame.area();
    let lang = |zh: &str, en: &str| app.lang_text(zh, en).to_string();
    let options = [
        lang("按歌曲名称搜索匹配", "Match by song name"),
        lang("按歌曲ID匹配", "Match by song ID"),
    ];
    let hint = lang("↑↓ 选择   Enter 确认   Esc 取消", "↑↓ select   Enter confirm   Esc cancel");
    let w = ((options[0].width().max(options[1].width()).max(hint.width()) + 8) as u16)
        .min(full.width.saturating_sub(2));
    let h = 7u16;
    let x = full.x + (full.width.saturating_sub(w)) / 2;
    let y = full.y + (full.height.saturating_sub(h)) / 2;
    let dialog = Rect { x, y, width: w, height: h };
    let dialog_style = Style::default()
        .fg(app.theme.color_text())
        .bg(app.theme.color_surface());
    frame.render_widget(Clear, dialog);
    frame.render_widget(
        Block::default()
            .borders(Borders::ALL)
            .border_set(crate::ui::borders::SOLID_BORDER)
            .title(Line::from(Span::styled(
                format!(" {} ", lang(title_zh, title_en)),
                Style::default().fg(app.theme.color_accent()),
            )))
            .style(dialog_style),
        dialog,
    );
    let inner = dialog.inner(ratatui::layout::Margin { horizontal: 2, vertical: 1 });
    let mut rows: Vec<Line> = Vec::new();
    for (idx, opt) in options.iter().enumerate() {
        if idx == focused {
            rows.push(Line::from(Span::styled(
                format!(" ▶ {} ", opt),
                Style::default()
                    .fg(app.theme.color_accent())
                    .add_modifier(Modifier::BOLD),
            )));
        } else {
            rows.push(Line::from(Span::styled(
                format!("   {} ", opt),
                Style::default().fg(app.theme.color_subtext()),
            )));
        }
    }
    rows.push(Line::from(Span::styled(
        hint,
        Style::default().fg(app.theme.color_subtext()),
    )));
    frame.render_widget(Paragraph::new(rows), inner);
}

/// U 键按歌曲ID匹配的 ID 输入弹窗。
fn draw_u_id_input(frame: &mut Frame, app: &mut App, buf: &str) {
    let full = frame.area();
    let lang = |zh: &str, en: &str| app.lang_text(zh, en).to_string();
    let label = lang("输入歌曲ID", "Enter song ID");
    let hint = lang("Enter 确认   Esc 取消", "Enter confirm   Esc cancel");
    let w = ((label.width().max(hint.width()) + 8) as u16)
        .min(full.width.saturating_sub(2));
    let h = 7u16;
    let x = full.x + (full.width.saturating_sub(w)) / 2;
    let y = full.y + (full.height.saturating_sub(h)) / 2;
    let dialog = Rect { x, y, width: w, height: h };
    let dialog_style = Style::default()
        .fg(app.theme.color_text())
        .bg(app.theme.color_surface());
    frame.render_widget(Clear, dialog);
    frame.render_widget(
        Block::default()
            .borders(Borders::ALL)
            .border_set(crate::ui::borders::SOLID_BORDER)
            .title(Line::from(Span::styled(
                format!(" {} ", lang("按歌曲ID匹配", "Match by song ID")),
                Style::default().fg(app.theme.color_accent()),
            )))
            .style(dialog_style),
        dialog,
    );
    let inner = dialog.inner(ratatui::layout::Margin { horizontal: 2, vertical: 1 });
    let mut rows: Vec<Line> = Vec::new();
    rows.push(Line::from(Span::styled(
        label,
        Style::default().fg(app.theme.color_subtext()),
    )));
    let input_style = Style::default().fg(app.theme.color_accent());
    let input_text: Line = if buf.is_empty() {
        Line::from(Span::styled(
            app.lang_text("（输入ID）", "(type ID)"),
            Style::default().fg(app.theme.color_subtext()),
        ))
    } else {
        Line::from(Span::styled(buf, input_style))
    };
    rows.push(input_text);
    rows.push(Line::from(Span::styled(
        hint,
        Style::default().fg(app.theme.color_subtext()),
    )));
    frame.render_widget(Paragraph::new(rows), inner);
}
