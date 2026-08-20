#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CavaChannels {
    Stereo,
    Mono,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CavaConfig {
    pub framerate_hz: u32,
    pub bars: usize,
    #[allow(dead_code)] // 仅 Linux cava 子进程实现读取
    pub channels: CavaChannels,
    #[allow(dead_code)] // 仅 Linux cava 子进程实现读取
    pub reverse: bool,
}

#[cfg(not(windows))]
mod impl_linux {
    //! Linux/其他平台：cava 子进程 + ASCII 泵（原始实现）。

    use super::{CavaChannels, CavaConfig};
    use anyhow::{Context, Result};
    use std::fs;
    use std::io::{BufRead, BufReader};
    use std::path::PathBuf;
    use std::process::{Child, Command, Stdio};
    use std::sync::OnceLock;
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{SystemTime, UNIX_EPOCH};

    pub struct CavaRunner {
        left: Arc<Mutex<Vec<f32>>>,
        right: Arc<Mutex<Vec<f32>>>,
        channels: CavaChannels,
        child: Child,
        _reader: thread::JoinHandle<()>,
        cfg_path: String,
    }

    pub fn is_available() -> bool {
        static AVAILABLE: OnceLock<bool> = OnceLock::new();
        *AVAILABLE.get_or_init(|| find_cava_executable().is_some())
    }

    impl CavaRunner {
        pub fn start(cfg: CavaConfig) -> Result<Self> {
            // Minimal config we generate ourselves (do not copy upstream example config).
            // Uses raw ascii output to stdout.
            // We request stereo; depending on cava version/backend, it may emit:
            // - 2 lines per frame (one per channel, each 64 values), OR
            // - 1 line per frame containing 128 values.
            let framerate_hz = cfg.framerate_hz.clamp(10, 120);
            let bars = cfg.bars.clamp(8, 96);
            let channels = cfg.channels;
            let channels_str = match channels {
                CavaChannels::Stereo => "stereo",
                CavaChannels::Mono => "mono",
            };
            let reverse = if cfg.reverse { 1 } else { 0 };
            let cfg = format!(
                "[general]\nframerate = {fr}\nbars = {bars}\nreverse = {reverse}\n\n[input]\n# Leave method/source unset: cava will pick the best supported backend (pipewire/pulse/etc).\n\n[output]\nmethod = raw\nchannels = {channels}\nraw_target = /dev/stdout\ndata_format = ascii\nascii_max_range = 1000\nbar_delimiter = 59\nframe_delimiter = 10\n",
                fr = framerate_hz,
                bars = bars,
                reverse = reverse,
                channels = channels_str
            );

            let cfg_path = temp_cfg_path();
            fs::write(&cfg_path, cfg).with_context(|| format!("write cava config: {cfg_path}"))?;

            let cava_exe = resolve_cava_executable()?;
            let mut child = Command::new(&cava_exe)
                .arg("-p")
                .arg(&cfg_path)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .with_context(|| format!("spawn cava: {}", cava_exe.display()))?;

            let stdout = child
                .stdout
                .take()
                .context("failed to capture cava stdout")?;

            let left: Arc<Mutex<Vec<f32>>> = Arc::new(Mutex::new(vec![0.0; bars]));
            let right: Arc<Mutex<Vec<f32>>> = Arc::new(Mutex::new(vec![0.0; bars]));
            let left_cloned = Arc::clone(&left);
            let right_cloned = Arc::clone(&right);

            let reader = thread::spawn(move || {
                let mut br = BufReader::new(stdout);
                let mut line = String::new();
                let mut next_is_left = true;
                loop {
                    line.clear();
                    match br.read_line(&mut line) {
                        Ok(0) => break, // EOF
                        Ok(_) => {
                            let frames = parse_frames_ascii(&line, bars);
                            match channels {
                                CavaChannels::Mono => {
                                    if let Some(frame) = frames.first() {
                                        let mut g = left_cloned.lock().unwrap();
                                        *g = frame.clone();
                                        let mut r = right_cloned.lock().unwrap();
                                        *r = frame.clone();
                                    }
                                }
                                CavaChannels::Stereo => match frames.len() {
                                    1 => {
                                        let frame = frames[0].clone();
                                        if next_is_left {
                                            let mut g = left_cloned.lock().unwrap();
                                            *g = frame;
                                        } else {
                                            let mut g = right_cloned.lock().unwrap();
                                            *g = frame;
                                        }
                                        next_is_left = !next_is_left;
                                    }
                                    2 => {
                                        {
                                            let mut g = left_cloned.lock().unwrap();
                                            *g = frames[0].clone();
                                        }
                                        {
                                            let mut g = right_cloned.lock().unwrap();
                                            *g = frames[1].clone();
                                        }
                                        next_is_left = true;
                                    }
                                    _ => {}
                                },
                            }
                        }
                        Err(_) => break,
                    }
                }
            });

            Ok(Self {
                left,
                right,
                channels,
                child,
                _reader: reader,
                cfg_path,
            })
        }

        pub fn latest_bars(&self) -> Vec<f32> {
            let l = self.left.lock().unwrap().clone();
            let r = self.right.lock().unwrap().clone();
            if self.channels == CavaChannels::Mono {
                return l;
            }
            let mut out = vec![0.0f32; l.len()];
            for i in 0..l.len().min(r.len()) {
                out[i] = ((l[i] + r[i]) * 0.5).clamp(0.0, 1.0);
            }
            out
        }
    }

    fn find_cava_executable() -> Option<PathBuf> {
        // Resolution order:
        // 1) env var override
        // 2) bundled next to our executable or in ./third_party/cava/
        // 3) PATH fallback
        if let Some(p) = std::env::var_os("TMPLAYER_CAVA") {
            let p = PathBuf::from(p);
            if p.is_file() {
                return Some(p);
            }
        }

        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Ok(exe) = std::env::current_exe() {
            if let Some(exe_dir) = exe.parent() {
                candidates.push(exe_dir.join("cava"));
                candidates.push(exe_dir.join("third_party").join("cava").join("cava"));
            }
        }

        if let Ok(cwd) = std::env::current_dir() {
            candidates.push(cwd.join("third_party").join("cava").join("cava"));
        }

        for p in candidates {
            if p.is_file() {
                return Some(p);
            }
        }

        if which_in_path("cava").is_some() {
            return Some(PathBuf::from("cava"));
        }

        None
    }

    fn resolve_cava_executable() -> Result<PathBuf> {
        if let Some(p) = find_cava_executable() {
            return Ok(p);
        }

        Err(anyhow::anyhow!("cava not found"))
    }

    fn which_in_path(bin: &str) -> Option<PathBuf> {
        let paths = std::env::var_os("PATH")?;
        for p in std::env::split_paths(&paths) {
            let cand = p.join(bin);
            if cand.is_file() {
                return Some(cand);
            }
        }
        None
    }

    impl Drop for CavaRunner {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            let _ = fs::remove_file(&self.cfg_path);
        }
    }

    fn parse_frames_ascii(s: &str, bars: usize) -> Vec<Vec<f32>> {
        // ascii_max_range=1000, bar_delimiter=';'
        // Can be N values (one channel) or 2N values (two channels) on a single line.
        let mut vals: Vec<f32> = Vec::new();
        for part in s.split([';', '\n', '\r', ' ', '\t']) {
            if part.is_empty() {
                continue;
            }
            if let Ok(v) = part.parse::<u32>() {
                vals.push((v as f32 / 1000.0).clamp(0.0, 1.0));
            }
        }

        if bars == 0 {
            return Vec::new();
        }

        let mut out: Vec<Vec<f32>> = Vec::new();
        let mut idx = 0usize;
        while idx + bars <= vals.len() {
            let mut frame = vec![0.0f32; bars];
            for i in 0..bars {
                frame[i] = vals[idx + i];
            }
            out.push(frame);
            idx += bars;
        }

        out
    }

    fn temp_cfg_path() -> String {
        let pid = std::process::id();
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        std::env::temp_dir()
            .join(format!("tmplayer-cava-{pid}-{ts}.conf"))
            .to_string_lossy()
            .into_owned()
    }
}

#[cfg(windows)]
mod impl_windows {
    //! Windows：WASAPI loopback 直采 + rustfft 计算频谱条。
    //! 与 Linux cava 子进程实现保持相同 API（`CavaRunner`/`is_available`），
    //! 输出 0..1 的条幅值，供宿主 `tick_main_cava` 与全屏页渲染。

    use super::CavaConfig;
    use anyhow::Result;
    use rustfft::num_complex::Complex;
    use rustfft::FftPlanner;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{Duration, Instant};

    /// FFT 窗口采样数（48kHz 下约 85ms；4096 使 40–200Hz 区间每带 0–1 个 bin 的粗糙度减半）。
    const FFT_SIZE: usize = 4096;
    const TARGET_RATE: u32 = crate::audio::loopback::TARGET_SAMPLE_RATE;
    /// 频带下限（log 分带的低频端）。
    const F_MIN: f32 = 40.0;
    /// cava 式频带 EQ 的高频翘频指数（`cut_off_freq[b]^EQ_FREQ_EXP`）。
    ///
    /// cava 原型取 0.85 但其 |X| 是 fftw×int16 的 ~2^28 量级，0.85 是为那个数值域调的；
    /// 我们走 f32 直接幅值，0.85 会把高频带推到远超其他带 → 整片超 1.0 被钳成平顶。
    /// 降到 0.45 让高频回落，恢复带间起伏（「拉满」与「太陡」均由它引起）。
    /// 0.45→0.55：略抬低频/压高频，分开两端让它们看得见（与 SPECTRUM_GAMMA 解耦）。
    const EQ_FREQ_EXP: f32 = 0.55;
    /// cava AGC（autosens）参数：`framerate_mod = AGC_FRAMERATE_REF / 实测fps`。
    const AGC_FRAMERATE_REF: f32 = 66.0;
    /// AGC 首帧爬升系数（sens_init 期间每帧 `*(1+0.02*mod)`）。
    const AGC_ATTACK_INIT: f32 = 0.02;
    /// AGC 稳态爬升系数（每帧 `*(1+0.002*mod)`）。
    const AGC_ATTACK_STEADY: f32 = 0.002;
    /// AGC 超冲回退系数（超 AGC_PEAK_TARGET 时每帧 `*(1-0.005*mod)`）。
    const AGC_RELEASE: f32 = 0.005;
    /// AGC 增益钳制范围（防失控）。
    const AGC_SENS_MIN: f32 = 0.001;
    const AGC_SENS_MAX: f32 = 64.0;
    /// AGC 目标工作点：最高带超过该值即判定 overshoot 回退 sens。
    /// 从 1.0 下移到 0.9，让最高带停在 ~0.85–0.9，给两端留动态余量（拉开视觉坡度）。
    const AGC_PEAK_TARGET: f32 = 0.9;
    /// 窗口弱信号判定阈值（低于则视为静音，暂停 AGC 爬升）。
    const SILENCE_PEAK: f32 = 1e-5;
    /// 顶部软限幅拐点与压缩斜率：超过拐点后增量打折，趋近 1.0 变圆滑，
    /// 避免一堆带同时被硬钳成平顶「拉满」；AGC 超冲判定仍基于 AGC_PEAK_TARGET。
    const PEAK_KNEE: f32 = 0.85;
    const PEAK_KNEE_COMPRESS: f32 = 0.3;
    /// 带值时域平滑（快起缓落）：上升每帧向新值收敛 SMOOTH_ATTACK，
    /// 回落不得低于前值 ×(1-SMOOTH_DECAY)——压掉 band 逐帧 0.3↔1.0 级振荡。
    const SMOOTH_ATTACK: f32 = 0.6;
    const SMOOTH_DECAY: f32 = 0.12;
    /// 谱幅值压缩指数（AGC 前对每带 `v^SPECTRUM_GAMMA`）：<1 拉近强-弱带差距，
    /// 压缩中频密集区对两端（bass/treble）的淹没。0.55 ≈ sqrt 档，0.4–0.7 可调。
    const SPECTRUM_GAMMA: f32 = 0.55;
    /// 有信号时每带输出下限（AGC/平滑之后）：防 40Hz/22kHz 等弱势端贴零，
    /// 看得见两端而不是直接消失。静音帧不生效（保持全零）。
    const SMOOTH_FLOOR: f32 = 0.02;

    pub fn is_available() -> bool {
        crate::audio::loopback::supported()
    }

    pub struct CavaRunner {
        frame: Arc<Mutex<Vec<f32>>>,
        stop: Arc<AtomicBool>,
        join: Option<thread::JoinHandle<()>>,
    }

    impl CavaRunner {
        pub fn start(cfg: CavaConfig) -> Result<Self> {
            let framerate_hz = cfg.framerate_hz.clamp(10, 120) as usize;
            let bars = cfg.bars.clamp(8, 96);
            let mut stream = crate::audio::loopback::LoopbackStream::start()?;
            let frame = Arc::new(Mutex::new(vec![0.0; bars]));
            let frame2 = Arc::clone(&frame);
            let stop = Arc::new(AtomicBool::new(false));
            let stop2 = Arc::clone(&stop);
            let join = thread::Builder::new()
                .name("cava-fft".into())
                .spawn(move || fft_loop(&mut stream, &frame2, &stop2, bars, framerate_hz))
                .map_err(|e| anyhow::anyhow!("spawn fft thread: {e}"))?;
            Ok(Self {
                frame,
                stop,
                join: Some(join),
            })
        }

        pub fn latest_bars(&self) -> Vec<f32> {
            self.frame.lock().unwrap().clone()
        }
    }

    impl Drop for CavaRunner {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(h) = self.join.take() {
                let _ = h.join();
            }
        }
    }

    fn fft_loop(
        stream: &mut crate::audio::loopback::LoopbackStream,
        frame: &Arc<Mutex<Vec<f32>>>,
        stop: &AtomicBool,
        bars: usize,
        framerate_hz: usize,
    ) {
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(FFT_SIZE);
        let win = hann_window(FFT_SIZE);

        // cava 式频带分划 + EQ：每带 = Σ|X| * fu^0.85 / 带内bin数 / log2(FFT_SIZE)。
        // （fu = 该带 log 上界频率；去掉 cava 的 /2^28，那是 fftw·int16 的标定，
        //  绝对尺度由下方 AGC 决定。）
        let band_map = log_bands(FFT_SIZE, TARGET_RATE, bars);
        let mut band_widths = vec![0usize; bars];
        for &b in band_map.iter().skip(1) {
            band_widths[b] += 1;
        }
        let f_max = TARGET_RATE as f32 / 2.0;
        let log_ratio = (f_max / F_MIN).ln();
        let fft_log2 = (FFT_SIZE as f32).log2();
        let eq: Vec<f32> = (0..bars)
            .map(|b| {
                let fu = F_MIN * ((b as f32 + 1.0) / bars as f32 * log_ratio).exp();
                fu.powf(EQ_FREQ_EXP) / band_widths[b].max(1) as f32 / fft_log2
            })
            .collect();

        // hop 步进：每帧只推进约一帧的采集量，保持重叠滑动窗（与 cava 一致）。
        // 不再每帧等满整窗（48kHz/2048 ≈ 43ms → 有效帧率被拖到 ~23fps）。
        let hop = ((TARGET_RATE as usize) / framerate_hz.max(1)).clamp(FFT_SIZE / 8, FFT_SIZE / 2);
        let mut ring: VecDeque<f32> = VecDeque::with_capacity(FFT_SIZE + hop);
        let mut spec = vec![Complex { re: 0.0, im: 0.0 }; FFT_SIZE];
        let mut bars_out = vec![0.0f32; bars];
        let mut smooth = vec![0.0f32; bars];
        let mut tmp: Vec<f32> = Vec::new();
        let interval = Duration::from_micros(1_000_000 / framerate_hz.max(1) as u64);

        // cava 式慢速 AGC（autosens）：单个全局增益缓慢逼近「峰值条 ≈ 工作点」，
        // 不逐帧除以峰值，保住带间动态与噪底低位。
        let mut sens = 1.0f32;
        let mut sens_init = true;
        // AGC 帧率口径：本循环按 interval 定帧输出（rate = framerate_hz），
        // 不能拿纯计算耗时当 fps（日志证实会量到 ~2000fps，把 framerate_mod 钉死在
        // 下限、AGC 爬升/回退慢 ~20 倍 → 中音死贴顶）。cava 的 `66/实测fps` 在此退化为 `66/framerate_hz`。
        let framerate_mod = AGC_FRAMERATE_REF / framerate_hz.max(1) as f32;

        // 诊断（TMPLAYER_SPECTRUM_DEBUG=1）。
        let debug = std::env::var_os("TMPLAYER_SPECTRUM_DEBUG").is_some_and(|v| v == "1");
        let mut last_log = Instant::now();
        let mut underfill = 0u64;

        while !stop.load(Ordering::Relaxed) {
            let tick = Instant::now();
            tmp.clear();
            let got = stream.read_mono_48k(&mut tmp, hop);
            if got < hop {
                underfill += 1;
            }
            ring.extend(tmp.drain(..));
            // 滑动窗口：只保留最近 FFT_SIZE 个采样。
            while ring.len() > FFT_SIZE {
                ring.pop_front();
            }
            if ring.len() < FFT_SIZE {
                // 起步期：窗口未满，暂不产帧（保持帧节律）。
                let elapsed = tick.elapsed();
                if elapsed < interval {
                    thread::sleep(interval - elapsed);
                }
                continue;
            }

            // 窗口 = 最近 FFT_SIZE 采样 × Hann。
            let mut peak = 0.0f32;
            for i in 0..FFT_SIZE {
                let s = ring[i];
                peak = peak.max(s.abs());
                spec[i] = Complex {
                    re: s * win[i],
                    im: 0.0,
                };
            }
            fft.process(&mut spec);

            // 每带幅值求和 × cava EQ。
            for v in bars_out.iter_mut() {
                *v = 0.0;
            }
            for k in 1..(FFT_SIZE / 2 + 1) {
                let v = spec[k];
                let mag = (v.re * v.re + v.im * v.im).sqrt();
                bars_out[band_map[k]] += mag;
            }
            for (v, &e) in bars_out.iter_mut().zip(eq.iter()) {
                *v *= e;
            }

            // 幅值压缩（gamma）压动态范围：日志证实带 20/40（240Hz–1kHz 密集区）能量
            // 是 5kHz 的 ~30 倍、40Hz 的 ~20 倍——AGC 被它们拖低后其余带全沉底，
            // 而那两条带又次次重新顶工作点 → 「悬崖+死贴满」。powf<1 拉近大-小素差，
            // 让两端可见；<1 的值会抬起（加噪袋由 tunable 兜底）。
            for v in bars_out.iter_mut() {
                *v = v.powf(SPECTRUM_GAMMA);
            }

            // 相邻带重叠平滑（消空列/抖动，5-tap 压平带间尖刺，边缘镜像延展）。
            for b in 0..bars {
                let i0 = b.saturating_sub(2);
                let i1 = b.saturating_sub(1);
                let i3 = (b + 1).min(bars - 1);
                let i4 = (b + 2).min(bars - 1);
                bars_out[b] = 0.08 * bars_out[i0]
                    + 0.2 * bars_out[i1]
                    + 0.44 * bars_out[b]
                    + 0.2 * bars_out[i3]
                    + 0.08 * bars_out[i4];
            }

            // AGC：乘全局增益；原始值超过工作点（0.9）的带回抓 overshoot 驱动 sens 回退，
            // 让最高带停在 ~0.85–0.9，给两端留动态余量；顶部过拐点后走软限幅压缩。
            let mut overshoot = false;
            for v in bars_out.iter_mut() {
                *v *= sens;
                if *v > AGC_PEAK_TARGET {
                    overshoot = true;
                }
                if *v > PEAK_KNEE {
                    *v = PEAK_KNEE + (*v - PEAK_KNEE) * PEAK_KNEE_COMPRESS;
                }
                *v = (*v).min(1.0);
            }

            // 时域平滑：快起缓落，压逐帧带值振荡（band 0.3↔1.0 那种）。
            for b in 0..bars {
                let prev = smooth[b];
                let mut v = bars_out[b];
                if v >= prev {
                    v = prev + (v - prev) * SMOOTH_ATTACK;
                } else {
                    v = v.max(prev * (1.0 - SMOOTH_DECAY));
                }
                smooth[b] = v;
                bars_out[b] = v;
            }

            // 有信号时给每带设下限，让弱势端（40Hz/5kHz/22kHz）不贴零。
            if peak > SILENCE_PEAK {
                for v in bars_out.iter_mut() {
                    *v = (*v).max(SMOOTH_FLOOR);
                }
            }

            if overshoot {
                sens *= 1.0 - AGC_RELEASE * framerate_mod;
                sens_init = false;
            } else if peak > SILENCE_PEAK {
                sens *= 1.0 + AGC_ATTACK_STEADY * framerate_mod;
                if sens_init {
                    sens *= 1.0 + AGC_ATTACK_INIT * framerate_mod;
                }
            }
            sens = sens.clamp(AGC_SENS_MIN, AGC_SENS_MAX);

            {
                let mut g = frame.lock().unwrap();
                *g = bars_out.clone();
            }

            if debug && last_log.elapsed() >= Duration::from_millis(500) {
                let fmt_note = crate::audio::loopback::format_note().unwrap_or("?");
                let prof = if bars <= 10 {
                    (0..bars)
                        .map(|b| format!("[{b}:{:.3}]", bars_out[b]))
                        .collect::<String>()
                } else {
                    let pts = [
                        (0, bars_out[0]),
                        (bars / 4, bars_out[bars / 4]),
                        (bars / 2, bars_out[bars / 2]),
                        (bars * 3 / 4, bars_out[bars * 3 / 4]),
                        (bars - 1, bars_out[bars - 1]),
                    ];
                    pts.iter()
                        .map(|(i, v)| format!("[{i}:{v:.3}]"))
                        .collect::<String>()
                };
                eprintln!(
                    "[SPECTRUM] fmt={fmt_note} mod={framerate_mod:.2} fps={} sens={sens:.4} init={sens_init} \
                     silent={} underfill={underfill} {prof}",
                    framerate_hz,
                    peak <= SILENCE_PEAK
                );
                last_log = Instant::now();
            }

            let elapsed = tick.elapsed();
            if elapsed < interval {
                thread::sleep(interval - elapsed);
            }
        }
    }

    fn hann_window(n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| {
                0.5
                    * (1.0
                        - (2.0 * std::f32::consts::PI * i as f32 / (n as f32 - 1.0)).cos())
            })
            .collect()
    }

    /// 把 FFT bin 映射到 log 分频带（40Hz ~ Nyquist）。
    fn log_bands(fft_size: usize, sample_rate: u32, bars: usize) -> Vec<usize> {
        let n = fft_size / 2 + 1;
        let f_min = F_MIN;
        let f_max = sample_rate as f32 / 2.0;
        let log_min = f_min.ln();
        let log_max = f_max.ln();
        let mut map = vec![0usize; n];
        for (k, band) in map.iter_mut().enumerate() {
            let f = k as f32 * sample_rate as f32 / fft_size as f32;
            let b = if f <= f_min {
                0
            } else {
                let t = ((f.ln() - log_min) / (log_max - log_min)).clamp(0.0, 1.0);
                (t * bars.saturating_sub(1) as f32).round() as usize
            };
            *band = b.min(bars.saturating_sub(1));
        }
        map
    }
}

#[cfg(not(windows))]
pub use impl_linux::{is_available, CavaRunner};
#[cfg(windows)]
pub use impl_windows::{is_available, CavaRunner};