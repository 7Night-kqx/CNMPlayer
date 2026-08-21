use anyhow::{Context, Result};
use ab_glyph::{Font, FontArc, PxScale, ScaleFont};
use fftw::array::AlignedVec;
use fftw::plan::*;
use fftw::types::*;
use image::{Rgb, RgbImage};
use rayon::prelude::*;
use std::cell::UnsafeCell;
use std::f32::consts::PI;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

const SPEC_W: u32 = 1600;
const LPAD: u32 = 60;
const RPAD: u32 = 90;
const TPAD: u32 = 80;
const BPAD: u32 = 40;
const GAP: i32 = 10;
const RULER_W: u32 = 10;
const SMALL_FONT_SIZE: f32 = 16.0;
const NORMAL_FONT_SIZE: f32 = 18.0;
const LARGE_FONT_SIZE: f32 = 20.0;
const TICK_LEN: f32 = 6.0;
const MIN_LABEL_SPACING: f32 = 3.0;

const FFT_BITS: u32 = 11;
const FFT_SIZE: usize = 1 << FFT_BITS;
const URANGE: f32 = 0.0;
const LRANGE: f32 = -120.0;

struct SharedFftPlan(UnsafeCell<R2CPlan32>);

unsafe impl Sync for SharedFftPlan {}

impl SharedFftPlan {
    fn r2c(&self, buf: &mut AlignedVec<f32>, out: &mut AlignedVec<c32>) {
        unsafe { (*self.0.get()).r2c(buf, out).unwrap() };
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowFunction {
    Hann,
    Hamming,
    BlackmanHarris,
}

impl Default for WindowFunction {
    fn default() -> Self {
        Self::Hann
    }
}

impl WindowFunction {
    pub fn next(self) -> Self {
        match self {
            Self::Hann => Self::Hamming,
            Self::Hamming => Self::BlackmanHarris,
            Self::BlackmanHarris => Self::Hann,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Hann => "Hann",
            Self::Hamming => "Hamming",
            Self::BlackmanHarris => "Blackman-Harris",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s.to_lowercase().as_str() {
            "hamming" => Self::Hamming,
            "blackmanharris" | "blackman_harris" | "blackman-harris" => Self::BlackmanHarris,
            _ => Self::Hann,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hann => "hann",
            Self::Hamming => "hamming",
            Self::BlackmanHarris => "blackmanharris",
        }
    }

    fn apply(self, sample: f32, i: usize, n: usize) -> f32 {
        let nf = n as f32 - 1.0;
        let w = match self {
            Self::Hann => 0.5 * (1.0 - (2.0 * PI * i as f32 / nf).cos()),
            Self::Hamming => 0.53836 - 0.46164 * (2.0 * PI * i as f32 / nf).cos(),
            Self::BlackmanHarris => {
                let t = i as f32 / nf;
                0.35875 - 0.48829 * (2.0 * PI * t).cos() + 0.14128 * (4.0 * PI * t).cos()
                    - 0.01168 * (6.0 * PI * t).cos()
            }
        };
        sample * w
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Palette {
    Spectrum,
    Sox,
    Mono,
}

impl Default for Palette {
    fn default() -> Self {
        Self::Sox
    }
}

impl Palette {
    pub fn next(self) -> Self {
        match self {
            Self::Spectrum => Self::Sox,
            Self::Sox => Self::Mono,
            Self::Mono => Self::Spectrum,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Spectrum => "Spectrum",
            Self::Sox => "SoX",
            Self::Mono => "Mono",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s.to_lowercase().as_str() {
            "spectrum" => Self::Spectrum,
            "mono" => Self::Mono,
            _ => Self::Sox,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Spectrum => "spectrum",
            Self::Sox => "sox",
            Self::Mono => "mono",
        }
    }

    fn color_at(self, t: f32) -> Rgb<u8> {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::Spectrum => spek_spectrum(t),
            Self::Sox => sox_palette(t),
            Self::Mono => mono_color(t),
        }
    }
}

fn spek_spectrum(level: f32) -> Rgb<u8> {
    let level = (level as f64 * 0.6625).clamp(0.0, 0.6625);
    let mut r = 0.0f64;
    let mut g = 0.0f64;
    let mut b = 0.0f64;

    if level >= 0.0 && level < 0.15 {
        r = (0.15 - level) / (0.15 + 0.075);
        b = 1.0;
    } else if level >= 0.15 && level < 0.275 {
        g = (level - 0.15) / (0.275 - 0.15);
        b = 1.0;
    } else if level >= 0.275 && level < 0.325 {
        g = 1.0;
        b = (0.325 - level) / (0.325 - 0.275);
    } else if level >= 0.325 && level < 0.5 {
        r = (level - 0.325) / (0.5 - 0.325);
        g = 1.0;
    } else if level >= 0.5 && level < 0.6625 {
        r = 1.0;
        g = (0.6625 - level) / (0.6625 - 0.5);
    } else if level >= 0.6625 {
        r = 1.0;
    }

    let level_unscaled = level / 0.6625;
    let cf = if level_unscaled >= 0.0 && level_unscaled < 0.1 {
        level_unscaled / 0.1
    } else {
        1.0
    };
    let cf = cf * 255.0;

    Rgb([
        (r * cf + 0.5) as u8,
        (g * cf + 0.5) as u8,
        (b * cf + 0.5) as u8,
    ])
}

fn sox_palette(level: f32) -> Rgb<u8> {
    let l = level as f64;

    let r = if l < 0.13 {
        0.0
    } else if l < 0.73 {
        ((l - 0.13) / 0.60 * std::f64::consts::FRAC_PI_2).sin()
    } else {
        1.0
    };

    let g = if l < 0.6 {
        0.0
    } else if l < 0.91 {
        ((l - 0.6) / 0.31 * std::f64::consts::FRAC_PI_2).sin()
    } else {
        1.0
    };

    let b = if l < 0.60 {
        0.5 * (l / 0.6 * std::f64::consts::PI).sin()
    } else if l >= 0.78 {
        (l - 0.78) / 0.22
    } else {
        0.0
    };

    Rgb([
        (r * 255.0 + 0.5) as u8,
        (g * 255.0 + 0.5) as u8,
        (b * 255.0 + 0.5) as u8,
    ])
}

fn mono_color(t: f32) -> Rgb<u8> {
    let v = (t * 255.0) as u8;
    Rgb([v, v, v])
}

struct FontPair {
    primary: FontArc,
    fallback: FontArc,
}

struct Fonts {
    small: FontPair,
    normal: FontPair,
    large: FontPair,
}

fn load_fonts() -> Result<Fonts> {
    let primary_paths = [
        "/usr/share/fonts/google-droid-sans-fonts/DroidSans.ttf",
        "/usr/share/fonts/adwaita-sans-fonts/AdwaitaSans-Regular.ttf",
        "/usr/share/fonts/google-carlito-fonts/Carlito-Regular.ttf",
    ];
    let fallback_paths = [
        "/usr/share/fonts/google-droid-sans-fonts/DroidSansFallbackFull.ttf",
    ];
    let mono_paths = [
        "/usr/share/fonts/dejavu-sans-mono-fonts/DejaVuSansMono.ttf",
        "/usr/share/fonts/liberation-mono-fonts/LiberationMono-Regular.ttf",
    ];

    let primary = load_font_from(&primary_paths)
        .or_else(|| load_font_from(&mono_paths))
        .context("no font found for spectrogram labels")?;
    let fallback = load_font_from(&fallback_paths)
        .unwrap_or_else(|| primary.clone());
    let pair = FontPair { primary, fallback };
    Ok(Fonts {
        small: FontPair { primary: pair.primary.clone(), fallback: pair.fallback.clone() },
        normal: FontPair { primary: pair.primary.clone(), fallback: pair.fallback.clone() },
        large: pair,
    })
}

fn load_font_from(paths: &[&str]) -> Option<FontArc> {
    for p in paths {
        if let Ok(data) = std::fs::read(p) {
            if let Ok(font) = FontArc::try_from_vec(data) {
                return Some(font);
            }
        }
    }
    None
}

fn text_width(pair: &FontPair, text: &str, scale: PxScale) -> f32 {
    let ps = pair.primary.as_scaled(scale);
    let fs = pair.fallback.as_scaled(scale);
    let mut width = 0.0f32;
    let mut prev: Option<(ab_glyph::GlyphId, bool)> = None;
    for c in text.chars() {
        let gid = ps.glyph_id(c);
        let (cur_scaled, cur_gid, cur_is_primary) = if gid.0 != 0 {
            (ps.clone(), gid, true)
        } else {
            (fs.clone(), fs.glyph_id(c), false)
        };
        if let Some((prev_gid, was_primary)) = prev {
            if cur_is_primary == was_primary {
                width += cur_scaled.kern(prev_gid, cur_gid);
            }
        }
        width += cur_scaled.h_advance(cur_gid);
        prev = Some((cur_gid, cur_is_primary));
    }
    width
}

fn draw_text_outlined(
    img: &mut RgbImage,
    pair: &FontPair,
    text: &str,
    x: f32,
    y: f32,
    scale: PxScale,
    color: Rgb<u8>,
) {
    let outline = Rgb([0, 0, 0]);
    for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)] {
        draw_text_inner(img, pair, text, x + dx as f32, y + dy as f32, scale, outline);
    }
    draw_text_inner(img, pair, text, x, y, scale, color);
}

fn draw_text_inner(
    img: &mut RgbImage,
    pair: &FontPair,
    text: &str,
    x: f32,
    y: f32,
    scale: PxScale,
    color: Rgb<u8>,
) {
    let ps = pair.primary.as_scaled(scale);
    let fs = pair.fallback.as_scaled(scale);
    let mut cursor_x = x;
    let mut prev: Option<(ab_glyph::GlyphId, bool)> = None;
    for c in text.chars() {
        let gid = ps.glyph_id(c);
        let (cur_scaled, cur_gid, cur_is_primary) = if gid.0 != 0 {
            (ps.clone(), gid, true)
        } else {
            (fs.clone(), fs.glyph_id(c), false)
        };
        if let Some((prev_gid, was_primary)) = prev {
            if cur_is_primary == was_primary {
                cursor_x += cur_scaled.kern(prev_gid, cur_gid);
            }
        }
        if let Some(outlined) = cur_scaled.outline_glyph(
            cur_gid.with_scale_and_position(scale, ab_glyph::point(cursor_x, y)),
        ) {
            let px = outlined.px_bounds();
            outlined.draw(|px_x, px_y, coverage| {
                let ix = px.min.x as i32 + px_x as i32;
                let iy = px.min.y as i32 + px_y as i32;
                if ix >= 0 && iy >= 0 {
                    let ux = ix as u32;
                    let uy = iy as u32;
                    if ux < img.width() && uy < img.height() {
                        if coverage > 0.0 {
                            let bg = img.get_pixel_mut(ux, uy);
                            let af = coverage;
                            bg[0] = (color[0] as f32 * af + bg[0] as f32 * (1.0 - af)) as u8;
                            bg[1] = (color[1] as f32 * af + bg[1] as f32 * (1.0 - af)) as u8;
                            bg[2] = (color[2] as f32 * af + bg[2] as f32 * (1.0 - af)) as u8;
                        }
                    }
                }
            });
        }
        cursor_x += cur_scaled.h_advance(cur_gid);
        prev = Some((cur_gid, cur_is_primary));
    }
}

fn draw_hline(img: &mut RgbImage, x0: u32, x1: u32, y: u32, color: Rgb<u8>) {
    let w = img.width();
    let h = img.height();
    if y >= h {
        return;
    }
    for x in x0..=x1.min(w - 1) {
        img.put_pixel(x, y, color);
    }
}

fn draw_vline(img: &mut RgbImage, x: u32, y0: u32, y1: u32, color: Rgb<u8>) {
    let w = img.width();
    let h = img.height();
    if x >= w {
        return;
    }
    for y in y0..=y1.min(h - 1) {
        img.put_pixel(x, y, color);
    }
}

fn draw_rect(img: &mut RgbImage, x0: u32, y0: u32, x1: u32, y1: u32, color: Rgb<u8>) {
    draw_hline(img, x0, x1, y0, color);
    draw_hline(img, x0, x1, y1, color);
    draw_vline(img, x0, y0, y1, color);
    draw_vline(img, x1, y0, y1, color);
}

struct RulerTick {
    pos: f32,
    label: Option<String>,
}

fn compute_ruler_ticks(
    min_val: f32,
    max_val: f32,
    factors: &[f32],
    label_fmt: impl Fn(f32) -> String,
    text_w: f32,
    total_px: f32,
) -> Vec<RulerTick> {
    let range = max_val - min_val;
    if range <= 0.0 {
        return vec![];
    }

    let scale_px = total_px / range;

    let mut chosen_factor = factors[0];
    for &f in factors {
        if scale_px * f >= MIN_LABEL_SPACING * text_w {
            chosen_factor = f;
            break;
        }
        chosen_factor = f;
    }

    let mut ticks = Vec::new();
    let start = (min_val / chosen_factor).ceil() as i32;
    let end = (max_val / chosen_factor).floor() as i32;

    for i in start..=end {
        let val = i as f32 * chosen_factor;
        if val < min_val || val > max_val {
            continue;
        }
        let pos = ((val - min_val) / range) * total_px;
        let label = label_fmt(val);
        ticks.push(RulerTick {
            pos,
            label: Some(label),
        });
    }

    if ticks.is_empty() || (ticks.first().unwrap().pos - 0.0).abs() > 0.5 {
        ticks.insert(
            0,
            RulerTick {
                pos: 0.0,
                label: Some(label_fmt(min_val)),
            },
        );
    }

    let last_pos = total_px;
    if (ticks.last().unwrap().pos - last_pos).abs() > 0.5 {
        ticks.push(RulerTick {
            pos: last_pos,
            label: Some(label_fmt(max_val)),
        });
    }

    ticks
}

struct AudioInfo {
    desc: String,
    sample_rate: u32,
    #[allow(dead_code)]
    channels: u32,
}

fn get_audio_info(path: &Path) -> AudioInfo {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=codec_name,codec_long_name,sample_rate,channels,bits_per_sample,bit_rate",
            "-show_entries",
            "format=format_name,format_long_name,duration",
            "-of",
            "json",
            &path.to_string_lossy(),
        ])
        .output();

    let output = match output {
        Ok(o) => o,
        Err(_) => {
            return AudioInfo {
                desc: String::new(),
                sample_rate: 44100,
                channels: 2,
            }
        }
    };

    let json: serde_json::Value = match serde_json::from_slice(&output.stdout) {
        Ok(v) => v,
        Err(_) => {
            return AudioInfo {
                desc: String::new(),
                sample_rate: 44100,
                channels: 2,
            }
        }
    };

    let stream = json["streams"].as_array().and_then(|s| s.first());
    let format = &json["format"];

    let codec_name = stream
        .and_then(|s| s["codec_long_name"].as_str())
        .or_else(|| stream.and_then(|s| s["codec_name"].as_str()))
        .unwrap_or("Unknown");

    let sample_rate = stream
        .and_then(|s| s["sample_rate"].as_str())
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(44100);

    let channels = stream
        .and_then(|s| s["channels"].as_u64())
        .unwrap_or(2) as u32;

    let channel_str = if channels == 1 {
        "channel 1".to_string()
    } else {
        format!("channel 1 / {}", channels)
    };

    let bits = stream
        .and_then(|s| s["bits_per_sample"].as_u64())
        .unwrap_or(0);

    let bitrate = stream
        .and_then(|s| s["bit_rate"].as_str())
        .and_then(|s| s.parse::<u64>().ok())
        .or_else(|| {
            format["bit_rate"]
                .as_str()
                .and_then(|s| s.parse::<u64>().ok())
        });

    let mut parts = vec![codec_name.to_string()];

    if let Some(br) = bitrate {
        if br > 0 {
            parts.push(format!("{} kbps", br / 1000));
        }
    }

    parts.push(format!("{} Hz", sample_rate));

    if bits > 0 && bitrate.is_none() {
        parts.push(format!("{} bits", bits));
    }

    parts.push(channel_str);

    AudioInfo {
        desc: parts.join(", "),
        sample_rate,
        channels,
    }
}

fn decode_pcm_channel(path: &Path) -> Result<Vec<f32>> {
    let mut child = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-i",
            &path.to_string_lossy(),
            "-f",
            "f32le",
            "-af",
            "pan=mono|c0=c0",
            "-acodec",
            "pcm_f32le",
            "pipe:1",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("failed to spawn ffmpeg for PCM decode")?;

    let mut raw = Vec::new();
    let mut stdout = child.stdout.take().unwrap();
    stdout
        .read_to_end(&mut raw)
        .context("failed to read ffmpeg stdout")?;
    drop(stdout);

    let stderr = child.stderr.take().unwrap();
    let mut stderr_buf = Vec::new();
    let mut stderr_read = std::io::BufReader::new(stderr);
    let _ = std::io::Read::read_to_end(&mut stderr_read, &mut stderr_buf);

    let status = child.wait().context("failed to wait for ffmpeg")?;
    if !status.success() {
        let msg = String::from_utf8_lossy(&stderr_buf);
        let msg = msg.trim();
        if msg.is_empty() {
            anyhow::bail!("ffmpeg exited with status: {}", status);
        } else {
            anyhow::bail!("ffmpeg: {}", msg);
        }
    }

    let chunks = raw.chunks_exact(4);
    let remainder = chunks.remainder().len();
    let samples: Vec<f32> = chunks
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    if remainder > 0 {
        eprintln!(
            "[spectrogram] warning: {} trailing bytes dropped ({} samples parsed)",
            remainder,
            samples.len()
        );
    }
    Ok(samples)
}

fn draw_palette_bar(
    img: &mut RgbImage,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    palette: Palette,
) {
    for py in 0..h {
        let t = 1.0 - py as f32 / (h - 1).max(1) as f32;
        let color = palette.color_at(t);
        for px in 0..w {
            img.put_pixel(x + px, y + py, color);
        }
    }
}

pub fn generate_spectrogram_png(
    path: &Path,
    palette: Palette,
    window: WindowFunction,
) -> Result<Vec<u8>> {
    let audio_info = get_audio_info(path);
    let sample_rate = audio_info.sample_rate;

    let samples = decode_pcm_channel(path)?;
    if samples.is_empty() {
        anyhow::bail!("no audio samples decoded");
    }

    let total_samples = samples.len();
    let duration_secs = total_samples as f64 / sample_rate as f64;
    let nyquist = sample_rate / 2;
    let spec_h = (FFT_SIZE / 2 + 1) as u32;
    let num_bands = FFT_SIZE / 2 + 1;
    let num_cols = SPEC_W as usize;

    let plan = SharedFftPlan(UnsafeCell::new(
        R2CPlan32::aligned(&[FFT_SIZE], Flag::MEASURE).unwrap(),
    ));

    let column_results: Vec<(usize, Vec<f32>)> = (0..num_cols)
        .into_par_iter()
        .map(|col| {
            let col_start = col * total_samples / num_cols;
            let col_end = (col + 1) * total_samples / num_cols;

            let mut buf = AlignedVec::<f32>::new(FFT_SIZE);
            let mut out = AlignedVec::<c32>::new(FFT_SIZE / 2 + 1);
            let mut band_sums = vec![0.0f64; num_bands];
            let mut count = 0u32;

            let mut pos = col_start;
            while pos + FFT_SIZE <= col_end {
                for i in 0..FFT_SIZE {
                    buf[i] = window.apply(samples[pos + i], i, FFT_SIZE);
                }

                plan.r2c(&mut buf, &mut out);

                let n2 = (FFT_SIZE as f32) * (FFT_SIZE as f32);
                for i in 0..num_bands {
                    let re = out[i].re;
                    let im = out[i].im;
                    let power = (re * re + im * im) / n2;
                    let db = if power > 1e-20 {
                        10.0 * power.log10()
                    } else {
                        -200.0
                    };
                    band_sums[i] += db as f64;
                }
                count += 1;
                pos += FFT_SIZE;
            }

            let levels: Vec<f32> = if count > 0 {
                (0..num_bands)
                    .map(|i| {
                        let avg_db = (band_sums[i] / count as f64) as f32;
                        let clamped = avg_db.clamp(LRANGE, URANGE);
                        (clamped - LRANGE) / (URANGE - LRANGE)
                    })
                    .collect()
            } else {
                vec![0.0; num_bands]
            };

            (col, levels)
        })
        .collect();

    let mut spec_data: Vec<Vec<f32>> = vec![vec![LRANGE; SPEC_W as usize]; spec_h as usize];
    for (col, levels) in column_results {
        for i in 0..num_bands {
            let py = spec_h as usize - 1 - i;
            if py < spec_h as usize {
                spec_data[py][col] = levels[i];
            }
        }
    }

    let spec_x = LPAD;
    let spec_y = TPAD;
    let total_w = LPAD + SPEC_W + RULER_W + GAP as u32 + RPAD;
    let total_h = TPAD + spec_h + BPAD;
    let mut canvas = RgbImage::from_pixel(total_w, total_h, Rgb([0, 0, 0]));

    for y in 0..spec_h as usize {
        for x in 0..SPEC_W as usize {
            let level = spec_data[y][x];
            let color = palette.color_at(level);
            canvas.put_pixel(spec_x + x as u32, spec_y + y as u32, color);
        }
    }

    let border_color = Rgb([255, 255, 255]);
    let label_color = Rgb([255, 255, 255]);
    let tick_color = Rgb([255, 255, 255]);

    draw_rect(
        &mut canvas,
        spec_x,
        spec_y,
        spec_x + SPEC_W - 1,
        spec_y + spec_h - 1,
        border_color,
    );

    let fonts = load_fonts()?;
    let small_scale = PxScale::from(SMALL_FONT_SIZE);
    let normal_scale = PxScale::from(NORMAL_FONT_SIZE);
    let large_scale = PxScale::from(LARGE_FONT_SIZE);

    let file_name = path.to_string_lossy().to_string();

    let title_y =
        spec_y as f32 - GAP as f32 - NORMAL_FONT_SIZE - GAP as f32 - LARGE_FONT_SIZE;
    draw_text_outlined(
        &mut canvas,
        &fonts.large,
        &file_name,
        spec_x as f32,
        title_y,
        large_scale,
        label_color,
    );

    let window_fmt = format!(", W:{}, F:{}", FFT_SIZE, window.label());
    let desc_line = format!("{}{}", audio_info.desc, window_fmt);
    let desc_y = spec_y as f32 - GAP as f32 - NORMAL_FONT_SIZE;
    draw_text_outlined(
        &mut canvas,
        &fonts.normal,
        &desc_line,
        spec_x as f32,
        desc_y,
        normal_scale,
        label_color,
    );

    let app_name = "CNMPlayer";
    let app_version = env!("CARGO_PKG_VERSION");
    let app_w = text_width(&fonts.large, app_name, large_scale);
    let ver_w = text_width(&fonts.small, app_version, small_scale);
    let app_x = (total_w as f32) - RPAD as f32 - app_w - ver_w - 2.0;
    draw_text_outlined(
        &mut canvas,
        &fonts.large,
        app_name,
        app_x,
        title_y,
        large_scale,
        label_color,
    );
    draw_text_outlined(
        &mut canvas,
        &fonts.small,
        app_version,
        app_x + app_w + 4.0,
        title_y + LARGE_FONT_SIZE - SMALL_FONT_SIZE,
        small_scale,
        label_color,
    );

    let freq_factors = [1000.0, 2000.0, 5000.0, 10000.0, 15000.0, 16000.0, 20000.0];
    let sample_label_w = text_width(&fonts.small, "20 kHz", small_scale);
    let freq_ticks = compute_ruler_ticks(
        0.0,
        nyquist as f32,
        &freq_factors,
        |v| {
            if v >= 1000.0 {
                format!("{} kHz", v as u32 / 1000)
            } else {
                format!("{} Hz", v as u32)
            }
        },
        sample_label_w,
        spec_h as f32,
    );

    for tick in &freq_ticks {
        let py = spec_y + spec_h - tick.pos as u32;
        if let Some(ref label) = tick.label {
            let tw = text_width(&fonts.small, label, small_scale);
            let lx = spec_x as f32 - GAP as f32 - tw;
            draw_text_outlined(
                &mut canvas,
                &fonts.small,
                label,
                lx,
                py as f32 - SMALL_FONT_SIZE / 2.0,
                small_scale,
                label_color,
            );
        }
        let tick_start = spec_x.saturating_sub(TICK_LEN as u32);
        draw_hline(
            &mut canvas,
            tick_start,
            spec_x.saturating_sub(1),
            py,
            tick_color,
        );
    }

    let hz_16k_label = "16 kHz";
    let hz_16k_pos = (16000.0f32 / nyquist as f32 * spec_h as f32) as u32;
    let hz_16k_y = spec_y + spec_h - hz_16k_pos;
    {
        let tw = text_width(&fonts.small, hz_16k_label, small_scale);
        let lx = spec_x as f32 - GAP as f32 - tw;
        draw_text_outlined(
            &mut canvas,
            &fonts.small,
            hz_16k_label,
            lx,
            hz_16k_y as f32 - SMALL_FONT_SIZE / 2.0,
            small_scale,
            label_color,
        );
        let tick_start = spec_x.saturating_sub(TICK_LEN as u32);
        draw_hline(
            &mut canvas,
            tick_start,
            spec_x.saturating_sub(1),
            hz_16k_y,
            tick_color,
        );
    }

    let palette_x = spec_x + SPEC_W + GAP as u32;
    draw_palette_bar(&mut canvas, palette_x, spec_y, RULER_W, spec_h, palette);

    let db_factors = [1.0, 2.0, 5.0, 10.0, 20.0, 50.0];
    let db_label = "-100 dB";
    let db_label_w = text_width(&fonts.small, db_label, small_scale);
    let db_x = palette_x + RULER_W + GAP as u32;
    let db_ticks = compute_ruler_ticks(
        -120.0,
        0.0,
        &db_factors,
        |v| format!("{} dB", v as i32),
        db_label_w,
        spec_h as f32,
    );

    for tick in &db_ticks {
        let py = spec_y + spec_h - tick.pos as u32;
        if let Some(ref label) = tick.label {
            draw_text_outlined(
                &mut canvas,
                &fonts.small,
                label,
                db_x as f32,
                py as f32 - SMALL_FONT_SIZE / 2.0,
                small_scale,
                label_color,
            );
        }
        let tick_start = palette_x + RULER_W;
        draw_hline(
            &mut canvas,
            tick_start,
            tick_start + TICK_LEN as u32 - 1,
            py,
            tick_color,
        );
    }

    if duration_secs > 0.0 {
        let time_factors = [
            1.0, 2.0, 5.0, 10.0, 20.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1200.0, 1800.0,
        ];
        let sample_time_label = "00:00";
        let time_label_w = text_width(&fonts.small, sample_time_label, small_scale);
        let time_ticks = compute_ruler_ticks(
            0.0,
            duration_secs as f32,
            &time_factors,
            |v| {
                let s = v as u64;
                format!("{}:{:02}", s / 60, s % 60)
            },
            time_label_w,
            SPEC_W as f32,
        );

        for tick in &time_ticks {
            let px = spec_x + tick.pos as u32;
            if let Some(ref label) = tick.label {
                let tw = text_width(&fonts.small, label, small_scale);
                let lx = px as f32 - tw / 2.0;
                let ly = spec_y as f32 + spec_h as f32 + GAP as f32;
                draw_text_outlined(
                    &mut canvas,
                    &fonts.small,
                    label,
                    lx,
                    ly,
                    small_scale,
                    label_color,
                );
            }
            let tick_end = spec_y + spec_h;
            let tick_start = tick_end;
            draw_vline(
                &mut canvas,
                px,
                tick_start,
                tick_start + TICK_LEN as u32 - 1,
                tick_color,
            );
        }
    }

    let mut buf = std::io::Cursor::new(Vec::new());
    canvas.write_to(&mut buf, image::ImageFormat::Png)?;
    Ok(buf.into_inner())
}
