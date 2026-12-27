//! 真实系统音频采集 + 频谱分析。
//!
//! Windows 上用 WASAPI loopback 抓默认播放设备的混音输出（不需要虚拟声卡/驱动），
//! 单声道化后做 Hann 窗 FFT，汇总成 16 个对数频段和 4 格迷你均衡器电平（0.0~1.0）。
//! 后台线程持续采集，界面线程通过 `Spectrum::snapshot()` 非阻塞读取最新快照。

#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const BANDS: usize = 16;
/// 菜单迷你频谱的竖条数：与 16 个频段一一对应（够密）
pub const EQ_BARS: usize = 16;
/// 音乐频谱模块用的细频段（64 段，覆盖 40Hz~16kHz）
pub const FINE_BANDS: usize = 64;
const FFT_SIZE: usize = 2048;

/// 一次频谱分析结果
#[derive(Clone, Copy, Debug)]
pub struct AudioSnapshot {
    /// 16 个对数频段电平（低频 → 高频），0.0 ~ 1.0
    pub bands: [f32; BANDS],
    /// 64 个细对数频段电平（低频 → 高频），0.0 ~ 1.0
    pub fine: [f32; FINE_BANDS],
    /// 4 格迷你均衡器电平，0.0 ~ 1.0
    pub bars: [f32; EQ_BARS],
    /// 原始信号 RMS（0.0 ~ 1.0 左右）
    pub rms: f32,
    /// 当前是否连上了采集设备
    pub capturing: bool,
}

impl Default for AudioSnapshot {
    fn default() -> Self {
        Self {
            bands: [0.0; BANDS],
            fine: [0.0; FINE_BANDS],
            bars: [0.0; EQ_BARS],
            rms: 0.0,
            capturing: false,
        }
    }
}

/// 音频频谱采集器：`start()` 后后台持续采集，随时读取最新快照
pub struct Spectrum {
    shared: Arc<Mutex<AudioSnapshot>>,
}

impl Spectrum {
    pub fn start() -> Self {
        let shared = Arc::new(Mutex::new(AudioSnapshot::default()));
        let shared_bg = Arc::clone(&shared);
        let _ = std::thread::Builder::new()
            .name("phosphor-audio".to_string())
            .spawn(move || capture_thread(shared_bg));
        Self { shared }
    }

    /// 非阻塞读取最新频谱快照
    pub fn snapshot(&self) -> AudioSnapshot {
        match self.shared.lock() {
            Ok(g) => *g,
            Err(poisoned) => *poisoned.into_inner(),
        }
    }
}

fn store(shared: &Arc<Mutex<AudioSnapshot>>, snap: AudioSnapshot) {
    let mut g = shared.lock().unwrap_or_else(|p| p.into_inner());
    *g = snap;
}

// ===== 纯算法部分：FFT 频谱分析（跨平台，可在单测里直接验证） =====

use rustfft::num_complex::Complex;
use rustfft::FftPlanner;

/// 单声道 PCM → 16 频段 + 4 格电平
struct Analyzer {
    fft: Arc<dyn rustfft::Fft<f32>>,
    window: Vec<f32>,
    band_ranges: Vec<(usize, usize)>,
    fine_ranges: Vec<(usize, usize)>,
    buf: Vec<Complex<f32>>,
    smooth: [f32; BANDS],
    fine_smooth: [f32; FINE_BANDS],
    bars: [f32; EQ_BARS],
}

/// 把 40Hz ~ 16kHz 按对数刻度切成 `count` 个频段，返回每段覆盖的 FFT bin 范围
fn log_band_ranges(sr: f32, count: usize) -> Vec<(usize, usize)> {
    let bin_hz = sr / FFT_SIZE as f32;
    let f_min = 40.0_f32;
    let f_max = (sr * 0.45).min(16000.0);
    let ratio = (f_max / f_min).max(1.0001);
    let mut ranges = Vec::with_capacity(count);
    for i in 0..count {
        let lo = f_min * ratio.powf(i as f32 / count as f32);
        let hi = f_min * ratio.powf((i + 1) as f32 / count as f32);
        let k_lo = ((lo / bin_hz).floor() as usize).max(1);
        let k_hi = ((hi / bin_hz).ceil() as usize)
            .min(FFT_SIZE / 2)
            .max(k_lo);
        ranges.push((k_lo, k_hi));
    }
    ranges
}

/// 把 FFT 结果按频段能量汇总并映射到 0~1（约 -48dB → 0，-6dB → 1）
fn band_levels(buf: &[Complex<f32>], ranges: &[(usize, usize)], out: &mut [f32]) {
    let scale = 4.0 / FFT_SIZE as f32;
    for (i, &(k_lo, k_hi)) in ranges.iter().enumerate() {
        let mut sum_pow = 0.0f32;
        for k in k_lo..=k_hi {
            let re = buf[k].re;
            let im = buf[k].im;
            let amp = (re * re + im * im).sqrt() * scale;
            sum_pow += amp * amp;
        }
        // 频段内各 bin 能量求和再开方（频段总幅度，纯音不会被宽频段稀释）
        let amp = sum_pow.sqrt();
        let db = 20.0 * (amp + 1e-9).log10();
        out[i] = ((db + 48.0) / 42.0).clamp(0.0, 1.0);
    }
}

/// 上升快、回落稍慢，视觉上更自然
fn smooth_levels(smooth: &mut [f32], raw: &[f32]) {
    for (s, &r) in smooth.iter_mut().zip(raw.iter()) {
        let prev = *s;
        *s = if r > prev {
            prev + (r - prev) * 0.85
        } else {
            prev * 0.72 + r * 0.28
        };
    }
}

impl Analyzer {
    fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(8000) as f32;
        let fft = FftPlanner::<f32>::new().plan_fft_forward(FFT_SIZE);
        let window: Vec<f32> = (0..FFT_SIZE)
            .map(|i| {
                let x = std::f32::consts::TAU * i as f32 / (FFT_SIZE - 1) as f32;
                0.5 - 0.5 * x.cos()
            })
            .collect();

        Self {
            fft,
            window,
            band_ranges: log_band_ranges(sr, BANDS),
            fine_ranges: log_band_ranges(sr, FINE_BANDS),
            buf: vec![Complex::new(0.0, 0.0); FFT_SIZE],
            smooth: [0.0; BANDS],
            fine_smooth: [0.0; FINE_BANDS],
            bars: [0.0; EQ_BARS],
        }
    }

    /// 输入一帧单声道样本（长度不足 FFT_SIZE 时补零），返回平滑后的电平
    fn analyze(&mut self, samples: &[f32]) -> AudioSnapshot {
        let mut sum_sq = 0.0f64;
        for i in 0..FFT_SIZE {
            let s = samples.get(i).copied().unwrap_or(0.0);
            sum_sq += (s as f64) * (s as f64);
            self.buf[i] = Complex::new(s * self.window[i], 0.0);
        }
        let rms = (sum_sq / FFT_SIZE as f64).sqrt() as f32;

        self.fft.process(&mut self.buf);

        let mut raw = [0.0f32; BANDS];
        band_levels(&self.buf, &self.band_ranges, &mut raw);
        smooth_levels(&mut self.smooth, &raw);

        let mut fine_raw = [0.0f32; FINE_BANDS];
        band_levels(&self.buf, &self.fine_ranges, &mut fine_raw);
        smooth_levels(&mut self.fine_smooth, &fine_raw);

        // 16 个频段合成迷你频谱（低频 → 高频；组内取能量均方根避免单频段被摊薄）
        let per = BANDS / EQ_BARS;
        for (b, bar) in self.bars.iter_mut().enumerate() {
            let mut sum_sq = 0.0f32;
            for i in b * per..(b + 1) * per {
                sum_sq += self.smooth[i] * self.smooth[i];
            }
            *bar = (sum_sq / per as f32).sqrt().clamp(0.0, 1.0);
        }

        AudioSnapshot {
            bands: self.smooth,
            fine: self.fine_smooth,
            bars: self.bars,
            rms,
            capturing: true,
        }
    }
}

// ===== Windows：WASAPI loopback 采集 =====

#[cfg(windows)]
#[derive(Clone, Copy, Debug)]
enum SampleFormat {
    F32,
    I16,
    I32,
    I24,
}

#[cfg(windows)]
unsafe fn parse_mix_format(
    ptr: *const windows::Win32::Media::Audio::WAVEFORMATEX,
) -> Option<(u16, u32, SampleFormat)> {
    use windows::Win32::Media::Audio::{WAVEFORMATEX, WAVEFORMATEXTENSIBLE};

    let base: WAVEFORMATEX = unsafe { ptr.read_unaligned() };
    let mut tag = base.wFormatTag as u32;
    let mut bits = base.wBitsPerSample;
    if tag == 0xFFFE {
        let ext: WAVEFORMATEXTENSIBLE =
            unsafe { ptr.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned() };
        let inner: WAVEFORMATEX = ext.Format;
        bits = inner.wBitsPerSample;
        // KSDATAFORMAT_SUBTYPE_* 的 GUID 前 4 字节就是格式标签（3=float, 1=PCM）
        tag = ext.SubFormat.data1;
    }
    let fmt = match (tag, bits) {
        (3, 32) => SampleFormat::F32,
        (1, 16) => SampleFormat::I16,
        (1, 32) => SampleFormat::I32,
        (1, 24) => SampleFormat::I24,
        _ => return None,
    };
    if base.nChannels == 0 || base.nBlockAlign == 0 || base.nSamplesPerSec == 0 {
        return None;
    }
    Some((base.nChannels, base.nSamplesPerSec, fmt))
}

/// 交错多声道 PCM → 单声道 f32（各声道取平均）
#[cfg(windows)]
fn append_mono(out: &mut Vec<f32>, bytes: &[u8], channels: usize, fmt: SampleFormat) {
    let ch = channels.max(1);
    let sample_bytes = match fmt {
        SampleFormat::F32 | SampleFormat::I32 => 4,
        SampleFormat::I16 => 2,
        SampleFormat::I24 => 3,
    };
    let stride = sample_bytes * ch;
    if stride == 0 {
        return;
    }
    for frame in bytes.chunks_exact(stride) {
        let mut sum = 0.0f32;
        for c in 0..ch {
            let b = &frame[c * sample_bytes..(c + 1) * sample_bytes];
            let v = match fmt {
                SampleFormat::F32 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                SampleFormat::I16 => i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0,
                SampleFormat::I32 => {
                    i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0
                }
                SampleFormat::I24 => {
                    let raw = (b[0] as i32) | ((b[1] as i32) << 8) | ((b[2] as i8 as i32) << 16);
                    raw as f32 / 8_388_608.0
                }
            };
            sum += v;
        }
        out.push(sum / ch as f32);
    }
}

#[cfg(windows)]
fn capture_thread(shared: Arc<Mutex<AudioSnapshot>>) {
    loop {
        let res = unsafe { windows_capture(&shared) };
        // 设备断开 / 初始化失败：清空电平，稍后自动重试
        store(&shared, AudioSnapshot::default());
        if res.is_err() {
            std::thread::sleep(Duration::from_millis(800));
        } else {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

#[cfg(windows)]
unsafe fn windows_capture(shared: &Arc<Mutex<AudioSnapshot>>) -> Result<(), String> {
    use windows::Win32::Media::Audio::{
        eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
        AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK,
        MMDeviceEnumerator,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED,
    };

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED).ok();

        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| e.to_string())?;
        let device = enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .map_err(|e| e.to_string())?;
        let client: IAudioClient = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| e.to_string())?;

        let mix_ptr = client.GetMixFormat().map_err(|e| e.to_string())?;
        let parsed = parse_mix_format(mix_ptr);
        let init_res = client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK,
            10_000_000, // 1s 缓冲
            0,
            mix_ptr,
            None,
        );
        CoTaskMemFree(Some(mix_ptr as *const core::ffi::c_void));
        init_res.map_err(|e| e.to_string())?;

        let (channels, sample_rate, fmt) = parsed.ok_or_else(|| "不支持的混音格式".to_string())?;
        let capture: IAudioCaptureClient = client.GetService().map_err(|e| e.to_string())?;
        client.Start().map_err(|e| e.to_string())?;

        store(
            shared,
            AudioSnapshot {
                capturing: true,
                ..Default::default()
            },
        );

        let mut analyzer = Analyzer::new(sample_rate);
        let mut pending: Vec<f32> = Vec::with_capacity(FFT_SIZE * 3);
        let mut last_packet = Instant::now();

        loop {
            let mut got_any = false;
            loop {
                let next = capture.GetNextPacketSize().map_err(|e| e.to_string())?;
                if next == 0 {
                    break;
                }
                let mut data: *mut u8 = std::ptr::null_mut();
                let mut frames: u32 = 0;
                let mut flags: u32 = 0;
                capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                    .map_err(|e| e.to_string())?;
                let silent = (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0;
                let n_frames = frames as usize;
                if silent || data.is_null() {
                    pending.resize(pending.len() + n_frames, 0.0);
                } else {
                    let bytes = std::slice::from_raw_parts(data, n_frames * channels as usize * {
                        match fmt {
                            SampleFormat::F32 | SampleFormat::I32 => 4,
                            SampleFormat::I16 => 2,
                            SampleFormat::I24 => 3,
                        }
                    });
                    append_mono(&mut pending, bytes, channels as usize, fmt);
                }
                capture.ReleaseBuffer(frames).map_err(|e| e.to_string())?;
                got_any = true;
                last_packet = Instant::now();
            }

            // 设备没在出声时 loopback 可能不再送包：用静音补齐，让电平自然回落
            if !got_any && last_packet.elapsed() >= Duration::from_millis(30) {
                let zeros = (sample_rate as f64 * last_packet.elapsed().as_secs_f64()) as usize;
                pending.resize(pending.len() + zeros.min(sample_rate as usize / 2), 0.0);
                last_packet = Instant::now();
            }

            while pending.len() >= FFT_SIZE {
                let start = pending.len() - FFT_SIZE;
                let snap = analyzer.analyze(&pending[start..]);
                store(shared, snap);
                // 保留一半重叠，分析块之间无缝
                pending.drain(..pending.len() - FFT_SIZE / 2);
            }

            std::thread::sleep(Duration::from_millis(8));
        }
    }
}

#[cfg(not(windows))]
fn capture_thread(_shared: Arc<Mutex<AudioSnapshot>>) {
    // 非 Windows 平台暂无 loopback 采集
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(sample_rate: u32, freq: f32, amp: f32) -> Vec<f32> {
        (0..FFT_SIZE)
            .map(|i| {
                let t = i as f32 / sample_rate as f32;
                amp * (std::f32::consts::TAU * freq * t).sin()
            })
            .collect()
    }

    #[test]
    fn silence_gives_zero_levels() {
        let mut a = Analyzer::new(48000);
        let snap = a.analyze(&[0.0; FFT_SIZE]);
        assert!(snap.rms < 1e-6);
        assert!(snap.bands.iter().all(|&v| v == 0.0));
        assert!(snap.fine.iter().all(|&v| v == 0.0));
        assert!(snap.bars.iter().all(|&v| v == 0.0));
        assert!(snap.capturing);
    }

    #[test]
    fn fine_bands_cover_full_range() {
        let mut a = Analyzer::new(48000);
        // 440Hz 正弦应点亮 64 段中的中低频段，高频段保持安静
        let snap = a.analyze(&sine(48000, 440.0, 0.5));
        let loud_fine = snap
            .fine
            .iter()
            .enumerate()
            .max_by(|x, y| x.1.partial_cmp(y.1).unwrap())
            .map(|(i, _)| i)
            .unwrap();
        assert!((24..=28).contains(&loud_fine), "loud fine = {loud_fine}");
        assert!(snap.fine[loud_fine] > 0.3, "fine = {:?}", snap.fine);
        assert!(snap.fine[60] < 0.1);
    }

    #[test]
    fn sine_wave_energizes_its_band() {
        let mut a = Analyzer::new(48000);
        let samples = sine(48000, 440.0, 0.5);
        let snap = a.analyze(&samples);
        // 440Hz 落在 16 个对数频段的第 6~7 段（从 0 开始），对应同索引的频谱竖条
        let loud_band = snap
            .bars
            .iter()
            .enumerate()
            .max_by(|x, y| x.1.partial_cmp(y.1).unwrap())
            .map(|(i, _)| i)
            .unwrap();
        assert!((5..=7).contains(&loud_band), "loud bar = {loud_band}");
        assert!(snap.bars[6] > 0.3, "bars = {:?}", snap.bars);
        assert!(snap.bars[0] < snap.bars[6]);
        // 0.5 振幅正弦的 RMS ≈ 0.5/√2
        assert!((snap.rms - 0.3535).abs() < 0.02, "rms = {}", snap.rms);
    }

    #[test]
    fn high_frequency_sine_goes_to_treble_bars() {
        let mut a = Analyzer::new(48000);
        let samples = sine(48000, 6000.0, 0.5);
        let snap = a.analyze(&samples);
        // 6kHz 落在第 13 段附近（高频侧）
        assert!(snap.bars[13] > 0.3, "bars = {:?}", snap.bars);
    }

    #[test]
    fn level_decays_toward_zero_after_silence() {
        let mut a = Analyzer::new(48000);
        // 1000Hz 落在第 8 段（800~1160Hz 左右）
        let _ = a.analyze(&sine(48000, 1000.0, 0.5));
        let loud = a.analyze(&sine(48000, 1000.0, 0.5)).bars[8];
        assert!(loud > 0.3, "loud = {loud}");
        let mut last = loud;
        for _ in 0..40 {
            last = a.analyze(&[0.0; FFT_SIZE]).bars[8];
        }
        assert!(last < 0.02, "after silence bar = {last}");
    }

    /// 真实 loopback 探测：需要本机有默认播放设备（手动运行：cargo test wasapi_live_probe -- --ignored --nocapture）
    #[cfg(windows)]
    #[test]
    #[ignore = "live probe：访问真实 WASAPI loopback 设备"]
    fn wasapi_live_probe() {
        let spectrum = Spectrum::start();
        std::thread::sleep(Duration::from_millis(1500));
        let snap = spectrum.snapshot();
        println!(
            "WASAPI probe: capturing={} rms={:.4} bars={:?} bands={:?}",
            snap.capturing, snap.rms, snap.bars, snap.bands
        );
        assert!(snap.capturing, "未能连接 WASAPI loopback 采集");
    }
}
