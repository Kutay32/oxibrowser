//! Güvenli favicon URL doğrulama, PNG/ICO çözümleme, sınırlı LRU önbellek ve monogram çizimi.

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};
use url::{Host, Url};

use crate::render::{draw_ui_text, fill_rounded_rect};
use crate::types::{Color, TextAlign};

pub const MAX_CACHED_FAVICONS: usize = 128;
pub const MAX_FAVICON_BYTES: usize = 64 * 1024;
pub const MAX_FAVICON_URL_LEN: usize = 1024;
pub const FAVICON_FAILURE_TTL: Duration = Duration::from_secs(60);
pub const FAVICON_MAX_IN_FLIGHT: usize = 16;

const FAVICON_WORKER_THREADS: usize = 2;

pub type FaviconFetchResult = (u32, String, Option<Arc<Pixmap>>);
pub type FaviconNotifier = Arc<dyn Fn() + Send + Sync>;

const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const ICO_MAGIC: &[u8; 4] = b"\x00\x00\x01\x00";
const MAX_ICON_DIM: u32 = 256;
const TARGET_DOWNSCALE_DIM: u32 = 64;

fn is_public_ipv4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    let is_this_network = octets[0] == 0;
    let is_cgnat = octets[0] == 100 && (64..=127).contains(&octets[1]);
    let is_ietf_protocol = octets[0] == 192 && octets[1] == 0 && octets[2] == 0;
    let is_benchmark = octets[0] == 198 && (octets[1] == 18 || octets[1] == 19);
    let is_reserved = octets[0] >= 240;
    !(is_this_network
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_documentation()
        || is_cgnat
        || is_ietf_protocol
        || is_benchmark
        || is_reserved)
}

fn is_public_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(mapped) = ip.to_ipv4_mapped() {
        return is_public_ipv4(mapped);
    }
    let segs = ip.segments();
    let seg0 = segs[0];
    let is_unique_local = (seg0 & 0xfe00) == 0xfc00; // fc00::/7
    let is_link_local = (seg0 & 0xffc0) == 0xfe80; // fe80::/10
    let is_doc = seg0 == 0x2001 && segs[1] == 0x0db8;
    let is_nat64 = segs[0] == 0x0064
        && segs[1] == 0xff9b
        && segs[2] == 0
        && segs[3] == 0
        && segs[4] == 0
        && segs[5] == 0; // 64:ff9b::/96
    let is_ipv4_compatible =
        segs[0] == 0 && segs[1] == 0 && segs[2] == 0 && segs[3] == 0 && segs[4] == 0 && segs[5] == 0; // ::a.b.c.d (includes :: and ::1)
    !(ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || is_unique_local
        || is_link_local
        || is_doc
        || is_nat64
        || is_ipv4_compatible)
}

/// Favicon indirme URL'sinin SSRF ve şema kurallarına uygun olup olmadığını denetler.
pub fn is_safe_favicon_url(raw: &str) -> bool {
    if raw.is_empty() || raw.len() > MAX_FAVICON_URL_LEN {
        return false;
    }
    if raw.chars().any(|c| c.is_control()) {
        return false;
    }
    let Ok(parsed) = Url::parse(raw) else {
        return false;
    };
    if parsed.scheme() != "https" || !parsed.has_authority() {
        return false;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }

    match parsed.host() {
        Some(Host::Ipv4(ip)) => is_public_ipv4(ip),
        Some(Host::Ipv6(ip)) => is_public_ipv6(ip),
        Some(Host::Domain(domain)) => {
            let trimmed = domain.trim_end_matches('.').to_ascii_lowercase();
            if trimmed.is_empty() {
                return false;
            }
            if trimmed == "localhost"
                || trimmed.ends_with(".localhost")
                || trimmed.ends_with(".local")
            {
                return false;
            }
            // Sayısal/IPv4 dizesi host olarak gelmişse tekrar kontrol et
            if let Ok(ip4) = trimmed.parse::<Ipv4Addr>() {
                return is_public_ipv4(ip4);
            }
            if let Ok(ip6) = trimmed.parse::<Ipv6Addr>() {
                return is_public_ipv6(ip6);
            }
            true
        }
        None => false,
    }
}

fn downscale_if_needed(pixmap: Pixmap) -> Option<Pixmap> {
    let w = pixmap.width();
    let h = pixmap.height();
    if w == 0 || h == 0 || w > MAX_ICON_DIM || h > MAX_ICON_DIM {
        return None;
    }
    if w <= TARGET_DOWNSCALE_DIM && h <= TARGET_DOWNSCALE_DIM {
        return Some(pixmap);
    }

    let mut dst = Pixmap::new(TARGET_DOWNSCALE_DIM, TARGET_DOWNSCALE_DIM)?;
    let sx = TARGET_DOWNSCALE_DIM as f32 / w as f32;
    let sy = TARGET_DOWNSCALE_DIM as f32 / h as f32;
    let paint = PixmapPaint {
        quality: FilterQuality::Bilinear,
        ..PixmapPaint::default()
    };
    dst.draw_pixmap(0, 0, pixmap.as_ref(), &paint, Transform::from_scale(sx, sy), None);
    Some(dst)
}

/// Decompression bomb koruması için `decode_png` öncesi PNG IHDR boyutlarını doğrular.
fn parse_png_ihdr_dimensions(slice: &[u8]) -> Option<(u32, u32)> {
    if slice.len() < 24 || !slice.starts_with(PNG_MAGIC) {
        return None;
    }
    let ihdr_len = u32::from_be_bytes([slice[8], slice[9], slice[10], slice[11]]);
    if ihdr_len != 13 || &slice[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([slice[16], slice[17], slice[18], slice[19]]);
    let height = u32::from_be_bytes([slice[20], slice[21], slice[22], slice[23]]);
    if width == 0 || height == 0 || width > MAX_ICON_DIM || height > MAX_ICON_DIM {
        return None;
    }
    Some((width, height))
}

/// Doğrudan PNG veya içine PNG gömülü ICO bayt dizisini güvenli biçimde çözer.
pub fn decode_favicon_png_or_ico(bytes: &[u8]) -> Option<Pixmap> {
    if bytes.is_empty() || bytes.len() > MAX_FAVICON_BYTES {
        return None;
    }

    if bytes.starts_with(PNG_MAGIC) {
        parse_png_ihdr_dimensions(bytes)?;
        let pixmap = Pixmap::decode_png(bytes).ok()?;
        return downscale_if_needed(pixmap);
    }

    if bytes.len() >= 6 && bytes.starts_with(ICO_MAGIC) {
        let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
        if count == 0 || count > 64 {
            return None;
        }
        let dir_end = 6usize.checked_add(count.checked_mul(16)?)?;
        if dir_end > bytes.len() {
            return None;
        }

        let mut best: Option<Pixmap> = None;
        let mut best_area: u64 = 0;

        for i in 0..count {
            let entry_start = 6 + i * 16;
            let size = u32::from_le_bytes([
                bytes[entry_start + 8],
                bytes[entry_start + 9],
                bytes[entry_start + 10],
                bytes[entry_start + 11],
            ]) as usize;
            let offset = u32::from_le_bytes([
                bytes[entry_start + 12],
                bytes[entry_start + 13],
                bytes[entry_start + 14],
                bytes[entry_start + 15],
            ]) as usize;

            let Some(end) = offset.checked_add(size) else {
                continue;
            };
            if size < PNG_MAGIC.len() || end > bytes.len() {
                continue;
            }
            let slice = &bytes[offset..end];
            if parse_png_ihdr_dimensions(slice).is_none() {
                continue;
            }
            if let Ok(decoded) = Pixmap::decode_png(slice) {
                let area = (decoded.width() as u64).saturating_mul(decoded.height() as u64);
                if decoded.width() > 0
                    && decoded.height() > 0
                    && decoded.width() <= MAX_ICON_DIM
                    && decoded.height() <= MAX_ICON_DIM
                    && area > best_area
                {
                    best_area = area;
                    best = Some(decoded);
                }
            }
        }

        return best.and_then(downscale_if_needed);
    }

    None
}

struct LruNode {
    key: Arc<str>,
    value: Arc<Pixmap>,
    prev: Option<usize>,
    next: Option<usize>,
}

/// Host bazlı sınırlı O(1) true-LRU favicon önbelleği (başarısızlıklar için kısa TTL negatif önbellekli).
pub struct FaviconCache {
    nodes: Vec<Option<LruNode>>,
    free: Vec<usize>,
    head: Option<usize>,
    tail: Option<usize>,
    entries: HashMap<Arc<str>, usize>,
    failed_order: VecDeque<String>,
    failed_entries: HashMap<String, Instant>,
    capacity: usize,
}

impl Default for FaviconCache {
    fn default() -> Self {
        Self::new()
    }
}

impl FaviconCache {
    pub fn new() -> Self {
        Self {
            nodes: Vec::new(),
            free: Vec::new(),
            head: None,
            tail: None,
            entries: HashMap::new(),
            failed_order: VecDeque::new(),
            failed_entries: HashMap::new(),
            capacity: MAX_CACHED_FAVICONS,
        }
    }

    fn normalize_host(host: &str) -> String {
        host.trim().trim_end_matches('.').to_ascii_lowercase()
    }

    fn normalize_host_cow(host: &str) -> Cow<'_, str> {
        let trimmed = host.trim().trim_end_matches('.');
        if !trimmed.bytes().any(|b| b.is_ascii_uppercase()) {
            Cow::Borrowed(trimmed)
        } else {
            Cow::Owned(trimmed.to_ascii_lowercase())
        }
    }

    fn remove_from_order(order: &mut VecDeque<String>, key: &str) {
        if let Some(pos) = order.iter().position(|k| k == key) {
            order.remove(pos);
        }
    }

    fn unlink(&mut self, idx: usize) {
        let (prev, next) = match self.nodes[idx].as_mut() {
            Some(node) => (node.prev.take(), node.next.take()),
            None => return,
        };
        match prev {
            Some(p) => {
                if let Some(p_node) = self.nodes[p].as_mut() {
                    p_node.next = next;
                }
            }
            None => self.head = next,
        }
        match next {
            Some(n) => {
                if let Some(n_node) = self.nodes[n].as_mut() {
                    n_node.prev = prev;
                }
            }
            None => self.tail = prev,
        }
    }

    fn push_back_idx(&mut self, idx: usize) {
        let prev_tail = self.tail;
        if let Some(node) = self.nodes[idx].as_mut() {
            node.prev = prev_tail;
            node.next = None;
        } else {
            return;
        }
        match prev_tail {
            Some(t) => {
                if let Some(t_node) = self.nodes[t].as_mut() {
                    t_node.next = Some(idx);
                }
            }
            None => self.head = Some(idx),
        }
        self.tail = Some(idx);
    }

    fn move_to_back(&mut self, idx: usize) {
        if self.tail == Some(idx) {
            return;
        }
        self.unlink(idx);
        self.push_back_idx(idx);
    }

    fn pop_front(&mut self) -> Option<LruNode> {
        let idx = self.head?;
        self.unlink(idx);
        let node = self.nodes[idx].take()?;
        self.free.push(idx);
        Some(node)
    }

    #[cfg(test)]
    fn mru_key(&self) -> Option<&str> {
        self.tail
            .and_then(|idx| self.nodes.get(idx)?.as_ref())
            .map(|n| n.key.as_ref())
    }

    /// LRU sırasını değiştirmeden ve tahsis yapmadan önbellekten okur.
    pub fn peek(&self, host: &str) -> Option<Arc<Pixmap>> {
        let key = Self::normalize_host_cow(host);
        let &idx = self.entries.get(key.as_ref())?;
        self.nodes.get(idx)?.as_ref().map(|n| Arc::clone(&n.value))
    }

    /// O(1) gerçek LRU erişimi: eşleşen girdiyi MRU ucuna taşır.
    pub fn get(&mut self, host: &str) -> Option<Arc<Pixmap>> {
        let key = Self::normalize_host_cow(host);
        let &idx = self.entries.get(key.as_ref())?;
        let value = self.nodes.get(idx)?.as_ref().map(|n| Arc::clone(&n.value))?;
        self.move_to_back(idx);
        Some(value)
    }

    pub fn insert(&mut self, host: &str, pixmap: Arc<Pixmap>) {
        let key = Self::normalize_host(host);
        if key.is_empty() || self.capacity == 0 {
            return;
        }
        if self.failed_entries.remove(&key).is_some() {
            Self::remove_from_order(&mut self.failed_order, &key);
        }
        if let Some(&idx) = self.entries.get(key.as_str()) {
            if self.nodes.get(idx).is_some_and(Option::is_some) {
                if let Some(Some(node)) = self.nodes.get_mut(idx) {
                    node.value = pixmap;
                }
                self.move_to_back(idx);
                return;
            }
            self.entries.remove(key.as_str());
        }
        if self.entries.len() >= self.capacity {
            if let Some(oldest) = self.pop_front() {
                self.entries.remove(oldest.key.as_ref());
            }
        }
        let arc_key: Arc<str> = Arc::from(key);
        let node = LruNode {
            key: Arc::clone(&arc_key),
            value: pixmap,
            prev: None,
            next: None,
        };
        let idx = if let Some(slot) = self.free.pop() {
            self.nodes[slot] = Some(node);
            slot
        } else {
            let slot = self.nodes.len();
            self.nodes.push(Some(node));
            slot
        };
        self.push_back_idx(idx);
        self.entries.insert(arc_key, idx);
    }

    pub fn insert_failure(&mut self, host: &str) {
        self.insert_failure_at(host, Instant::now(), FAVICON_FAILURE_TTL);
    }

    pub(crate) fn insert_failure_at(&mut self, host: &str, now: Instant, ttl: Duration) {
        let key = Self::normalize_host(host);
        if key.is_empty()
            || self.capacity == 0
            || ttl.is_zero()
            || self.entries.contains_key(key.as_str())
        {
            return;
        }
        let Some(expires_at) = now.checked_add(ttl) else {
            return;
        };
        if self.failed_entries.contains_key(&key) {
            Self::remove_from_order(&mut self.failed_order, &key);
        } else if self.failed_entries.len() >= self.capacity {
            self.prune_expired_failures_at(now);
            if self.failed_entries.len() >= self.capacity {
                if let Some(oldest) = self.failed_order.pop_front() {
                    self.failed_entries.remove(&oldest);
                }
            }
        }
        self.failed_order.push_back(key.clone());
        self.failed_entries.insert(key, expires_at);
    }

    pub fn is_failed(&mut self, host: &str) -> bool {
        self.is_failed_at(host, Instant::now())
    }

    pub(crate) fn is_failed_at(&mut self, host: &str, now: Instant) -> bool {
        let key = Self::normalize_host(host);
        let Some(&expires_at) = self.failed_entries.get(&key) else {
            return false;
        };
        if now < expires_at {
            true
        } else {
            self.failed_entries.remove(&key);
            Self::remove_from_order(&mut self.failed_order, &key);
            false
        }
    }

    fn prune_expired_failures_at(&mut self, now: Instant) {
        self.failed_entries.retain(|_, &mut expires_at| now < expires_at);
        self.failed_order
            .retain(|k| self.failed_entries.contains_key(k));
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.nodes.clear();
        self.free.clear();
        self.head = None;
        self.tail = None;
        self.entries.clear();
        self.failed_order.clear();
        self.failed_entries.clear();
    }
}

fn monogram_char(host: &str) -> char {
    let clean = host
        .trim()
        .to_lowercase();
    let stripped = clean.strip_prefix("www.").unwrap_or(&clean);
    stripped
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .unwrap_or('O')
}

fn monogram_bg(ch: char, incognito: bool, is_dark: bool) -> Color {
    if incognito {
        return if is_dark {
            Color::new(82, 72, 118, 255)
        } else {
            Color::new(102, 86, 152, 255)
        };
    }
    const PALETTE: &[(u8, u8, u8)] = &[
        (37, 99, 235),  // Blue
        (13, 148, 136), // Teal
        (217, 119, 6),  // Amber
        (225, 29, 72),  // Rose
        (124, 58, 237), // Purple
        (71, 85, 105),  // Slate
    ];
    let idx = (ch as usize) % PALETTE.len();
    let (r, g, b) = PALETTE[idx];
    Color::new(r, g, b, 255)
}

/// Önbellekteki favicon'u ölçekleyerek çizer; yoksa host baş harfinden deterministik bir rozet çizer.
#[allow(clippy::too_many_arguments)]
pub fn draw_favicon_or_monogram(
    pixmap: &mut Pixmap,
    host: &str,
    cached: Option<&Pixmap>,
    x: f32,
    y: f32,
    size: f32,
    incognito: bool,
    is_dark: bool,
) {
    if !x.is_finite() || !y.is_finite() || !size.is_finite() || size <= 0.0 {
        return;
    }

    if let Some(icon) = cached {
        if icon.width() > 0 && icon.height() > 0 {
            let sx = size / icon.width() as f32;
            let sy = size / icon.height() as f32;
            let paint = PixmapPaint {
                quality: FilterQuality::Bilinear,
                ..PixmapPaint::default()
            };
            let transform = Transform::from_scale(sx, sy).post_translate(x, y);
            pixmap.draw_pixmap(0, 0, icon.as_ref(), &paint, transform, None);
            return;
        }
    }

    let ch = monogram_char(host);
    let bg = monogram_bg(ch, incognito, is_dark);
    fill_rounded_rect(pixmap, x, y, size, size, size * 0.45, bg);

    let mut buf = [0u8; 4];
    let letter = ch.encode_utf8(&mut buf);
    let font_size = (size * 0.58).max(8.0);
    draw_ui_text(
        pixmap,
        letter,
        x,
        y + (size - font_size) * 0.35,
        size,
        font_size,
        Color::WHITE,
        TextAlign::Center,
    );
}

struct FaviconInFlightGuard(Arc<AtomicUsize>);

impl Drop for FaviconInFlightGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

/// Görev başarısız olsa, paniklese veya iptal edilse bile bekleme kaydının temizlenmesi için
/// sonuç kuyruğuna mutlaka bir kayıt (hata durumunda `None`) yazar, kilidi bırakır, sayacı düşürür
/// ve ardından (silahsizlandırılmadıysa) uyandırıcıyı çağırır.
struct FaviconCompletionGuard {
    tab_id: u32,
    host: String,
    results: Arc<Mutex<Vec<FaviconFetchResult>>>,
    on_complete: Option<FaviconNotifier>,
    finished: bool,
    in_flight: Option<FaviconInFlightGuard>,
}

impl FaviconCompletionGuard {
    fn push_and_notify(&mut self, icon: Option<Arc<Pixmap>>) {
        let entry = (self.tab_id, std::mem::take(&mut self.host), icon);
        {
            let mut out = self.results.lock().unwrap_or_else(|p| p.into_inner());
            out.push(entry);
        }
        // Release the in-flight slot and results lock before waking the event loop.
        self.in_flight.take();
        if let Some(notify) = self.on_complete.take() {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| notify()));
        }
    }

    fn complete(mut self, icon: Option<Arc<Pixmap>>) {
        self.finished = true;
        self.push_and_notify(icon);
    }

    fn disarm(mut self) {
        self.finished = true;
        self.on_complete = None;
    }
}

impl Drop for FaviconCompletionGuard {
    fn drop(&mut self) {
        if !self.finished {
            self.finished = true;
            self.push_and_notify(None);
        }
    }
}

const FAVICON_RETRY_INITIAL_BACKOFF: Duration = Duration::from_secs(1);
const FAVICON_RETRY_MAX_BACKOFF: Duration = Duration::from_secs(60);

/// Tembel başlatılan, sınırlı ve paylaşılan Tokio runtime + `reqwest::Client` favicon indiricisi.
pub struct FaviconFetcher {
    jobs: Option<std::sync::mpsc::SyncSender<(FaviconCompletionGuard, String)>>,
    in_flight: Arc<AtomicUsize>,
    max_in_flight: usize,
    init_failed: bool,
    consecutive_failures: u32,
    retry_after: Option<Instant>,
}

impl FaviconFetcher {
    pub fn new(max_in_flight: usize) -> Self {
        Self {
            jobs: None,
            in_flight: Arc::new(AtomicUsize::new(0)),
            max_in_flight,
            init_failed: false,
            consecutive_failures: 0,
            retry_after: None,
        }
    }

    pub fn init_failed(&self) -> bool {
        self.init_failed
    }

    fn compute_retry_backoff(consecutive_failures: u32) -> Duration {
        let shift = consecutive_failures.saturating_sub(1).min(6);
        let secs = FAVICON_RETRY_INITIAL_BACKOFF
            .as_secs()
            .saturating_mul(1u64 << shift)
            .min(FAVICON_RETRY_MAX_BACKOFF.as_secs());
        Duration::from_secs(secs)
    }

    fn record_worker_failure(&mut self, now: Instant) {
        self.init_failed = true;
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        let delay = Self::compute_retry_backoff(self.consecutive_failures);
        self.retry_after = now.checked_add(delay);
    }

    fn record_worker_ready(&mut self) {
        self.init_failed = false;
        self.consecutive_failures = 0;
        self.retry_after = None;
    }

    #[cfg(test)]
    fn has_worker(&self) -> bool {
        self.jobs.is_some()
    }

    #[cfg(test)]
    fn in_flight_count(&self) -> usize {
        self.in_flight.load(Ordering::Acquire)
    }

    fn try_acquire(&self) -> Option<FaviconInFlightGuard> {
        self.in_flight
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
                (cur < self.max_in_flight).then_some(cur + 1)
            })
            .ok()?;
        Some(FaviconInFlightGuard(self.in_flight.clone()))
    }

    // TLS ve runtime kurulurken UI beklemez. Kanal kapanınca bekleyen
    // işler de düşer ve tamamlanma koruyucuları bekleme kayıtlarını temizler.
    fn start_worker(&self) -> Option<std::sync::mpsc::SyncSender<(FaviconCompletionGuard, String)>> {
        let (tx, rx) = std::sync::mpsc::sync_channel::<(FaviconCompletionGuard, String)>(
            self.max_in_flight,
        );
        std::thread::Builder::new()
            .name("oxibrowser-favicon-queue".into())
            .spawn(move || {
                let Ok(runtime) = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(FAVICON_WORKER_THREADS)
                    .thread_name("oxibrowser-favicon")
                    .enable_all()
                    .build()
                else { return };
                let Some(client) = build_favicon_client() else { return };
                for (guard, url) in rx {
                    let client = client.clone();
                    Self::spawn_with_guard(&runtime, guard, async move {
                        let bytes = fetch_favicon_bytes_ssrf_safe(&client, &url).await;
                        bytes.and_then(|b| decode_favicon_png_or_ico(&b)).map(Arc::new)
                    });
                }
                runtime.shutdown_background();
            })
            .ok()?;
        Some(tx)
    }

    fn spawn_with_guard<F>(
        runtime: &tokio::runtime::Runtime,
        guard: FaviconCompletionGuard,
        fut: F,
    ) -> tokio::task::JoinHandle<()>
    where
        F: std::future::Future<Output = Option<Arc<Pixmap>>> + Send + 'static,
    {
        runtime.spawn(async move {
            let icon = fut.await;
            guard.complete(icon);
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_with_options<S>(
        &mut self,
        tab_id: u32,
        host: String,
        url: String,
        results: Arc<Mutex<Vec<FaviconFetchResult>>>,
        on_complete: Option<FaviconNotifier>,
        now: Instant,
        start_worker: S,
    ) -> bool
    where
        S: FnOnce(&Self) -> Option<std::sync::mpsc::SyncSender<(FaviconCompletionGuard, String)>>,
    {
        if !is_safe_favicon_url(&url) {
            return false;
        }
        if self.jobs.is_none() && self.retry_after.is_some_and(|until| now < until) {
            return false;
        }
        let Some(in_flight_guard) = self.try_acquire() else {
            return false;
        };
        if self.jobs.is_none() {
            let Some(tx) = start_worker(self) else {
                self.record_worker_failure(now);
                return false;
            };
            self.jobs = Some(tx);
        }
        let Some(jobs) = self.jobs.as_ref() else {
            self.record_worker_failure(now);
            return false;
        };
        let completion = FaviconCompletionGuard {
            tab_id,
            host,
            results,
            on_complete,
            finished: false,
            in_flight: Some(in_flight_guard),
        };
        match jobs.try_send((completion, url)) {
            Ok(()) => {
                self.record_worker_ready();
                true
            }
            Err(std::sync::mpsc::TrySendError::Full((guard, _))) => {
                // Worker yaşıyor ama kanal geçici olarak dolu: kanalı kapatma ve
                // host için sahte negatif önbellek sonucu üretme.
                self.record_worker_ready();
                guard.disarm();
                false
            }
            Err(std::sync::mpsc::TrySendError::Disconnected((guard, _))) => {
                self.jobs.take();
                self.record_worker_failure(now);
                guard.disarm();
                false
            }
        }
    }

    #[cfg(test)]
    fn spawn_with<S>(
        &mut self,
        tab_id: u32,
        host: String,
        url: String,
        results: Arc<Mutex<Vec<FaviconFetchResult>>>,
        now: Instant,
        start_worker: S,
    ) -> bool
    where
        S: FnOnce(&Self) -> Option<std::sync::mpsc::SyncSender<(FaviconCompletionGuard, String)>>,
    {
        self.spawn_with_options(tab_id, host, url, results, None, now, start_worker)
    }

    pub fn spawn_with_notifier(
        &mut self,
        tab_id: u32,
        host: String,
        url: String,
        results: Arc<Mutex<Vec<FaviconFetchResult>>>,
        on_complete: FaviconNotifier,
    ) -> bool {
        self.spawn_with_options(
            tab_id,
            host,
            url,
            results,
            Some(on_complete),
            Instant::now(),
            Self::start_worker,
        )
    }

    pub fn spawn(
        &mut self,
        tab_id: u32,
        host: String,
        url: String,
        results: Arc<Mutex<Vec<FaviconFetchResult>>>,
    ) -> bool {
        self.spawn_with_options(
            tab_id,
            host,
            url,
            results,
            None,
            Instant::now(),
            Self::start_worker,
        )
    }
}

fn build_favicon_client() -> Option<reqwest::Client> {
    let policy = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 3 {
            return attempt.stop();
        }
        if is_safe_favicon_url(attempt.url().as_str()) {
            attempt.follow()
        } else {
            attempt.stop()
        }
    });
    reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .redirect(policy)
        .build()
        .ok()
}

/// SSRF ve boyut sınırı (`<= MAX_FAVICON_BYTES`) korumalı favicon indirici.
/// Yönlendirmeler her adımda `is_safe_favicon_url` ile denetlenir.
async fn fetch_favicon_bytes_ssrf_safe(client: &reqwest::Client, url: &str) -> Option<Vec<u8>> {
    if !is_safe_favicon_url(url) {
        return None;
    }
    let mut resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    if !is_safe_favicon_url(resp.url().as_str()) {
        return None;
    }
    if let Some(len) = resp.content_length() {
        if len > MAX_FAVICON_BYTES as u64 {
            return None;
        }
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await.ok()? {
        if buf.len().saturating_add(chunk.len()) > MAX_FAVICON_BYTES {
            return None;
        }
        buf.extend_from_slice(&chunk);
    }
    Some(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_png(w: u32, h: u32) -> Vec<u8> {
        let mut p = Pixmap::new(w, h).unwrap();
        p.fill(tiny_skia::Color::from_rgba8(20, 120, 220, 255));
        p.encode_png().unwrap()
    }

    fn make_ico_with_png(png: &[u8], w: u8, h: u8) -> Vec<u8> {
        let mut ico = Vec::new();
        // ICONDIR
        ico.extend_from_slice(&0u16.to_le_bytes()); // reserved
        ico.extend_from_slice(&1u16.to_le_bytes()); // type = icon
        ico.extend_from_slice(&1u16.to_le_bytes()); // count = 1
        // ICONDIRENTRY (16 bytes)
        ico.push(w);
        ico.push(h);
        ico.push(0); // colors
        ico.push(0); // reserved
        ico.extend_from_slice(&1u16.to_le_bytes()); // planes
        ico.extend_from_slice(&32u16.to_le_bytes()); // bit count
        ico.extend_from_slice(&(png.len() as u32).to_le_bytes());
        ico.extend_from_slice(&22u32.to_le_bytes()); // offset = 6 + 16
        ico.extend_from_slice(png);
        ico
    }

    #[test]
    fn ssrf_blocks_unsafe_favicon_urls() {
        let blocked = [
            "",
            "http://example.com/favicon.ico",
            "https://user:pass@example.com/favicon.ico",
            "https://user@example.com/favicon.ico",
            "https://localhost/favicon.ico",
            "https://localhost./favicon.ico",
            "https://app.localhost/favicon.ico",
            "https://printer.local/favicon.ico",
            "https://127.0.0.1/favicon.ico",
            "https://127.1.2.3/favicon.ico",
            "https://10.0.0.1/favicon.ico",
            "https://192.168.1.1/favicon.ico",
            "https://172.16.0.5/favicon.ico",
            "https://172.31.255.254/favicon.ico",
            "https://169.254.169.254/latest/meta-data/",
            "https://0.0.0.0/favicon.ico",
            "https://0.1.2.3/favicon.ico",
            "https://100.64.0.1/favicon.ico",
            "https://192.0.0.1/favicon.ico",
            "https://198.18.0.1/favicon.ico",
            "https://198.19.255.254/favicon.ico",
            "https://224.0.0.1/favicon.ico",
            "https://255.255.255.255/favicon.ico",
            "https://[::1]/favicon.ico",
            "https://[::]/favicon.ico",
            "https://[::1.2.3.4]/favicon.ico",
            "https://[64:ff9b::127.0.0.1]/favicon.ico",
            "https://[64:ff9b::8.8.8.8]/favicon.ico",
            "https://[fc00::1]/favicon.ico",
            "https://[fd12:3456::1]/favicon.ico",
            "https://[fe80::1]/favicon.ico",
            "https://[::ffff:127.0.0.1]/favicon.ico",
            "https://[::ffff:169.254.169.254]/favicon.ico",
            "https://[::ffff:10.0.0.1]/favicon.ico",
            "https://example.com/a\nb.png",
        ];
        for url in blocked {
            assert!(!is_safe_favicon_url(url), "expected blocked: {url}");
        }

        let too_long = format!("https://example.com/{}", "a".repeat(MAX_FAVICON_URL_LEN));
        assert!(!is_safe_favicon_url(&too_long));
    }

    #[test]
    fn ssrf_allows_public_https_urls() {
        assert!(is_safe_favicon_url("https://github.com/favicon.ico"));
        assert!(is_safe_favicon_url("https://www.rust-lang.org/static/images/favicon-32x32.png"));
        assert!(is_safe_favicon_url("https://1.1.1.1/favicon.ico"));
        assert!(is_safe_favicon_url("https://[2606:4700:4700::1111]/favicon.ico"));
    }

    #[test]
    fn decode_png_ico_and_downscale() {
        let png16 = make_png(16, 16);
        let decoded = decode_favicon_png_or_ico(&png16).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (16, 16));

        let ico = make_ico_with_png(&png16, 16, 16);
        let decoded_ico = decode_favicon_png_or_ico(&ico).unwrap();
        assert_eq!((decoded_ico.width(), decoded_ico.height()), (16, 16));

        let png128 = make_png(128, 128);
        let downscaled = decode_favicon_png_or_ico(&png128).unwrap();
        assert_eq!((downscaled.width(), downscaled.height()), (64, 64));
    }

    #[test]
    fn decode_rejects_corrupt_and_oversized() {
        assert!(decode_favicon_png_or_ico(&[]).is_none());
        assert!(decode_favicon_png_or_ico(b"not an image").is_none());

        let huge = vec![0u8; MAX_FAVICON_BYTES + 1];
        assert!(decode_favicon_png_or_ico(&huge).is_none());

        // Truncated ICO
        assert!(decode_favicon_png_or_ico(&[0, 0, 1, 0, 5, 0]).is_none());

        // Overflowing ICO offset
        let mut bad_ico = vec![0, 0, 1, 0, 1, 0];
        bad_ico.extend_from_slice(&[16, 16, 0, 0, 1, 0, 32, 0]);
        bad_ico.extend_from_slice(&100u32.to_le_bytes());
        bad_ico.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_favicon_png_or_ico(&bad_ico).is_none());

        // Dimension > 256 rejected
        let png300 = make_png(300, 300);
        assert!(decode_favicon_png_or_ico(&png300).is_none());

        // Decompression bomb: 16384x16384 IHDR in a tiny fake PNG rejected before decode_png
        let mut bomb = Vec::new();
        bomb.extend_from_slice(PNG_MAGIC);
        bomb.extend_from_slice(&13u32.to_be_bytes());
        bomb.extend_from_slice(b"IHDR");
        bomb.extend_from_slice(&16384u32.to_be_bytes());
        bomb.extend_from_slice(&16384u32.to_be_bytes());
        bomb.extend_from_slice(&[8, 6, 0, 0, 0]); // bit depth, color type, comp, filter, interlace
        assert_eq!(parse_png_ihdr_dimensions(&bomb), None);
        assert!(decode_favicon_png_or_ico(&bomb).is_none());
        let bomb_ico = make_ico_with_png(&bomb, 0, 0);
        assert!(decode_favicon_png_or_ico(&bomb_ico).is_none());
    }

    #[test]
    fn lru_cache_evicts_least_recently_used() {
        let mut cache = FaviconCache::new();
        assert!(cache.is_empty());
        let icon = Arc::new(Pixmap::new(16, 16).unwrap());

        for i in 0..MAX_CACHED_FAVICONS {
            cache.insert(&format!("site{i}.example"), Arc::clone(&icon));
        }
        assert_eq!(cache.len(), MAX_CACHED_FAVICONS);

        // site0'a eriş → en yeni olsun, site1 düşsün
        assert!(cache.get("SITE0.EXAMPLE.").is_some());
        cache.insert("new.example", Arc::clone(&icon));

        assert_eq!(cache.len(), MAX_CACHED_FAVICONS);
        assert!(cache.get("site0.example").is_some());
        assert!(cache.get("site1.example").is_none());
        assert!(cache.get("new.example").is_some());

        cache.clear();
        assert!(cache.is_empty());
    }

    #[test]
    fn peek_preserves_lru_order_and_get_short_circuits_mru() {
        let mut cache = FaviconCache::new();
        let icon = Arc::new(Pixmap::new(16, 16).unwrap());
        for i in 0..MAX_CACHED_FAVICONS {
            cache.insert(&format!("site{i}.example"), Arc::clone(&icon));
        }

        // peek() site0'ı MRU'ya taşımamalı; yeni kayıt eklendiğinde site0 düşmeli.
        assert!(cache.peek("SITE0.EXAMPLE.").is_some());
        cache.insert("after-peek.example", Arc::clone(&icon));
        assert!(cache.peek("site0.example").is_none());
        assert!(cache.peek("site1.example").is_some());

        // MRU ucundaki kayıt üzerinde get() sırayı değiştirmeden dönmeli.
        let mru_before = cache.mru_key().map(str::to_owned);
        assert!(cache.get("AFTER-PEEK.EXAMPLE.").is_some());
        assert_eq!(cache.mru_key().map(str::to_owned), mru_before);
    }

    #[test]
    fn lru_cache_o1_promotions_overwrites_and_slot_reuse() {
        let mut cache = FaviconCache::new();
        let make_icon = |r: u8| {
            let mut p = Pixmap::new(1, 1).unwrap();
            p.fill(tiny_skia::Color::from_rgba8(r, 0, 0, 255));
            Arc::new(p)
        };

        for i in 0..MAX_CACHED_FAVICONS {
            cache.insert(&format!("h{i}.example"), make_icon(i as u8));
        }
        assert_eq!(cache.nodes.len(), MAX_CACHED_FAVICONS);
        assert_eq!(cache.free.len(), 0);

        // Promote head (h0), middle (h64), and tail (h127 -> unchanged).
        assert!(cache.get("h0.example").is_some());
        assert_eq!(cache.mru_key(), Some("h0.example"));
        assert!(cache.get("H64.EXAMPLE.").is_some());
        assert_eq!(cache.mru_key(), Some("h64.example"));
        assert!(cache.get("h64.example").is_some());
        assert_eq!(cache.mru_key(), Some("h64.example"));

        // Overwrite existing entry updates pixel and promotes without evicting h1.
        cache.insert("h1.example", make_icon(250));
        assert_eq!(cache.mru_key(), Some("h1.example"));
        assert_eq!(cache.peek("h1.example").unwrap().pixel(0, 0).unwrap().red(), 250);
        assert!(cache.peek("h2.example").is_some());
        assert_eq!(cache.len(), MAX_CACHED_FAVICONS);

        // peek() on LRU (h2) does not promote it; next insert evicts h2 and reuses its slot.
        assert!(cache.peek("h2.example").is_some());
        cache.insert("new.example", make_icon(251));
        assert!(cache.peek("h2.example").is_none());
        assert!(cache.peek("h3.example").is_some());
        assert_eq!(cache.nodes.len(), MAX_CACHED_FAVICONS);
        assert_eq!(cache.free.len(), 0);

        // clear() resets list links and slot pool completely.
        cache.clear();
        assert!(cache.is_empty());
        assert!(cache.head.is_none());
        assert!(cache.tail.is_none());
        assert!(cache.nodes.is_empty());
        assert!(cache.free.is_empty());
    }

    #[test]
    fn negative_cache_respects_short_ttl_and_clears_on_success() {
        let mut cache = FaviconCache::new();
        let now = Instant::now();
        let icon = Arc::new(Pixmap::new(16, 16).unwrap());

        assert!(FAVICON_FAILURE_TTL > Duration::ZERO);
        assert!(FAVICON_FAILURE_TTL <= Duration::from_secs(120));

        cache.insert_failure_at("BAD.EXAMPLE.", now, FAVICON_FAILURE_TTL);
        assert!(cache.is_failed_at("bad.example", now));
        assert!(cache.is_failed_at("bad.example", now + FAVICON_FAILURE_TTL - Duration::from_millis(1)));
        assert!(!cache.is_failed_at("bad.example", now + FAVICON_FAILURE_TTL));

        // Başarılı kayıt negatif kaydı temizler ve üzerine başarısızlık yazılmaz.
        cache.insert_failure_at("recover.example", now, FAVICON_FAILURE_TTL);
        assert!(cache.is_failed_at("recover.example", now));
        cache.insert("RECOVER.EXAMPLE", Arc::clone(&icon));
        assert!(!cache.is_failed_at("recover.example", now));
        cache.insert_failure_at("recover.example", now, FAVICON_FAILURE_TTL);
        assert!(!cache.is_failed_at("recover.example", now));
        assert!(cache.get("recover.example").is_some());

        // clear() negatif kayıtları da temizler.
        cache.insert_failure_at("other.example", now, FAVICON_FAILURE_TTL);
        cache.clear();
        assert!(!cache.is_failed_at("other.example", now));
    }

    #[test]
    fn negative_cache_is_bounded_and_prunes_expired_entries() {
        let mut cache = FaviconCache::new();
        let start = Instant::now();
        let short = Duration::from_secs(5);
        let long = Duration::from_secs(60);

        cache.insert_failure_at("expiring.example", start, short);
        for i in 1..MAX_CACHED_FAVICONS {
            cache.insert_failure_at(&format!("fail{i}.example"), start, long);
        }
        assert_eq!(cache.failed_entries.len(), MAX_CACHED_FAVICONS);

        // Süresi dolmuş girdi budandığı için aktif fail1 korunur.
        let later = start + short;
        cache.insert_failure_at("fresh.example", later, long);
        assert_eq!(cache.failed_entries.len(), MAX_CACHED_FAVICONS);
        assert!(!cache.is_failed_at("expiring.example", later));
        assert!(cache.is_failed_at("fail1.example", later));
        assert!(cache.is_failed_at("fresh.example", later));
    }

    #[test]
    fn draw_favicon_and_monogram_render_pixels() {
        let mut canvas = Pixmap::new(64, 32).unwrap();
        let mut icon = Pixmap::new(16, 16).unwrap();
        icon.fill(tiny_skia::Color::from_rgba8(16, 185, 129, 255));

        draw_favicon_or_monogram(&mut canvas, "www.github.com", None, 4.0, 8.0, 16.0, false, false);
        assert!(canvas.pixel(12, 16).unwrap().alpha() > 0);

        draw_favicon_or_monogram(&mut canvas, "gizli.example", Some(&icon), 28.0, 8.0, 16.0, true, true);
        let px = canvas.pixel(36, 16).unwrap();
        assert_eq!((px.red(), px.green(), px.blue()), (16, 185, 129));
    }

    #[test]
    fn favicon_fetcher_is_lazy_rejects_unsafe_urls_and_enforces_bound() {
        let results = Arc::new(Mutex::new(Vec::new()));
        let mut fetcher = FaviconFetcher::new(FAVICON_MAX_IN_FLIGHT);
        assert!(!fetcher.has_worker());

        assert!(!fetcher.spawn(
            1,
            "example.com".to_string(),
            "http://example.com/favicon.ico".to_string(),
            results.clone()
        ));
        assert!(!fetcher.spawn(
            1,
            "127.0.0.1".to_string(),
            "https://127.0.0.1/favicon.ico".to_string(),
            results.clone()
        ));
        assert!(!fetcher.has_worker());
        assert_eq!(fetcher.in_flight_count(), 0);

        let mut capped = FaviconFetcher::new(0);
        assert!(!capped.spawn(
            1,
            "example.com".to_string(),
            "https://example.com/favicon.ico".to_string(),
            results
        ));
        assert!(!capped.has_worker());
        assert_eq!(capped.in_flight_count(), 0);
    }

    #[test]
    fn favicon_completion_guard_clears_pending_on_panic_and_failure() {
        let in_flight = Arc::new(AtomicUsize::new(1));
        let results = Arc::new(Mutex::new(Vec::new()));
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        let panic_guard = FaviconCompletionGuard {
            tab_id: 7,
            host: "panic.example".to_string(),
            results: Arc::clone(&results),
            on_complete: None,
            finished: false,
            in_flight: Some(FaviconInFlightGuard(Arc::clone(&in_flight))),
        };
        let handle = FaviconFetcher::spawn_with_guard(&rt, panic_guard, async move {
            panic!("simulated favicon worker panic");
        });
        assert!(rt.block_on(handle).unwrap_err().is_panic());
        assert_eq!(in_flight.load(Ordering::Acquire), 0);
        {
            let mut out = results.lock().unwrap();
            assert_eq!(out.len(), 1);
            assert_eq!(out[0].0, 7);
            assert_eq!(out[0].1, "panic.example");
            assert!(out[0].2.is_none());
            out.clear();
        }

        in_flight.store(1, Ordering::Release);
        let none_guard = FaviconCompletionGuard {
            tab_id: 8,
            host: "failed.example".to_string(),
            results: Arc::clone(&results),
            on_complete: None,
            finished: false,
            in_flight: Some(FaviconInFlightGuard(Arc::clone(&in_flight))),
        };
        let handle = FaviconFetcher::spawn_with_guard(&rt, none_guard, async move { None });
        rt.block_on(handle).unwrap();
        assert_eq!(in_flight.load(Ordering::Acquire), 0);
        {
            let mut out = results.lock().unwrap();
            assert_eq!(out.len(), 1);
            assert_eq!(out[0].0, 8);
            assert_eq!(out[0].1, "failed.example");
            assert!(out[0].2.is_none());
            out.clear();
        }

        in_flight.store(1, Ordering::Release);
        {
            let _dropped = FaviconCompletionGuard {
                tab_id: 9,
                host: "dropped.example".to_string(),
                results: Arc::clone(&results),
                on_complete: None,
                finished: false,
                in_flight: Some(FaviconInFlightGuard(Arc::clone(&in_flight))),
            };
        }
        assert_eq!(in_flight.load(Ordering::Acquire), 0);
        let out = results.lock().unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, 9);
        assert_eq!(out[0].1, "dropped.example");
        assert!(out[0].2.is_none());
    }

    #[test]
    fn favicon_notifier_fires_after_push_and_unlock_and_skips_disarmed_or_failed_send() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let results = Arc::new(Mutex::new(Vec::new()));
        let wakes = Arc::new(AtomicUsize::new(0));
        let in_flight = Arc::new(AtomicUsize::new(0));

        // Notifier locks `results` directly: succeeds only if result is queued,
        // mutex is unlocked, and in_flight is decremented before notification.
        let make_notifier = |expected_host: &'static str, wakes: &Arc<AtomicUsize>, results: &Arc<Mutex<Vec<FaviconFetchResult>>>, in_flight: &Arc<AtomicUsize>| -> FaviconNotifier {
            let wakes = Arc::clone(wakes);
            let results = Arc::clone(results);
            let in_flight = Arc::clone(in_flight);
            Arc::new(move || {
                assert_eq!(in_flight.load(Ordering::Acquire), 0);
                let mut out = results.try_lock().expect("results lock must be released before notify");
                assert_eq!(out.len(), 1);
                assert_eq!(out[0].1, expected_host);
                out.clear();
                wakes.fetch_add(1, Ordering::AcqRel);
            })
        };

        // 1) Normal completion wakes once after push & unlock.
        in_flight.store(1, Ordering::Release);
        let guard = FaviconCompletionGuard {
            tab_id: 1,
            host: "ok.example".to_string(),
            results: Arc::clone(&results),
            on_complete: Some(make_notifier("ok.example", &wakes, &results, &in_flight)),
            finished: false,
            in_flight: Some(FaviconInFlightGuard(Arc::clone(&in_flight))),
        };
        guard.complete(None);
        assert_eq!(wakes.load(Ordering::Acquire), 1);

        // 2) Worker task panic wakes once via Drop after queuing None.
        in_flight.store(1, Ordering::Release);
        let panic_guard = FaviconCompletionGuard {
            tab_id: 2,
            host: "panic.example".to_string(),
            results: Arc::clone(&results),
            on_complete: Some(make_notifier("panic.example", &wakes, &results, &in_flight)),
            finished: false,
            in_flight: Some(FaviconInFlightGuard(Arc::clone(&in_flight))),
        };
        let handle = FaviconFetcher::spawn_with_guard(&rt, panic_guard, async move {
            panic!("boom");
        });
        assert!(rt.block_on(handle).unwrap_err().is_panic());
        assert_eq!(wakes.load(Ordering::Acquire), 2);

        // 3) Queued guard dropped when worker exits early wakes once.
        in_flight.store(1, Ordering::Release);
        {
            let _dropped = FaviconCompletionGuard {
                tab_id: 3,
                host: "drop.example".to_string(),
                results: Arc::clone(&results),
                on_complete: Some(make_notifier("drop.example", &wakes, &results, &in_flight)),
                finished: false,
                in_flight: Some(FaviconInFlightGuard(Arc::clone(&in_flight))),
            };
        }
        assert_eq!(wakes.load(Ordering::Acquire), 3);

        // 4) Disarmed guard, launch failure, full channel, and disconnected channel never wake.
        let never_wakes = Arc::new(AtomicUsize::new(0));
        let never_notify: FaviconNotifier = {
            let never_wakes = Arc::clone(&never_wakes);
            Arc::new(move || {
                never_wakes.fetch_add(1, Ordering::AcqRel);
            })
        };
        in_flight.store(1, Ordering::Release);
        let disarmed = FaviconCompletionGuard {
            tab_id: 4,
            host: "disarm.example".to_string(),
            results: Arc::clone(&results),
            on_complete: Some(Arc::clone(&never_notify)),
            finished: false,
            in_flight: Some(FaviconInFlightGuard(Arc::clone(&in_flight))),
        };
        disarmed.disarm();
        assert_eq!(in_flight.load(Ordering::Acquire), 0);
        assert!(results.lock().unwrap().is_empty());

        let mut fetcher = FaviconFetcher::new(1);
        let t0 = Instant::now();
        assert!(!fetcher.spawn_with_options(
            5,
            "fail.example".to_string(),
            "https://fail.example/favicon.ico".to_string(),
            Arc::clone(&results),
            Some(Arc::clone(&never_notify)),
            t0,
            |_| None,
        ));
        let t1 = t0 + Duration::from_secs(1);
        let (full_tx, full_rx) = std::sync::mpsc::sync_channel(0);
        assert!(!fetcher.spawn_with_options(
            6,
            "full.example".to_string(),
            "https://full.example/favicon.ico".to_string(),
            Arc::clone(&results),
            Some(Arc::clone(&never_notify)),
            t1,
            |_| Some(full_tx.clone()),
        ));
        drop(full_rx);
        fetcher.jobs.take();
        assert!(!fetcher.spawn_with_options(
            7,
            "disc.example".to_string(),
            "https://disc.example/favicon.ico".to_string(),
            Arc::clone(&results),
            Some(Arc::clone(&never_notify)),
            t1,
            |_| {
                let (tx, rx) = std::sync::mpsc::sync_channel(1);
                drop(rx);
                Some(tx)
            },
        ));
        assert_eq!(never_wakes.load(Ordering::Acquire), 0);
        assert!(results.lock().unwrap().is_empty());
    }

    #[test]
    fn favicon_fetcher_backs_off_on_launch_and_disconnect_and_keeps_worker_when_full() {
        let results = Arc::new(Mutex::new(Vec::new()));
        let mut fetcher = FaviconFetcher::new(2);
        let t0 = Instant::now();
        let mut launches = 0usize;

        // 1) Launch failure triggers exponential backoff (1s, then 2s).
        assert!(!fetcher.spawn_with(
            1,
            "a.example".to_string(),
            "https://a.example/favicon.ico".to_string(),
            results.clone(),
            t0,
            |_| {
                launches += 1;
                None
            },
        ));
        assert!(fetcher.init_failed());
        assert_eq!(launches, 1);
        assert_eq!(fetcher.in_flight_count(), 0);
        assert!(results.lock().unwrap().is_empty());

        // Inside 1s window: starter is not invoked again.
        assert!(!fetcher.spawn_with(
            1,
            "b.example".to_string(),
            "https://b.example/favicon.ico".to_string(),
            results.clone(),
            t0 + Duration::from_millis(999),
            |_| {
                launches += 1;
                None
            },
        ));
        assert_eq!(launches, 1);
        assert!(fetcher.init_failed());

        // At 1s: retries once; failing again doubles backoff to 2s.
        let t1 = t0 + Duration::from_secs(1);
        assert!(!fetcher.spawn_with(
            1,
            "c.example".to_string(),
            "https://c.example/favicon.ico".to_string(),
            results.clone(),
            t1,
            |_| {
                launches += 1;
                None
            },
        ));
        assert_eq!(launches, 2);

        // Inside 2s window: skipped.
        assert!(!fetcher.spawn_with(
            1,
            "d.example".to_string(),
            "https://d.example/favicon.ico".to_string(),
            results.clone(),
            t1 + Duration::from_millis(1999),
            |_| {
                launches += 1;
                None
            },
        ));
        assert_eq!(launches, 2);

        // 2) Disconnected worker clears jobs, records backoff, emits no spurious result, and frees slot.
        let t2 = t1 + Duration::from_secs(2);
        assert!(!fetcher.spawn_with(
            1,
            "disc.example".to_string(),
            "https://disc.example/favicon.ico".to_string(),
            results.clone(),
            t2,
            |_| {
                launches += 1;
                let (tx, rx) = std::sync::mpsc::sync_channel(1);
                drop(rx);
                Some(tx)
            },
        ));
        assert_eq!(launches, 3);
        assert!(!fetcher.has_worker());
        assert!(fetcher.init_failed());
        assert_eq!(fetcher.in_flight_count(), 0);
        assert!(results.lock().unwrap().is_empty());

        // Backoff is now 4s.
        assert!(!fetcher.spawn_with(
            1,
            "wait.example".to_string(),
            "https://wait.example/favicon.ico".to_string(),
            results.clone(),
            t2 + Duration::from_millis(3999),
            |_| {
                launches += 1;
                None
            },
        ));
        assert_eq!(launches, 3);

        // 3) Full channel keeps worker alive without setting init_failed or pushing failure results.
        let t3 = t2 + Duration::from_secs(4);
        let (full_tx, full_rx) = std::sync::mpsc::sync_channel(0);
        assert!(!fetcher.spawn_with(
            1,
            "full.example".to_string(),
            "https://full.example/favicon.ico".to_string(),
            results.clone(),
            t3,
            |_| {
                launches += 1;
                Some(full_tx.clone())
            },
        ));
        assert_eq!(launches, 4);
        assert!(fetcher.has_worker());
        assert!(!fetcher.init_failed());
        assert_eq!(fetcher.consecutive_failures, 0);
        assert!(fetcher.retry_after.is_none());
        assert_eq!(fetcher.in_flight_count(), 0);
        assert!(results.lock().unwrap().is_empty());
        drop(full_rx);

        // 4) Healthy worker clears failure state and resets backoff.
        let (live_tx, live_rx) = std::sync::mpsc::sync_channel(1);
        fetcher.jobs = Some(live_tx);
        assert!(fetcher.spawn_with(
            2,
            "ok.example".to_string(),
            "https://ok.example/favicon.ico".to_string(),
            results.clone(),
            t3,
            |_| panic!("existing live worker must be reused"),
        ));
        assert!(!fetcher.init_failed());
        assert_eq!(fetcher.consecutive_failures, 0);
        assert!(fetcher.retry_after.is_none());
        let (guard, url) = live_rx.try_recv().unwrap();
        assert_eq!(url, "https://ok.example/favicon.ico");
        guard.complete(None);
        assert_eq!(fetcher.in_flight_count(), 0);
        assert_eq!(results.lock().unwrap().len(), 1);

        // Backoff cap check.
        assert_eq!(FaviconFetcher::compute_retry_backoff(1), Duration::from_secs(1));
        assert_eq!(FaviconFetcher::compute_retry_backoff(2), Duration::from_secs(2));
        assert_eq!(FaviconFetcher::compute_retry_backoff(7), FAVICON_RETRY_MAX_BACKOFF);
        assert_eq!(FaviconFetcher::compute_retry_backoff(100), FAVICON_RETRY_MAX_BACKOFF);
    }

    #[test]
    fn panicking_notifier_on_drop_releases_permit_and_queues_failure() {
        let in_flight = Arc::new(AtomicUsize::new(1));
        let results = Arc::new(Mutex::new(Vec::new()));
        let called = Arc::new(AtomicUsize::new(0));
        let notify: FaviconNotifier = {
            let called = Arc::clone(&called);
            Arc::new(move || {
                called.fetch_add(1, Ordering::AcqRel);
                panic!("simulated notifier panic");
            })
        };

        {
            let _dropped = FaviconCompletionGuard {
                tab_id: 11,
                host: "notify-panic.example".to_string(),
                results: Arc::clone(&results),
                on_complete: Some(notify),
                finished: false,
                in_flight: Some(FaviconInFlightGuard(Arc::clone(&in_flight))),
            };
        }

        assert_eq!(called.load(Ordering::Acquire), 1);
        assert_eq!(in_flight.load(Ordering::Acquire), 0);
        let out = results.lock().unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, 11);
        assert_eq!(out[0].1, "notify-panic.example");
        assert!(out[0].2.is_none());
    }
}
