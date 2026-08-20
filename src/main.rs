mod app;
mod audio;
mod data;
mod ipc;
mod local_library;
mod render;
mod track_detail;
mod ui;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

use anyhow::Result;
use app::App;
use app::PlaybackRepeatMode;
use app::PlaybackRuntimeState;
use crossterm::event::{self, DisableMouseCapture, EnableMouseCapture, Event};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use data::config::Config;
use data::theme_loader::ThemeLoader;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use rustls::crypto::ring;
use std::io::{self, Stdout};
use std::time::{Duration, Instant};

fn redirect_stderr_to_log() {
    let path = match std::env::var("CNMPLAYER_LOG") {
        Ok(value) if !value.trim().is_empty() => {
            if matches!(value.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no") {
                return;
            }
            std::path::PathBuf::from(value)
        }
        _ => std::path::PathBuf::from("cnmplayer.log"),
    };

    let file = match std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&path)
    {
        Ok(f) => f,
        Err(_) => return,
    };

    #[cfg(unix)]
    unsafe {
        unsafe extern "C" {
            fn dup2(oldfd: i32, newfd: i32) -> i32;
        }
        use std::os::unix::io::AsRawFd;
        dup2(file.as_raw_fd(), 2);
        drop(file);
    }
    #[cfg(windows)]
    {
        use core::ffi::c_void;
        use std::os::windows::io::AsRawHandle;
        unsafe {
            unsafe extern "system" {
                fn SetStdHandle(n_std_handle: u32, handle: *mut c_void) -> i32;
            }
            const STD_ERROR_HANDLE: u32 = u32::MAX - 11;
            SetStdHandle(STD_ERROR_HANDLE, file.as_raw_handle() as *mut c_void);
        }
        std::mem::forget(file);
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    redirect_stderr_to_log();
    ring::default_provider().install_default().unwrap();
    let config = Config::load_or_default()?;
    let theme = ThemeLoader::load(&config.theme).unwrap_or_default();
    let mut app = App::new(config, theme).await?;

    let mut terminal = init_terminal()?;
    let run_result = run_app(&mut terminal, &mut app).await;
    restore_terminal(&mut terminal)?;
    run_result
}

fn init_terminal() -> Result<Terminal<CrosstermBackend<Stdout>>> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    Ok(Terminal::new(backend)?)
}

fn restore_terminal(terminal: &mut Terminal<CrosstermBackend<Stdout>>) -> Result<()> {
    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        DisableMouseCapture,
        LeaveAlternateScreen
    )?;
    terminal.show_cursor()?;
    Ok(())
}

/// Linux 下保持 `/tmp/cnmplayer-cover`（GNOME 扩展读取契约）；其他平台落系统临时目录。
fn cover_file_path() -> std::path::PathBuf {
    #[cfg(target_os = "linux")]
    {
        std::path::PathBuf::from("/tmp/cnmplayer-cover")
    }
    #[cfg(not(target_os = "linux"))]
    {
        std::env::temp_dir().join("cnmplayer-cover")
    }
}

fn write_cover_file(bytes: &[u8]) {
    let path = cover_file_path();
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

fn write_host_ipc_state(app: &mut App) {
    let state_str = match app.playback_state {
        PlaybackRuntimeState::Playing => "Playing",
        PlaybackRuntimeState::Paused => "Paused",
        PlaybackRuntimeState::Stopped => "Stopped",
    };

    let shuffle = app.playback_repeat_mode == PlaybackRepeatMode::Shuffle;
    let repeat_str = match app.playback_repeat_mode {
        PlaybackRepeatMode::Sequence | PlaybackRepeatMode::Shuffle => "Off",
        PlaybackRepeatMode::LoopAll => "All",
        PlaybackRepeatMode::LoopOne => "One",
    };

    let now_song_id = app
        .now_playing
        .as_ref()
        .map(|t| t.song_id.as_str())
        .unwrap_or("");
    let lyrics_sig = (now_song_id.to_string(), app.lyrics_generation);

    let (has_lyrics, lyrics_json, current_lyric, next_lyric) = match app
        .now_playing
        .as_ref()
        .and_then(|t| t.lyrics.as_ref())
    {
        Some(lines) if !lines.is_empty() => {
            let pos = app.playback_position();
            let (cur, nxt) = ipc::current_and_next(lines, pos);
            let lyrics_json = match &app.ipc_lyrics_cache {
                Some((song_id, lyr_gen, cached)) if lyrics_sig == (song_id.clone(), *lyr_gen) => {
                    cached.clone()
                }
                _ => {
                    let rebuilt = ipc::format_lyrics_array(lines);
                    app.ipc_lyrics_cache = Some((
                        lyrics_sig.0.clone(),
                        lyrics_sig.1,
                        rebuilt.clone(),
                    ));
                    rebuilt
                }
            };
            (true, lyrics_json, cur, nxt)
        }
        _ => (false, "[]".into(), String::new(), String::new()),
    };

    let cover_color = app.ipc_cover_color();

    let cover_arc = app.now_playing.as_ref().and_then(|t| t.cover.clone());
    let now_song_id = app
        .now_playing
        .as_ref()
        .map(|t| t.song_id.as_str())
        .unwrap_or("")
        .to_string();
    let cover_sig = (now_song_id, cover_arc.is_some());
    if app.ipc_cover_sig.as_ref() != Some(&cover_sig) {
        app.ipc_cover_sig = Some(cover_sig);
        app.ipc_cover_version = app.ipc_cover_version.wrapping_add(1);
        match cover_arc {
            Some(bytes) => write_cover_file(&bytes),
            None => {
                let _ = std::fs::remove_file(cover_file_path());
            }
        }
    }

    let title = app
        .now_playing
        .as_ref()
        .map(|t| t.title.as_str())
        .unwrap_or("");
    let artist = app
        .now_playing
        .as_ref()
        .map(|t| t.artist.as_str())
        .unwrap_or("");
    let album = app
        .now_playing
        .as_ref()
        .map(|t| t.album.as_str())
        .unwrap_or("");

    let json = format!(
        r#"{{"state":"{}","song_title":{},"song_artist":{},"song_album":{},"duration_secs":{},"position_secs":{},"shuffle":{},"repeat":"{}","liked":{},"current_lyric":{},"next_lyric":{},"lyrics":{},"has_lyrics":{},"cover_color":{},"cover_version":{}}}"#,
        state_str,
        ipc::json_escape(title),
        ipc::json_escape(artist),
        ipc::json_escape(album),
        app.playback_duration().as_secs_f64(),
        app.playback_position().as_secs_f64(),
        if shuffle { "true" } else { "false" },
        repeat_str,
        if app.now_playing_liked { "true" } else { "false" },
        ipc::json_escape(&current_lyric),
        ipc::json_escape(&next_lyric),
        lyrics_json,
        if has_lyrics { "true" } else { "false" },
        ipc::json_escape(&cover_color),
        app.ipc_cover_version,
    );

    ipc::write_state_json(&json);
}

async fn run_app(terminal: &mut Terminal<CrosstermBackend<Stdout>>, app: &mut App) -> Result<()> {
    let mut needs_redraw = true;
    let mut active_graphics_protocol = app.config.graphics_protocol;
    let mut last_draw_at = Instant::now()
        .checked_sub(Duration::from_millis(250))
        .unwrap_or_else(Instant::now);
    let mut ipc_tick: u32 = 0;

    loop {
        app.tick().await;

        ipc_tick = ipc_tick.wrapping_add(1);
        if ipc_tick % 30 == 0 {
            write_host_ipc_state(app);
        }
        if ipc_tick % 5 == 0 {
            while let Some(cmd) = ipc::read_command() {
                app.execute_ipc_command(cmd).await;
            }
        }

        if app.config.graphics_protocol != active_graphics_protocol {
            active_graphics_protocol = app.config.graphics_protocol;
            needs_redraw = true;
        }

        if app.consume_fullscreen_launch_request() {
            app.enter_fullscreen_playback();
            needs_redraw = true;
            continue;
        }

        let animating = app.main_should_continuous_redraw();
        let frame_dt = if animating {
            let fps = app.main_active_fps();
            Duration::from_millis((1000_u64 / u64::from(fps.max(1))).max(8))
        } else {
            // Host pages: event-driven + one 1s redraw (progress bar cadence). No more
            // 4-12fps idle redraw churn — Windows Terminal re-composites sixel overlay
            // tiles on every received frame, which is the source of the static
            // home-tile cover flicker.
            Duration::from_secs(1)
        };

        if needs_redraw || last_draw_at.elapsed() >= frame_dt {
            terminal.draw(|frame| {
                ui::draw(frame, app);
                ui::draw_settings(frame, app);
            })?;
            last_draw_at = Instant::now();
            needs_redraw = false;
            if app.should_quit {
                app.persist_playback_memory_on_exit();
                break;
            }
        }

        let wait_timeout = if animating {
            frame_dt.saturating_sub(last_draw_at.elapsed())
        } else {
            Duration::from_millis(160)
        };

        if event::poll(wait_timeout)? {
            match event::read()? {
                Event::Key(key) => {
                    app.handle_key(key).await;
                    needs_redraw = true;
                }
                Event::Mouse(mouse) => {
                    app.handle_mouse(mouse).await;
                    needs_redraw = true;
                }
                Event::Resize(_, _) => {
                    needs_redraw = true;
                }
                _ => {}
            }
        }
    }

    Ok(())
}
