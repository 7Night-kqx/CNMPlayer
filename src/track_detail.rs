use crate::app::PlaybackTrack;
use crate::data::config::Language;
use ratatui::layout::{Constraint, Direction, Layout, Margin, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use ratatui::Frame;
use ratatui::style::Color;
use std::sync::mpsc::Receiver;
use unicode_width::UnicodeWidthStr;

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct CommentItem {
    pub comment_id: String,
    pub user_name: String,
    pub content: String,
    pub time: i64,
    pub liked_count: i64,
    pub avatar_url: Option<String>,
    pub liked: bool,
}

#[derive(Debug)]
#[allow(dead_code)]
pub struct CommentChunk {
    pub page: Vec<CommentItem>,
    pub done: bool,
    pub failed: bool,
    pub total: usize,
}

#[derive(Debug)]
#[allow(dead_code)]
pub enum CommentDrain {
    Extended(usize),
    Done,
    Failed,
}

/// Which content panel is shown in the lower half of the track detail page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackDetailTab {
    Comments,
    Lyrics,
}

#[derive(Debug)]
pub struct TrackDetailView {
    pub track: PlaybackTrack,
    pub liked: bool,
    pub red_count: Option<i64>,
    pub comments: Vec<CommentItem>,
    pub all_comments: Vec<CommentItem>,
    pub all_comments_count: usize,
    pub hot_comments_count: usize,
    pub comments_all_loaded: bool,
    pub comments_rx: Option<Receiver<CommentChunk>>,
    pub liked_comment_ids: std::collections::HashSet<String>,
    pub comment_offset: usize,
    pub loading: bool,
    pub focused_comment: usize,
    pub scroll_offset: usize,
    /// Active lower panel (comments vs lyrics). Toggled with Tab.
    pub view_tab: TrackDetailTab,
    /// Lyrics of the viewed song (loaded from the track or fetched on demand).
    pub lyrics: Vec<crate::app::state::LyricLine>,
    /// Line-level scroll offset within the lyrics list.
    pub lyrics_scroll_offset: usize,
    /// True once lyrics have been attempted to load.
    pub lyrics_loaded: bool,
    /// True while lyrics are being fetched asynchronously.
    pub lyrics_loading: bool,
}

impl TrackDetailView {
    pub fn new(track: PlaybackTrack) -> Self {
        let lyrics = track.lyrics.clone();
        let lyrics_loaded = lyrics.is_some();
        Self {
            track,
            liked: false,
            red_count: None,
            comments: Vec::new(),
            all_comments: Vec::new(),
            all_comments_count: 0,
            hot_comments_count: 0,
            comments_all_loaded: false,
            comments_rx: None,
            liked_comment_ids: std::collections::HashSet::new(),
            comment_offset: 0,
            loading: true,
            focused_comment: 0,
            scroll_offset: 0,
            view_tab: TrackDetailTab::Comments,
            lyrics: lyrics.unwrap_or_default(),
            lyrics_scroll_offset: 0,
            lyrics_loaded,
            lyrics_loading: false,
        }
    }

    pub fn drain_comments(&mut self) -> CommentDrain {
        let Some(rx) = self.comments_rx.as_ref() else {
            return CommentDrain::Extended(0);
        };
        let mut total_new = 0usize;
        loop {
            match rx.try_recv() {
                Ok(chunk) => {
                    total_new += chunk.page.len();
                    if chunk.total > 0 {
                        self.hot_comments_count = chunk.total;
                    }
                    for c in &chunk.page {
                        self.all_comments.push(c.clone());
                    }
                    if self.all_comments.is_empty() && chunk.failed {
                        self.loading = false;
                        return CommentDrain::Failed;
                    }
                    if chunk.done {
                        self.comments_all_loaded = true;
                        self.loading = false;
                        self.comments = self.all_comments[..self.all_comments.len().min(100)].to_vec();
                        for c in &self.comments {
                            if c.liked {
                                self.liked_comment_ids.insert(c.comment_id.clone());
                            }
                        }
                        let max_focus = self.comments.len().saturating_sub(1);
                        if self.focused_comment > max_focus {
                            self.focused_comment = max_focus;
                        }
                        return CommentDrain::Done;
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.loading = false;
                    return CommentDrain::Failed;
                }
            }
        }
        let total = self.all_comments.len();
        let end = total.min(self.comment_offset + 100);
        let start = self.comment_offset.min(end);
        self.comments = self.all_comments[start..end].to_vec();
        for c in &self.comments {
            if c.liked {
                self.liked_comment_ids.insert(c.comment_id.clone());
            }
        }
        let max_focus = self.comments.len().saturating_sub(1);
        if self.focused_comment > max_focus {
            self.focused_comment = max_focus;
        }
        CommentDrain::Extended(total_new)
    }

    #[allow(dead_code)]
    pub fn set_page(&mut self, offset: usize) {
        if self.comments_all_loaded {
            let end = self.all_comments.len().min(offset + 100);
            let start = offset.min(end);
            self.comments = self.all_comments[start..end].to_vec();
            self.comment_offset = offset;
            self.focused_comment = 0;
            self.scroll_offset = 0;
        } else {
            self.comment_offset = offset;
            self.loading = true;
        }
    }

    #[allow(dead_code)]
    pub fn page_info(&self, lang: Language) -> Option<String> {
        let count = if self.comments_all_loaded || self.loading {
            self.all_comments.len()
        } else {
            self.comments.len()
        };
        if count == 0 && !self.loading {
            return None;
        }
        let page = self.comment_offset / 100 + 1;
        let total_pages = count.max(1).div_ceil(100);
        Some(match lang {
            Language::Zh => format!("热门评论 ({}条) [{}页/{}页]", count, page, total_pages),
            Language::En => format!("Hot Comments ({}) [Page {}/{}]", count, page, total_pages),
        })
    }

    #[allow(dead_code)]
    pub fn comment_liked(&self, comment_id: &str) -> bool {
        self.liked_comment_ids.contains(comment_id)
    }

    #[allow(dead_code)]
    pub fn toggle_comment_like(&mut self, comment_id: &str) {
        if self.liked_comment_ids.contains(comment_id) {
            self.liked_comment_ids.remove(comment_id);
            if let Some(c) = self.comments.iter_mut().find(|c| c.comment_id == comment_id) {
                c.liked_count = c.liked_count.saturating_sub(1);
            }
        } else {
            self.liked_comment_ids.insert(comment_id.to_string());
            if let Some(c) = self.comments.iter_mut().find(|c| c.comment_id == comment_id) {
                c.liked_count = c.liked_count.saturating_add(1);
                c.liked = true;
            }
        }
    }
}

pub trait TrackDetailTheme {
    fn color_text(&self) -> Color;
    fn color_subtext(&self) -> Color;
    fn color_surface(&self) -> Color;
    fn color_accent(&self) -> Color;
    fn color_accent2(&self) -> Color;
    fn color_accent3(&self) -> Color;
}

impl TrackDetailTheme for crate::ui::theme::Theme {
    fn color_text(&self) -> Color { self.color_text() }
    fn color_subtext(&self) -> Color { self.color_subtext() }
    fn color_surface(&self) -> Color { self.color_surface() }
    fn color_accent(&self) -> Color { self.color_accent() }
    fn color_accent2(&self) -> Color { self.color_accent2() }
    fn color_accent3(&self) -> Color { self.color_accent3() }
}

pub fn modal_area(size: Rect) -> Rect {
    let popup_width = size.width.min(74);
    let popup_height = size.height.min(34);
    let x = size.x + (size.width.saturating_sub(popup_width)) / 2;
    let y = size.y + (size.height.saturating_sub(popup_height)) / 2;
    Rect { x, y, width: popup_width, height: popup_height }
}

pub fn lang_text<'a>(lang: Language, zh: &'a str, en: &'a str) -> &'a str {
    match lang {
        Language::Zh => zh,
        Language::En => en,
    }
}

pub fn wrap_text(text: &str, max_width: usize) -> Vec<String> {
    if max_width == 0 {
        return vec![text.to_string()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        let ch_w = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if unicode_width::UnicodeWidthStr::width(current.as_str()) + ch_w > max_width && !current.is_empty() {
            lines.push(current);
            current = String::new();
        }
        current.push(ch);
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

pub fn format_count(n: Option<u64>, lang: Language) -> String {
    match n {
        None => "--".to_string(),
        Some(n) => match lang {
            Language::Zh => {
                if n >= 100_000_000 {
                    format!("{:.1}亿+", n as f64 / 100_000_000.0)
                } else if n >= 10_000 {
                    format!("{:.1}万+", n as f64 / 10_000.0)
                } else {
                    n.to_string()
                }
            }
            Language::En => {
                if n >= 1_000_000 {
                    format!("{:.1}M+", n as f64 / 1_000_000.0)
                } else if n >= 1_000 {
                    format!("{:.1}K+", n as f64 / 1_000.0)
                } else {
                    n.to_string()
                }
            }
        },
    }
}

#[allow(dead_code)]
pub fn format_duration(ms: i64) -> String {
    if ms <= 0 {
        return "--:--".to_string();
    }
    let total_secs = ms / 1000;
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{}:{:02}", mins, secs)
}

pub fn comment_panel_header(lang: Language, count: usize, offset: usize) -> String {
    let page = offset / 100 + 1;
    let total_pages = count.max(1).div_ceil(100);
    match lang {
        Language::Zh => format!("热门评论 ({}条) [{}页/{}页]", count, page, total_pages),
        Language::En => format!("Hot Comments ({}) [Page {}/{}]", count, page, total_pages),
    }
}

pub fn comment_hint(lang: Language, like_key: &str, in_cloud: bool, deletable: bool) -> String {
    let mut hint = match lang {
        Language::Zh => format!("I/Esc 关闭 · Enter 点赞 · {} 收藏歌曲 · ↑↓ 翻阅 · ←→ 翻页 · Tab 歌词", like_key),
        Language::En => format!("I/Esc Close · Enter Like · {} Like Song · ↑↓ Scroll · ←→ Page · Tab Lyrics", like_key),
    };
    if in_cloud {
        hint.push_str(match lang {
            Language::Zh => " · U 云盘匹配",
            Language::En => " · U Cloud Match",
        });
    }
    if deletable {
        hint.push_str(match lang {
            Language::Zh => " · Alt+D 删除",
            Language::En => " · Alt+D Delete",
        });
    }
    hint
}

pub fn lyrics_hint(lang: Language, in_cloud: bool, deletable: bool) -> String {
    let mut hint = match lang {
        Language::Zh => "I/Esc 关闭 · ↑↓ 滚动歌词 · Tab 评论".to_string(),
        Language::En => "I/Esc Close · ↑↓ Scroll Lyrics · Tab Comments".to_string(),
    };
    if in_cloud {
        hint.push_str(match lang {
            Language::Zh => " · U 云盘匹配",
            Language::En => " · U Cloud Match",
        });
    }
    if deletable {
        hint.push_str(match lang {
            Language::Zh => " · Alt+D 删除",
            Language::En => " · Alt+D Delete",
        });
    }
    hint
}

pub struct TrackDetailRenderParams<'a> {
    pub lang: Language,
    pub like_song_keybind: &'a str,
    pub song_liked: bool,
    pub cover_area_out: Option<&'a mut Option<Rect>>,
    pub cover_img_ratio: Option<f64>,
    /// Whether the current track is a cloud disk entry (labels file line "云盘/Cloud").
    pub in_cloud: bool,
    /// Whether the current track is a local file (labels file line "本地/Local").
    pub is_local: bool,
    /// Path of a matching local copy for an online track (host only; shows "本地/Local"),
    /// with its size in bytes.
    pub local_copy_path: Option<(String, u64)>,
    /// Audio properties from a local copy for an online track: (bitrate_kbps, sample_rate, bit_depth).
    pub local_audio: Option<(Option<u32>, Option<u32>, Option<u32>)>,
}

pub fn render_track_detail_modal(
    f: &mut Frame,
    area: Rect,
    view: &mut TrackDetailView,
    theme: &dyn TrackDetailTheme,
    params: TrackDetailRenderParams,
    paint_cover: &mut dyn FnMut(&mut Frame, Rect),
) {
    let title_label = lang_text(params.lang, "歌曲详情", "Track Detail");
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(crate::ui::borders::SOLID_BORDER)
        .title(format!(" {} ", title_label))
        .style(
            Style::default()
                .fg(theme.color_accent())
                .bg(theme.color_surface()),
        );
    f.render_widget(block, area);

    let inner = area.inner(Margin { horizontal: 2, vertical: 1 });
    if inner.width < 10 || inner.height < 4 {
        return;
    }

    let label_style = Style::default().fg(theme.color_subtext());
    let value_style = Style::default().fg(theme.color_text());

    let mut meta_lines: Vec<Line> = Vec::new();
    meta_lines.push(Line::from(vec![
        Span::styled("♪ ", label_style),
        Span::styled(view.track.title.clone(), Style::default().fg(theme.color_accent()).add_modifier(Modifier::BOLD)),
    ]));
    meta_lines.push(Line::from(vec![
        Span::styled(format!("{}: ", lang_text(params.lang, "歌手", "Artist")), label_style),
        Span::styled(view.track.artist.clone(), value_style),
    ]));
    if !view.track.album.is_empty() {
        meta_lines.push(Line::from(vec![
            Span::styled(format!("{}: ", lang_text(params.lang, "专辑", "Album")), label_style),
            Span::styled(view.track.album.clone(), value_style),
        ]));
    }
    if view.track.duration_ms > 0 {
        let total_secs = (view.track.duration_ms / 1000) as u64;
        let mm = total_secs / 60;
        let ss = total_secs % 60;
        meta_lines.push(Line::from(vec![
            Span::styled(format!("{}: ", lang_text(params.lang, "时长", "Duration")), label_style),
            Span::styled(format!("{:02}:{:02}", mm, ss), value_style),
        ]));
    }
    if !view.track.song_id.is_empty() {
        meta_lines.push(Line::from(vec![
            Span::styled(format!("{}: ", lang_text(params.lang, "ID", "ID")), label_style),
            Span::styled(view.track.song_id.clone(), value_style),
        ]));
    }

    let display_name = if params.is_local {
        view.track
            .file_path
            .as_ref()
            .map(|p| std::path::absolute(p).map(|a| a.to_string_lossy().to_string()).unwrap_or_else(|_| p.to_string_lossy().to_string()))
    } else {
        view.track.file_name.clone().or_else(|| {
            view.track.file_path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string())
        })
    };
    let file_label = if params.in_cloud {
        lang_text(params.lang, "云盘", "Cloud")
    } else if params.is_local {
        lang_text(params.lang, "本地", "Local")
    } else {
        lang_text(params.lang, "文件", "File")
    };
    // 云盘/本地来源始终显示来源行（在线歌曲无文件名时回退标题）；纯在线歌曲且无文件名则不显示。
    if let Some(name) = display_name {
        let size_text = view.track.file_size.map(|s| format_file_size(s)).unwrap_or_default();
        let file_text = if size_text.is_empty() {
            name.to_string()
        } else {
            format!("{} ({})", name, size_text)
        };
        meta_lines.push(Line::from(vec![
            Span::styled(format!("{}: ", file_label), label_style),
            Span::styled(file_text, value_style),
        ]));
    } else if params.in_cloud || params.is_local {
        let file_text = if view.track.title.is_empty() {
            file_label.to_string()
        } else {
            view.track.title.clone()
        };
        meta_lines.push(Line::from(vec![
            Span::styled(format!("{}: ", file_label), label_style),
            Span::styled(file_text, value_style),
        ]));
    }

    let audio_bitrate = if params.is_local {
        view.track.bitrate_kbps
    } else {
        params.local_audio.and_then(|(br, _, _)| br)
    };
    let audio_sample_rate = if params.is_local {
        view.track.sample_rate
    } else {
        params.local_audio.and_then(|(_, sr, _)| sr)
    };
    let audio_bit_depth = if params.is_local {
        view.track.bit_depth
    } else {
        params.local_audio.and_then(|(_, _, bd)| bd)
    };
    if audio_bitrate.is_some() || audio_sample_rate.is_some() || audio_bit_depth.is_some() {
        let parts = [
            audio_bitrate.map(|v| format!("{} kbps", v)),
            audio_sample_rate.map(|v| format!("{} Hz", v)),
            audio_bit_depth.map(|v| format!("{} bit", v)),
        ];
        let info: Vec<&str> = parts.iter().filter_map(|s| s.as_deref()).collect();
        if !info.is_empty() {
            meta_lines.push(Line::from(vec![
                Span::styled(format!("{}: ", lang_text(params.lang, "音频", "Audio")), label_style),
                Span::styled(info.join(", "), value_style),
            ]));
        }
    }

    if let Some((path, size)) = &params.local_copy_path {
        let size_text = format_file_size(*size);
        meta_lines.push(Line::from(vec![
            Span::styled(format!("{}: ", lang_text(params.lang, "本地", "Local")), label_style),
            Span::styled(format!("{} ({})", path, size_text), value_style),
        ]));
    }

    let heart_char = if params.song_liked { "\u{f004}" } else { "\u{f08a}" };
    let heart_style = if params.song_liked {
        Style::default().fg(theme.color_accent3())
    } else {
        Style::default().fg(theme.color_subtext())
    };
    let like_text = format!("{} {}", heart_char, format_count(view.red_count.map(|v| v as u64), params.lang));
    let comment_text = format!("\u{f27a} {}", format_count(Some(view.all_comments_count as u64), params.lang));
    let comment_style = Style::default().fg(theme.color_accent2());
    meta_lines.push(Line::from(Span::styled(like_text, heart_style)));
    meta_lines.push(Line::from(Span::styled(comment_text, comment_style)));

    let mut top_h = meta_lines.len() as u16;
    for _ in 0..3 {
        let cover_w = (top_h * 2).saturating_sub(2);
        let meta_w = inner.width.saturating_sub(cover_w + 1);
        if meta_w == 0 { break; }
        let visual_h: u16 = meta_lines.iter()
            .map(|line| {
                let w: usize = line.spans.iter()
                    .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
                    .sum();
                ((w as u16 + meta_w - 1) / meta_w).max(1)
            })
            .sum();
        if visual_h == top_h { break; }
        top_h = visual_h;
    }
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(top_h), Constraint::Min(0)])
        .split(inner);

    let cover_outer_h = top_h;
    let img_ratio = params.cover_img_ratio.unwrap_or(1.0);
    let cell_ratio = 0.5f64;
    let cover_outer_w = ((cover_outer_h as f64 - 2.0).max(1.0) * img_ratio / cell_ratio + 2.0).round() as u16;
    let cover_outer = Rect {
        x: chunks[0].x,
        y: chunks[0].y,
        width: cover_outer_w.min(chunks[0].width),
        height: cover_outer_h,
    };

    let cover_border = Block::default()
        .borders(Borders::ALL)
        .border_set(crate::ui::borders::SOLID_BORDER)
        .style(Style::default().fg(theme.color_subtext()));
    f.render_widget(cover_border, cover_outer);

    let cover_inner = cover_outer.inner(Margin { horizontal: 1, vertical: 1 });
    if let Some(out) = params.cover_area_out {
        *out = Some(cover_inner);
    }
    paint_cover(f, cover_inner);

    let meta_area = Rect {
        x: chunks[0].x + cover_outer_w.min(chunks[0].width) + 1,
        y: chunks[0].y,
        width: chunks[0].width.saturating_sub(cover_outer_w + 1),
        height: chunks[0].height,
    };
    let paragraph = Paragraph::new(meta_lines).wrap(Wrap { trim: false });
    f.render_widget(paragraph, meta_area);

    let bottom = chunks[1];
    let hint_h: u16 = 2;
    let show_comments = view.view_tab == TrackDetailTab::Comments;

    let mut header_lines: Vec<Line> = Vec::new();
    if show_comments {
        if !view.comments.is_empty() {
            let count = view.hot_comments_count;
            if count > 0 {
                let page_info = comment_panel_header(params.lang, count, view.comment_offset);
                header_lines.push(Line::from(Span::styled(page_info, label_style)));
                header_lines.push(Line::from(""));
            }
        }
    } else {
        let lyrics_title = lang_text(params.lang, "歌词", "Lyrics");
        header_lines.push(Line::from(Span::styled(lyrics_title, label_style)));
        header_lines.push(Line::from(""));
    }
    let header_h = header_lines.len() as u16;

    let content_area = Rect {
        x: bottom.x,
        y: bottom.y + header_h,
        width: bottom.width,
        height: bottom.height.saturating_sub(header_h).saturating_sub(hint_h),
    };

    let deletable = params.is_local || params.in_cloud;
    let hint_text = if show_comments {
        comment_hint(params.lang, params.like_song_keybind, params.in_cloud, deletable)
    } else {
        lyrics_hint(params.lang, params.in_cloud, deletable)
    };
    let hint_lines: Vec<Line> = vec![
        Line::from(""),
        Line::from(Span::styled(hint_text, Style::default().fg(theme.color_subtext()))),
    ];

    let mut content_lines: Vec<Line> = Vec::new();
    let mut comment_line_starts: Vec<usize> = Vec::new();

    if show_comments {
        if view.comments.is_empty() && view.loading {
            content_lines.push(Line::from(Span::styled(
                lang_text(params.lang, "正在加载评论...", "Loading comments..."),
                label_style,
            )));
        } else if view.comments.is_empty() {
            content_lines.push(Line::from(Span::styled(
                lang_text(params.lang, "暂无热门评论", "No hot comments"),
                label_style,
            )));
        } else {
            for (i, comment) in view.comments.iter().enumerate() {
                comment_line_starts.push(content_lines.len());
                let is_focused = i == view.focused_comment;
                let text_style = if is_focused {
                    Style::default()
                        .fg(theme.color_accent())
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.color_text())
                };
                let comment_liked = view.liked_comment_ids.contains(&comment.comment_id);
                let heart_char = if comment_liked { "\u{f004}" } else { "\u{f08a}" };
                let heart_style = if comment_liked {
                    Style::default().fg(theme.color_accent3())
                } else {
                    Style::default().fg(theme.color_subtext())
                };
                let heart_text = format!(" {}{}", heart_char, comment.liked_count);

                if !comment.user_name.is_empty() {
                    content_lines.push(Line::from(Span::styled(
                        format!("{}: ", comment.user_name),
                        text_style,
                    )));
                    let content_w = content_area.width as usize;
                    let wrapped = wrap_text(&comment.content, content_w.saturating_sub(2).max(10));
                    for (wi, seg) in wrapped.iter().enumerate() {
                        let mut line_spans = Vec::new();
                        line_spans.push(Span::styled(format!("  {}", seg), text_style));
                        if wi == wrapped.len() - 1 {
                            line_spans.push(Span::styled(heart_text.clone(), heart_style));
                        }
                        content_lines.push(Line::from(line_spans));
                    }
                } else {
                    content_lines.push(Line::from(vec![
                        Span::styled(format!("  {}", comment.content), text_style),
                        Span::styled(heart_text, heart_style),
                    ]));
                }
            }
        }
    } else {
        if view.lyrics_loading {
            content_lines.push(Line::from(Span::styled(
                lang_text(params.lang, "正在加载歌词...", "Loading lyrics..."),
                label_style,
            )));
        } else if view.lyrics.is_empty() {
            content_lines.push(Line::from(Span::styled(
                lang_text(params.lang, "暂无歌词", "No lyrics available"),
                label_style,
            )));
        } else {
            let content_w = content_area.width.saturating_sub(2).max(10) as usize;
            let lyric_style = Style::default().fg(theme.color_text());
            let trans_style = Style::default().fg(theme.color_subtext());
            for lyric in &view.lyrics {
                if lyric.text.trim().is_empty() {
                    content_lines.push(Line::from(""));
                    continue;
                }
                for seg in wrap_text(&lyric.text, content_w) {
                    content_lines.push(Line::from(Span::styled(
                        format!("  {}", seg),
                        lyric_style,
                    )));
                }
                if let Some(trans) = lyric.trans.as_deref().filter(|t| !t.trim().is_empty()) {
                    for seg in wrap_text(trans, content_w) {
                        content_lines.push(Line::from(Span::styled(
                            format!("  {}", seg),
                            trans_style,
                        )));
                    }
                }
            }
        }
    }

    let visible_rows = content_area.height as usize;
    let total_lines = content_lines.len();
    if show_comments {
        if !comment_line_starts.is_empty() && view.focused_comment < comment_line_starts.len() {
            let focused_line = comment_line_starts[view.focused_comment];
            if focused_line < view.scroll_offset {
                view.scroll_offset = focused_line;
            } else if focused_line >= view.scroll_offset + visible_rows.max(1) {
                view.scroll_offset = focused_line.saturating_add(1).saturating_sub(visible_rows.max(1));
            }
            let max_scroll = total_lines.saturating_sub(visible_rows.max(1));
            if view.scroll_offset > max_scroll {
                view.scroll_offset = max_scroll;
            }
        }
    } else if view.lyrics_scroll_offset > total_lines.saturating_sub(visible_rows.max(1)) {
        view.lyrics_scroll_offset = total_lines.saturating_sub(visible_rows.max(1));
    }

    if !header_lines.is_empty() {
        let header_rect = Rect {
            x: bottom.x,
            y: bottom.y,
            width: bottom.width,
            height: header_h,
        };
        let header_paragraph = Paragraph::new(header_lines).wrap(Wrap { trim: false });
        f.render_widget(header_paragraph, header_rect);
    }

    let scroll_off = if show_comments {
        view.scroll_offset
    } else {
        view.lyrics_scroll_offset
    };
    let content_paragraph = Paragraph::new(content_lines).wrap(Wrap { trim: false });
    f.render_widget(content_paragraph.scroll((scroll_off as u16, 0)), content_area);

    if !hint_lines.is_empty() {
        let hint_rect = Rect {
            x: bottom.x,
            y: bottom.y + bottom.height.saturating_sub(hint_h),
            width: bottom.width,
            height: hint_h,
        };
        let hint_paragraph = Paragraph::new(hint_lines).wrap(Wrap { trim: false });
        f.render_widget(hint_paragraph, hint_rect);
    }
}

fn format_file_size(bytes: u64) -> String {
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
