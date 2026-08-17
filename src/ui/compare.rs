use crate::app::App;
use crate::ui::borders::SOLID_BORDER;
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Margin, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use unicode_width::UnicodeWidthStr;

/// 原曲与匹配曲比较的两组字段。
#[derive(Debug, Clone)]
pub struct CompareFields {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub song_id: String,
    pub duration_ms: i64,
}

fn format_duration(ms: i64) -> String {
    let total = (ms.max(0) / 1000) as u64;
    format!("{:02}:{:02}", total / 60, total % 60)
}

fn dash_if_empty(value: &str) -> String {
    if value.trim().is_empty() {
        "—".to_string()
    } else {
        value.to_string()
    }
}

/// 横向比较弹窗：左列原曲，右列匹配曲，变化值 accent2 高亮。
pub fn draw_compare_dialog(
    frame: &mut Frame,
    app: &mut App,
    title_zh: &str,
    title_en: &str,
    original: &CompareFields,
    matched: &CompareFields,
) {
    let full = frame.area();
    let width: u16 = 72.min(full.width.saturating_sub(2));
    let height: u16 = 13.min(full.height.saturating_sub(2));
    let v = Layout::default()
        .direction(Direction::Vertical)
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
            .border_set(SOLID_BORDER)
            .title(Line::from(Span::styled(
                format!(
                    " {} ",
                    match app.config.language {
                        crate::data::config::Language::Zh => title_zh,
                        crate::data::config::Language::En => title_en,
                    }
                ),
                Style::default().fg(app.theme.color_accent()),
            )))
            .style(Style::default().bg(app.theme.color_surface())),
        area,
    );

    let inner = area.inner(Margin {
        horizontal: 2,
        vertical: 1,
    });

    let mut rows: Vec<Line> = Vec::new();
    let header_style = Style::default().fg(app.theme.color_accent3());
    let file_style = Style::default().fg(app.theme.color_subtext());
    let matched_style = Style::default().fg(app.theme.color_accent2());

    rows.push(Line::from(vec![
        Span::styled(
            format!("{:<10}", app.lang_text("字段", "Field")),
            header_style,
        ),
        Span::styled(
            format!("{:<22}", app.lang_text("原曲", "Original")),
            header_style,
        ),
        Span::raw(" "),
        Span::styled(app.lang_text("匹配曲", "Matched"), header_style),
    ]));

    macro_rules! cmp_row {
        ($label:expr, $o:expr, $m:expr) => {{
            let cloud_val = dash_if_empty(&$o);
            let rec_val = dash_if_empty(&$m);
            let changed = cloud_val != rec_val;
            let cw = UnicodeWidthStr::width(cloud_val.as_str());
            rows.push(Line::from(vec![
                Span::raw(format!("{:<10}", $label)),
                Span::styled(
                    format!("{}{}", cloud_val, " ".repeat(22usize.saturating_sub(cw))),
                    file_style,
                ),
                Span::raw(" "),
                Span::styled(rec_val, if changed { matched_style } else { file_style }),
            ]));
        }};
    }

    cmp_row!(
        "Title",
        original.title,
        matched.title
    );
    cmp_row!(
        "Artist",
        original.artist,
        matched.artist
    );
    cmp_row!(
        "Album",
        original.album,
        matched.album
    );
    cmp_row!("ID", original.song_id, matched.song_id);
    cmp_row!(
        app.lang_text("时长", "Duration"),
        format_duration(original.duration_ms),
        format_duration(matched.duration_ms)
    );

    frame.render_widget(Paragraph::new(rows), inner);

    let hint = app.lang_text(
        "  Enter 确认   Esc 取消  ",
        "  Enter confirm   Esc cancel  ",
    );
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