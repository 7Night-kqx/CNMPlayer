use crate::app::{App, RecognitionPhase};
use crate::data::config::Language;
use ratatui::Frame;
use ratatui::layout::{Margin, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

const MAX_DIALOG_W: u16 = 96;

/// 听歌识曲结果覆盖层。仅在 app.recognition.active() 时由 ui::mod::draw 调用。
pub fn draw_recognize_overlay(frame: &mut Frame, app: &mut App) {
    let full = frame.area();
    if full.width == 0 || full.height == 0 {
        return;
    }

    let (title, lines) = match app.recognition.phase {
        RecognitionPhase::Capturing => build_capturing(app),
        RecognitionPhase::Result => build_result(app),
        RecognitionPhase::Error => build_error(app),
        RecognitionPhase::Idle => return,
    };

    let mask_style = if app.config.transparent_background {
        Style::default()
    } else {
        Style::default().bg(app.theme.color_base())
    };
    frame.render_widget(Block::default().style(mask_style), full);

    let w = (MAX_DIALOG_W.min(full.width.saturating_sub(2))) as usize;
    let h = lines.len().max(4).min(full.height.saturating_sub(2) as usize);
    let area = Rect {
        x: full.x + (full.width.saturating_sub(w as u16)) / 2,
        y: full.y + (full.height.saturating_sub(h as u16)) / 2,
        width: w as u16,
        height: h as u16,
    };

    frame.render_widget(Clear, area);

    let panel_style = Style::default()
        .fg(app.theme.color_subtext())
        .bg(app.theme.color_surface());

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

    let rows: Vec<Line> = lines
        .into_iter()
        .map(|(span, style)| Line::from(Span::styled(span, style)))
        .collect();

    frame.render_widget(
        Paragraph::new(rows).style(Style::default().fg(app.theme.color_text())),
        inner,
    );
}

fn build_capturing(app: &App) -> (String, Vec<(String, Style)>) {
    let title = match app.config.language {
        Language::Zh => "听歌识曲",
        Language::En => "Song Recognition",
    };
    let mut lines = Vec::new();
    lines.push((
        match app.config.language {
            Language::Zh => "正在捕获并识别当前播放的歌曲…",
            Language::En => "Capturing and identifying the currently playing song...",
        }
        .to_string(),
        Style::default().fg(app.theme.color_text()),
    ));
    lines.push((String::new(), Style::default()));
    lines.push((
        match app.config.language {
            Language::Zh => "按 Esc 取消 / Press Esc to cancel",
            Language::En => "Press Esc to cancel",
        }
        .to_string(),
        Style::default().fg(app.theme.color_subtext()),
    ));
    (title.to_string(), lines)
}

fn build_result(app: &App) -> (String, Vec<(String, Style)>) {
    let title = match app.config.language {
        Language::Zh => "识别结果",
        Language::En => "Recognition Result",
    };
    let mut lines = Vec::new();
    let Some(res) = &app.recognition.result else {
        return (
            title.to_string(),
            vec![(
                match app.config.language {
                    Language::Zh => "无结果",
                    Language::En => "No result",
                }
                .to_string(),
                Style::default().fg(app.theme.color_text()),
            )],
        );
    };

    lines.push((
        res.song_name.clone(),
        Style::default()
            .fg(app.theme.color_accent())
            .add_modifier(Modifier::BOLD),
    ));
    if !res.artist.is_empty() {
        lines.push((
            res.artist.clone(),
            Style::default().fg(app.theme.color_text()),
        ));
    }
    if !res.album.is_empty() {
        lines.push((
            format!("{} - {}", match app.config.language {
                Language::Zh => "专辑",
                Language::En => "Album",
            }, res.album),
            Style::default().fg(app.theme.color_subtext()),
        ));
    }
    if res.duration_ms > 0 {
        lines.push((
            format!(
                "{} {}",
                match app.config.language {
                    Language::Zh => "时长",
                    Language::En => "Duration",
                },
                format_ms(res.duration_ms)
            ),
            Style::default().fg(app.theme.color_subtext()),
        ));
    }

    lines.push((String::new(), Style::default()));

    // 独立播放器状态：进度条 + 时间 + 播放态（若有播放器）。
    let player = app.recognize_player.as_ref();
    let player_state = player.map(|rp| {
        (
            rp.position(),
            rp.total_duration(),
            rp.state() == crate::app::player::AudioPlayerState::Playing,
        )
    });

    if let Some((pos, total, _)) = player_state {
        if !total.is_zero() {
            let bar_w = (MAX_DIALOG_W as usize).saturating_sub(14).max(10);
            let filled = ((pos.as_secs_f64() / total.as_secs_f64()) * bar_w as f64) as usize;
            let filled = filled.min(bar_w);
            let mut bar = String::new();
            for i in 0..bar_w {
                if i < filled {
                    bar.push('\u{e00b}'); // nf-oct-fill
                } else {
                    bar.push('\u{e00a}'); // nf-oct-empty
                }
            }
            let secs = pos.as_secs().max(0);
            let total_secs = total.as_secs().max(0);
            lines.push((
                format!(
                    "{} [{:02}:{:02} / {:02}:{:02}]",
                    bar,
                    secs / 60,
                    secs % 60,
                    total_secs / 60,
                    total_secs % 60
                ),
                Style::default().fg(app.theme.color_accent()),
            ));
        }
    }

    if let Some(err) = player.and_then(|rp| rp.error()) {
        lines.push((
            format!(
                "{}: {}",
                match app.config.language {
                    Language::Zh => "加载失败",
                    Language::En => "Load failed",
                },
                err
            ),
            Style::default().fg(app.theme.color_subtext()),
        ));
    } else if let Some((pos, _total, playing)) = player_state {
        if pos.is_zero() {
            lines.push((
                match app.config.language {
                    Language::Zh => "正在加载…",
                    Language::En => "Loading...",
                }
                .to_string(),
                Style::default().fg(app.theme.color_subtext()),
            ));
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
            lines.push((
                state_txt.to_string(),
                Style::default().fg(app.theme.color_accent3()),
            ));
        }
    }

    lines.push((String::new(), Style::default()));

    let hint = match app.config.language {
        Language::Zh => "空格 播放/暂停   ←/→ 快退/快进(5s)   Esc 关闭",
        Language::En => "Space Play/Pause   ←/→ Seek(5s)   Esc Close",
    };
    lines.push((
        hint.to_string(),
        Style::default().fg(app.theme.color_subtext()),
    ));

    (title.to_string(), lines)
}

fn build_error(app: &App) -> (String, Vec<(String, Style)>) {
    let title = match app.config.language {
        Language::Zh => "识别失败",
        Language::En => "Recognition Failed",
    };
    let msg = app.recognition.error.clone().unwrap_or_default();
    let mut lines = vec![(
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
    )];
    lines.push((String::new(), Style::default()));
    lines.push((
        match app.config.language {
            Language::Zh => "按 Enter 或 Esc 关闭 / Press Enter or Esc to close",
            Language::En => "Press Enter or Esc to close",
        }
        .to_string(),
        Style::default().fg(app.theme.color_subtext()),
    ));
    (title.to_string(), lines)
}

fn format_ms(ms: i64) -> String {
    let secs = (ms / 1000).max(0);
    let m = secs / 60;
    let s = secs % 60;
    format!("{m:02}:{s:02}")
}