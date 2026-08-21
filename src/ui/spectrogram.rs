use crate::app::App;
use crate::data::spectrogram::{Palette, WindowFunction, generate_spectrogram_png};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use std::path::PathBuf;

use ratatui_image::protocol::StatefulProtocol;

pub struct SpectrogramState {
    pub file_path: PathBuf,
    pub image_bytes: Option<Vec<u8>>,
    pub window: WindowFunction,
    pub palette: Palette,
    pub error: Option<String>,
    pub loading: bool,
    cached_key: Option<(usize, u16, u16)>,
    cached_protocol: Option<StatefulProtocol>,
}

impl SpectrogramState {
    pub fn new(file_path: PathBuf) -> Self {
        Self {
            file_path,
            image_bytes: None,
            window: WindowFunction::Hann,
            palette: Palette::Sox,
            error: None,
            loading: true,
            cached_key: None,
            cached_protocol: None,
        }
    }
}

pub fn draw_spectrogram_overlay(frame: &mut Frame, app: &mut App) {
    let size = frame.area();
    if size.width < 30 || size.height < 12 {
        return;
    }

    let mask_style = if app.config.transparent_background {
        Style::default()
    } else {
        Style::default().bg(app.theme.color_base())
    };
    frame.render_widget(Block::default().style(mask_style), size);

    let modal_area = centered_rect(90, 90, size);
    frame.render_widget(Clear, modal_area);

    let border_style = Style::default().fg(app.theme.color_accent());
    let block = Block::default()
        .title(" Spectrogram ")
        .borders(Borders::ALL)
        .border_style(border_style)
        .style(Style::default().bg(app.theme.color_surface()));
    let inner = block.inner(modal_area);
    frame.render_widget(block, modal_area);

    let mut state = match app.spectrogram.take() {
        Some(s) => s,
        None => return,
    };

    if let Some(ref err) = state.error {
        let lines = vec![
            Line::from(Span::styled(
                format!("Error: {}", err),
                Style::default().fg(Color::Red),
            )),
            Line::from(""),
            Line::from(Span::styled(
                match app.config.language {
                    crate::data::config::Language::Zh => "Esc 关闭",
                    crate::data::config::Language::En => "Esc to close",
                },
                Style::default().fg(app.theme.color_subtext()),
            )),
        ];
        frame.render_widget(Paragraph::new(lines), inner);
        app.spectrogram = Some(state);
        return;
    }

    if state.loading {
        let loading_text = match app.config.language {
            crate::data::config::Language::Zh => "正在分析音频文件...",
            crate::data::config::Language::En => "Analyzing audio file...",
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                loading_text,
                Style::default().fg(app.theme.color_subtext()),
            ))),
            inner,
        );
        app.spectrogram = Some(state);
        return;
    }

    if let Some(ref image_bytes) = state.image_bytes {
        if inner.width < 4 || inner.height < 4 {
            app.spectrogram = Some(state);
            return;
        }

        let hint_h: u16 = 1;
        let img_area = Rect {
            x: inner.x,
            y: inner.y,
            width: inner.width,
            height: inner.height.saturating_sub(hint_h),
        };

        let key = (image_bytes.len(), img_area.width, img_area.height);
        if state.cached_key != Some(key) {
            if let Ok(img) = image::load_from_memory(image_bytes) {
                let (font_w, font_h) = app.graphics_picker.font_size();
                let pixel_w = img_area.width as u32 * font_w as u32;
                let pixel_h = img_area.height as u32 * font_h as u32;
                let resized = img.resize_exact(
                    pixel_w.max(1),
                    pixel_h.max(1),
                    image::imageops::FilterType::Triangle,
                );
                let dyn_img = image::DynamicImage::ImageRgb8(resized.to_rgb8());
                state.cached_protocol = Some(app.graphics_picker.new_resize_protocol(dyn_img));
                state.cached_key = Some(key);
            }
        }

        if let Some(ref mut proto) = state.cached_protocol {
            use ratatui_image::StatefulImage;
            frame.render_stateful_widget(StatefulImage::default(), img_area, proto);
        }

        let hint_style = Style::default().fg(app.theme.color_subtext());
        let hint_area = Rect {
            x: inner.x,
            y: inner.y + inner.height - 1,
            width: inner.width,
            height: 1,
        };
        let hint_text = match app.config.language {
            crate::data::config::Language::Zh => "f 窗函数  p 调色板  Esc 关闭",
            crate::data::config::Language::En => "f window  p palette  Esc close",
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(hint_text, hint_style))),
            hint_area,
        );
    }

    app.spectrogram = Some(state);
}

pub fn start_spectrogram_generation(
    file_path: PathBuf,
    palette: Palette,
    window: WindowFunction,
) -> std::sync::mpsc::Receiver<Result<Vec<u8>, String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let result = generate_spectrogram_png(&file_path, palette, window)
            .map_err(|e| e.to_string());
        let _ = tx.send(result);
    });
    rx
}

pub fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup_layout[1])[1]
}
