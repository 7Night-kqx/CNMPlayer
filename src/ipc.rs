use crate::app::state::LyricLine;
use std::path::PathBuf;
use std::time::Duration;

/// Linux 下保持 `/tmp`（GNOME 扩展读取契约）；其他平台落到系统临时目录。
fn state_file() -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        PathBuf::from("/tmp/cnmplayer-state.json")
    }
    #[cfg(not(target_os = "linux"))]
    {
        std::env::temp_dir().join("cnmplayer-state.json")
    }
}

fn cmd_file() -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        PathBuf::from("/tmp/cnmplayer-cmd")
    }
    #[cfg(not(target_os = "linux"))]
    {
        std::env::temp_dir().join("cnmplayer-cmd")
    }
}

pub fn write_state_json(json: &str) {
    let path = state_file();
    let tmp = format!("{}.tmp", path.display());
    if let Err(e) = std::fs::write(&tmp, json) {
        eprintln!("IPC: failed to write state file: {e}");
    } else if let Err(e) = std::fs::rename(&tmp, path) {
        eprintln!("IPC: failed to rename state file: {e}");
    }
}

pub enum IpcCommand {
    PlayPause,
    Next,
    Prev,
    Mode,
    Like,
    Stop,
}

pub fn read_command() -> Option<IpcCommand> {
    let cmd_path = cmd_file();
    let content = std::fs::read_to_string(&cmd_path).ok()?;
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return None;
    }
    let _ = std::fs::write(&cmd_path, "");
    match trimmed {
        "play_pause" => Some(IpcCommand::PlayPause),
        "next" => Some(IpcCommand::Next),
        "prev" => Some(IpcCommand::Prev),
        "mode" => Some(IpcCommand::Mode),
        "like" => Some(IpcCommand::Like),
        "stop" => Some(IpcCommand::Stop),
        _ => None,
    }
}

pub fn current_and_next(lines: &[LyricLine], pos: Duration) -> (String, String) {
    let secs = pos.as_secs_f64();
    let mut current = String::new();
    let mut next = String::new();
    let mut found_next = false;
    for line in lines {
        let t = line.start_ms as f64 / 1000.0;
        if t <= secs {
            if !line.text.trim().is_empty() {
                current = line.text.clone();
                found_next = false;
            }
        } else if !found_next && !line.text.trim().is_empty() {
            next = line.text.clone();
            found_next = true;
        }
    }
    (current, next)
}

pub fn format_lyrics_array(lines: &[LyricLine]) -> String {
    if lines.is_empty() {
        return "[]".into();
    }
    let mut r = String::from("[");
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            r.push(',');
        }
        let secs = line.start_ms as f64 / 1000.0;
        r.push_str(&format!("[{},{}]", secs, json_escape(&line.text)));
    }
    r.push(']');
    r
}

pub fn json_escape(s: &str) -> String {
    let mut r = String::with_capacity(s.len() + 2);
    r.push('"');
    for c in s.chars() {
        match c {
            '"' => r.push_str("\\\""),
            '\\' => r.push_str("\\\\"),
            '\n' => r.push_str("\\n"),
            '\r' => r.push_str("\\r"),
            '\t' => r.push_str("\\t"),
            c => r.push(c),
        }
    }
    r.push('"');
    r
}
