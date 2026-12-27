//! 通过网易云音乐内嵌 CEF 的本地调试端口读取真实播放进度。
//!
//! 新版网易云（3.x）的 SMTC 时间轴恒为 0，UIA 只暴露壳节点，插件注入（BetterNCM）也会被新版拦截；
//! 但网易云是 CEF 应用：带 `--remote-debugging-port=9222` 启动后，本地 9222 端口会提供页面调试接口。
//! 这里通过 WebSocket 调用 `Runtime.evaluate`，只读底部播放栏 DOM 的进度滑块（秒）、曲名、歌手和播放状态。
//! 不注入、不截屏、不修改网易云；读不到时调用方自动退回兜底时钟。

use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

const CDP_HOST: &str = "127.0.0.1";
const CDP_PORT: u16 = 9222;
const POLL_INTERVAL: Duration = Duration::from_millis(120);
const RETRY_INTERVAL: Duration = Duration::from_millis(500);
const IO_TIMEOUT: Duration = Duration::from_millis(900);

/// JS：读取网易云底部播放栏的进度滑块、曲目信息和播放状态。
/// 注意网易云有两套播放栏 DOM：
/// - 普通模式：default-bar-wrapper（标题/歌手/按钮都在里面）
/// - 全屏黑胶播放器模式：vinyl-page-bar-wrapper 放标题/歌手/播放按钮，
///   同时仍保留一个标题为空的 default-bar-wrapper；只查 default-bar-wrapper 会拿到空标题。
const READ_STATE_JS: &str = r#"
(() => {
  const clean = (s) => (s || '').replace(/\s+/g, ' ').trim();
  const num = (v) => { const n = parseFloat(v); return Number.isFinite(n) ? n : NaN; };
  let inp = null, pos = NaN, dur = NaN;
  for (const prog of document.querySelectorAll('[aria-label="播放进度调节"]')) {
    const cand = prog.querySelector('input[type="range"]');
    if (!cand) continue;
    const p = num(cand.value), d = num(cand.max);
    if (Number.isFinite(p) && Number.isFinite(d) && d > 0) { inp = cand; pos = p; dur = d; break; }
  }
  if (!inp) return '';
  let title = '';
  for (const el of document.querySelectorAll('.main-title')) {
    const span = el.querySelector('.cmd-space.title span') || el.querySelector('.vinly-title') || el;
    const t = clean(span.innerText);
    if (t) { title = t; break; }
  }
  if (!title) return '';
  let artist = '';
  for (const el of document.querySelectorAll('.author')) {
    const a = clean(el.innerText);
    if (a) { artist = a; break; }
  }
  let playing = false;
  for (const btn of document.querySelectorAll('.cmd-icon-play, .cmd-icon-pause')) {
    const r = btn.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) continue;
    if (!btn.closest('[class*="default-bar-wrapper"], [class*="vinyl-page-bar-wrapper"]')) continue;
    playing = btn.classList.contains('cmd-icon-pause');
    break;
  }
  // 当前歌曲封面：只从底部播放栏/黑胶小封面里找，避免抓到歌单列表缩略图
  let coverUrl = '';
  for (const sel of [
    '[class*="default-bar-wrapper"] img',
    '[class*="vinyl-page-bar-wrapper"] img',
    '[class*="miniVinylWrapper"] img'
  ]) {
    for (const img of document.querySelectorAll(sel)) {
      const src = img.currentSrc || img.src || '';
      const m = src.match(/https?:\/\/[^?\s"']+\.(?:jpg|jpeg|png|webp)/i);
      if (m) { coverUrl = m[0]; break; }
    }
    if (coverUrl) break;
  }
  // 页面自己的封面主题渐变（封面下载/解码失败时的兜底主色）
  let themeColors = [];
  const bgEl = document.querySelector('[class*="CoverBackgroundContainer"]');
  if (bgEl) {
    const bi = getComputedStyle(bgEl).backgroundImage || '';
    const re = /rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)/g;
    let m;
    while ((m = re.exec(bi)) !== null) themeColors.push([+m[1], +m[2], +m[3]]);
  }
  return JSON.stringify({
    title,
    artist,
    pos_ms: Math.round(pos * 1000),
    dur_ms: Math.round(dur * 1000),
    playing,
    coverUrl,
    themeColors
  });
})()
"#;

/// 一次从网易云内嵌页面读到的真实播放状态
#[derive(Clone, Debug)]
pub struct CdpProgress {
    pub title: String,
    #[allow(dead_code)]
    pub artist: String,
    /// 采样时的播放进度（毫秒）
    pub pos_ms: u64,
    pub duration_ms: u64,
    pub playing: bool,
    /// 当前歌曲封面图的基础 URL（已去掉网易云 cache 包装和缩放参数）
    pub cover_url: Option<String>,
    /// 页面根据封面算出的主题渐变色，封面取色失败时兜底
    pub theme_colors: Vec<[u8; 3]>,
    /// 采样时刻，用于在两次轮询之间平滑外推
    pub updated_at: Instant,
}

impl CdpProgress {
    /// 当前进度（毫秒）：播放中按经过时间外推，暂停时冻结，并限制在总时长内
    #[allow(dead_code)]
    pub fn current_position_ms(&self) -> u64 {
        let elapsed = if self.playing {
            self.updated_at.elapsed().as_millis().min(u64::MAX as u128) as u64
        } else {
            0
        };
        extrapolate_position(self.pos_ms, self.duration_ms, self.playing, elapsed)
    }
}

pub(crate) fn extrapolate_position(pos_ms: u64, duration_ms: u64, playing: bool, elapsed_ms: u64) -> u64 {
    if duration_ms == 0 {
        return 0;
    }
    let base = pos_ms.min(duration_ms);
    let extra = if playing { elapsed_ms } else { 0 };
    base.saturating_add(extra).min(duration_ms)
}

/// 后台进度轮询器：非阻塞读取最新 CDP 样本
pub struct ProgressPoller {
    rx: Receiver<Option<CdpProgress>>,
    /// 当前是否能连上网易云的本地调试端口（用于识别 SMTC 会话归属）
    available: Arc<AtomicBool>,
}

impl ProgressPoller {
    pub fn start() -> Self {
        let (tx, rx) = mpsc::channel();
        let available = Arc::new(AtomicBool::new(false));
        let available_ref = Arc::clone(&available);
        let _ = std::thread::Builder::new()
            .name("phosphor-netease-cdp".to_string())
            .spawn(move || run_poller(tx, available_ref));
        Self { rx, available }
    }

    /// 网易云本地调试端口当前是否连通
    pub fn is_available(&self) -> bool {
        self.available.load(Ordering::Relaxed)
    }

    /// 取走自上次调用以来最新的样本：
    /// - 没有新消息 → `None`
    /// - 有新消息 → `Some(Some(样本))`；网易云没开调试端口或没在播放 → `Some(None)`
    pub fn poll(&self) -> Option<Option<CdpProgress>> {
        let mut latest = None;
        let mut got = false;
        loop {
            match self.rx.try_recv() {
                Ok(v) => {
                    latest = Some(v);
                    got = true;
                }
                Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
            }
        }
        if got { latest } else { None }
    }
}

fn run_poller(tx: mpsc::Sender<Option<CdpProgress>>, available: Arc<AtomicBool>) {
    let mut socket: Option<CdpSocket> = None;
    loop {
        if socket.is_none() {
            match discover_page_ws().and_then(|url| CdpSocket::connect(&url)) {
                Ok(s) => socket = Some(s),
                Err(_) => {
                    available.store(false, Ordering::Relaxed);
                    if tx.send(None).is_err() {
                        break; // 菜单已退出
                    }
                    std::thread::sleep(RETRY_INTERVAL);
                    continue;
                }
            }
        }
        let result = match socket.as_mut() {
            Some(s) => s.read_progress(),
            None => unreachable!(),
        };
        match result {
            Ok(sample) => {
                available.store(true, Ordering::Relaxed);
                if tx.send(sample).is_err() {
                    break;
                }
                std::thread::sleep(POLL_INTERVAL);
            }
            Err(_) => {
                socket = None;
                available.store(false, Ordering::Relaxed);
                if tx.send(None).is_err() {
                    break;
                }
                std::thread::sleep(RETRY_INTERVAL);
            }
        }
    }
}

/// 从 `/json/list` 找到网易云页面并返回它的 WebSocket 地址
fn discover_page_ws() -> io::Result<String> {
    let url = format!("http://{CDP_HOST}:{CDP_PORT}/json/list");
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_millis(600))
        .build()
        .map_err(io::Error::other)?;
    let text = client
        .get(&url)
        .send()
        .and_then(|r| r.error_for_status()?.text())
        .map_err(io::Error::other)?;
    let v: Value = serde_json::from_str(&text)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let pages = v
        .as_array()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "CDP list is not an array"))?;
    let page = pages
        .iter()
        .find(|p| {
            p.get("type").and_then(|x| x.as_str()) == Some("page")
                && p.get("url")
                    .and_then(|x| x.as_str())
                    .map(|u| u.contains("orpheus"))
                    .unwrap_or(false)
        })
        .or_else(|| {
            pages
                .iter()
                .find(|p| p.get("type").and_then(|x| x.as_str()) == Some("page"))
        })
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no CDP page target"))?;
    let ws = page
        .get("webSocketDebuggerUrl")
        .and_then(|x| x.as_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no webSocketDebuggerUrl"))?;
    Ok(ws.to_string())
}

fn parse_progress_json(s: &str) -> Option<CdpProgress> {
    let v: Value = serde_json::from_str(s).ok()?;
    let title = v.get("title")?.as_str()?.trim().to_string();
    if title.is_empty() {
        return None;
    }
    let artist = v
        .get("artist")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let pos_ms = v.get("pos_ms")?.as_u64()?;
    let duration_ms = v.get("dur_ms")?.as_u64()?;
    if duration_ms == 0 {
        return None;
    }
    let playing = v.get("playing").and_then(|x| x.as_bool()).unwrap_or(false);
    let cover_url = v
        .get("coverUrl")
        .and_then(|x| x.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    let theme_colors = v
        .get("themeColors")
        .and_then(|x| x.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|c| {
                    let a = c.as_array()?;
                    if a.len() < 3 {
                        return None;
                    }
                    Some([
                        a[0].as_u64()?.min(255) as u8,
                        a[1].as_u64()?.min(255) as u8,
                        a[2].as_u64()?.min(255) as u8,
                    ])
                })
                .collect()
        })
        .unwrap_or_default();
    Some(CdpProgress {
        title,
        artist,
        pos_ms: pos_ms.min(duration_ms),
        duration_ms,
        playing,
        cover_url,
        theme_colors,
        updated_at: Instant::now(),
    })
}

struct CdpSocket {
    stream: TcpStream,
    next_id: u64,
    rng: u64,
}

impl CdpSocket {
    fn connect(ws_url: &str) -> io::Result<Self> {
        let rest = ws_url
            .strip_prefix("ws://")
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "unsupported ws url"))?;
        let (hostport, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let addr_text = if hostport.contains(':') {
            hostport.to_string()
        } else {
            format!("{hostport}:80")
        };
        let sock_addr = addr_text
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "ws host not resolved"))?;
        let stream = TcpStream::connect_timeout(&sock_addr, IO_TIMEOUT)?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(IO_TIMEOUT))?;
        stream.set_write_timeout(Some(IO_TIMEOUT))?;

        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0)
            ^ ((std::process::id() as u64) << 32)
            ^ (ws_url.as_ptr() as usize as u64);
        let mut sock = Self {
            stream,
            next_id: 0,
            rng: seed | 1,
        };
        let key = sock.ws_key();
        let req = format!(
            "GET {path} HTTP/1.1\r\nHost: {hostport}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        sock.stream.write_all(req.as_bytes())?;

        let mut header = Vec::with_capacity(512);
        let mut buf = [0u8; 256];
        loop {
            let n = sock.stream.read(&mut buf)?;
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "ws handshake closed",
                ));
            }
            header.extend_from_slice(&buf[..n]);
            if let Some(pos) = find_subslice(&header, b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&header[..pos]);
                let status = head.lines().next().unwrap_or("");
                if !status.contains(" 101") {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        format!("ws handshake failed: {status}"),
                    ));
                }
                break;
            }
            if header.len() > 8192 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ws handshake too large",
                ));
            }
        }
        Ok(sock)
    }

    fn next_rand(&mut self) -> u64 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        x
    }

    fn ws_key(&mut self) -> String {
        let a = self.next_rand().to_le_bytes();
        let b = self.next_rand().to_le_bytes();
        let mut key = [0u8; 16];
        key[..8].copy_from_slice(&a);
        key[8..].copy_from_slice(&b);
        b64_encode(&key)
    }

    fn read_progress(&mut self) -> io::Result<Option<CdpProgress>> {
        let v = self.evaluate(READ_STATE_JS)?;
        if v.pointer("/result/exceptionDetails").is_some() {
            return Ok(None);
        }
        let Some(value) = v
            .pointer("/result/result/value")
            .and_then(|x| x.as_str())
        else {
            return Ok(None);
        };
        if value.is_empty() {
            return Ok(None);
        }
        Ok(parse_progress_json(value))
    }

    fn evaluate(&mut self, expr: &str) -> io::Result<Value> {
        self.next_id += 1;
        let id = self.next_id;
        let req = serde_json::json!({
            "id": id,
            "method": "Runtime.evaluate",
            "params": { "expression": expr, "returnByValue": true }
        });
        self.send_frame(0x1, req.to_string().as_bytes())?;

        let mut msg_buf: Vec<u8> = Vec::new();
        let mut msg_is_text = false;
        loop {
            let (fin, opcode, payload) = self.read_frame()?;
            match opcode {
                0x9 => {
                    // ping → pong
                    self.send_frame(0xA, &payload)?;
                    continue;
                }
                0xA => continue,
                0x8 => {
                    return Err(io::Error::new(
                        io::ErrorKind::ConnectionAborted,
                        "ws closed by peer",
                    ));
                }
                0x1 => {
                    msg_buf.clear();
                    msg_buf.extend_from_slice(&payload);
                    msg_is_text = true;
                    if !fin {
                        continue;
                    }
                }
                0x0 => {
                    msg_buf.extend_from_slice(&payload);
                    if !fin {
                        continue;
                    }
                }
                _ => continue,
            }
            if !msg_is_text {
                msg_buf.clear();
                continue;
            }
            msg_is_text = false;
            let v: Value = match serde_json::from_slice(&msg_buf) {
                Ok(v) => v,
                Err(_) => {
                    msg_buf.clear();
                    continue;
                }
            };
            msg_buf.clear();
            if v.get("id").and_then(|x| x.as_u64()) != Some(id) {
                continue; // 忽略事件或迟到的其它响应
            }
            if let Some(err) = v.get("error") {
                return Err(io::Error::other(err.to_string()));
            }
            return Ok(v);
        }
    }

    fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> io::Result<()> {
        let mut frame = Vec::with_capacity(payload.len() + 14);
        frame.push(0x80 | (opcode & 0x0f));
        let len = payload.len();
        if len <= 125 {
            frame.push(0x80 | len as u8);
        } else if len <= u16::MAX as usize {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
        let mask = self.next_rand().to_le_bytes();
        frame.extend_from_slice(&mask[..4]);
        for (i, b) in payload.iter().enumerate() {
            frame.push(*b ^ mask[i & 3]);
        }
        self.stream.write_all(&frame)
    }

    fn read_frame(&mut self) -> io::Result<(bool, u8, Vec<u8>)> {
        let mut head = [0u8; 2];
        self.stream.read_exact(&mut head)?;
        let fin = head[0] & 0x80 != 0;
        let opcode = head[0] & 0x0f;
        let masked = head[1] & 0x80 != 0;
        let mut len = (head[1] & 0x7f) as usize;
        if len == 126 {
            let mut ext = [0u8; 2];
            self.stream.read_exact(&mut ext)?;
            len = u16::from_be_bytes(ext) as usize;
        } else if len == 127 {
            let mut ext = [0u8; 8];
            self.stream.read_exact(&mut ext)?;
            let n = u64::from_be_bytes(ext);
            if n > 1_048_576 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ws frame too large",
                ));
            }
            len = n as usize;
        }
        let mask = if masked {
            let mut m = [0u8; 4];
            self.stream.read_exact(&mut m)?;
            Some(m)
        } else {
            None
        };
        let mut payload = vec![0u8; len];
        self.stream.read_exact(&mut payload)?;
        if let Some(m) = mask {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= m[i & 3];
            }
        }
        Ok((fin, opcode, payload))
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn b64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(playing: bool) -> CdpProgress {
        CdpProgress {
            title: "晴天".into(),
            artist: "周杰伦".into(),
            pos_ms: 83_000,
            duration_ms: 269_000,
            playing,
            cover_url: None,
            theme_colors: Vec::new(),
            updated_at: Instant::now(),
        }
    }

    #[test]
    fn extrapolates_while_playing_and_freezes_when_paused() {
        assert_eq!(extrapolate_position(83_000, 269_000, true, 250), 83_250);
        assert_eq!(extrapolate_position(83_000, 269_000, false, 250), 83_000);
        assert_eq!(extrapolate_position(83_000, 269_000, true, 900_000), 269_000);
        assert_eq!(extrapolate_position(83_000, 0, true, 250), 0);
        // 暂停样本不会随时间推进
        assert_eq!(sample(false).current_position_ms(), 83_000);
    }

    #[test]
    fn parses_cdp_progress_json() {
        let raw = r#"{"title":"LUA NA PRAÇA","artist":"DJ Samir / DJ Zarek","pos_ms":27016,"dur_ms":88000,"playing":true,"coverUrl":"https://p4.music.126.net/abc==/1.jpg","themeColors":[[157,16,21],[69,7,9]]}"#;
        let p = parse_progress_json(raw).expect("should parse");
        assert_eq!(p.title, "LUA NA PRAÇA");
        assert_eq!(p.artist, "DJ Samir / DJ Zarek");
        assert_eq!(p.pos_ms, 27_016);
        assert_eq!(p.duration_ms, 88_000);
        assert!(p.playing);
        assert_eq!(p.cover_url.as_deref(), Some("https://p4.music.126.net/abc==/1.jpg"));
        assert_eq!(p.theme_colors, vec![[157, 16, 21], [69, 7, 9]]);
        // 旧格式没有封面字段也能正常解析
        let old = parse_progress_json(r#"{"title":"x","artist":"y","pos_ms":0,"dur_ms":1000,"playing":false}"#).unwrap();
        assert!(old.cover_url.is_none());
        assert!(old.theme_colors.is_empty());
        // 空标题、零时长、非 JSON 都返回 None
        assert!(parse_progress_json(r#"{"title":"","pos_ms":0,"dur_ms":1000,"playing":true}"#).is_none());
        assert!(parse_progress_json(r#"{"title":"x","pos_ms":0,"dur_ms":0,"playing":true}"#).is_none());
        assert!(parse_progress_json("not json").is_none());
    }

    #[test]
    fn base64_encodes_ws_key() {
        // RFC 6455 示例：16 字节 nonce 的 Base64
        assert_eq!(b64_encode(b"the sample nonce"), "dGhlIHNhbXBsZSBub25jZQ==");
        assert_eq!(b64_encode(b"f"), "Zg==");
        assert_eq!(b64_encode(b"fo"), "Zm8=");
        assert_eq!(b64_encode(b"foo"), "Zm9v");
    }

    /// 真实探针：读取本机网易云 CDP 进度 4 秒（需网易云带 --remote-debugging-port=9222 启动）
    /// 手动运行：cargo test netease_cdp_live_probe -- --ignored --nocapture
    #[test]
    #[ignore = "live probe：需要网易云带 --remote-debugging-port=9222 运行"]
    fn netease_cdp_live_probe() {
        let poller = ProgressPoller::start();
        let start = Instant::now();
        let mut last = None;
        while start.elapsed() < Duration::from_secs(4) {
            if let Some(s) = poller.poll() {
                last = s;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        match last {
            Some(s) => {
                println!(
                    "CDP PROGRESS: title={:?} artist={:?} state={} pos={}ms dur={}ms cover={:?} theme={:?}",
                    s.title,
                    s.artist,
                    if s.playing { "playing" } else { "paused" },
                    s.current_position_ms(),
                    s.duration_ms,
                    s.cover_url,
                    s.theme_colors
                );
                if let Some(p) = crate::cover::fetch_palette(s.cover_url.as_deref(), &s.theme_colors) {
                    println!("COVER PALETTE: name={:?} stops={:?}", p.name, p.stops);
                } else {
                    println!("COVER PALETTE: 取色失败");
                }
            }
            None => println!(
                "CDP PROGRESS: 没有读到（网易云没开调试端口 9222、没在播放或页面结构变化）"
            ),
        }
    }
}
