//! Streaming audio reader that downloads while playing.
//!
//! Implements a Read + Seek trait that blocks when data isn't yet downloaded.

use anyhow::{Context, Result, bail};
use reqwest::Client;
use std::fs::{File, OpenOptions};
use std::io::{Error, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use tokio::sync::watch::Sender;
use tokio::task::AbortHandle;
use tokio::time::sleep;

/// Maximum time without receiving any data before a streaming download is
/// considered stalled and fails (unblocks any blocking decode).
const NO_DATA_TIMEOUT: Duration = Duration::from_secs(60);

/// Maximum time to wait for the response headers of a streaming request
/// before it is considered failed. Without this, a Range request whose headers
/// never arrive (stalled proxy/CDN) would hang the restart task forever and
/// silently block all future streaming seeks.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// A read-only view over an in-progress (or completed) streaming download.
/// Shares the download's `StreamingState` so reads block until the requested
/// position is written, but does NOT own the background download: dropping a
/// reader never aborts the downloader, so multiple decoders can seek within
/// the same local file without triggering a new network request.
pub struct StreamingReader {
    /// Shared state between the reader and the downloader
    state: Arc<StreamingState>,
    /// The file being written by the downloader and read from here
    file: File,
    /// Byte offset the download content starts at in the full song
    start_offset: u64,
}

/// Owns the lifecycle of one streaming download (the writer task + the local
/// `.part` file). Kept alive by the `AudioPlayer` for the whole song so seeks
/// can re-decode the local file without re-requesting the source. When dropped
/// it aborts the writer and cleans up the temp file (unless the download
/// completed and was renamed to its cache path).
pub struct StreamingDownload {
    /// Shared state between the downloader and all readers
    state: Arc<StreamingState>,
    /// Temp file path written by the downloader
    tmp_path: PathBuf,
    /// Whether to delete the temp file instead of keeping it as cache
    no_cache: bool,
    /// Byte offset the download was requested from (Range restart)
    start_offset: u64,
    /// Handle to cancel the writer task
    writer: AbortHandle,
}

#[derive(Default)]
pub(crate) struct StreamingState {
    /// How many bytes have been written to the file
    downloaded: AtomicU64,
    /// Total content length (0 if unknown until headers parsed)
    total: AtomicU64,
    /// The actual byte offset the download content starts at (0 when a
    /// requested Range was ignored by the server)
    actual_offset: AtomicU64,
    /// Whether the response headers have been parsed (status/offset/total set).
    /// Needed because chunked responses have no Content-Length, so `total`
    /// alone cannot signal that headers arrived.
    headers_ready: AtomicBool,
    /// Mutex + Condvar for efficient blocking waits
    condvar: Condvar,
    /// Async notification for non-blocking waits
    notify: tokio::sync::Notify,
    /// Mutex to serialize file operations
    file_lock: Mutex<()>,
    /// Whether download has completed or failed
    done: AtomicU64, // 0 = in_progress, 1 = done, 2 = error
    /// Error message if done == 2
    error: Mutex<Option<String>>,
}

impl StreamingState {
    /// Total content length of the download (0 until response headers parsed).
    pub(crate) fn total_bytes(&self) -> u64 {
        self.total.load(Ordering::SeqCst)
    }
}

impl Drop for StreamingDownload {
    fn drop(&mut self) {
        self.writer.abort();

        // Wake any reader blocked waiting for a position: the downloader is
        // gone, so its data will never arrive. (A completed download already
        // set done=1; marking it 2 here is harmless since readers return Ok
        // for positions below `downloaded` regardless of the done state.)
        self.state.done.store(2, Ordering::SeqCst);
        self.state.condvar.notify_all();
        self.state.notify.notify_waiters();

        let done = self.state.done.load(Ordering::SeqCst);
        if done != 1 {
            // Download incomplete: clean up temp file
            let _ = std::fs::remove_file(&self.tmp_path);
        } else if self.no_cache {
            // Download complete but no-cache mode: delete temp file
            let _ = std::fs::remove_file(&self.tmp_path);
        }
    }
}

impl StreamingDownload {
    /// Create a new streaming download, starting the background writer.
    /// When `cache_path` is `None`, the downloaded file is deleted after streaming.
    /// `unique_tmp` writes to a random temp file even when caching, then renames
    /// to `cache_path` on completion — used by seek restarts so an in-progress
    /// stream's `.part` file is never truncated under it. `start_offset` requests
    /// the download to resume from this byte offset via a `Range` header.
    pub async fn start(
        http: &reqwest::Client,
        url: &str,
        cache_path: Option<PathBuf>,
        unique_tmp: bool,
        cookie: Option<&str>,
        progress_tx: Sender<(u64, u64)>,
        start_offset: u64,
    ) -> Result<Self> {
        let state = Arc::new(StreamingState::default());
        let no_cache = cache_path.is_none();

        // Always create temp file (needed for Read/Seek during streaming)
        let cache_dir = cache_path
            .as_ref()
            .and_then(|p| p.parent())
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| std::env::temp_dir());

        std::fs::create_dir_all(&cache_dir).context("create streaming cache dir")?;

        let tmp_path = if unique_tmp || cache_path.is_none() {
            // Use a random temp path when not caching or to avoid clobbering a
            // file an active stream is still reading/writing.
            cache_dir.join(format!("stream_{}.part", uuid_simple()))
        } else if let Some(ref cp) = cache_path {
            cp.with_extension("part")
        } else {
            cache_dir.join(format!("stream_{}.part", uuid_simple()))
        };

        // Pre-create the file so readers can open it immediately.
        OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&tmp_path)
            .context("create streaming temp file")?;

        // Start background download
        let download = download_streaming(
            http.clone(),
            url.to_string(),
            tmp_path.clone(),
            cache_path,
            state.clone(),
            cookie.map(|s| s.to_string()),
            progress_tx,
            start_offset,
        );

        let state_clone = state.clone();
        let hnd = tokio::spawn(async move {
            if let Err(e) = download.await {
                let mut err = state.error.lock().unwrap();
                *err = Some(e.to_string());
                state.done.store(2, Ordering::SeqCst);
                state.condvar.notify_all();
                state.notify.notify_waiters();
            }
        });

        Ok(Self {
            state: state_clone,
            tmp_path,
            no_cache,
            start_offset,
            writer: hnd.abort_handle(),
        })
    }

    /// Opens a read-only view over this download without starting a new one.
    /// Multiple readers may exist concurrently; they all block (via the shared
    /// state) until the downloader writes the requested bytes.
    pub fn reader(&self) -> Result<StreamingReader> {
        StreamingReader::open(self.state.clone(), self.tmp_path.clone(), self.start_offset)
    }

    /// Whether a seek can be served locally from this download: it must be an
    /// in-progress full-body download (content starts at byte 0), so a new
    /// decoder can read the local `.part` file and block only until the target
    /// bytes are written — no new network request.
    pub fn can_local_seek(&self) -> bool {
        self.state.done.load(Ordering::SeqCst) == 0
            && self.state.actual_offset.load(Ordering::SeqCst) == 0
    }

    /// The local file currently being written (`.part`, or `.audio` once the
    /// download completed and was renamed).
    pub fn local_path(&self) -> &std::path::Path {
        &self.tmp_path
    }

    /// Shared download state (downloaded/total/done).
    pub fn state(&self) -> &Arc<StreamingState> {
        &self.state
    }

    /// 等待整首下载完成（成功 `done==1` 或失败 `done==2`）。下载器自身带
    /// 请求/无数据超时，保证 `done` 终会置位，故此等待不会无限挂起。
    pub async fn wait_for_completion(&self) -> Result<()> {
        loop {
            if self.state.done.load(Ordering::SeqCst) != 0 {
                break;
            }
            self.state.notify.notified().await;
        }
        if self.state.done.load(Ordering::SeqCst) == 2 {
            bail!("download failed before completion");
        }
        Ok(())
    }
}

impl StreamingReader {
    /// Opens a read-only view over an existing streaming download (shared
    /// state + local temp file), without starting a new download. Used by
    /// local buffer seeks: the decoder reads the same file the downloader is
    /// still writing, blocking until the requested bytes arrive.
    pub fn open(
        state: Arc<StreamingState>,
        tmp_path: PathBuf,
        start_offset: u64,
    ) -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .open(&tmp_path)
            .with_context(|| format!("open streaming temp file failed: {}", tmp_path.display()))?;
        Ok(Self {
            state,
            file,
            start_offset,
        })
    }

    /// The actual byte offset the downloaded content starts at.
    /// Equals the requested `start_offset` when the server honored the Range
    /// request (206), or 0 when it returned the full body (200).
    pub fn actual_start_offset(&self) -> u64 {
        self.state.actual_offset.load(Ordering::SeqCst)
    }

    pub fn requested_start_offset(&self) -> u64 {
        self.start_offset
    }

    /// Async wait until the response headers have been parsed (offset/total
    /// known) or the download finished/failed. Used before relying on
    /// `actual_start_offset`. Returns quickly even for chunked responses that
    /// carry no Content-Length.
    pub async fn wait_for_headers(&self, timeout: Duration) {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let ready = self.state.headers_ready.load(Ordering::SeqCst);
            let done = self.state.done.load(Ordering::SeqCst);
            if ready || done != 0 || tokio::time::Instant::now() >= deadline {
                return;
            }
            self.state.notify.notified().await;
        }
    }

    /// Wait efficiently until position is available or download completes/fails.
    fn wait_for_position(&self, pos: u64) -> std::io::Result<()> {
        let mut file_lock = self.state.file_lock.lock().unwrap();

        loop {
            let downloaded = self.state.downloaded.load(Ordering::SeqCst);
            let done = self.state.done.load(Ordering::SeqCst);

            if done == 1 && pos >= downloaded {
                return Ok(());
            }
            if done == 2 {
                let err = self.state.error.lock().unwrap();
                if let Some(msg) = err.as_ref() {
                    return Err(Error::new(ErrorKind::Other, msg.clone()));
                }
                return Err(Error::new(ErrorKind::Other, "download failed"));
            }
            if pos < downloaded {
                return Ok(());
            }

            file_lock = self
                .state
                .condvar
                .wait_timeout(file_lock, Duration::from_secs(1))
                .unwrap()
                .0;
        }
    }
}

/// Generate a simple unique ID without external dependencies.
fn uuid_simple() -> u64 {
    use std::sync::atomic::AtomicU64;
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64;
    ts ^ COUNTER.fetch_add(1, Ordering::Relaxed)
}

impl Read for StreamingReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let pos = {
            let _guard = self.state.file_lock.lock().unwrap();
            self.file.stream_position()?
        };

        self.wait_for_position(pos)?;

        let _guard = self.state.file_lock.lock().unwrap();
        self.file.read(buf)
    }
}

impl Seek for StreamingReader {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        let new_pos = match pos {
            SeekFrom::Start(p) => p,
            SeekFrom::End(p) => {
                let total = self.state.total.load(Ordering::SeqCst);
                total.wrapping_add_signed(p)
            }
            SeekFrom::Current(p) => {
                let _guard = self.state.file_lock.lock().unwrap();
                let current = self.file.stream_position()?;
                current.wrapping_add_signed(p)
            }
        };

        // For End seeks (duration queries), skip the wait - just return total immediately
        if !matches!(pos, SeekFrom::End(_)) {
            loop {
                let downloaded = self.state.downloaded.load(Ordering::SeqCst);
                let done = self.state.done.load(Ordering::SeqCst);

                if done == 1 {
                    break;
                }
                if done == 2 {
                    return Err(Error::new(ErrorKind::Other, "download failed"));
                }
                if new_pos <= downloaded {
                    break;
                }

                let mut file_lock = self.state.file_lock.lock().unwrap();
                file_lock = self
                    .state
                    .condvar
                    .wait_timeout(file_lock, Duration::from_secs(1))
                    .unwrap()
                    .0;
            }
        }

        let _guard = self.state.file_lock.lock().unwrap();
        self.file.seek(SeekFrom::Start(new_pos))
    }
}

async fn download_streaming(
    http: Client,
    url: String,
    tmp_path: PathBuf,
    cache_path: Option<PathBuf>,
    state: Arc<StreamingState>,
    cookie: Option<String>,
    progress_tx: Sender<(u64, u64)>,
    start_offset: u64,
) -> Result<()> {
    let mut request = http.get(url);
    if let Some(cookie) = cookie {
        request = request.header("Cookie", cookie);
    }
    if start_offset > 0 {
        request = request.header(reqwest::header::RANGE, format!("bytes={start_offset}-"));
    }
    let response = match tokio::time::timeout(REQUEST_TIMEOUT, request.send()).await {
        Ok(res) => res.context("send streaming request")?,
        Err(_) => bail!("send streaming request timed out after {:?}", REQUEST_TIMEOUT),
    };

    // Detect whether the server honored the Range request.
    // 206 → content starts at start_offset; 200 → full body from byte 0.
    let range_honored =
        start_offset > 0 && response.status() == reqwest::StatusCode::PARTIAL_CONTENT;
    state
        .actual_offset
        .store(if range_honored { start_offset } else { 0 }, Ordering::SeqCst);

    let total = response.content_length().unwrap_or(0);
    state.total.store(total, Ordering::SeqCst);
    state.headers_ready.store(true, Ordering::SeqCst);
    state.notify.notify_waiters();

    eprintln!(
        "[STREAM-SEEK] download: status={} content_length={} start_offset={} range_honored={}",
        response.status(),
        total,
        start_offset,
        range_honored,
    );

    let mut response = response
        .error_for_status()
        .context("streaming response status")?;

    let mut file = {
        let _guard = state.file_lock.lock().unwrap();
        OpenOptions::new()
            .write(true)
            .append(true)
            .open(&tmp_path)
            .context("open streaming temp file for write")?
    };

    let mut downloaded: u64 = 0;

    loop {
        let chunk = match tokio::time::timeout(
            NO_DATA_TIMEOUT,
            response.chunk(),
        )
        .await
        {
            Ok(Ok(Some(chunk))) => chunk,
            Ok(Ok(None)) => break,
            Ok(Err(e)) if e.is_timeout() || e.is_connect() => {
                sleep(Duration::from_millis(10)).await;
                continue;
            }
            Ok(Err(e)) => bail!("download chunk error: {}", e),
            Err(_) => bail!("download stalled: no data received within {:?}", NO_DATA_TIMEOUT),
        };

        if chunk.is_empty() {
            break;
        }

        {
            let _guard = state.file_lock.lock().unwrap();
            file.write_all(&chunk).context("write streaming chunk")?;
            file.flush().context("flush streaming chunk")?;
        }

        downloaded = downloaded.wrapping_add(chunk.len() as u64);
        state.downloaded.store(downloaded, Ordering::SeqCst);
        let _ = progress_tx.send((downloaded, state.total.load(Ordering::SeqCst)));
        state.condvar.notify_all();
        state.notify.notify_waiters();
    }

    // Rename to final cache path, or delete if no-cache mode
    if let Some(cp) = &cache_path {
        let _guard = state.file_lock.lock().unwrap();
        drop(file);
        std::fs::rename(&tmp_path, cp).context("rename streaming temp file")?;
    }
    // When cache_path is None, the temp file is deleted in StreamingReader::drop

    state.done.store(1, Ordering::SeqCst);
    state.condvar.notify_all();
    state.notify.notify_waiters();

    Ok(())
}
