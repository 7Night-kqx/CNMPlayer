use crate::app::{App, CloudUploadStatus, DownloadStatus, PanelTab};
use crate::data::config::Language;
use ncm_api::CloudUploadStage;
use ratatui::Frame;
use ratatui::layout::{Margin, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub fn draw_cloud_upload_panel(frame: &mut Frame, app: &mut App, area: Rect) {
    if area.width < 20 || area.height < 8 {
        return;
    }

    let mask_style = if app.config.transparent_background {
        Style::default()
    } else {
        Style::default().bg(app.theme.color_base())
    };
    frame.render_widget(Block::default().style(mask_style), area);

    let max_width = (area.width * 7 / 10).clamp(40, 80).min(area.width);
    let max_height = (area.height / 2).clamp(8, area.height.saturating_sub(2));
    app.cloud_upload_panel_anim_span_cells = max_width;

    let panel = Rect {
        x: area.x + (area.width.saturating_sub(max_width)) / 2,
        y: area.y + (area.height.saturating_sub(max_height)) / 2,
        width: max_width,
        height: max_height,
    };

    frame.render_widget(Clear, panel);

    let title = match app.config.language {
        Language::Zh => "下载 / 上传进度",
        Language::En => "Download / Upload Progress",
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

    let inner = panel.inner(Margin {
        horizontal: 1,
        vertical: 1,
    });
    if inner.width < 10 || inner.height < 4 {
        return;
    }

    draw_tabs(frame, app, inner);
    let list_area = Rect {
        x: inner.x,
        y: inner.y + 2,
        width: inner.width,
        height: inner.height.saturating_sub(2),
    };
    if list_area.height < 1 {
        return;
    }
    draw_task_list(frame, app, list_area);
}

fn draw_tabs(frame: &mut Frame, app: &App, area: Rect) {
    let language = app.config.language;
    let accent = app.theme.color_accent();
    let accent2 = app.theme.color_accent2();
    let subtext = app.theme.color_subtext();
    let text = app.theme.color_text();

    let (dl_label, up_label) = match language {
        Language::Zh => (" 下载 ", " 上传 "),
        Language::En => (" Download ", " Upload "),
    };

    let dl_style = if app.cloud_upload_panel.active_tab == PanelTab::Download {
        Style::default()
            .fg(accent)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(subtext)
    };
    let up_style = if app.cloud_upload_panel.active_tab == PanelTab::Upload {
        Style::default()
            .fg(accent2)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(subtext)
    };

    let line = Line::from(vec![
        Span::styled("Tab: ", Style::default().fg(text)),
        Span::styled(dl_label, dl_style),
        Span::styled("|", Style::default().fg(subtext)),
        Span::styled(up_label, up_style),
    ]);
    frame.render_widget(Paragraph::new(line), Rect {
        x: area.x,
        y: area.y,
        width: area.width,
        height: 1,
    });
}

struct RowData {
    icon: &'static str,
    icon_color: ratatui::style::Color,
    fg: ratatui::style::Color,
    bg: Option<ratatui::style::Color>,
    name: String,
    stage_label: String,
    bar: String,
    bar_color: ratatui::style::Color,
}

fn draw_task_list(frame: &mut Frame, app: &mut App, area: Rect) {
    if area.width < 10 || area.height < 1 {
        return;
    }

    let text_color = app.theme.color_text();
    let subtext = app.theme.color_subtext();
    let accent = app.theme.color_accent();
    let accent2 = app.theme.color_accent2();
    let accent3 = app.theme.color_accent3();
    let language = app.config.language;
    let close_bind = app.config.keybind_cloud_upload_progress.clone();

    let (total, is_download) = match app.cloud_upload_panel.active_tab {
        PanelTab::Download => (app.download_tasks.len(), true),
        PanelTab::Upload => (app.cloud_upload_tasks.len(), false),
    };
    if total == 0 {
        let empty_text = match (is_download, language) {
            (true, Language::Zh) => "(没有下载任务，按 G 下载当前歌曲)",
            (true, Language::En) => "(no download tasks, press G to download current song)",
            (false, Language::Zh) => "(没有上传任务)",
            (false, Language::En) => "(no upload tasks)",
        };
        frame.render_widget(
            Paragraph::new(empty_text).style(Style::default().fg(subtext)),
            area,
        );
        return;
    }

    let footer_rows: u16 = 2;
    let row_h: usize = 2;
    let list_rows = area.height.saturating_sub(footer_rows);
    if list_rows == 0 {
        return;
    }

    let max_tasks = (list_rows as usize) / row_h;
    if max_tasks == 0 {
        return;
    }

    let selected = app.cloud_upload_panel.selected.min(total - 1);
    let start = if total > max_tasks {
        let desired = selected.saturating_add(1).saturating_sub(max_tasks);
        desired.min(total - max_tasks)
    } else {
        0
    };

    let rows: Vec<RowData> = (0..total)
        .map(|i| {
            build_row(app, i, i == selected, area.width, language, text_color, subtext, accent, accent2, accent3, is_download)
        })
        .collect();

    for (idx, row) in rows.iter().enumerate().skip(start).take(max_tasks) {
        let y = area.y + ((idx - start) * row_h) as u16;
        render_row(frame, row, Rect {
            x: area.x,
            y,
            width: area.width,
            height: 1,
        });
        render_bar(frame, row, Rect {
            x: area.x + 4,
            y: y + 1,
            width: area.width.saturating_sub(6).max(2),
            height: 1,
        });
    }

    let footer_y = area.y + area.height.saturating_sub(1);
    let summary = match language {
        Language::Zh => format!(
            "{} 个任务 | Tab 切换  ↑/↓ 选择  PgUp/PgDn/Home/End 翻页  Esc 或 {} 关闭",
            total, close_bind
        ),
        Language::En => format!(
            "{} tasks | Tab switch  ↑/↓ select  PgUp/PgDn/Home/End page  Esc or {} to close",
            total, close_bind
        ),
    };
    frame.render_widget(
        Paragraph::new(summary).style(Style::default().fg(subtext)),
        Rect {
            x: area.x,
            y: footer_y,
            width: area.width,
            height: 1,
        },
    );
}

fn build_row(
    app: &App,
    task_idx: usize,
    selected: bool,
    area_width: u16,
    language: Language,
    text_color: ratatui::style::Color,
    subtext: ratatui::style::Color,
    accent: ratatui::style::Color,
    accent2: ratatui::style::Color,
    accent3: ratatui::style::Color,
    is_download: bool,
) -> RowData {
    let (fg, bg) = if selected {
        (text_color, Some(accent))
    } else {
        (text_color, None)
    };

    if is_download {
        let task = &app.download_tasks[task_idx];
        let (icon, icon_color) = match task.status {
            DownloadStatus::Resolving => ("\u{23f3}", subtext),
            DownloadStatus::Downloading => ("\u{1f4e5}", accent3),
            DownloadStatus::Done => ("\u{2714}", accent3),
            DownloadStatus::Failed => ("\u{2718}", accent2),
        };
        let display_name = task.title.clone();
        let stage_label = format!(" {}", download_stage_text(task.status, language));
        let name_width = area_width.saturating_sub(stage_label.width() as u16 + 4);
        let name = if name_width > 0 {
            truncate_str(&display_name, name_width as usize)
        } else {
            String::new()
        };
        let (bar, bar_color) = match task.status {
            DownloadStatus::Downloading => {
                let pct = if task.total > 0 {
                    (task.sent as f64 / task.total as f64).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let bar_w = area_width.saturating_sub(6).max(2) as usize;
                let fill = ((bar_w.saturating_sub(2)) as f64 * pct).round() as usize;
                (
                    format!(
                        "[{}]",
                        "\u{2588}".repeat(fill.min(bar_w)) + &" ".repeat(bar_w.saturating_sub(fill))
                    ),
                    accent3,
                )
            }
            DownloadStatus::Resolving => {
                let bar_w = area_width.saturating_sub(6).max(2) as usize;
                (".".repeat(bar_w), subtext)
            }
            DownloadStatus::Done => (String::new(), text_color),
            DownloadStatus::Failed => (
                truncate_str(&task.message, area_width.saturating_sub(6).max(2) as usize),
                accent2,
            ),
        };
        return RowData {
            icon,
            icon_color,
            fg,
            bg,
            name,
            stage_label,
            bar,
            bar_color,
        };
    }

    let task = &app.cloud_upload_tasks[task_idx];
    let (icon, icon_color) = match task.status {
        CloudUploadStatus::Queued => ("\u{23f3}", subtext),
        CloudUploadStatus::Running(_) => ("\u{1f500}", accent3),
        CloudUploadStatus::Done => ("\u{2714}", accent3),
        CloudUploadStatus::Failed => ("\u{2718}", accent2),
    };
    let display_name = if task.file_name.is_empty() {
        task.title.clone()
    } else {
        task.file_name.clone()
    };
    let stage_label = format!(" {}", stage_text(task, language));
    let name_width = area_width.saturating_sub(stage_label.width() as u16 + 4);
    let name = if name_width > 0 {
        truncate_str(&display_name, name_width as usize)
    } else {
        String::new()
    };
    let (bar, bar_color) = match task.status {
        CloudUploadStatus::Running(CloudUploadStage::Uploading) => {
            let pct = if task.total > 0 {
                (task.sent as f64 / task.total as f64).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let bar_w = area_width.saturating_sub(6).max(2) as usize;
            let fill = ((bar_w.saturating_sub(2)) as f64 * pct).round() as usize;
            (
                format!(
                    "[{}]",
                    "\u{2588}".repeat(fill.min(bar_w)) + &" ".repeat(bar_w.saturating_sub(fill))
                ),
                accent3,
            )
        }
        CloudUploadStatus::Running(_) => {
            let bar_w = area_width.saturating_sub(6).max(2) as usize;
            (".".repeat(bar_w), subtext)
        }
        CloudUploadStatus::Done => (String::new(), text_color),
        CloudUploadStatus::Failed => (truncate_str(&task.message, area_width.saturating_sub(6).max(2) as usize), accent2),
        CloudUploadStatus::Queued => (String::new(), text_color),
    };

    RowData {
        icon,
        icon_color,
        fg,
        bg,
        name,
        stage_label,
        bar,
        bar_color,
    }
}

fn download_stage_text(status: DownloadStatus, language: Language) -> &'static str {
    match (status, language) {
        (DownloadStatus::Resolving, Language::Zh) => "解析中",
        (DownloadStatus::Resolving, Language::En) => "Resolving",
        (DownloadStatus::Downloading, Language::Zh) => "下载中",
        (DownloadStatus::Downloading, Language::En) => "Downloading",
        (DownloadStatus::Done, Language::Zh) => "已完成",
        (DownloadStatus::Done, Language::En) => "Done",
        (DownloadStatus::Failed, Language::Zh) => "失败",
        (DownloadStatus::Failed, Language::En) => "Failed",
    }
}

fn render_row(frame: &mut Frame, row: &RowData, area: Rect) {
    if area.width < 8 {
        return;
    }
    let mut text_style = Style::default().fg(row.fg);
    if let Some(bg) = row.bg {
        text_style = text_style.bg(bg);
    }
    if row.bg.is_some() {
        text_style = text_style.add_modifier(Modifier::BOLD);
    }
    let mut icon_style = Style::default().fg(row.icon_color);
    if let Some(bg) = row.bg {
        icon_style = icon_style.bg(bg);
    }

    let mut line = Line::default();
    line.spans.push(Span::styled(row.icon, icon_style));
    line.spans.push(Span::styled("  ", text_style));
    line.spans.push(Span::styled(row.name.clone(), text_style));
    line.spans.push(Span::styled(row.stage_label.clone(), text_style));
    frame.render_widget(Paragraph::new(line), area);
}

fn render_bar(frame: &mut Frame, row: &RowData, area: Rect) {
    if area.width < 4 || row.bar.is_empty() {
        return;
    }
    frame.render_widget(
        Paragraph::new(row.bar.clone()).style(Style::default().fg(row.bar_color)),
        area,
    );
}

fn stage_text(task: &crate::app::CloudUploadTask, language: Language) -> &'static str {
    match (task.status, language) {
        (CloudUploadStatus::Queued, Language::Zh) => "排队中",
        (CloudUploadStatus::Queued, Language::En) => "Queued",
        (CloudUploadStatus::Running(stage), Language::Zh) => match stage {
            CloudUploadStage::Checking => "检查中",
            CloudUploadStage::Allocating => "申请中",
            CloudUploadStage::Uploading => "上传中",
            CloudUploadStage::Info => "提交信息",
            CloudUploadStage::Pub => "发布中",
            CloudUploadStage::Matching => "匹配纠正",
        },
        (CloudUploadStatus::Running(stage), Language::En) => match stage {
            CloudUploadStage::Checking => "Checking",
            CloudUploadStage::Allocating => "Allocating",
            CloudUploadStage::Uploading => "Uploading",
            CloudUploadStage::Info => "Info",
            CloudUploadStage::Pub => "Publishing",
            CloudUploadStage::Matching => "Matching",
        },
        (CloudUploadStatus::Done, Language::Zh) => "已完成",
        (CloudUploadStatus::Done, Language::En) => "Done",
        (CloudUploadStatus::Failed, Language::Zh) => "失败",
        (CloudUploadStatus::Failed, Language::En) => "Failed",
    }
}

fn truncate_str(s: &str, max_width: usize) -> String {
    if s.width() <= max_width {
        return s.to_string();
    }
    let mut out = String::new();
    for ch in s.chars() {
        if out.width() + ch.width().unwrap_or(0) + 1 > max_width {
            break;
        }
        out.push(ch);
    }
    out
}
