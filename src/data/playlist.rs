use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct PlaylistItem {
    pub path: PathBuf,
    pub title: String,
    pub artist: String,
}

#[derive(Debug, Default, Clone)]
pub struct Playlist {
    pub items: Vec<PlaylistItem>,
    pub selected: usize,
    pub current: Option<usize>,
}

impl Playlist {
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn clamp_selected(&mut self) {
        if self.items.is_empty() {
            self.selected = 0;
        } else if self.selected >= self.items.len() {
            self.selected = self.items.len() - 1;
        }
    }

    pub fn move_up(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
        }
    }

    pub fn move_down(&mut self) {
        if !self.items.is_empty() {
            self.selected = (self.selected + 1).min(self.items.len() - 1);
        }
    }

    pub fn page_up(&mut self, page_size: usize) {
        if page_size == 0 { return; }
        if self.selected >= page_size {
            self.selected -= page_size;
        } else {
            self.selected = 0;
        }
    }

    pub fn page_down(&mut self, page_size: usize) {
        if page_size == 0 || self.items.is_empty() { return; }
        self.selected = (self.selected + page_size).min(self.items.len() - 1);
    }

    pub fn select_first(&mut self) {
        if !self.items.is_empty() {
            self.selected = 0;
        }
    }

    pub fn select_last(&mut self) {
        if !self.items.is_empty() {
            self.selected = self.items.len() - 1;
        }
    }

    pub fn move_selected_item_up(&mut self) -> bool {
        if self.items.len() < 2 || self.selected == 0 {
            return false;
        }
        let s = self.selected;
        self.items.swap(s, s - 1);
        self.selected = s - 1;

        if let Some(cur) = self.current {
            if cur == s {
                self.current = Some(s - 1);
            } else if cur == s - 1 {
                self.current = Some(s);
            }
        }
        true
    }

    pub fn move_selected_item_down(&mut self) -> bool {
        if self.items.len() < 2 {
            return false;
        }
        let s = self.selected;
        if s + 1 >= self.items.len() {
            return false;
        }
        self.items.swap(s, s + 1);
        self.selected = s + 1;

        if let Some(cur) = self.current {
            if cur == s {
                self.current = Some(s + 1);
            } else if cur == s + 1 {
                self.current = Some(s);
            }
        }
        true
    }

    pub fn current_path(&self) -> Option<&PathBuf> {
        self.current
            .and_then(|i| self.items.get(i))
            .map(|it| &it.path)
    }

    pub fn selected_path(&self) -> Option<&PathBuf> {
        self.items.get(self.selected).map(|it| &it.path)
    }

    pub fn set_current_selected(&mut self) {
        if self.items.is_empty() {
            self.current = None;
        } else {
            self.current = Some(self.selected);
        }
    }

    pub fn next_index_sequence(&self) -> Option<usize> {
        let cur = self.current?;
        if self.items.is_empty() {
            None
        } else {
            Some((cur + 1) % self.items.len())
        }
    }

    pub fn next_index_no_wrap(&self) -> Option<usize> {
        let cur = self.current?;
        if self.items.is_empty() {
            return None;
        }
        if cur + 1 >= self.items.len() {
            None
        } else {
            Some(cur + 1)
        }
    }

    pub fn prev_index_sequence(&self) -> Option<usize> {
        let cur = self.current?;
        if self.items.is_empty() {
            None
        } else {
            Some((cur + self.items.len() - 1) % self.items.len())
        }
    }

    pub fn prev_index_no_wrap(&self) -> Option<usize> {
        let cur = self.current?;
        if self.items.is_empty() {
            return None;
        }
        if cur == 0 { None } else { Some(cur - 1) }
    }

}

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

/// Max rendered cover-ASCII entries kept per folder's `.order.toml` cache.
const COVER_ASCII_CACHE_MAX: usize = 64;

#[derive(Debug, Serialize, Deserialize, Default)]
struct OrderFile {
    // Cached rendered cover ASCII, keyed by "<hash>:<width>x<height>".
    // Stored here to speed up subsequent loads without re-decoding/resizing images.
    #[serde(default)]
    cover: HashMap<String, String>,
    // Insertion order of `cover` keys, oldest first; used to evict when the
    // cache exceeds COVER_ASCII_CACHE_MAX.
    #[serde(default)]
    order: Vec<String>,
}

fn cover_key(hash: u64, width: u16, height: u16) -> String {
    format!("{hash}:{width}x{height}")
}

fn evict_cover_ascii_cache(of: &mut OrderFile) {
    while of.cover.len() > COVER_ASCII_CACHE_MAX {
        let oldest = of
            .order
            .first()
            .cloned()
            .or_else(|| of.cover.keys().next().cloned());
        let Some(oldest) = oldest else { break };
        of.cover.remove(&oldest);
        of.order.retain(|k| k != &oldest);
    }
}

pub fn write_cover_ascii_cache(
    folder: &Path,
    hash: u64,
    width: u16,
    height: u16,
    ascii: &str,
) -> Result<bool> {
    // If the file exists but is unreadable/unparseable, avoid clobbering it.
    let p = folder.join(".order.toml");
    let mut of = if p.exists() {
        match read_order_file(folder) {
            Some(v) => v,
            None => return Ok(false),
        }
    } else {
        OrderFile::default()
    };

    let k = cover_key(hash, width, height);
    if let Some(existing) = of.cover.get(&k) {
        if existing == ascii {
            return Ok(false);
        }
    } else {
        of.order.push(k.clone());
    }

    of.cover.insert(k, ascii.to_string());
    evict_cover_ascii_cache(&mut of);
    write_order_file_struct(folder, &of)?;
    Ok(true)
}

fn read_order_file(folder: &Path) -> Option<OrderFile> {
    let p = folder.join(".order.toml");
    let s = std::fs::read_to_string(p).ok()?;
    toml::from_str(&s).ok()
}

fn write_order_file_struct(folder: &Path, of: &OrderFile) -> Result<()> {
    let content = toml::to_string_pretty(of)?;

    let tmp = folder.join(".order.toml.tmp");
    let dst = folder.join(".order.toml");
    std::fs::write(&tmp, content)?;
    // Best-effort atomic replace.
    let _ = std::fs::remove_file(&dst);
    std::fs::rename(&tmp, &dst)?;
    Ok(())
}
