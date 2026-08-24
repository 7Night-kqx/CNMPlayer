use crate::app::{App, Overlay};
use crate::data::config::{
    AudioQuality, BarChannels, BarNumber, HomeRecommendScheme, Language, VisualizeMode,
};
use crate::data::about::{BrailleImage, about_info};
use crate::ui::borders::SOLID_BORDER;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

/// Vertical scroll offset that keeps the selected row visible within `visible`
/// rows. 0 when the selection is already in view.
fn settings_scroll(selected: usize, total: usize, visible: usize) -> u16 {
    if visible == 0 || selected < visible {
        0
    } else {
        (selected + 1 - visible).min(total.saturating_sub(visible)) as u16
    }
}

/// Render a settings option list into `area`, scrolling so the selected row is
/// always visible when the list is taller than the area.
fn render_settings_list(
    frame: &mut Frame,
    lines: Vec<Line>,
    selected: usize,
    area: Rect,
    theme: &crate::ui::theme::Theme,
) {
    let scroll = settings_scroll(selected, lines.len(), area.height as usize);
    frame.render_widget(
        Paragraph::new(lines)
            .style(Style::default().bg(theme.color_surface()))
            .scroll((scroll, 0)),
        area,
    );
}

pub fn draw_settings_modal(frame: &mut Frame, app: &App) {
    let size = frame.area();

    if matches!(app.overlay, Some(Overlay::SettingsAbout)) {
        draw_about_modal(frame, app, size);        return;
    }

    let area = centered_rect(70, 20, size);

    frame.render_widget(Clear, area);

    let title = match app.overlay {
        Some(Overlay::Settings) => l(app, " 设置 ", " Settings "),
        Some(Overlay::SettingsGeneral) => l(app, " 通用设置 ", " General Settings "),
        Some(Overlay::SettingsHome) => l(app, " 主页设置 ", " Home Settings "),
        Some(Overlay::SettingsDownloadNetwork) => l(app, " 下载与网络 ", " Download & Network "),
        Some(Overlay::SettingsPlayback) => l(app, " 播放设置 ", " Playback Settings "),
        Some(Overlay::SettingsAdvanced) => l(app, " 高级设置 ", " Advanced Settings "),
        Some(Overlay::SettingsKeybinds) => l(app, " 按键绑定 ", " Keybinds "),
        Some(Overlay::SettingsAbout) => " about ",
        Some(Overlay::SettingsAccount) => l(app, " 账号操作 ", " Account "),
        Some(Overlay::SettingsAccountPick) => l(app, " 切换账号 ", " Switch Account "),
        _ => l(app, " 设置 ", " Settings "),
    };

    frame.render_widget(
        Block::default()
            .borders(Borders::ALL)
            .border_set(SOLID_BORDER)
            .title(title)
            .border_style(Style::default().fg(app.theme.color_subtext()))
            .style(base_bg_style(app)),
        area,
    );

    let inner = area.inner(ratatui::layout::Margin {
        horizontal: 2,
        vertical: 1,
    });

    match app.overlay {
        Some(Overlay::SettingsGeneral) => draw_general_settings(frame, app, inner),
        Some(Overlay::SettingsHome) => draw_home_settings(frame, app, inner),
        Some(Overlay::SettingsDownloadNetwork) => draw_dlnet_settings(frame, app, inner),
        Some(Overlay::SettingsPlayback) => draw_playback_settings(frame, app, inner),
        Some(Overlay::SettingsAdvanced) => draw_advanced_settings(frame, app, inner),
        Some(Overlay::SettingsKeybinds) => draw_keybind_settings(frame, app, inner),
        Some(Overlay::SettingsAccount) => draw_account_settings(frame, app, inner),
        Some(Overlay::SettingsAccountPick) => draw_account_picker(frame, app, inner),
        _ => draw_root_settings(frame, app, inner),
    }
}

fn draw_root_settings(frame: &mut Frame, app: &App, inner: Rect) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(inner);
    frame.render_widget(
        Paragraph::new("").style(Style::default().bg(app.theme.color_surface())),
        rows[0],
    );

    let items = vec![
        format!("{}...", l(app, "通用设置", "General Settings")),
        format!("{}...", l(app, "主页设置", "Home Settings")),
        format!("{}...", l(app, "下载与网络", "Download & Network")),
        format!("{}...", l(app, "播放设置", "Playback Settings")),
        format!("{}...", l(app, "按键绑定", "Keybinds")),
        format!("{}...", l(app, "高级设置", "Advanced Settings")),
        l(app, "切换/登录/退出 账号", "Switch/Login/Logout Account").to_string(),
        "about".to_string(),
    ];

    let lines: Vec<Line> = items
        .iter()
        .enumerate()
        .map(|(idx, text)| {
            let style = if idx == app.settings_selected {
                Style::default()
                    .fg(app.theme.color_accent2())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(app.theme.color_text())
            };
            Line::from(Span::styled(format!("  {}", text), style))
        })
        .collect();

    render_settings_list(frame, lines, app.settings_selected, rows[1], &app.theme);

    frame.render_widget(
        Paragraph::new("").style(Style::default().bg(app.theme.color_surface())),
        rows[2],
    );
}

fn draw_account_settings(frame: &mut Frame, app: &App, inner: Rect) {
    let current = if app.home_sidebar.user_name.is_empty() {
        app.current_user_id.clone().unwrap_or_default()
    } else {
        app.home_sidebar.user_name.clone()
    };
    let items = vec![
        l(app, "切换账号", "Switch Account").to_string(),
        l(app, "登录新账号", "Login new account").to_string(),
        format!("{}：{}", l(app, "退出登录", "Logout"), current),
    ];

    let lines: Vec<Line> = items
        .iter()
        .enumerate()
        .map(|(idx, text)| {
            let style = if idx == app.settings_account_menu_selected {
                Style::default()
                    .fg(app.theme.color_accent2())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(app.theme.color_text())
            };
            Line::from(Span::styled(format!("  {}", text), style))
        })
        .collect();

    render_settings_list(
        frame,
        lines,
        app.settings_account_menu_selected,
        inner,
        &app.theme,
    );
}

fn draw_account_picker(frame: &mut Frame, app: &App, inner: Rect) {
    let items: Vec<String> = app
        .settings_accounts
        .iter()
        .map(|account| {
            let is_current = app.current_user_id.as_deref() == Some(account.uid.as_str());
            let name = account
                .nickname
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| account.uid.clone());
            let marker = if is_current {
                l(app, "（当前）", " (current)")
            } else {
                ""
            };
            format!("{}{}", name, marker)
        })
        .collect();

    let lines: Vec<Line> = items
        .iter()
        .enumerate()
        .map(|(idx, text)| {
            let style = if idx == app.settings_account_selected {
                Style::default()
                    .fg(app.theme.color_accent2())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(app.theme.color_text())
            };
            Line::from(Span::styled(format!("  {}", text), style))
        })
        .collect();

    render_settings_list(
        frame,
        lines,
        app.settings_account_selected,
        inner,
        &app.theme,
    );
}

fn draw_general_settings(frame: &mut Frame, app: &App, inner: Rect) {
    let items = vec![
        format!("{}: {}", l(app, "主题", "Theme"), app.config.theme),
        format!(
            "{}: {}",
            l(app, "背景透明", "Transparent Background"),
            on_off(app, app.config.transparent_background)
        ),
        format!(
            "{}: {}",
            l(app, "语言", "Language"),
            match app.config.language {
                Language::Zh => l(app, "中文", "Chinese"),
                Language::En => "English",
            }
        ),
        format!(
            "{}: {}",
            l(app, "图像协议", "Image Protocol"),
            app.config.graphics_protocol.display_name()
        ),
        format!(
            "{}: {}",
            l(app, "显示提示", "Show Hints"),
            on_off(app, app.config.show_hints)
        ),
    ];

    let lines: Vec<Line> = items
        .iter()
        .enumerate()
        .map(|(idx, text)| {
            let style = if idx == app.settings_general_selected {
                Style::default()
                    .fg(app.theme.color_accent2())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(app.theme.color_text())
            };
            Line::from(Span::styled(format!("  {}", text), style))
        })
        .collect();

    render_settings_list(frame, lines, app.settings_general_selected, inner, &app.theme);
}

fn draw_home_settings(frame: &mut Frame, app: &App, inner: Rect) {    let items = vec![
        format!(
            "{}: {}",
            l(app, "主页更多推荐", "More Home Recommendations"),
            on_off(app, app.config.home_more_recommend)
        ),
        format!(
            "{}: {}",
            l(app, "主页推荐方案", "Home Recommend Scheme"),
            home_recommend_scheme_display(app, app.config.home_recommend_scheme)
        ),
        format!(
            "{}: {}",
            l(app, "主页块高度", "Home Tile Height"),
            app.config.home_tile_height
        ),
        format!(
            "{}: {}",
            l(app, "侧边栏时长显示", "Sidebar Listen Duration"),
            app.config.sidebar_listen_mode.label(&app.config.language)
        ),
    ];

    let lines: Vec<Line> = items
        .iter()
        .enumerate()
        .map(|(idx, text)| {
            let style = if idx == app.settings_home_selected {
                Style::default()
                    .fg(app.theme.color_accent2())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(app.theme.color_text())
            };
            Line::from(Span::styled(format!("  {}", text), style))
        })
        .collect();

    render_settings_list(frame, lines, app.settings_home_selected, inner, &app.theme);
}

fn draw_dlnet_settings(frame: &mut Frame, app: &App, inner: Rect) {
    let proxy_addr = if app.config.proxy_address.is_empty() {
        l(app, "未设置", "Not Set").to_string()
    } else {
        app.config.proxy_address.clone()
    };
    let download_path = if app.config.download_path.is_empty() {
        l(app, "未设置", "Not Set").to_string()
    } else {
        app.config.download_path.clone()
    };

    let items = vec![
        format!(
            "{}: {}",
            l(app, "代理开启", "Proxy Enabled"),
            on_off(app, app.config.proxy_enabled)
        ),
        format!("{}: {}", l(app, "代理地址", "Proxy Address"), proxy_addr),
        format!("{}: {}", l(app, "下载路径", "Download Path"), download_path),
        format!(
            "{}: {}",
            l(app, "下载命名格式", "Download Naming Pattern"),
            app.config.download_naming_pattern
        ),
        format!(
            "{}: {}",
            l(app, "多歌手分隔符", "Artist Separator"),
            app.config.download_artist_separator
        ),
        format!(
            "{}: {}",
            l(app, "下载音质", "Download Quality"),
            audio_quality_label(app, app.config.download_quality)
        ),
    ];

    let lines: Vec<Line> = items
        .iter()
        .enumerate()
        .map(|(idx, text)| {
            let style = if idx == app.settings_dlnet_selected {
                Style::default()
                    .fg(app.theme.color_accent2())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(app.theme.color_text())
            };
            Line::from(Span::styled(format!("  {}", text), style))
        })
        .collect();

    render_settings_list(frame, lines, app.settings_dlnet_selected, inner, &app.theme);
}

fn draw_playback_settings(frame: &mut Frame, app: &App, inner: Rect) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(inner);
    frame.render_widget(
        Paragraph::new("").style(Style::default().bg(app.theme.color_surface())),
        rows[0],
    );

    let bar_number = match app.config.bar_number {
        BarNumber::Auto => l(app, "自动", "Auto"),
        BarNumber::N16 => "16",
        BarNumber::N32 => "32",
        BarNumber::N48 => "48",
        BarNumber::N64 => "64",
        BarNumber::N80 => "80",
        BarNumber::N96 => "96",
    };

    let channels = match app.config.bar_channels {
        BarChannels::Mono => "Mono",
        BarChannels::Stereo => "Stereo",
    };

    let items = vec![
        format!(
            "{}: {}",
            l(app, "可视化", "Visualization"),
            match app.config.visualize {
                VisualizeMode::Off => l(app, "关闭", "Off"),
                VisualizeMode::Bars => l(app, "频谱", "Bars"),
                VisualizeMode::Oscilloscope => l(app, "示波器", "Oscilloscope"),
            }
        ),
        format!(
            "{}: {}",
            l(app, "超级流畅", "Super Smooth"),
            on_off(app, app.config.super_smooth_bar)
        ),
        format!(
            "{}: {}",
            l(app, "频谱间隔", "Bars Gap"),
            on_off(app, app.config.bars_gap)
        ),
        format!("{}: {}", l(app, "频谱数", "Bars Count"), bar_number),
        format!("{}: {}", l(app, "声道", "Channels"), channels),
        format!(
            "{}: {}",
            l(app, "封面边框", "Cover Border"),
            on_off(app, app.config.album_border)
        ),
        format!(
            "{}: {}",
            l(app, "音质", "Audio Quality"),
            audio_quality_label(app, app.config.audio_quality)
        ),
        format!(
            "{}: {}",
            l(app, "播放记忆", "Playback Memory"),
            on_off(app, app.config.playback_memory)
        ),
        format!(
            "{}: {}",
            l(app, "声道反转", "Channel Reverse"),
            on_off(app, app.config.bar_channel_reverse)
        ),
        format!(
            "{}: {}",
            l(app, "独立歌词页", "Page Lyrics"),
            on_off(app, app.config.page_lyrics)
        ),
        format!(
            "{}: {}",
            l(app, "恢复播放位置", "Resume Position"),
            on_off(app, app.config.resume_last_position)
        ),
        format!(
            "{}: {}%",
            l(app, "歌词区域", "Lyrics Area"),
            app.config.lyrics_area_ratio
        ),
        format!(
            "{}: {}",
            l(app, "优先播放本地副本", "Prefer Local Copy"),
            on_off(app, app.config.prefer_local_copy)
        ),
        format!(
            "{}: {}",
            l(app, "折叠栏封面", "Player Bar Cover"),
            on_off(app, app.config.player_bar_show_cover)
        ),
    ];

    let lines: Vec<Line> = items
        .iter()
        .enumerate()
        .map(|(idx, text)| {
            let style = if idx == 0 && !crate::audio::cava::is_available() {
                Style::default().fg(app.theme.color_subtext())
            } else if idx == app.settings_playback_selected {
                Style::default()
                    .fg(app.theme.color_accent2())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(app.theme.color_text())
            };
            Line::from(Span::styled(format!("  {}", text), style))
        })
        .collect();

    render_settings_list(frame, lines, app.settings_playback_selected, rows[1], &app.theme);

    frame.render_widget(
        Paragraph::new("").style(Style::default().bg(app.theme.color_surface())),
        rows[2],
    );
}

fn draw_advanced_settings(frame: &mut Frame, app: &App, inner: Rect) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(inner);
    frame.render_widget(
        Paragraph::new("").style(Style::default().bg(app.theme.color_surface())),
        rows[0],
    );

    let kitty_scale = app.config.kitty_cover_scale_percent;
    let acoustid_key = if app.config.acoustid_api_key.is_empty() {
        l(app, "未设置", "Not Set").to_string()
    } else {
        format!("{}...", &app.config.acoustid_api_key[..app.config.acoustid_api_key.len().min(16)])
    };
    let opening_title = if app.config.default_opening_title.is_empty() {
        l(app, "未设置", "Not Set").to_string()
    } else {
        app.config.default_opening_title.clone()
    };

    let list_title_label = match app.config.list_title_format {
        crate::data::config::ListTitleFormat::Title =>
            l(app, "仅标题", "Title"),
        crate::data::config::ListTitleFormat::ArtistTitle =>
            l(app, "歌手 - 标题", "Artist - Title"),
        crate::data::config::ListTitleFormat::TitleArtist =>
            l(app, "标题 - 歌手", "Title - Artist"),
    };

    let items = vec![
        format!("{}: {}", l(app, "AcoustID API Key", "AcoustID API Key"), acoustid_key),
        format!("{}: {}%", l(app, "Kitty封面缩放", "Kitty Cover Scale"), kitty_scale),
        format!("{}: {}", l(app, "列表标题格式", "List Title Format"), list_title_label),
        format!("{}: {}", l(app, "默认启动标题", "Default Opening Title"), opening_title),
    ];

    let lines: Vec<Line> = items
        .iter()
        .enumerate()
        .map(|(idx, text)| {
            let style = if idx == app.settings_advanced_selected {
                Style::default()
                    .fg(app.theme.color_accent2())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(app.theme.color_text())
            };
            Line::from(Span::styled(format!("  {}", text), style))
        })
        .collect();

    render_settings_list(frame, lines, app.settings_advanced_selected, rows[1], &app.theme);

    frame.render_widget(
        Paragraph::new("").style(Style::default().bg(app.theme.color_surface())),
        rows[2],
    );
}

fn draw_keybind_settings(frame: &mut Frame, app: &App, inner: Rect) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(2),
        ])
        .split(inner);
    frame.render_widget(
        Paragraph::new("").style(Style::default().bg(app.theme.color_surface())),
        rows[0],
    );

    let mut lines: Vec<Line> = (0..crate::app::SETTINGS_KEYBIND_ITEMS)
        .map(|idx| {
            let is_rebinding = app.settings_keybind_rebinding == Some(idx);
            let style = if is_rebinding {
                Style::default()
                    .fg(app.theme.color_accent())
                    .add_modifier(Modifier::BOLD)
            } else if idx == app.settings_keybind_selected {
                Style::default()
                    .fg(app.theme.color_accent2())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(app.theme.color_text())
            };

            let mut label = app.keybind_label_for_index(idx);
            if is_rebinding {
                label.push_str(l(app, "  [等待输入]", "  [Waiting Input]"));
            }

            Line::from(Span::styled(format!("  {}", label), style))
        })
        .collect();

    lines.push(Line::from(Span::styled(
        format!(
            "  {}",
            l(
                app,
                "侧边栏歌单区切换（Ctrl+up/down）",
                "Sidebar Playlist Section Switch (Ctrl+Up/Down)",
            )
        ),
        Style::default().fg(app.theme.color_subtext()),
    )));
    lines.push(Line::from(Span::styled(
        format!(
            "  {}",
            l(app, "重置快捷键（Ctrl+Alt+R）", "Reset Keybinds (Ctrl+Alt+R)")
        ),
        Style::default().fg(app.theme.color_subtext()),
    )));
    lines.push(Line::from(Span::styled(
        format!(
            "  {}",
            l(
                app,
                "歌单/本地音乐翻50首（←/→）",
                "Playlist/Local Library skip 50 (←/→)"
            )
        ),
        Style::default().fg(app.theme.color_subtext()),
    )));
    lines.push(Line::from(Span::styled(
        format!(
            "  {}",
            l(
                app,
                "歌曲详情评论翻页（←/→）",
                "Track Detail Comments Page (←/→)"
            )
        ),
        Style::default().fg(app.theme.color_subtext()),
    )));
    lines.push(Line::from(Span::styled(
        format!(
            "  {}",
            l(
                app,
                "本地路径删除（d）",
                "Delete local dir (d)"
            )
        ),
        Style::default().fg(app.theme.color_subtext()),
    )));
    lines.push(Line::from(Span::styled(
        format!(
            "  {}",
            l(
                app,
                "重置快捷键（Ctrl+Alt+R）",
                "Reset Keybinds (Ctrl+Alt+R)"
            )
        ),
        Style::default().fg(app.theme.color_subtext()),
    )));

    let focus_index = app
        .settings_keybind_rebinding
        .unwrap_or(app.settings_keybind_selected);
    render_settings_list(frame, lines, focus_index, rows[1], &app.theme);

    let hint = if let Some(index) = app.settings_keybind_rebinding {
        format!(
            "{}: {}  {}",
            l(app, "正在重绑", "Rebinding"),
            app.keybind_label_for_index(index),
            l(
                app,
                "按下新快捷键，Esc 取消",
                "Press a new shortcut, Esc to cancel"
            )
        )
    } else {
        l(
            app,
            "Enter 重绑  Ctrl+Alt+R 重置  Esc 返回",
            "Enter rebind  Ctrl+Alt+R reset  Esc back",
        )
        .to_string()
    };

    frame.render_widget(
        Paragraph::new(hint)
            .style(
                Style::default()
                    .fg(app.theme.color_subtext())
                    .bg(app.theme.color_surface()),
            )
            .wrap(ratatui::widgets::Wrap { trim: true }),
        rows[2],
    );
}

fn draw_about_modal(frame: &mut Frame, app: &App, size: Rect) {
    let area = centered_rect(70, 22, size);
    frame.render_widget(Clear, area);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(SOLID_BORDER)
        .title(" about ")
        .style(base_bg_style(app));
    frame.render_widget(block, area);

    let inner = area.inner(ratatui::layout::Margin {
        horizontal: 1,
        vertical: 1,
    });
    let chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(40), Constraint::Percentage(60)])
        .split(inner);

    draw_about_braille(frame, app, chunks[0]);
    draw_about_text(frame, app, chunks[1]);

    let info = about_info();
    let version = format!("v{}", info.version);
    let y = area.y + area.height.saturating_sub(1);
    let version_area = Rect {
        x: area.x.saturating_add(1),
        y,
        width: area.width.saturating_sub(2),
        height: 1,
    };
    frame.render_widget(
        Paragraph::new(version).alignment(Alignment::Center).style(
            Style::default()
                .fg(app.theme.color_subtext())
                .bg(app.theme.color_surface()),
        ),
        version_area,
    );
}

fn draw_about_braille(frame: &mut Frame, app: &App, area: Rect) {
    if area.width == 0 || area.height == 0 {
        return;
    }

    let lines = about_braille_lines(area.width as usize, area.height as usize);
    let p = Paragraph::new(lines).style(
        Style::default()
            .fg(app.theme.color_text())
            .bg(app.theme.color_surface()),
    );
    frame.render_widget(p, area);
}

fn draw_about_text(frame: &mut Frame, app: &App, area: Rect) {
    if area.width == 0 || area.height == 0 {
        return;
    }

    let info = about_info();
    let max_width = area.width as usize;
    if max_width == 0 {
        return;
    }

    let mut rendered: Vec<String> = Vec::new();
    for (k, v) in &info.links {
        let line = if k.eq_ignore_ascii_case("github_url") {
            v.to_string()
        } else {
            format!("{}: {}", k, v)
        };
        rendered.extend(wrap_text(&line, max_width));
    }

    let desc_lines: Vec<String> = wrap_text(&info.description, max_width);
    if !desc_lines.is_empty() {
        rendered.push(String::new());
        rendered.extend(desc_lines);
    }

    let max_line_len = rendered
        .iter()
        .map(|l| l.chars().count())
        .max()
        .unwrap_or(0)
        .min(max_width);
    let block_h = rendered.len() as u16;
    let block_w = max_line_len.max(1) as u16;
    let offset_x = (area.width.saturating_sub(block_w)) / 2;
    let offset_y = if block_h <= area.height {
        (area.height.saturating_sub(block_h)) / 2
    } else {
        0
    };

    let lines: Vec<Line> = rendered
        .into_iter()
        .map(|l| {
            Line::styled(
                l,
                Style::default()
                    .fg(app.theme.color_text())
                    .bg(app.theme.color_surface()),
            )
        })
        .collect();
    let p = Paragraph::new(lines)
        .style(Style::default().bg(app.theme.color_surface()))
        .wrap(ratatui::widgets::Wrap { trim: false });
    let text_h = area.height.saturating_sub(offset_y).min(block_h.max(1));
    let text_area = Rect {
        x: area.x + offset_x,
        y: area.y + offset_y,
        width: block_w,
        height: text_h,
    };
    frame.render_widget(p, text_area);
}

fn wrap_text(s: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return Vec::new();
    }
    if s.is_empty() {
        return vec![String::new()];
    }

    let mut out: Vec<String> = Vec::new();
    let mut buf = String::new();
    for ch in s.chars() {
        if buf.chars().count() >= width {
            out.push(buf);
            buf = String::new();
        }
        buf.push(ch);
    }
    if !buf.is_empty() {
        out.push(buf);
    }
    out
}

fn about_braille_lines(width: usize, height: usize) -> Vec<Line<'static>> {
    let blank = " ".repeat(width);
    if width == 0 || height == 0 {
        return Vec::new();
    }

    let info = about_info();
    let Some(selected) = select_about_braille_art(width, height, &info.braille_images) else {
        return (0..height).map(|_| Line::from(blank.clone())).collect();
    };

    let mut rows: Vec<String> = selected
        .art
        .lines()
        .map(|line| line.trim_end().to_string())
        .collect();

    let mut start = 0usize;
    let mut end = rows.len();
    while start < end && rows[start].trim().is_empty() {
        start += 1;
    }
    while end > start && rows[end - 1].trim().is_empty() {
        end -= 1;
    }
    rows = rows[start..end].to_vec();

    let rows_w = rows
        .iter()
        .map(|line| line.chars().count())
        .max()
        .unwrap_or(0);
    let canvas_w = selected.width.max(rows_w);
    let canvas_h = selected.height.max(rows.len());

    let offset_x = width.saturating_sub(canvas_w) / 2;
    let offset_y = height.saturating_sub(canvas_h) / 2;
    let mut grid: Vec<Vec<char>> = vec![vec![' '; width]; height];

    for (row_idx, row) in rows.iter().enumerate() {
        let gy = offset_y + row_idx;
        if gy >= height {
            break;
        }
        for (col_idx, ch) in row.chars().enumerate() {
            let gx = offset_x + col_idx;
            if gx >= width {
                break;
            }
            grid[gy][gx] = ch;
        }
    }

    grid.into_iter()
        .map(|row| Line::from(row.into_iter().collect::<String>()))
        .collect()
}

fn select_about_braille_art(
    width: usize,
    height: usize,
    arts: &[BrailleImage],
) -> Option<&BrailleImage> {
    let mut best_fit: Option<(&BrailleImage, u128)> = None;
    for art in arts {
        if art.width == 0 || art.height == 0 {
            continue;
        }
        if art.width <= width && art.height <= height {
            let score = (art.width as u128) * (art.height as u128);
            let should_replace = best_fit
                .as_ref()
                .map(|(_, best_score)| score > *best_score)
                .unwrap_or(true);
            if should_replace {
                best_fit = Some((art, score));
            }
        }
    }

    if let Some((art, _)) = best_fit {
        return Some(art);
    }

    arts.iter()
        .filter(|art| art.width > 0 && art.height > 0)
        .min_by_key(|art| {
            let dw = art.width.saturating_sub(width) as u128;
            let dh = art.height.saturating_sub(height) as u128;
            let overflow = dw.saturating_mul(dh).saturating_add(dw).saturating_add(dh);
            let area = (art.width as u128).saturating_mul(art.height as u128);
            (overflow, area)
        })
}

fn centered_rect(width: u16, height: u16, area: Rect) -> Rect {
    let w = width.min(area.width.saturating_sub(2)).max(12);
    let h = height.min(area.height.saturating_sub(2)).max(5);
    Rect {
        x: area.x + area.width.saturating_sub(w) / 2,
        y: area.y + area.height.saturating_sub(h) / 2,
        width: w,
        height: h,
    }
}

fn base_bg_style(app: &App) -> Style {
    Style::default()
        .fg(app.theme.color_subtext())
        .bg(app.theme.color_surface())
}

pub(crate) fn audio_quality_label(app: &App, quality: AudioQuality) -> &'static str {
    match app.config.language {
        Language::Zh => match quality {
            AudioQuality::Standard => "标准",
            AudioQuality::Higher => "较高",
            AudioQuality::Exhigh => "极高",
            AudioQuality::Lossless => "无损",
            AudioQuality::Hires => "Hi-Res",
            AudioQuality::Jyeffect => "高清环绕声",
            AudioQuality::Sky => "沉浸环绕声",
            AudioQuality::Dolby => "杜比全景声",
            AudioQuality::Jymaster => "超清母带",
        },
        Language::En => match quality {
            AudioQuality::Standard => "Standard",
            AudioQuality::Higher => "Higher",
            AudioQuality::Exhigh => "Exhigh",
            AudioQuality::Lossless => "Lossless",
            AudioQuality::Hires => "Hi-Res",
            AudioQuality::Jyeffect => "JYEffect",
            AudioQuality::Sky => "Sky",
            AudioQuality::Dolby => "Dolby",
            AudioQuality::Jymaster => "JYMaster",
        },
    }
}

fn l<'a>(app: &App, zh: &'a str, en: &'a str) -> &'a str {
    match app.config.language {
        Language::Zh => zh,
        Language::En => en,
    }
}

fn on_off(app: &App, enabled: bool) -> &'static str {
    match app.config.language {
        Language::Zh => {
            if enabled {
                "开"
            } else {
                "关"
            }
        }
        Language::En => {
            if enabled {
                "On"
            } else {
                "Off"
            }
        }
    }
}

fn home_recommend_scheme_display(app: &App, scheme: HomeRecommendScheme) -> &'static str {
    match app.config.language {
        Language::Zh => match scheme {
            HomeRecommendScheme::Fixed => "固定推荐",
            HomeRecommendScheme::Personalized => "个性化",
            HomeRecommendScheme::HighQuality => "精品歌单",
            HomeRecommendScheme::Toplist => "网友精选碟",
        },
        Language::En => match scheme {
            HomeRecommendScheme::Fixed => "Fixed",
            HomeRecommendScheme::Personalized => "Personalized",
            HomeRecommendScheme::HighQuality => "Curated",
            HomeRecommendScheme::Toplist => "Hot Playlists",
        },
    }
}
