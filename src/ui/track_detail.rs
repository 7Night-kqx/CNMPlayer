use crate::app::App;
use crate::data::config::Language;
use image::GenericImageView;
use lofty::file::AudioFile;
use ratatui::Frame;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

pub fn draw_track_detail_overlay(frame: &mut Frame, app: &mut App) {
    let size = frame.area();

    if size.width < 14 || size.height < 10 {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                match app.config.language {
                    Language::Zh => "终端窗口过小",
                    Language::En => "Terminal too small",
                },
                Style::default().fg(app.theme.color_subtext()),
            ))),
            size,
        );
        return;
    }

    // Dim mask: full-screen dark overlay behind the modal
    let mask_style = if app.config.transparent_background {
        Style::default()
    } else {
        Style::default().bg(app.theme.color_base())
    };
    frame.render_widget(ratatui::widgets::Block::default().style(mask_style), size);

    let area = crate::track_detail::modal_area(size);
    frame.render_widget(ratatui::widgets::Clear, area);

    let song_liked = app.track_detail.as_ref()
        .is_some_and(|d| app.liked_song_ids.contains(&d.view.track.song_id));
    let draw_ascii = app.draw_ascii();
    let bg_style = if app.config.transparent_background {
        None
    } else {
        Some(Style::default().bg(app.theme.color_surface()))
    };
    let text_style = Style::default().fg(app.theme.color_text());
    let like_key = app.config.keybind_toggle_like_collapsed.clone();
    let lang = app.config.language;

    let mut cover_area = None;
    let mut in_cloud = false;
    let mut is_local = false;
    let mut local_copy_path = None;
    let mut local_audio = None;
    if let Some(d) = app.track_detail.as_ref() {
        in_cloud = app.cloud_song_ids.contains(&d.view.track.song_id);
        is_local = d.view.track.is_local;
        if !is_local {
            if let Some(path) = app
                .local_copy_paths(
                    &d.view.track.title,
                    &d.view.track.artist,
                    Some(d.view.track.duration_ms),
                    &d.view.track.album,
                )
                .first()
                .cloned()
            {
                let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                local_copy_path = Some((path.to_string_lossy().to_string(), size));
                if let Ok(tagged) = lofty::read_from_path(&path) {
                    let props = tagged.properties();
                    local_audio = Some((
                        props.overall_bitrate(),
                        props.sample_rate(),
                        props.bit_depth().map(|b| b as u32),
                    ));
                }
            }
        }
        let cover_img_ratio = crate::app::peek_shared_future(&d.cover.image)
            .map(|img| {
                let (w, h) = img.dimensions();
                w as f64 / h as f64
            });
        if let Some(d) = app.track_detail.as_mut() {
            crate::track_detail::render_track_detail_modal(
                frame,
                area,
                &mut d.view,
                &app.theme,
                crate::track_detail::TrackDetailRenderParams {
                    lang,
                    like_song_keybind: &like_key,
                    song_liked,
                    cover_area_out: Some(&mut cover_area),
                    cover_img_ratio,
                    in_cloud,
                    is_local,
                    local_copy_path,
                    local_audio,
                },
                &mut |_, _| {},
            );
        }
    }

    if let (Some(cover_inner), Some(d)) = (cover_area, app.track_detail.as_mut()) {
        d.cover.render(
            frame,
            &mut app.graphics_picker,
            cover_inner,
            text_style,
            bg_style,
            draw_ascii,
            false,
        );
    }

    if app.track_detail.as_ref().is_some_and(|d| d.delete_confirm) {
        let (title, hint) = match app.config.language {
            Language::Zh => ("确认删除该歌曲？", "Enter 确认  Esc 取消"),
            Language::En => ("Delete this track?", "Enter confirm  Esc cancel"),
        };
        crate::ui::draw_confirm_dialog(frame, app, size, title, hint);
    }
}
