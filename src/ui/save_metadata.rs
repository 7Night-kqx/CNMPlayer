use crate::app::{App, SaveMetadataPhase};
use ratatui::Frame;
use ratatui::layout::{Direction, Layout, Constraint, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use ratatui_image::StatefulImage;
use unicode_width::UnicodeWidthStr;

fn centered_rect(r: Rect, width: u16, height: u16) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length((r.height.saturating_sub(height)) / 2),
            Constraint::Length(height),
            Constraint::Min(0),
        ])
        .split(r);
    let h = popup_layout[1];
    let w = width.min(h.width);
    let x = h.x + (h.width.saturating_sub(w)) / 2;
    Rect::new(x, h.y, w, h.height)
}

fn lang_text<'a>(app: &App, zh: &'a str, en: &'a str) -> &'a str {
    match app.config.language {
        crate::data::config::Language::Zh => zh,
        crate::data::config::Language::En => en,
    }
}

pub fn draw_save_metadata_overlay(frame: &mut Frame, app: &mut App) {
    let size = frame.area();
    match app.save_metadata_phase {
        SaveMetadataPhase::SourceSelect => draw_source_select(frame, app, size),
        SaveMetadataPhase::Fetching => draw_fetching(frame, app, size),
        SaveMetadataPhase::SaveConfirm => draw_save_confirm(frame, app, size),
        SaveMetadataPhase::MatchFailed => draw_match_failed(frame, app, size),
    }
}

fn draw_match_failed(frame: &mut Frame, app: &App, size: Rect) {
    let title = lang_text(app, "匹配失败", "Match failed");
    let prompt = lang_text(
        app,
        "是否强制使用所选音乐元数据写入本地文件？",
        "Force write selected music metadata to local file?",
    );
    let hint = lang_text(app, "Y 确认  N 取消", "Y confirm  N cancel");

    let title_w = UnicodeWidthStr::width(title);
    let prompt_w = UnicodeWidthStr::width(prompt);
    let hint_w = UnicodeWidthStr::width(hint);
    let w = ((title_w.max(prompt_w).max(hint_w) + 8) as u16).min(size.width.saturating_sub(2));
    let h = 7u16;
    let x = size.x + (size.width.saturating_sub(w)) / 2;
    let y = size.y + (size.height.saturating_sub(h)) / 2;
    let area = Rect { x, y, width: w, height: h };
    frame.render_widget(ratatui::widgets::Clear, area);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(crate::ui::borders::SOLID_BORDER)
        .title(format!(" {} ", title))
        .style(
            Style::default()
                .fg(app.theme.color_accent())
                .bg(app.theme.color_surface()),
        );
    frame.render_widget(block, area);

    let inner = area.inner(ratatui::layout::Margin {
        horizontal: 2,
        vertical: 1,
    });
    let lines = vec![
        Line::styled(
            prompt,
            Style::default()
                .fg(app.theme.color_text())
                .bg(app.theme.color_surface()),
        ),
        Line::styled(
            "",
            Style::default().bg(app.theme.color_surface()),
        ),
        Line::styled(
            hint,
            Style::default()
                .fg(app.theme.color_subtext())
                .bg(app.theme.color_surface()),
        ),
    ];
    let p = Paragraph::new(lines).style(Style::default().bg(app.theme.color_surface()));
    frame.render_widget(p, inner);
}

fn draw_source_select(frame: &mut Frame, app: &App, size: Rect) {
    let area = centered_rect(size, 50, 10);
    frame.render_widget(ratatui::widgets::Clear, area);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(crate::ui::borders::SOLID_BORDER)
        .title(format!(
            " {} ",
            lang_text(app, "选择数据源", "Select source")
        ))
        .style(
            Style::default()
                .fg(app.theme.color_accent())
                .bg(app.theme.color_surface()),
        );
    frame.render_widget(block, area);

    let inner = area.inner(ratatui::layout::Margin {
        horizontal: 2,
        vertical: 1,
    });

    let sources = [
        ("Auto", "自动匹配"),
        ("Netease", "网易云音乐"),
        ("ByNeteaseSongId", "按照网易云歌曲ID匹配"),
        ("QQ", "QQ音乐"),
        ("KuGou", "酷狗音乐"),
        ("Local", "本地文件"),
    ];
    let mut lines = Vec::new();
    for (i, (en, zh)) in sources.iter().enumerate() {
        let selected = i == app.save_metadata_source_index;
        let label = match app.config.language {
            crate::data::config::Language::Zh => zh,
            crate::data::config::Language::En => en,
        };
        let text = if selected {
            format!(" ▸ {}", label)
        } else {
            format!("   {}", label)
        };
        let style = if selected {
            Style::default()
                .fg(app.theme.color_accent())
                .bg(app.theme.color_surface())
        } else {
            Style::default()
                .fg(app.theme.color_text())
                .bg(app.theme.color_surface())
        };
        lines.push(Line::styled(text, style));
    }
    lines.push(Line::styled(
        "",
        Style::default().bg(app.theme.color_surface()),
    ));

    let hint = lang_text(app, "↑↓ 选择  Enter 确认  Esc 取消", "↑↓ select  Enter confirm  Esc cancel");
    lines.push(Line::styled(
        hint,
        Style::default()
            .fg(app.theme.color_subtext())
            .bg(app.theme.color_surface()),
    ));

    let p = Paragraph::new(lines)
        .style(Style::default().bg(app.theme.color_surface()))
        .wrap(Wrap { trim: true });
    frame.render_widget(p, inner);

    if let Some(buf) = &app.save_metadata_id_input {
        draw_save_metadata_id_input(frame, app, size, buf);
    }
}

fn draw_save_metadata_id_input(frame: &mut Frame, app: &App, size: Rect, buf: &str) {
    let title = lang_text(app, "按照网易云歌曲ID匹配", "By Netease Song ID");
    let label = lang_text(app, "输入歌曲ID", "Enter song ID");
    let hint = lang_text(app, "Enter 确认   Esc 取消", "Enter confirm   Esc cancel");

    let title_w = UnicodeWidthStr::width(title);
    let label_w = UnicodeWidthStr::width(label);
    let hint_w = UnicodeWidthStr::width(hint);
    let w = ((title_w.max(label_w).max(hint_w) + 8) as u16).min(size.width.saturating_sub(2));
    let h = 7u16;
    let x = size.x + (size.width.saturating_sub(w)) / 2;
    let y = size.y + (size.height.saturating_sub(h)) / 2;
    let area = Rect { x, y, width: w, height: h };
    frame.render_widget(ratatui::widgets::Clear, area);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(crate::ui::borders::SOLID_BORDER)
        .title(format!(" {} ", title))
        .style(
            Style::default()
                .fg(app.theme.color_accent())
                .bg(app.theme.color_surface()),
        );
    frame.render_widget(block, area);

    let inner = area.inner(ratatui::layout::Margin {
        horizontal: 2,
        vertical: 1,
    });
    let input_text = if buf.is_empty() {
        lang_text(app, "（输入ID）", "(type ID)").to_string()
    } else {
        buf.to_string()
    };
    let lines = vec![
        Line::styled(
            label,
            Style::default()
                .fg(app.theme.color_subtext())
                .bg(app.theme.color_surface()),
        ),
        Line::styled(
            input_text,
            Style::default()
                .fg(app.theme.color_accent())
                .bg(app.theme.color_surface()),
        ),
        Line::styled(
            hint,
            Style::default()
                .fg(app.theme.color_subtext())
                .bg(app.theme.color_surface()),
        ),
    ];
    let p = Paragraph::new(lines).style(Style::default().bg(app.theme.color_surface()));
    frame.render_widget(p, inner);
}

fn draw_fetching(frame: &mut Frame, app: &App, size: Rect) {
    let area = centered_rect(size, 50, 6);
    frame.render_widget(ratatui::widgets::Clear, area);

    let source_name = match app.save_metadata_fetch_source {
        Some(crate::data::remote_fetch::FetchSource::Netease) => "Netease",
        Some(crate::data::remote_fetch::FetchSource::QQ) => "QQ",
        Some(crate::data::remote_fetch::FetchSource::KuGou) => "KuGou",
        _ => "",
    };

    let title = format!(
        " {} {}… ",
        lang_text(app, "正在从", "Fetching from"),
        source_name,
    );

    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(crate::ui::borders::SOLID_BORDER)
        .title(title)
        .style(
            Style::default()
                .fg(app.theme.color_accent())
                .bg(app.theme.color_surface()),
        );
    frame.render_widget(block, area);

    let inner = area.inner(ratatui::layout::Margin {
        horizontal: 2,
        vertical: 1,
    });

    let text = lang_text(app, "匹配中，请稍候...", "Matching, please wait...");
    let p = Paragraph::new(Line::styled(
        text,
        Style::default()
            .fg(app.theme.color_text())
            .bg(app.theme.color_surface()),
    ))
    .style(Style::default().bg(app.theme.color_surface()));
    frame.render_widget(p, inner);
}

fn draw_save_confirm(frame: &mut Frame, app: &mut App, size: Rect) {
    let area = centered_rect(size, 62, 20);
    frame.render_widget(ratatui::widgets::Clear, area);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(crate::ui::borders::SOLID_BORDER)
        .title(format!(
            " {} ",
            lang_text(app, "保存元数据到文件", "Save metadata to file")
        ))
        .style(
            Style::default()
                .fg(app.theme.color_accent())
                .bg(app.theme.color_surface()),
        );
    frame.render_widget(block, area);

    let inner = area.inner(ratatui::layout::Margin {
        horizontal: 2,
        vertical: 1,
    });

    let Some(ref info) = app.save_metadata_pending_save.clone() else {
        return;
    };

    let mut rows: Vec<ratatui::text::Line> = Vec::new();

    let file_style = Style::default().fg(app.theme.color_subtext());
    let matched_style = Style::default().fg(app.theme.color_accent2());

    macro_rules! row {
        ($idx:expr, $label:expr, $file:expr, $matched:expr) => {
            let file_val = $file.unwrap_or_else(|| "—".to_string());
            let matched_val = $matched.unwrap_or_else(|| "—".to_string());
            let changed = file_val != matched_val;
            let selected = match $idx {
                0 => info.selections.title,
                1 => info.selections.artist,
                2 => info.selections.album,
                3 => info.selections.date,
                4 => info.selections.lyrics,
                5 => info.selections.cover,
                6 => info.selections.include_trans,
                7 => info.selections.song_id,
                _ => info.selections.netease_mark,
            };
            let selected = if $idx == 4 { selected || info.selections.include_trans } else { selected };
            let focused = $idx == info.focus;
            let check = if selected { "[✓]" } else { "[ ]" };
            let label_style = if focused {
                Style::default().fg(app.theme.color_accent())
            } else {
                Style::default().fg(app.theme.color_text())
            };
            let fw = UnicodeWidthStr::width(file_val.as_str());
            let mw = UnicodeWidthStr::width(matched_val.as_str());
            rows.push(ratatui::text::Line::from(vec![
                ratatui::text::Span::styled(
                    format!("{} {:<8} ", check, $label),
                    label_style,
                ),
                ratatui::text::Span::styled(
                    format!("{}{}", file_val, " ".repeat(20usize.saturating_sub(fw))),
                    file_style,
                ),
                ratatui::text::Span::raw(" "),
                ratatui::text::Span::styled(
                    format!("{}{}", matched_val, " ".repeat(20usize.saturating_sub(mw))),
                    if changed { matched_style } else { file_style },
                ),
            ]));
        };
    }

    row!(0, "Title", Some(info.file_title.clone()), Some(info.matched_title.clone()));
    row!(1, "Artist", Some(info.file_artist.clone()), Some(info.matched_artist.clone()));
    row!(2, "Album", Some(info.file_album.clone()), Some(info.matched_album.clone()));
    row!(3, "Date", info.file_date.map(|y| y.to_string()), info.matched_date.map(|y| y.to_string()));
    row!(4, "Lyrics", Some(if info.file_has_lyrics { "✓".into() } else { "—".into() }), Some(if info.matched_lyrics.is_some() { "✓".into() } else { "—".into() }));
    row!(5, "Cover", Some(if info.file_has_cover { "✓".into() } else { "—".into() }), Some(if info.matched_cover.is_some() { "✓".into() } else { "—".into() }));

    row!(6, "Trans",
        Some(if info.file_has_trans { "✓".into() } else { "—".into() }),
        Some(if info.matched_lyrics.as_deref().is_some_and(crate::data::metadata::lyrics_have_trans) { "✓".into() } else { "—".into() }));
    row!(7, "ID", info.file_song_id.clone(), info.matched_song_id.clone());
    row!(8, "Netease",
        Some(if info.file_has_netease { "✓".into() } else { "—".into() }),
        Some(if info.selections.song_id { "✓".into() } else { "—".into() }));

    let prompt = format!(
        " {} ",
        lang_text(app, "空格 切换  Y 保存  N 取消", "Space toggle  Y save  N cancel")
    );

    let text_rows = 10;
    frame.render_widget(
        Paragraph::new(rows).style(Style::default().bg(app.theme.color_surface())),
        Rect { x: inner.x, y: inner.y, width: inner.width, height: text_rows },
    );

    let cover_width: u16 = 26;
    let cover_height: u16 = 8;
    let cover_y = inner.y + text_rows;
    let left_cover = Rect { x: inner.x + 1, y: cover_y, width: cover_width, height: cover_height };
    let right_cover = Rect { x: inner.x + 1 + cover_width + 2, y: cover_y, width: cover_width, height: cover_height };

    render_cover_bytes(frame, app, info.file_cover.as_deref().map(|b| b.as_slice()), left_cover);
    render_cover_bytes(frame, app, info.matched_cover.as_deref().map(|b| b.as_slice()), right_cover);

    let hint_y = area.y + area.height - 1;
    let hint_area = Rect {
        x: area.x + 1,
        y: hint_y,
        width: area.width - 2,
        height: 1,
    };
    frame.render_widget(
        Paragraph::new(Line::styled(
            prompt,
            Style::default().fg(app.theme.color_subtext()),
        ))
        .style(Style::default().bg(app.theme.color_surface())),
        hint_area,
    );
}

fn render_cover_bytes(frame: &mut Frame, app: &mut App, bytes: Option<&[u8]>, area: Rect) {
    let Some(bytes) = bytes else {
        let p = Paragraph::new("—").style(Style::default().fg(app.theme.color_subtext()));
        frame.render_widget(p, area);
        return;
    };
    let Ok(img) = image::load_from_memory(bytes) else {
        let p = Paragraph::new("—").style(Style::default().fg(app.theme.color_subtext()));
        frame.render_widget(p, area);
        return;
    };
    if app.config.graphics_protocol == crate::data::config::GraphicsProtocol::Off {
        let p = Paragraph::new("🖼").style(Style::default().fg(app.theme.color_subtext()));
        frame.render_widget(p, area);
        return;
    }
    let (font_w, font_h) = app.graphics_picker.font_size();
    let target_w = ((area.width as u32) * (font_w as u32)).max(1);
    let target_h = ((area.height as u32) * (font_h as u32)).max(1);
    let img = img.resize_exact(target_w, target_h, image::imageops::FilterType::Triangle);
    let mut proto = app.graphics_picker.new_resize_protocol(img);
    let widget = StatefulImage::default();
    frame.render_stateful_widget(widget, area, &mut proto);
}
