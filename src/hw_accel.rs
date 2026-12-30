//! Donanım hızlandırma profilleri, arka plan sekme uyutma (Memory Saver)
//! ve birleştirilmiş asenkron disk yazıcı (`AsyncProfileWriter`).

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

/// `wry 0.55.1` içinde `with_additional_browser_args` çağrıldığında varsayılan
/// bayraklar ezilir; bu nedenle tüm profiller bu birleşik bayrağı korur.
pub const WRY_DEFAULT_DISABLE_FEATURES: &str =
    "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection";

/// Privacy Sandbox / FLEDGE / Topics API bayraklarını kapatmak için devre dışı bırakılan özellikler.
pub const PRIVACY_SANDBOX_DISABLE_FEATURES: &str =
    "PrivacySandboxAdsAPIsOverride,Topics,Fledge,InterestGroupStorage";

/// WebView2 donanım hızlandırma ve kaynak bütçesi profili.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum HwAccelProfile {
    /// Dengeli GPU raster, DXVA video çözme, zero-copy, BFCache ve yoğun uyandırma kısıtlama.
    #[default]
    Auto,
    /// Maksimum GPU hızlandırma ve daha yüksek renderer süreç sınırı.
    PerformanceGpu,
    /// 15 yıllık bilgisayarlar (2–4 GB RAM, eski GPU, 5400 RPM HDD) için optimize edilmiş profil.
    LowEnd15Yr,
    /// Bozuk eski GPU sürücüleri için güvenli yazılımsal render modu.
    SoftwareSafe,
}

impl HwAccelProfile {
    pub const ALL: [Self; 4] = [
        Self::Auto,
        Self::PerformanceGpu,
        Self::LowEnd15Yr,
        Self::SoftwareSafe,
    ];

    pub fn label_tr(&self) -> &'static str {
        match self {
            Self::Auto => "Otomatik (Dengeli)",
            Self::PerformanceGpu => "Yüksek GPU Performansı",
            Self::LowEnd15Yr => "Düşük Donanım (15 Yıllık PC)",
            Self::SoftwareSafe => "Güvenli Yazılım Modu",
        }
    }

    pub fn description_tr(&self) -> &'static str {
        match self {
            Self::Auto => {
                "Dengeli GPU rasterization, DXVA video çözme, zero-copy, BFCache ve arka plan zamanlayıcı kısıtlama (limit: 4)."
            }
            Self::PerformanceGpu => {
                "Maksimum GPU hızlandırma, Canvas OOP rasterization, blocklist geçersiz kılma ve yüksek süreç limiti (limit: 6)."
            }
            Self::LowEnd15Yr => {
                "2–4 GB RAM ve eski HDD'ler için: düşük renderer limiti (2), 512 MB JS yığın tavanı, 100 MB disk önbelleği."
            }
            Self::SoftwareSafe => {
                "Sorunlu GPU sürücülerinde çökmeleri önlemek için GPU compositing kapalı güvenli mod (limit: 2)."
            }
        }
    }

    pub fn default_sleep_minutes(&self) -> u16 {
        match self {
            Self::Auto => 15,
            Self::PerformanceGpu => 30,
            Self::LowEnd15Yr => 5,
            Self::SoftwareSafe => 10,
        }
    }

    pub fn additional_browser_args(&self) -> String {
        match self {
            Self::Auto => format!(
                "{WRY_DEFAULT_DISABLE_FEATURES} --enable-gpu-rasterization --enable-zero-copy --enable-accelerated-video-decode --enable-features=BackForwardCache,IntensiveWakeUpThrottling --renderer-process-limit=4"
            ),
            Self::PerformanceGpu => format!(
                "{WRY_DEFAULT_DISABLE_FEATURES} --enable-gpu-rasterization --enable-zero-copy --enable-accelerated-video-decode --ignore-gpu-blocklist --enable-features=CanvasOopRasterization,BackForwardCache --renderer-process-limit=6"
            ),
            Self::LowEnd15Yr => format!(
                "{WRY_DEFAULT_DISABLE_FEATURES} --enable-accelerated-video-decode --enable-features=BackForwardCache,IntensiveWakeUpThrottling,QuickIntensiveWakeUpThrottlingAfterLoading --renderer-process-limit=2 --js-flags=--max-old-space-size=512 --disk-cache-size=104857600"
            ),
            Self::SoftwareSafe => format!(
                "{WRY_DEFAULT_DISABLE_FEATURES} --disable-gpu --disable-gpu-compositing --renderer-process-limit=2"
            ),
        }
    }
}

/// Donanım hızlandırma, Privacy Sandbox kapatma ve Güvenli DNS (DoH) bayraklarını
/// tek bir `--disable-features=...` ve en fazla bir `--enable-features=...` bayrağında birleştirir.
/// (Chromium tekrarlanan `--disable-features` / `--enable-features` bayraklarını ezer.)
pub fn build_browser_launch_args(
    hw: HwAccelProfile,
    dns: crate::dns::DnsProvider,
) -> String {
    let base = hw.additional_browser_args();

    let mut other_tokens: Vec<&str> = Vec::new();
    let mut disabled_features: Vec<&str> = Vec::new();
    let mut enabled_features: Vec<&str> = Vec::new();
    for token in base.split_whitespace() {
        if let Some(list) = token.strip_prefix("--disable-features=") {
            for feat in list.split(',').filter(|s| !s.is_empty()) {
                if !disabled_features.contains(&feat) {
                    disabled_features.push(feat);
                }
            }
        } else if let Some(list) = token.strip_prefix("--enable-features=") {
            for feat in list.split(',').filter(|s| !s.is_empty()) {
                if !enabled_features.contains(&feat) {
                    enabled_features.push(feat);
                }
            }
        } else {
            other_tokens.push(token);
        }
    }

    for feat in PRIVACY_SANDBOX_DISABLE_FEATURES
        .split(',')
        .filter(|s| !s.is_empty())
    {
        if !disabled_features.contains(&feat) {
            disabled_features.push(feat);
        }
    }

    let doh_template = dns.doh_template();
    if doh_template.is_some() && !enabled_features.contains(&"dns-over-https<DoHTrial") {
        enabled_features.push("dns-over-https<DoHTrial");
    }

    let mut out = format!("--disable-features={}", disabled_features.join(","));
    if !other_tokens.is_empty() {
        out.push(' ');
        out.push_str(&other_tokens.join(" "));
    }
    if !enabled_features.is_empty() {
        out.push_str(" --enable-features=");
        out.push_str(&enabled_features.join(","));
    }
    if let Some(template) = doh_template {
        let encoded = crate::dns::encode_doh_field_trial_param(template);
        out.push_str(&format!(
            " --force-fieldtrials=DoHTrial/Group1 --force-fieldtrial-params=DoHTrial.Group1:server/{encoded}/method/POST"
        ));
    }
    out
}

/// `about_to_wait` ve yükleme animasyonu zamanlama sabitleri.
pub const SLEEP_SWEEP_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);
pub const BACKGROUND_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(100);
pub const LOADING_FRAME_INTERVAL: std::time::Duration = std::time::Duration::from_millis(33);
pub const LOADING_ANIMATION_MAX_DURATION: std::time::Duration = std::time::Duration::from_secs(12);

pub fn protect_split_panes(candidates: &mut Vec<u32>, split: &crate::tab_groups::SplitViewState) {
    candidates.retain(|id| !split.contains(*id));
}

/// Ses çalan (`audible`) sekmeleri hem otomatik hem manuel uyutma listesinden çıkarır.
pub fn protect_audible_tabs(candidates: &mut Vec<u32>, audible_tab_ids: &[u32]) {
    if audible_tab_ids.is_empty() {
        return;
    }
    if audible_tab_ids.len() <= 8 {
        candidates.retain(|id| !audible_tab_ids.contains(id));
    } else {
        let audible: std::collections::HashSet<u32> = audible_tab_ids.iter().copied().collect();
        candidates.retain(|id| !audible.contains(id));
    }
}

/// Pencere küçültülmüş veya boyutsuzsa çizim ve animasyon zamanlayıcılarını bekletir.
pub fn is_window_drawable(is_minimized: Option<bool>, width: u32, height: u32) -> bool {
    is_minimized != Some(true) && width > 0 && height > 0
}

/// Yükleme animasyonunun başlangıç anını aktif sekme bazında korur;
/// aynı sekmede uzun yükleme ve yönlendirmeler süre tavanını sıfırlamaz.
pub fn resolve_loading_anim_start(
    previous: Option<(Option<u32>, std::time::Instant)>,
    active_tab_id: Option<u32>,
    now: std::time::Instant,
) -> (std::time::Instant, bool) {
    match previous {
        Some((prev_tab_id, started)) if prev_tab_id == active_tab_id => (started, false),
        _ => (now, true),
    }
}

/// Yükleme animasyonunun süre sınırı içinde kalan süresini döndürür;
/// süre dolduysa `None` döner ve sürekli yeniden çizim durdurulur.
pub fn loading_animation_remaining(
    now: std::time::Instant,
    started_at: std::time::Instant,
) -> Option<std::time::Duration> {
    let elapsed = now.saturating_duration_since(started_at);
    if elapsed >= LOADING_ANIMATION_MAX_DURATION {
        None
    } else {
        Some(LOADING_ANIMATION_MAX_DURATION - elapsed)
    }
}

/// Yükleme animasyonunun bir sonraki kareye kadar bekleme süresini döndürür.
/// Süre sınırı dolduysa `None`, kare zamanı geldiyse `Some(Duration::ZERO)` döner.
pub fn next_loading_frame_wait(
    now: std::time::Instant,
    started_at: std::time::Instant,
    last_frame: Option<std::time::Instant>,
) -> Option<std::time::Duration> {
    let remaining = loading_animation_remaining(now, started_at)?;
    let frame_wait = match last_frame {
        Some(last) => LOADING_FRAME_INTERVAL.saturating_sub(now.saturating_duration_since(last)),
        None => std::time::Duration::ZERO,
    };
    Some(frame_wait.min(remaining))
}

/// Arka plan işleri (favicon, uBOL, CWS) sürüyorsa yoklama aralığını döndürür.
pub fn background_poll_wait(
    pending_favicon: bool,
    ubol_install_running: bool,
    cws_installs_pending: bool,
) -> Option<std::time::Duration> {
    (pending_favicon || ubol_install_running || cws_installs_pending)
        .then_some(BACKGROUND_POLL_INTERVAL)
}

/// Bir sonraki otomatik sekme uyutma taraması için bekleme süresini döndürür.
/// `eligible_last_active`, canlı, arka plan, sabitlenmemiş, yüklenmeyen, split dışında
/// ve ses çalmayan sekmelerin son etkinlik zamanlarını içerir.
pub fn next_sleep_sweep_wait(
    now: std::time::Instant,
    last_sleep_sweep: std::time::Instant,
    memory_saver_enabled: bool,
    threshold_secs: u64,
    eligible_last_active: &[std::time::Instant],
) -> Option<std::time::Duration> {
    if !memory_saver_enabled || threshold_secs == 0 || eligible_last_active.is_empty() {
        return None;
    }
    let threshold = std::time::Duration::from_secs(threshold_secs);
    let earliest_tab_wait = eligible_last_active
        .iter()
        .map(|&last| threshold.saturating_sub(now.saturating_duration_since(last)))
        .min()?;
    let sweep_wait =
        SLEEP_SWEEP_INTERVAL.saturating_sub(now.saturating_duration_since(last_sleep_sweep));
    Some(earliest_tab_wait.max(sweep_wait))
}

/// Aday bekleme sürelerinden en yakın güvenli `Instant` hedefini seçer.
pub fn next_wait_deadline(
    now: std::time::Instant,
    waits: &[Option<std::time::Duration>],
) -> Option<std::time::Instant> {
    waits
        .iter()
        .copied()
        .flatten()
        .min()
        .and_then(|d| now.checked_add(d))
}

/// Memory Saver: uyutulması gereken boşta kalan arka plan sekmelerini seçer.
///
/// `candidates` öğeleri: `(tab_id, pinned, loading, idle_secs)`.
/// Aktif, sabitlenmiş (pinned) veya hâlâ yüklenen sekmeler asla seçilmez.
pub fn select_tabs_to_sleep(
    candidates: &[(u32, bool, bool, u64)],
    active_tab_id: Option<u32>,
    memory_saver_enabled: bool,
    threshold_secs: u64,
) -> Vec<u32> {
    if !memory_saver_enabled || threshold_secs == 0 {
        return Vec::new();
    }
    candidates
        .iter()
        .filter(|&&(tab_id, pinned, loading, idle_secs)| {
            Some(tab_id) != active_tab_id && !pinned && !loading && idle_secs >= threshold_secs
        })
        .map(|&(tab_id, _, _, _)| tab_id)
        .collect()
}

/// Manuel "Arka Plan Sekmelerini Şimdi Uyut" için uyutulabilir tüm sekmeleri seçer.
///
/// `candidates` öğeleri: `(tab_id, pinned, loading)`.
/// Aktif, sabitlenmiş veya hâlâ yüklenen sekmeler asla seçilmez.
pub fn select_all_sleepable_background_tabs(
    candidates: &[(u32, bool, bool)],
    active_tab_id: Option<u32>,
) -> Vec<u32> {
    candidates
        .iter()
        .filter(|&&(tab_id, pinned, loading)| Some(tab_id) != active_tab_id && !pinned && !loading)
        .map(|&(tab_id, _, _)| tab_id)
        .collect()
}

/// Başlık-yalnız arka plan kayıtları için sessizlik (debounce) penceresi.
pub const TITLE_SAVE_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(1000);
/// Başlık-yalnız arka plan kayıtlarının ilk güncellemeden itibaren azami erteleme süresi.
pub const TITLE_SAVE_MAX_DELAY: std::time::Duration = std::time::Duration::from_secs(5);

enum WriteInput {
    Ready(Result<Vec<u8>, String>),
    #[cfg(test)]
    Lazy(Box<dyn FnOnce() -> Result<Vec<u8>, String> + Send>),
    Snapshot(u64, Box<dyn FnOnce() -> Result<Vec<u8>, String> + Send>),
    // A full save can replace a session snapshot before I/O, but once it is
    // being serialized it cannot itself be superseded by a session or title.
    Verified(u64, Box<dyn FnOnce() -> Result<Vec<u8>, String> + Send>),
}

impl WriteInput {
    fn snapshot_store(&self) -> Option<u64> {
        match self {
            Self::Snapshot(store_id, _) => Some(*store_id),
            _ => None,
        }
    }

    fn superseding_immediate_store(&self) -> Option<u64> {
        match self {
            Self::Snapshot(store_id, _) | Self::Verified(store_id, _) => Some(*store_id),
            _ => None,
        }
    }
}

struct PendingDeferred {
    input: WriteInput,
    deadline: std::time::Instant,
    max_deadline: std::time::Instant,
}

impl PendingDeferred {
    fn new(
        input: WriteInput,
        now: std::time::Instant,
        debounce: std::time::Duration,
        max_delay: std::time::Duration,
    ) -> Self {
        let max_deadline = now.checked_add(max_delay).unwrap_or(now);
        let clamped_debounce = debounce.min(max_delay);
        let deadline = now
            .checked_add(clamped_debounce)
            .unwrap_or(max_deadline)
            .min(max_deadline);
        Self {
            input,
            deadline,
            max_deadline,
        }
    }

    fn replace(
        &mut self,
        input: WriteInput,
        now: std::time::Instant,
        debounce: std::time::Duration,
        max_delay: std::time::Duration,
    ) -> WriteInput {
        let previous = std::mem::replace(&mut self.input, input);
        if let Some(candidate_max) = now.checked_add(max_delay) {
            self.max_deadline = self.max_deadline.min(candidate_max);
        }
        let clamped_debounce = debounce.min(max_delay);
        self.deadline = now
            .checked_add(clamped_debounce)
            .unwrap_or(self.max_deadline)
            .min(self.max_deadline);
        previous
    }

    fn remaining(&self, now: std::time::Instant) -> std::time::Duration {
        self.deadline.saturating_duration_since(now)
    }
}

struct ActivePending {
    immediate: Option<WriteInput>,
    deferred: Option<PendingDeferred>,
}

struct BarrierEntry {
    immediate: Option<WriteInput>,
    deferred: Option<WriteInput>,
    waiters: Vec<Sender<Result<(), String>>>,
    shutdown: bool,
}

struct WriterQueueState {
    active: ActivePending,
    barriers: VecDeque<BarrierEntry>,
    shutting_down: bool,
    closed: bool,
}

struct WriterQueue {
    state: Mutex<WriterQueueState>,
    cvar: Condvar,
}

impl WriterQueue {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(WriterQueueState {
                active: ActivePending {
                    immediate: None,
                    deferred: None,
                },
                barriers: VecDeque::new(),
                shutting_down: false,
                closed: false,
            }),
            cvar: Condvar::new(),
        })
    }

    fn record_closed_error(last_error: &Arc<Mutex<Option<String>>>) -> String {
        let error = "Arka plan yazıcı kanalı kapalı".to_string();
        if let Ok(mut slot) = last_error.lock() {
            *slot = Some(error.clone());
        }
        error
    }

    fn enqueue_immediate(
        &self,
        input: WriteInput,
        last_error: &Arc<Mutex<Option<String>>>,
    ) -> Result<(), String> {
        let dropped = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.shutting_down || state.closed {
                drop(state);
                drop(input);
                return Err(Self::record_closed_error(last_error));
            }
            let old_imm = state.active.immediate.replace(input);
            let old_def = state.active.deferred.take();
            self.cvar.notify_one();
            (old_imm, old_def)
        };
        drop(dropped);
        Ok(())
    }

    fn enqueue_deferred(
        &self,
        input: WriteInput,
        debounce: std::time::Duration,
        max_delay: std::time::Duration,
        last_error: &Arc<Mutex<Option<String>>>,
    ) -> Result<(), String> {
        let dropped = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.shutting_down || state.closed {
                drop(state);
                drop(input);
                return Err(Self::record_closed_error(last_error));
            }
            // A title snapshot includes the complete session. Keep its predecessor's
            // urgency and release any superseded closures after unlocking.
            let same_snapshot = matches!(input.snapshot_store(), Some(s)
                if state.active.immediate.as_ref().and_then(WriteInput::snapshot_store) == Some(s));
            let dropped = if same_snapshot {
                (state.active.immediate.replace(input), state.active.deferred.take().map(|p| p.input))
            } else {
                let now = std::time::Instant::now();
                let old = match &mut state.active.deferred {
                    Some(pending) => Some(pending.replace(input, now, debounce, max_delay)),
                    None => {
                        state.active.deferred = Some(PendingDeferred::new(input, now, debounce, max_delay));
                        None
                    }
                };
                (old, None)
            };
            self.cvar.notify_one();
            dropped
        };
        drop(dropped);
        Ok(())
    }

    fn enqueue_barrier(&self, shutdown: bool) -> Result<Receiver<Result<(), String>>, String> {
        let (ack_tx, ack_rx) = mpsc::channel();
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if state.shutting_down || state.closed {
            return Err("Arka plan yazıcı kanalı kapalı".to_string());
        }
        if shutdown {
            state.shutting_down = true;
        }
        let has_active = state.active.immediate.is_some() || state.active.deferred.is_some();
        if has_active || state.barriers.is_empty() {
            let immediate = state.active.immediate.take();
            let deferred = state.active.deferred.take().map(|p| p.input);
            state.barriers.push_back(BarrierEntry {
                immediate,
                deferred,
                waiters: vec![ack_tx],
                shutdown,
            });
        } else if let Some(last) = state.barriers.back_mut() {
            last.waiters.push(ack_tx);
            if shutdown {
                last.shutdown = true;
            }
        }
        self.cvar.notify_one();
        Ok(ack_rx)
    }

    fn mark_closed(&self) {
        let dropped_barriers = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.shutting_down = true;
            state.closed = true;
            let old_imm = state.active.immediate.take();
            let old_def = state.active.deferred.take();
            let old_barriers = std::mem::take(&mut state.barriers);
            self.cvar.notify_all();
            (old_imm, old_def, old_barriers)
        };
        drop(dropped_barriers);
    }

    #[cfg(test)]
    fn disconnect(&self) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.shutting_down = true;
        self.cvar.notify_one();
    }

    #[cfg(test)]
    fn pending_counts(&self) -> (usize, usize, usize) {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        (
            usize::from(state.active.immediate.is_some()),
            usize::from(state.active.deferred.is_some()),
            state.barriers.len(),
        )
    }
}

/// Arka plan iş parçacığında (`oxibrowser-io`) ardışık profil yazımlarını O(1) bekleyen
/// son-durum yuvalarında birleştirip atomik olarak diske kaydeden yazıcı.
pub struct AsyncProfileWriter {
    queue: Arc<WriterQueue>,
    handle: Mutex<Option<JoinHandle<()>>>,
    last_error: Arc<Mutex<Option<String>>>,
}

impl AsyncProfileWriter {
    pub fn new(path: PathBuf) -> Self {
        let queue = WriterQueue::new();
        let worker_queue = Arc::clone(&queue);
        let last_error = Arc::new(Mutex::new(None));
        let err_slot = last_error.clone();
        #[cfg(test)]
        let probe = crate::flush_bench::current();
        let handle = thread::Builder::new()
            .name("oxibrowser-io".to_string())
            .spawn(move || {
                #[cfg(test)]
                crate::flush_bench::attach(probe);
                writer_loop(worker_queue, err_slot, |bytes| {
                    write_atomic_with_retry(&path, bytes)
                })
            })
            .ok();
        if handle.is_none() {
            queue.mark_closed();
        }
        Self {
            queue,
            handle: Mutex::new(handle),
            last_error,
        }
    }

    pub fn enqueue(&self, json_bytes: Vec<u8>) -> Result<(), ()> {
        self.enqueue_result(Ok(json_bytes)).map_err(|_| ())
    }

    pub(crate) fn enqueue_result(&self, payload: Result<Vec<u8>, String>) -> Result<(), String> {
        self.queue
            .enqueue_immediate(WriteInput::Ready(payload), &self.last_error)
    }

    #[cfg(test)]
    pub(crate) fn enqueue_serialize(
        &self,
        serializer: impl FnOnce() -> Result<Vec<u8>, String> + Send + 'static,
    ) -> Result<(), String> {
        self.queue
            .enqueue_immediate(WriteInput::Lazy(Box::new(serializer)), &self.last_error)
    }

    pub(crate) fn enqueue_verified(
        &self,
        store_id: u64,
        serializer: impl FnOnce() -> Result<Vec<u8>, String> + Send + 'static,
    ) -> Result<(), String> {
        self.queue.enqueue_immediate(
            WriteInput::Verified(store_id, Box::new(serializer)),
            &self.last_error,
        )
    }

    pub(crate) fn enqueue_snapshot(
        &self,
        store_id: u64,
        serializer: impl FnOnce() -> Result<Vec<u8>, String> + Send + 'static,
    ) -> Result<(), String> {
        self.queue.enqueue_immediate(
            WriteInput::Snapshot(store_id, Box::new(serializer)),
            &self.last_error,
        )
    }

    pub(crate) fn enqueue_deferred_snapshot(
        &self,
        store_id: u64,
        debounce: std::time::Duration,
        max_delay: std::time::Duration,
        serializer: impl FnOnce() -> Result<Vec<u8>, String> + Send + 'static,
    ) -> Result<(), String> {
        self.queue.enqueue_deferred(
            WriteInput::Snapshot(store_id, Box::new(serializer)),
            debounce,
            max_delay,
            &self.last_error,
        )
    }

    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().ok().and_then(|g| g.clone())
    }

    #[cfg(test)]
    pub(crate) fn pending_counts(&self) -> (usize, usize, usize) {
        self.queue.pending_counts()
    }

    pub fn flush(&self) -> Result<(), String> {
        let ack_rx = self.queue.enqueue_barrier(false)?;
        ack_rx
            .recv()
            .map_err(|_| "Arka plan yazıcı yanıt vermedi".to_string())?
    }
}

impl Drop for AsyncProfileWriter {
    fn drop(&mut self) {
        if let Ok(ack_rx) = self.queue.enqueue_barrier(true) {
            let _ = ack_rx.recv();
        }
        if let Ok(mut guard) = self.handle.lock() {
            if let Some(handle) = guard.take() {
                let _ = handle.join();
            }
        }
    }
}

fn write_atomic_with_retry(path: &PathBuf, bytes: &[u8]) -> Result<(), String> {
    match crate::crypto::write_file_atomic(path, bytes, true) {
        Ok(()) => Ok(()),
        Err(first_err) => {
            thread::sleep(std::time::Duration::from_millis(15));
            crate::crypto::write_file_atomic(path, bytes, true).map_err(|retry_err| {
                format!("{retry_err} (ilk deneme: {first_err})")
            })
        }
    }
}

fn serialize_input(latest: WriteInput) -> Result<Vec<u8>, String> {
    let serialize = match latest {
        WriteInput::Ready(result) => return result,
        #[cfg(test)]
        WriteInput::Lazy(serialize) => serialize,
        WriteInput::Snapshot(_, serialize) | WriteInput::Verified(_, serialize) => serialize,
    };
    #[cfg(test)]
    let start = std::time::Instant::now();
    let result = serialize();
    #[cfg(test)]
    crate::flush_bench::record(start, |s, t| s.serialize += t);
    result
}

fn finish_write(
    bytes: Result<Vec<u8>, String>,
    last_error: &Arc<Mutex<Option<String>>>,
    write: &mut impl FnMut(&[u8]) -> Result<(), String>,
) -> Result<(), String> {
    let res = bytes.and_then(|bytes| write(&bytes));
    match &res {
        Ok(()) => {
            if let Ok(mut slot) = last_error.lock() {
                *slot = None;
            }
        }
        Err(err) => {
            log::warn!("Arka plan profil yazımı başarısız: {err}");
            if let Ok(mut slot) = last_error.lock() {
                *slot = Some(err.clone());
            }
        }
    }
    res
}

fn commit_write(
    latest: WriteInput,
    last_error: &Arc<Mutex<Option<String>>>,
    write: &mut impl FnMut(&[u8]) -> Result<(), String>,
) -> Result<(), String> {
    finish_write(serialize_input(latest), last_error, write)
}

enum Supersede {
    None,
    SkipForFrontBarrier,
    TakeActive(WriteInput),
    TakeImmediate(WriteInput),
}

fn next_superseding_snapshot(state: &mut WriterQueueState, store_id: u64) -> Supersede {
    // Even an empty barrier separates two flushes. Leave sealed deferred work with
    // its waiters; a matching front-barrier immediate leaves waiters and shutdown intact.
    if let Some(front) = state.barriers.front_mut() {
        return if front.immediate.is_none()
            && front.deferred.as_ref().and_then(WriteInput::snapshot_store) == Some(store_id)
        {
            Supersede::SkipForFrontBarrier
        } else if front.deferred.is_none()
            && front.immediate.as_ref().and_then(WriteInput::superseding_immediate_store)
                == Some(store_id)
        {
            Supersede::TakeImmediate(front.immediate.take().unwrap())
        } else {
            Supersede::None
        };
    }
    if state.active.immediate.is_none()
        && state.active.deferred.as_ref().and_then(|p| p.input.snapshot_store()) == Some(store_id)
    {
        Supersede::TakeActive(state.active.deferred.take().unwrap().input)
    } else if state.active.deferred.is_none()
        && state
            .active
            .immediate
            .as_ref()
            .and_then(WriteInput::superseding_immediate_store)
            == Some(store_id)
    {
        Supersede::TakeImmediate(state.active.immediate.take().unwrap())
    } else {
        Supersede::None
    }
}

enum NextWork {
    Immediate(WriteInput),
    Deferred(WriteInput),
    Barrier(BarrierEntry),
    Exit,
}

fn writer_loop(
    queue: Arc<WriterQueue>,
    last_error: Arc<Mutex<Option<String>>>,
    mut write: impl FnMut(&[u8]) -> Result<(), String>,
) {
    struct CloseGuard(Arc<WriterQueue>);
    impl Drop for CloseGuard {
        fn drop(&mut self) {
            self.0.mark_closed();
        }
    }
    let _close_guard = CloseGuard(Arc::clone(&queue));

    loop {
        let work = {
            let mut state = queue.state.lock().unwrap_or_else(|p| p.into_inner());
            loop {
                if let Some(barrier) = state.barriers.pop_front() {
                    break NextWork::Barrier(barrier);
                }
                if let Some(input) = state.active.immediate.take() {
                    break NextWork::Immediate(input);
                }
                if let Some(pending) = state.active.deferred.as_ref() {
                    let wait = pending.remaining(std::time::Instant::now());
                    // Continuous traffic must not starve a pending write past its maximum delay.
                    if wait.is_zero() || state.shutting_down {
                        let input = state.active.deferred.take().unwrap().input;
                        break NextWork::Deferred(input);
                    }
                    state = queue
                        .cvar
                        .wait_timeout(state, wait)
                        .unwrap_or_else(|p| p.into_inner())
                        .0;
                    continue;
                }
                if state.shutting_down {
                    state.closed = true;
                    break NextWork::Exit;
                }
                state = queue.cvar.wait(state).unwrap_or_else(|p| p.into_inner());
            }
        };

        match work {
            NextWork::Deferred(input) => {
                let _ = commit_write(input, &last_error, &mut write);
            }
            NextWork::Immediate(input) => {
                let store_id = input.snapshot_store();
                let bytes = serialize_input(input);
                if let (Some(store_id), Ok(original)) = (store_id, &bytes) {
                    let action = {
                        let mut state = queue.state.lock().unwrap_or_else(|p| p.into_inner());
                        next_superseding_snapshot(&mut state, store_id)
                    };
                    match action {
                        Supersede::SkipForFrontBarrier => continue,
                        Supersede::TakeActive(title) => {
                            // Check just once so continuous updates cannot starve the write.
                            drop(bytes);
                            let _ = commit_write(title, &last_error, &mut write);
                            continue;
                        }
                        Supersede::TakeImmediate(newer) => {
                            // Retain the previous bytes until the latest snapshot is durable.
                            // Fallback success must not clear the latest snapshot's error.
                            if let Err(err) = commit_write(newer, &last_error, &mut write) {
                                if let Err(fallback) = write(original) {
                                    let message = format!(
                                        "{err} (önceki kayıt da başarısız: {fallback})"
                                    );
                                    log::warn!("{message}");
                                    if let Ok(mut slot) = last_error.lock() {
                                        *slot = Some(message);
                                    }
                                }
                            }
                            continue;
                        }
                        Supersede::None => {}
                    }
                }
                let _ = finish_write(bytes, &last_error, &mut write);
            }
            NextWork::Barrier(barrier) => {
                let mut result = None;
                if let Some(imm) = barrier.immediate {
                    result = Some(commit_write(imm, &last_error, &mut write));
                }
                if let Some(def) = barrier.deferred {
                    result = Some(commit_write(def, &last_error, &mut write));
                }
                let final_res = result.unwrap_or_else(|| {
                    last_error
                        .lock()
                        .ok()
                        .and_then(|g| g.clone())
                        .map_or(Ok(()), Err)
                });
                for ack in barrier.waiters {
                    let _ = ack.send(final_res.clone());
                }
                if barrier.shutdown {
                    break;
                }
            }
            NextWork::Exit => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDirGuard {
        dir: PathBuf,
    }

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let pid = std::process::id();
            let dir = std::env::temp_dir().join(format!("oxibrowser-hw-test-{prefix}-{pid}-{seq}"));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("geçici test dizini oluşturulmalı");
            Self { dir }
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn all_profiles_preserve_wry_default_disable_features_exactly_once() {
        for profile in HwAccelProfile::ALL {
            let args = profile.additional_browser_args();
            assert_eq!(
                args.matches("--disable-features=").count(),
                1,
                "{profile:?} birden fazla --disable-features= içeriyor: {args}"
            );
            assert!(
                args.contains(WRY_DEFAULT_DISABLE_FEATURES),
                "{profile:?} wry varsayılan bayraklarını korumuyor: {args}"
            );
        }
    }

    #[test]
    fn profile_specific_flags_and_sleep_defaults() {
        let auto = HwAccelProfile::Auto.additional_browser_args();
        assert!(auto.contains("--enable-gpu-rasterization"));
        assert!(auto.contains("--enable-zero-copy"));
        assert!(auto.contains("--enable-accelerated-video-decode"));
        assert!(auto.contains("BackForwardCache"));
        assert!(auto.contains("IntensiveWakeUpThrottling"));
        assert!(auto.contains("--renderer-process-limit=4"));
        assert_eq!(HwAccelProfile::Auto.default_sleep_minutes(), 15);

        let gpu = HwAccelProfile::PerformanceGpu.additional_browser_args();
        assert!(gpu.contains("--ignore-gpu-blocklist"));
        assert!(gpu.contains("CanvasOopRasterization"));
        assert!(gpu.contains("--renderer-process-limit=6"));
        assert_eq!(HwAccelProfile::PerformanceGpu.default_sleep_minutes(), 30);

        let low = HwAccelProfile::LowEnd15Yr.additional_browser_args();
        assert!(low.contains("--renderer-process-limit=2"));
        assert!(low.contains("--js-flags=--max-old-space-size=512"));
        assert!(low.contains("--disk-cache-size=104857600"));
        assert!(low.contains("QuickIntensiveWakeUpThrottlingAfterLoading"));
        assert_eq!(HwAccelProfile::LowEnd15Yr.default_sleep_minutes(), 5);

        let sw = HwAccelProfile::SoftwareSafe.additional_browser_args();
        assert!(sw.contains("--disable-gpu"));
        assert!(sw.contains("--disable-gpu-compositing"));
        assert!(sw.contains("--renderer-process-limit=2"));
        assert_eq!(HwAccelProfile::SoftwareSafe.default_sleep_minutes(), 10);
    }

    #[test]
    fn split_panes_are_protected_for_both_sleep_modes() {
        let split = crate::tab_groups::SplitViewState {
            active: true, left_tab_id: Some(1), right_tab_id: Some(3), ..Default::default()
        };
        let candidates = [(1,false,false), (2,false,false), (3,false,false), (4,true,false), (5,false,true)];
        let aged = candidates.map(|(id,p,l)| (id,p,l,600));
        for mut ids in [
            select_tabs_to_sleep(&aged, Some(3), true, 300),
            select_all_sleepable_background_tabs(&candidates, Some(3)),
        ] {
            protect_split_panes(&mut ids, &split);
            assert_eq!(ids, vec![2]);
        }
    }

    #[test]
    fn audible_tabs_are_protected_for_both_sleep_modes() {
        let split = crate::tab_groups::SplitViewState {
            active: true, left_tab_id: Some(1), right_tab_id: Some(3), ..Default::default()
        };
        let candidates = [
            (1, false, false), // split sol
            (2, false, false), // sesli arka plan
            (3, false, false), // aktif + split sağ
            (4, true, false),  // sabit
            (5, false, true),  // yükleniyor
            (6, false, false), // uyutulabilir
        ];
        let aged = candidates.map(|(id, p, l)| (id, p, l, 600));
        for mut ids in [
            select_tabs_to_sleep(&aged, Some(3), true, 300),
            select_all_sleepable_background_tabs(&candidates, Some(3)),
        ] {
            protect_split_panes(&mut ids, &split);
            protect_audible_tabs(&mut ids, &[2]);
            assert_eq!(ids, vec![6]);
        }

        let mut many_candidates: Vec<u32> = (0..50).collect();
        let many_audible: Vec<u32> = (0..50).filter(|id| id % 2 == 0).collect();
        protect_audible_tabs(&mut many_candidates, &[]);
        assert_eq!(many_candidates.len(), 50);
        protect_audible_tabs(&mut many_candidates, &many_audible);
        assert_eq!(many_candidates, (0..50).filter(|id| id % 2 == 1).collect::<Vec<_>>());
    }

    #[test]
    fn minimized_or_zero_size_window_is_not_drawable() {
        assert!(!is_window_drawable(Some(true), 1200, 800));
        assert!(!is_window_drawable(Some(true), 0, 0));
        assert!(!is_window_drawable(Some(false), 0, 800));
        assert!(!is_window_drawable(Some(false), 1200, 0));
        assert!(!is_window_drawable(None, 0, 0));
        assert!(is_window_drawable(Some(false), 1200, 800));
        assert!(is_window_drawable(None, 1200, 800));
    }

    #[test]
    fn loading_animation_cap_persists_across_redirects_on_same_tab() {
        let t0 = std::time::Instant::now();
        let (started, reset) = resolve_loading_anim_start(None, Some(1), t0);
        assert_eq!(started, t0);
        assert!(reset);

        // Yönlendirmeler aynı sekmede tavanı sıfırlamaz.
        let t5 = t0 + std::time::Duration::from_secs(5);
        let (kept, reset) = resolve_loading_anim_start(Some((Some(1), t0)), Some(1), t5);
        assert_eq!(kept, t0);
        assert!(!reset);
        assert_eq!(
            loading_animation_remaining(t5, kept),
            Some(LOADING_ANIMATION_MAX_DURATION - std::time::Duration::from_secs(5))
        );

        let t13 = t0 + LOADING_ANIMATION_MAX_DURATION + std::time::Duration::from_secs(1);
        let (still_expired, reset) = resolve_loading_anim_start(Some((Some(1), t0)), Some(1), t13);
        assert_eq!(still_expired, t0);
        assert!(!reset);
        assert_eq!(loading_animation_remaining(t13, still_expired), None);

        // Başka bir sekmeye geçildiğinde yeni animasyon oturumu başlar.
        let (switched, reset) = resolve_loading_anim_start(Some((Some(1), t0)), Some(2), t13);
        assert_eq!(switched, t13);
        assert!(reset);
        assert_eq!(
            loading_animation_remaining(t13, switched),
            Some(LOADING_ANIMATION_MAX_DURATION)
        );
    }

    #[test]
    fn loading_animation_respects_frame_interval_and_duration_cap() {
        let started = std::time::Instant::now();
        assert_eq!(
            next_loading_frame_wait(started, started, None),
            Some(std::time::Duration::ZERO)
        );
        assert_eq!(
            next_loading_frame_wait(
                started + std::time::Duration::from_millis(10),
                started,
                Some(started),
            ),
            Some(LOADING_FRAME_INTERVAL - std::time::Duration::from_millis(10))
        );
        assert_eq!(
            next_loading_frame_wait(
                started + LOADING_FRAME_INTERVAL,
                started,
                Some(started),
            ),
            Some(std::time::Duration::ZERO)
        );
        let near_cap = started + LOADING_ANIMATION_MAX_DURATION - std::time::Duration::from_millis(10);
        assert_eq!(
            next_loading_frame_wait(near_cap, started, Some(near_cap)),
            Some(std::time::Duration::from_millis(10))
        );
        let at_cap = started + LOADING_ANIMATION_MAX_DURATION;
        assert_eq!(loading_animation_remaining(at_cap, started), None);
        assert_eq!(next_loading_frame_wait(at_cap, started, Some(near_cap)), None);
        assert_eq!(
            next_loading_frame_wait(at_cap + std::time::Duration::from_secs(5), started, None),
            None
        );
    }

    #[test]
    fn scheduling_waits_avoid_idle_busy_loops() {
        assert_eq!(background_poll_wait(false, false, false), None);
        assert_eq!(background_poll_wait(true, false, false), Some(BACKGROUND_POLL_INTERVAL));
        assert_eq!(background_poll_wait(false, true, false), Some(BACKGROUND_POLL_INTERVAL));
        assert_eq!(background_poll_wait(false, false, true), Some(BACKGROUND_POLL_INTERVAL));

        let now = std::time::Instant::now();
        let recent_tab = now;
        assert_eq!(
            next_sleep_sweep_wait(now, now, false, 300, &[recent_tab]),
            None
        );
        assert_eq!(
            next_sleep_sweep_wait(now, now, true, 0, &[recent_tab]),
            None
        );
        assert_eq!(
            next_sleep_sweep_wait(now, now, true, 300, &[]),
            None
        );
        // Eşik süresi tarama aralığından uzunsa gereksiz erken uyanma yapma.
        assert_eq!(
            next_sleep_sweep_wait(now, now, true, 300, &[recent_tab]),
            Some(std::time::Duration::from_secs(300))
        );
        // Eşiği aşmış sekme varsa bile son taramadan sonra en az SLEEP_SWEEP_INTERVAL bekle.
        let overdue_check = now + std::time::Duration::from_secs(400);
        let recent_sweep = overdue_check - std::time::Duration::from_secs(10);
        assert_eq!(
            next_sleep_sweep_wait(overdue_check, recent_sweep, true, 300, &[recent_tab]),
            Some(std::time::Duration::from_secs(20))
        );

        assert_eq!(next_wait_deadline(now, &[None, None]), None);
        assert_eq!(
            next_wait_deadline(now, &[Some(std::time::Duration::MAX)]),
            None
        );
        let expected = now + std::time::Duration::from_secs(12);
        assert_eq!(
            next_wait_deadline(
                now,
                &[
                    None,
                    Some(std::time::Duration::MAX),
                    Some(std::time::Duration::from_secs(30)),
                    Some(std::time::Duration::from_secs(12)),
                ],
            ),
            Some(expected)
        );
    }

    #[test]
    fn select_tabs_to_sleep_respects_active_pinned_loading_and_flags() {
        let candidates = vec![
            (1, false, false, 600), // aktif -> uyutulmaz
            (2, true, false, 999),  // sabit -> uyutulmaz
            (3, false, true, 999),  // yükleniyor -> uyutulmaz
            (4, false, false, 299), // eşik altı -> uyutulmaz
            (5, false, false, 300), // tam eşik -> uyutulur
            (6, false, false, 900), // eşik üstü -> uyutulur
        ];

        assert_eq!(select_tabs_to_sleep(&candidates, Some(1), true, 300), vec![5, 6]);
        assert!(select_tabs_to_sleep(&candidates, Some(1), false, 300).is_empty());
        assert!(select_tabs_to_sleep(&candidates, Some(1), true, 0).is_empty());
    }

    #[test]
    fn select_all_sleepable_background_tabs_skips_protected() {
        let candidates = vec![
            (1, false, false), // aktif
            (2, true, false),  // sabit
            (3, false, true),  // yükleniyor
            (4, false, false), // uyutulabilir
            (5, false, false), // uyutulabilir
        ];
        assert_eq!(
            select_all_sleepable_background_tabs(&candidates, Some(1)),
            vec![4, 5]
        );
    }

    #[test]
    fn async_profile_writer_coalesces_burst_and_persists_latest() {
        let guard = TempDirGuard::new("writer");
        let path = guard.dir.join("profile.json");
        let writer = AsyncProfileWriter::new(path.clone());

        for i in 0..50 {
            let payload = format!(r#"{{"seq":{i}}}"#).into_bytes();
            writer.enqueue(payload).expect("kuyruğa yazılmalı");
        }
        writer.flush().expect("yazım başarılı olmalı");

        let disk = std::fs::read_to_string(&path).expect("profil dosyası yazılmış olmalı");
        assert_eq!(disk, r#"{"seq":49}"#);
        assert_eq!(writer.last_error(), None);

        drop(writer);
    }

    #[test]
    fn async_profile_writer_flush_reports_failure_before_next_write() {
        let queue = WriterQueue::new();
        let last_err = Arc::new(Mutex::new(None));
        queue.enqueue_immediate(WriteInput::Ready(Ok(b"first".to_vec())), &last_err).unwrap();
        let first_rx = queue.enqueue_barrier(false).unwrap();
        queue.enqueue_immediate(WriteInput::Ready(Ok(b"second".to_vec())), &last_err).unwrap();
        let second_rx = queue.enqueue_barrier(false).unwrap();
        queue.disconnect();
        let mut writes = Vec::new();
        writer_loop(queue, last_err, |payload| {
            writes.push(payload.to_vec());
            if payload == b"first" {
                return Err("Yazılamadı".to_string());
            }
            Ok(())
        });
        assert!(first_rx.recv().unwrap().is_err());
        assert!(second_rx.recv().unwrap().is_ok());
        assert_eq!(writes, [b"first".to_vec(), b"second".to_vec()]);
    }

    #[test]
    fn async_profile_writer_propagates_flush_error_and_recovers() {
        let guard = TempDirGuard::new("writer-err");
        let path = guard.dir.join("profile.json");
        std::fs::create_dir_all(&path).expect("engelleyici dizin oluşturulmalı");

        let writer = AsyncProfileWriter::new(path.clone());
        writer.enqueue(br#"{"ok":false}"#.to_vec()).expect("enqueue");
        let err = writer.flush();
        assert!(err.is_err(), "yazım hatası flush() ile dönmeli");
        assert!(writer.last_error().is_some());

        std::fs::remove_dir_all(&path).expect("engelleyici dizin kaldırılmalı");
        writer.enqueue(br#"{"ok":true}"#.to_vec()).expect("enqueue retry");
        assert!(writer.flush().is_ok());
        assert_eq!(writer.last_error(), None);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), r#"{"ok":true}"#);
    }

    #[test]
    fn async_profile_writer_coalesces_lazy_serialize_and_isolates_barriers() {
        let queue = WriterQueue::new();
        let last_err = Arc::new(Mutex::new(None));
        let calls = Arc::new(Mutex::new(Vec::<&'static str>::new()));

        let c1 = calls.clone();
        queue
            .enqueue_immediate(
                WriteInput::Lazy(Box::new(move || {
                    c1.lock().unwrap().push("s1");
                    Ok(b"s1".to_vec())
                })),
                &last_err,
            )
            .unwrap();
        let c2 = calls.clone();
        queue
            .enqueue_immediate(
                WriteInput::Lazy(Box::new(move || {
                    c2.lock().unwrap().push("s2");
                    Err("serileştirme hatası".to_string())
                })),
                &last_err,
            )
            .unwrap();
        let first_rx = queue.enqueue_barrier(false).unwrap();

        let c3 = calls.clone();
        queue
            .enqueue_immediate(
                WriteInput::Lazy(Box::new(move || {
                    c3.lock().unwrap().push("s3");
                    Ok(b"s3".to_vec())
                })),
                &last_err,
            )
            .unwrap();
        queue
            .enqueue_immediate(WriteInput::Ready(Ok(b"w4".to_vec())), &last_err)
            .unwrap();
        let second_rx = queue.enqueue_barrier(false).unwrap();
        queue.disconnect();

        let mut writes = Vec::new();
        writer_loop(queue, last_err.clone(), |payload| {
            writes.push(payload.to_vec());
            Ok(())
        });

        assert!(first_rx.recv().unwrap().is_err());
        assert!(second_rx.recv().unwrap().is_ok());
        assert_eq!(*calls.lock().unwrap(), vec!["s2"]);
        assert_eq!(writes, vec![b"w4".to_vec()]);
        assert_eq!(*last_err.lock().unwrap(), None);
    }

    #[test]
    fn async_profile_writer_runs_serialize_off_caller_thread_and_flushes_on_drop() {
        let guard = TempDirGuard::new("writer-serialize-drop");
        let path = guard.dir.join("profile.json");
        let caller_id = thread::current().id();
        let worker_name = Arc::new(Mutex::new(None::<String>));
        let worker_id = Arc::new(Mutex::new(None::<thread::ThreadId>));
        let wn = worker_name.clone();
        let wid = worker_id.clone();

        {
            let writer = AsyncProfileWriter::new(path.clone());
            writer
                .enqueue_serialize(move || {
                    *wn.lock().unwrap() = thread::current().name().map(str::to_string);
                    *wid.lock().unwrap() = Some(thread::current().id());
                    Ok(br#"{"saved_on_worker":true}"#.to_vec())
                })
                .expect("serialize enqueue");
        }

        assert_eq!(worker_name.lock().unwrap().as_deref(), Some("oxibrowser-io"));
        assert_ne!(*worker_id.lock().unwrap(), Some(caller_id));
        assert_eq!(
            std::fs::read_to_string(&path).expect("drop sonrası dosya yazılmış olmalı"),
            r#"{"saved_on_worker":true}"#
        );
    }

    #[test]
    fn pending_deferred_slides_within_max_delay_and_never_starves() {
        let t0 = std::time::Instant::now();
        let debounce = std::time::Duration::from_millis(1000);
        let max_delay = std::time::Duration::from_secs(5);
        let mut pending = PendingDeferred::new(WriteInput::Ready(Ok(b"0".to_vec())), t0, debounce, max_delay);
        assert_eq!(pending.deadline, t0 + debounce);
        assert_eq!(pending.max_deadline, t0 + max_delay);

        for step in 1..=24 {
            let now = t0 + std::time::Duration::from_millis(step * 200);
            pending.replace(WriteInput::Ready(Ok(step.to_string().into_bytes())), now, debounce, max_delay);
            let expected = (now + debounce).min(t0 + max_delay);
            assert_eq!(pending.deadline, expected);
            assert_eq!(pending.max_deadline, t0 + max_delay);
        }
        assert_eq!(pending.remaining(t0 + max_delay), std::time::Duration::ZERO);
        // debounce > max_delay durumunda da tavan süre aşılmaz.
        let capped = PendingDeferred::new(
            WriteInput::Ready(Ok(b"x".to_vec())),
            t0,
            std::time::Duration::from_secs(10),
            std::time::Duration::from_secs(2),
        );
        assert_eq!(capped.deadline, t0 + std::time::Duration::from_secs(2));
    }

    #[test]
    fn async_profile_writer_coalesces_deferred_burst_and_commits_latest_idle() {
        let queue = WriterQueue::new();
        let worker_queue = Arc::clone(&queue);
        let last_err = Arc::new(Mutex::new(None));
        let worker_err = Arc::clone(&last_err);
        let writes = Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));
        let writes_ref = writes.clone();
        let handle = thread::spawn(move || {
            writer_loop(worker_queue, worker_err, move |payload| {
                writes_ref.lock().unwrap().push(payload.to_vec());
                Ok(())
            });
        });

        for i in 0..10 {
            let payload = format!("t{i}").into_bytes();
            queue
                .enqueue_deferred(
                    WriteInput::Lazy(Box::new(move || Ok(payload))),
                    std::time::Duration::from_millis(150),
                    std::time::Duration::from_millis(600),
                    &last_err,
                )
                .unwrap();
        }
        // Boşta kalsa bile deadline dolduğunda son değer yazılmalı ve tek yazıma birleşmeli.
        let waited = std::time::Instant::now();
        while writes.lock().unwrap().is_empty()
            && waited.elapsed() < std::time::Duration::from_secs(2)
        {
            thread::sleep(std::time::Duration::from_millis(10));
        }
        let ack_rx = queue.enqueue_barrier(true).unwrap();
        ack_rx.recv().unwrap().unwrap();
        handle.join().unwrap();

        assert_eq!(*writes.lock().unwrap(), vec![b"t9".to_vec()]);
    }

    #[test]
    fn async_profile_writer_deferred_flush_shutdown_urgent_and_disconnect() {
        // 1) Urgent Write pending deferred'ı geçersiz kılar; Flush pending deferred'ı hemen yazar;
        //    kanal kopması pending deferred'ı kaybetmez.
        let queue = WriterQueue::new();
        let last_err = Arc::new(Mutex::new(None));
        let long = std::time::Duration::from_secs(60);
        queue
            .enqueue_deferred(
                WriteInput::Lazy(Box::new(|| Ok(b"stale".to_vec()))),
                long,
                long,
                &last_err,
            )
            .unwrap();
        queue
            .enqueue_immediate(WriteInput::Ready(Ok(b"urgent".to_vec())), &last_err)
            .unwrap();
        queue
            .enqueue_deferred(
                WriteInput::Lazy(Box::new(|| Ok(b"flushed".to_vec()))),
                long,
                long,
                &last_err,
            )
            .unwrap();
        let flush_rx = queue.enqueue_barrier(false).unwrap();
        queue
            .enqueue_deferred(
                WriteInput::Lazy(Box::new(|| Ok(b"on_shutdown".to_vec()))),
                long,
                long,
                &last_err,
            )
            .unwrap();
        let shut_rx = queue.enqueue_barrier(true).unwrap();

        let mut writes = Vec::new();
        writer_loop(queue, last_err, |payload| {
            writes.push(payload.to_vec());
            Ok(())
        });
        flush_rx.recv().unwrap().unwrap();
        shut_rx.recv().unwrap().unwrap();
        assert_eq!(
            writes,
            vec![b"urgent".to_vec(), b"flushed".to_vec(), b"on_shutdown".to_vec()]
        );

        // Disconnect also commits the most recent title.
        let queue2 = WriterQueue::new();
        let err2 = Arc::new(Mutex::new(None));
        queue2
            .enqueue_deferred(
                WriteInput::Lazy(Box::new(|| Ok(b"after_urgent".to_vec()))),
                long,
                long,
                &err2,
            )
            .unwrap();
        queue2.disconnect();
        let mut writes2 = Vec::new();
        writer_loop(queue2, err2, |p| {
            writes2.push(p.to_vec());
            Ok(())
        });
        assert_eq!(writes2, vec![b"after_urgent".to_vec()]);
    }

    #[test]
    fn async_profile_writer_coalesces_100_writes_in_o1_slot_under_blocked_writer() {
        let queue = WriterQueue::new();
        let worker_queue = Arc::clone(&queue);
        let last_err = Arc::new(Mutex::new(None));
        let worker_err = Arc::clone(&last_err);

        let started_pair = Arc::new((Mutex::new(false), Condvar::new()));
        let release_pair = Arc::new((Mutex::new(false), Condvar::new()));
        let started_worker = Arc::clone(&started_pair);
        let release_worker = Arc::clone(&release_pair);

        let writes = Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));
        let writes_worker = Arc::clone(&writes);
        let handle = thread::spawn(move || {
            writer_loop(worker_queue, worker_err, move |payload| {
                if payload == b"block" {
                    let (lock, cvar) = &*started_worker;
                    *lock.lock().unwrap() = true;
                    cvar.notify_all();

                    let (rlock, rcvar) = &*release_worker;
                    let mut go = rlock.lock().unwrap();
                    while !*go {
                        go = rcvar.wait(go).unwrap();
                    }
                }
                writes_worker.lock().unwrap().push(payload.to_vec());
                Ok(())
            });
        });

        queue
            .enqueue_immediate(WriteInput::Ready(Ok(b"block".to_vec())), &last_err)
            .unwrap();
        {
            let (lock, cvar) = &*started_pair;
            let mut started = lock.lock().unwrap();
            while !*started {
                started = cvar.wait(started).unwrap();
            }
        }

        let live_closures = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        struct DropTracker(Arc<std::sync::atomic::AtomicUsize>, usize);
        impl Drop for DropTracker {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::Relaxed);
            }
        }

        for i in 0..100 {
            live_closures.fetch_add(1, Ordering::Relaxed);
            let tracker = DropTracker(Arc::clone(&live_closures), i);
            queue
                .enqueue_immediate(
                    WriteInput::Lazy(Box::new(move || {
                        Ok(format!("seq-{}", tracker.1).into_bytes())
                    })),
                    &last_err,
                )
                .unwrap();
            assert_eq!(queue.pending_counts(), (1, 0, 0));
            assert_eq!(live_closures.load(Ordering::Relaxed), 1);
        }

        {
            let (rlock, rcvar) = &*release_pair;
            *rlock.lock().unwrap() = true;
            rcvar.notify_all();
        }
        let ack_rx = queue.enqueue_barrier(true).unwrap();
        ack_rx.recv().unwrap().unwrap();
        handle.join().unwrap();

        assert_eq!(live_closures.load(Ordering::Relaxed), 0);
        assert_eq!(
            *writes.lock().unwrap(),
            vec![b"block".to_vec(), b"seq-99".to_vec()]
        );
        assert_eq!(*last_err.lock().unwrap(), None);
    }

    #[test]
    fn async_profile_writer_prioritizes_immediate_over_deferred_and_isolates_barriers_live() {
        let queue = WriterQueue::new();
        let worker_queue = Arc::clone(&queue);
        let last_err = Arc::new(Mutex::new(None));
        let worker_err = Arc::clone(&last_err);

        let started_pair = Arc::new((Mutex::new(false), Condvar::new()));
        let release_pair = Arc::new((Mutex::new(false), Condvar::new()));
        let started_worker = Arc::clone(&started_pair);
        let release_worker = Arc::clone(&release_pair);
        let writes = Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));
        let writes_worker = Arc::clone(&writes);

        let handle = thread::spawn(move || {
            writer_loop(worker_queue, worker_err, move |payload| {
                if payload == b"gate" {
                    let (lock, cvar) = &*started_worker;
                    *lock.lock().unwrap() = true;
                    cvar.notify_all();
                    let (rlock, rcvar) = &*release_worker;
                    let mut go = rlock.lock().unwrap();
                    while !*go {
                        go = rcvar.wait(go).unwrap();
                    }
                }
                writes_worker.lock().unwrap().push(payload.to_vec());
                if payload == b"b1-err" {
                    return Err("bariyer-1-hatasi".to_string());
                }
                Ok(())
            });
        });

        queue
            .enqueue_immediate(WriteInput::Ready(Ok(b"gate".to_vec())), &last_err)
            .unwrap();
        {
            let (lock, cvar) = &*started_pair;
            let mut started = lock.lock().unwrap();
            while !*started {
                started = cvar.wait(started).unwrap();
            }
        }

        // Write(1) -> Flush(1) -> Write(2) -> Flush(2) while worker is blocked.
        let long = std::time::Duration::from_secs(60);
        queue
            .enqueue_deferred(
                WriteInput::Lazy(Box::new(|| Ok(b"stale-def".to_vec()))),
                long,
                long,
                &last_err,
            )
            .unwrap();
        queue
            .enqueue_immediate(WriteInput::Ready(Ok(b"b1-err".to_vec())), &last_err)
            .unwrap();
        let b1 = queue.enqueue_barrier(false).unwrap();
        queue
            .enqueue_immediate(WriteInput::Ready(Ok(b"b2-ok".to_vec())), &last_err)
            .unwrap();
        // Deferred added after immediate must not delay immediate or erase it.
        queue
            .enqueue_deferred(
                WriteInput::Lazy(Box::new(|| Ok(b"after-b2-def".to_vec()))),
                long,
                long,
                &last_err,
            )
            .unwrap();
        assert_eq!(queue.pending_counts(), (1, 1, 1));
        let b2 = queue.enqueue_barrier(false).unwrap();
        assert_eq!(queue.pending_counts(), (0, 0, 2));

        // After barrier 2, test immediate priority over a long-debounce deferred without a barrier.
        let urgent_seen = Arc::new((Mutex::new(false), Condvar::new()));
        let urgent_worker = Arc::clone(&urgent_seen);
        queue
            .enqueue_immediate(
                WriteInput::Lazy(Box::new(move || {
                    let (lock, cvar) = &*urgent_worker;
                    *lock.lock().unwrap() = true;
                    cvar.notify_all();
                    Ok(b"urgent-now".to_vec())
                })),
                &last_err,
            )
            .unwrap();
        queue
            .enqueue_deferred(
                WriteInput::Lazy(Box::new(|| Ok(b"trailing-def".to_vec()))),
                long,
                long,
                &last_err,
            )
            .unwrap();
        {
            let (rlock, rcvar) = &*release_pair;
            *rlock.lock().unwrap() = true;
            rcvar.notify_all();
        }
        assert_eq!(b1.recv().unwrap().unwrap_err(), "bariyer-1-hatasi");
        assert!(b2.recv().unwrap().is_ok());

        // Urgent write must execute immediately without waiting for the 60s deferred debounce.
        {
            let (lock, cvar) = &*urgent_seen;
            let mut seen = lock.lock().unwrap();
            while !*seen {
                seen = cvar.wait(seen).unwrap();
            }
        }
        assert_eq!(queue.pending_counts().1, 1);

        let shut = queue.enqueue_barrier(true).unwrap();
        shut.recv().unwrap().unwrap();
        handle.join().unwrap();

        assert_eq!(
            *writes.lock().unwrap(),
            vec![
                b"gate".to_vec(),
                b"b1-err".to_vec(),
                b"b2-ok".to_vec(),
                b"after-b2-def".to_vec(),
                b"urgent-now".to_vec(),
                b"trailing-def".to_vec(),
            ]
        );
        assert_eq!(*last_err.lock().unwrap(), None);
        // Kapalı kuyruğa ekleme hata döndürür ve last_error güncellenir.
        assert!(queue
            .enqueue_immediate(WriteInput::Ready(Ok(b"late".to_vec())), &last_err)
            .is_err());
        assert!(last_err.lock().unwrap().is_some());
    }

    fn snap(store: u64, bytes: &'static [u8]) -> WriteInput {
        WriteInput::Snapshot(store, Box::new(move || Ok(bytes.to_vec())))
    }

    fn pause_snapshot(
        store: u64,
        res: Result<&'static [u8], &'static str>,
    ) -> (WriteInput, Receiver<()>, Sender<()>) {
        let ((in_tx, in_rx), (go_tx, go_rx)) = (mpsc::channel(), mpsc::channel());
        let input = WriteInput::Snapshot(
            store,
            Box::new(move || {
                let _ = in_tx.send(());
                go_rx.recv_timeout(std::time::Duration::from_secs(5)).expect("gate");
                res.map(|b| b.to_vec()).map_err(str::to_string)
            }),
        );
        (input, in_rx, go_tx)
    }

    fn spawn_test_writer(
        q: &Arc<WriterQueue>,
        e: &Arc<Mutex<Option<String>>>,
        w_tx: Sender<Vec<u8>>,
        fail_on: Option<&'static [u8]>,
    ) -> JoinHandle<()> {
        let (q, e) = (Arc::clone(q), Arc::clone(e));
        thread::spawn(move || {
            writer_loop(q, e, move |p| {
                let _ = w_tx.send(p.to_vec());
                if fail_on == Some(p) {
                    Err("write-err".to_string())
                } else {
                    Ok(())
                }
            })
        })
    }

    #[test]
    fn snapshot_promotes_matching_deferred_title_preserving_urgency_and_isolation() {
        let (t, long) = (std::time::Duration::from_secs(5), std::time::Duration::from_secs(60));
        let (queue, last_err) = (WriterQueue::new(), Arc::new(Mutex::new(None)));
        let (w_tx, w_rx) = mpsc::channel();
        let handle = spawn_test_writer(&queue, &last_err, w_tx, None);
        let (gate, gate_rx, gate_go) = pause_snapshot(99, Ok(b"gate"));
        queue.enqueue_immediate(gate, &last_err).unwrap();
        gate_rx.recv_timeout(t).unwrap();

        let (drop_tx, drop_rx) = mpsc::channel();
        struct DropSig(Sender<()>);
        impl Drop for DropSig {
            fn drop(&mut self) {
                let _ = self.0.send(());
            }
        }
        let sig = DropSig(drop_tx);
        let stale = WriteInput::Snapshot(
            1,
            Box::new(move || {
                let _s = sig;
                panic!("skipped");
            }),
        );
        queue.enqueue_immediate(stale, &last_err).unwrap();
        queue.enqueue_deferred(snap(1, b"t1"), long, long, &last_err).unwrap();
        assert_eq!(queue.pending_counts(), (1, 0, 0));
        drop_rx.recv_timeout(t).unwrap();
        gate_go.send(()).unwrap();
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"gate");
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"t1");

        // Mismatched store or non-snapshot must not promote (hold worker on g2 for deterministic counts).
        let (g2, g2_rx, g2_go) = pause_snapshot(98, Ok(b"g2"));
        queue.enqueue_immediate(g2, &last_err).unwrap();
        g2_rx.recv_timeout(t).unwrap();
        let mut barriers = Vec::new();
        for (imm, def) in [
            (snap(1, b"s1"), snap(2, b"s2")),
            (WriteInput::Lazy(Box::new(|| Ok(b"l1".to_vec()))), snap(1, b"t2")),
            (snap(1, b"s3"), WriteInput::Lazy(Box::new(|| Ok(b"l2".to_vec())))),
        ] {
            queue.enqueue_immediate(imm, &last_err).unwrap();
            queue.enqueue_deferred(def, long, long, &last_err).unwrap();
            let p = queue.pending_counts();
            assert_eq!((p.0, p.1), (1, 1));
            barriers.push(queue.enqueue_barrier(barriers.len() == 2).unwrap());
        }
        g2_go.send(()).unwrap();
        for b in barriers {
            b.recv_timeout(t).unwrap().unwrap();
        }
        handle.join().unwrap();
        let got: Vec<_> = w_rx.try_iter().collect();
        assert_eq!(got, vec![b"g2", b"s1", b"s2", b"l1", b"t2", b"s3", b"l2"]);
    }

    #[test]
    fn snapshot_in_flight_coalesces_active_and_front_barrier_without_starvation() {
        let (t, long) = (std::time::Duration::from_secs(5), std::time::Duration::from_secs(60));
        let (queue, last_err) = (WriterQueue::new(), Arc::new(Mutex::new(None)));
        let (w_tx, w_rx) = mpsc::channel();
        let handle = spawn_test_writer(&queue, &last_err, w_tx, None);

        // Active deferred: skips s1 write, runs t1 immediately, and t2 cannot starve t1.
        let (s1, s1_rx, s1_go) = pause_snapshot(1, Ok(b"s1"));
        let (t1, t1_rx, t1_go) = pause_snapshot(1, Ok(b"t1"));
        queue.enqueue_immediate(s1, &last_err).unwrap();
        s1_rx.recv_timeout(t).unwrap();
        queue.enqueue_deferred(t1, long, long, &last_err).unwrap();
        s1_go.send(()).unwrap();
        t1_rx.recv_timeout(t).unwrap();
        queue.enqueue_deferred(snap(1, b"t2"), long, long, &last_err).unwrap();
        t1_go.send(()).unwrap();
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"t1");
        queue.enqueue_barrier(false).unwrap().recv_timeout(t).unwrap().unwrap();
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"t2");

        // Front barrier deferred: skips s2 write and leaves t3 sealed in front barrier.
        let (s2, s2_rx, s2_go) = pause_snapshot(1, Ok(b"s2"));
        queue.enqueue_immediate(s2, &last_err).unwrap();
        s2_rx.recv_timeout(t).unwrap();
        queue.enqueue_deferred(snap(1, b"t3"), long, long, &last_err).unwrap();
        let shut = queue.enqueue_barrier(true).unwrap();
        s2_go.send(()).unwrap();
        shut.recv_timeout(t).unwrap().unwrap();
        handle.join().unwrap();
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"t3");
        assert!(w_rx.try_recv().is_err());
    }

    #[test]
    fn snapshot_in_flight_keeps_other_store_titles_separate() {
        let timeout = std::time::Duration::from_secs(5);
        let long = std::time::Duration::from_secs(60);
        let queue = WriterQueue::new();
        let error = Arc::new(Mutex::new(None));
        let (tx, rx) = mpsc::channel();
        let worker = spawn_test_writer(&queue, &error, tx, None);
        for sealed in [false, true] {
            let (session, started, resume) = pause_snapshot(1, Ok(b"session"));
            queue.enqueue_immediate(session, &error).unwrap();
            started.recv_timeout(timeout).unwrap();
            queue.enqueue_deferred(snap(2, b"title"), long, long, &error).unwrap();
            let barrier = sealed.then(|| queue.enqueue_barrier(true).unwrap());
            resume.send(()).unwrap();
            assert_eq!(rx.recv_timeout(timeout).unwrap(), b"session");
            let ack = barrier.unwrap_or_else(|| queue.enqueue_barrier(false).unwrap());
            ack.recv_timeout(timeout).unwrap().unwrap();
            assert_eq!(rx.recv_timeout(timeout).unwrap(), b"title");
        }
        worker.join().unwrap();
    }

    #[test]
    fn snapshot_in_flight_respects_barriers_unrelated_writes_and_errors() {
        let (t, long) = (std::time::Duration::from_secs(5), std::time::Duration::from_secs(60));
        let (queue, last_err) = (WriterQueue::new(), Arc::new(Mutex::new(None)));
        let (w_tx, w_rx) = mpsc::channel();
        let handle = spawn_test_writer(&queue, &last_err, w_tx, Some(b"bad"));

        // 1) Empty front barrier blocks looking past it.
        let (s1, s1_rx, s1_go) = pause_snapshot(1, Ok(b"s1"));
        queue.enqueue_immediate(s1, &last_err).unwrap();
        s1_rx.recv_timeout(t).unwrap();
        let b1 = queue.enqueue_barrier(false).unwrap();
        queue.enqueue_immediate(snap(1, b"after"), &last_err).unwrap();
        let b2 = queue.enqueue_barrier(false).unwrap();
        s1_go.send(()).unwrap();
        b1.recv_timeout(t).unwrap().unwrap();
        b2.recv_timeout(t).unwrap().unwrap();
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"s1");
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"after");

        // 2) Unrelated immediate in front barrier prevents skipping s2.
        let (s2, s2_rx, s2_go) = pause_snapshot(1, Ok(b"s2"));
        queue.enqueue_immediate(s2, &last_err).unwrap();
        s2_rx.recv_timeout(t).unwrap();
        queue.enqueue_immediate(WriteInput::Ready(Ok(b"other".to_vec())), &last_err).unwrap();
        queue.enqueue_deferred(snap(1, b"t2"), long, long, &last_err).unwrap();
        let b3 = queue.enqueue_barrier(false).unwrap();
        s2_go.send(()).unwrap();
        b3.recv_timeout(t).unwrap().unwrap();
        let got: Vec<_> = (0..3).map(|_| w_rx.recv_timeout(t).unwrap()).collect();
        assert_eq!(got, vec![b"s2".to_vec(), b"other".to_vec(), b"t2".to_vec()]);

        // 3) Front barrier deferred error propagates and recovers.
        let (s3, s3_rx, s3_go) = pause_snapshot(1, Ok(b"s3"));
        queue.enqueue_immediate(s3, &last_err).unwrap();
        s3_rx.recv_timeout(t).unwrap();
        queue.enqueue_deferred(snap(1, b"bad"), long, long, &last_err).unwrap();
        let b4 = queue.enqueue_barrier(false).unwrap();
        s3_go.send(()).unwrap();
        assert_eq!(b4.recv_timeout(t).unwrap().unwrap_err(), "write-err");
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"bad");
        assert_eq!(last_err.lock().unwrap().as_deref(), Some("write-err"));

        // 4) Failed s4 serialization is recorded (not skipped) before deferred flush recovers.
        let (s4, s4_rx, s4_go) = pause_snapshot(1, Err("ser-err"));
        queue.enqueue_immediate(s4, &last_err).unwrap();
        s4_rx.recv_timeout(t).unwrap();
        queue.enqueue_deferred(snap(1, b"recover"), long, long, &last_err).unwrap();
        s4_go.send(()).unwrap();
        let start = std::time::Instant::now();
        while last_err.lock().unwrap().as_deref() != Some("ser-err") {
            assert!(start.elapsed() < t);
            thread::yield_now();
        }
        assert!(w_rx.try_recv().is_err());
        queue.enqueue_barrier(false).unwrap().recv_timeout(t).unwrap().unwrap();
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"recover");
        assert_eq!(*last_err.lock().unwrap(), None);

        // 5) Expired deferred title never coalesces into another deferred title.
        let (d1, d1_rx, d1_go) = pause_snapshot(1, Ok(b"d1"));
        queue.enqueue_deferred(d1, std::time::Duration::ZERO, std::time::Duration::ZERO, &last_err).unwrap();
        d1_rx.recv_timeout(t).unwrap();
        queue.enqueue_deferred(snap(1, b"d2"), long, long, &last_err).unwrap();
        d1_go.send(()).unwrap();
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"d1");
        queue.enqueue_barrier(true).unwrap().recv_timeout(t).unwrap().unwrap();
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"d2");
        handle.join().unwrap();
    }

    #[test]
    fn snapshot_in_flight_coalesces_immediate_active_and_sealed_without_starvation() {
        let (t, long) = (std::time::Duration::from_secs(5), std::time::Duration::from_secs(60));
        let (queue, last_err) = (WriterQueue::new(), Arc::new(Mutex::new(None)));
        let (w_tx, w_rx) = mpsc::channel();
        let handle = spawn_test_writer(&queue, &last_err, w_tx, None);

        // Active immediate: skips s1 write, runs s2 immediately, and s3 cannot starve s2.
        let (s1, s1_rx, s1_go) = pause_snapshot(1, Ok(b"s1"));
        let (s2, s2_rx, s2_go) = pause_snapshot(1, Ok(b"s2"));
        queue.enqueue_immediate(s1, &last_err).unwrap();
        s1_rx.recv_timeout(t).unwrap();
        queue.enqueue_immediate(s2, &last_err).unwrap();
        s1_go.send(()).unwrap();
        s2_rx.recv_timeout(t).unwrap();
        assert!(w_rx.try_recv().is_err());
        queue.enqueue_immediate(snap(1, b"s3"), &last_err).unwrap();
        s2_go.send(()).unwrap();
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"s2");
        queue.enqueue_barrier(false).unwrap().recv_timeout(t).unwrap().unwrap();
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"s3");

        // Deferred beside active immediate prevents skipping s4.
        let (s4, s4_rx, s4_go) = pause_snapshot(1, Ok(b"s4"));
        queue.enqueue_immediate(s4, &last_err).unwrap();
        s4_rx.recv_timeout(t).unwrap();
        queue.enqueue_immediate(snap(1, b"s5"), &last_err).unwrap();
        queue.enqueue_deferred(snap(2, b"d1"), long, long, &last_err).unwrap();
        assert_eq!(queue.pending_counts(), (1, 1, 0));
        s4_go.send(()).unwrap();
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"s4");
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"s5");
        queue.enqueue_barrier(false).unwrap().recv_timeout(t).unwrap().unwrap();
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"d1");

        // Sealed front barrier immediate: skips s6 write and keeps waiters + shutdown intact.
        let (s6, s6_rx, s6_go) = pause_snapshot(1, Ok(b"s6"));
        queue.enqueue_immediate(s6, &last_err).unwrap();
        s6_rx.recv_timeout(t).unwrap();
        queue.enqueue_immediate(snap(1, b"s7"), &last_err).unwrap();
        let b1 = queue.enqueue_barrier(false).unwrap();
        let shut = queue.enqueue_barrier(true).unwrap();
        assert_eq!(queue.pending_counts(), (0, 0, 1));
        s6_go.send(()).unwrap();
        b1.recv_timeout(t).unwrap().unwrap();
        shut.recv_timeout(t).unwrap().unwrap();
        handle.join().unwrap();
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"s7");
        assert!(w_rx.try_recv().is_err());
    }

    #[test]
    fn snapshot_in_flight_immediate_guards_other_store_empty_barrier_and_deferred_beside() {
        let (t, long) = (std::time::Duration::from_secs(5), std::time::Duration::from_secs(60));
        let (queue, last_err) = (WriterQueue::new(), Arc::new(Mutex::new(None)));
        let (w_tx, w_rx) = mpsc::channel();
        let handle = spawn_test_writer(&queue, &last_err, w_tx, Some(b"s3-bad"));

        // Other store (active): must not supersede.
        let (s1, s1_rx, s1_go) = pause_snapshot(1, Ok(b"s1"));
        queue.enqueue_immediate(s1, &last_err).unwrap();
        s1_rx.recv_timeout(t).unwrap();
        queue.enqueue_immediate(snap(2, b"other-a"), &last_err).unwrap();
        s1_go.send(()).unwrap();
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"s1");
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"other-a");

        // Other store (sealed): must not supersede.
        let (s2, s2_rx, s2_go) = pause_snapshot(1, Ok(b"s2"));
        queue.enqueue_immediate(s2, &last_err).unwrap();
        s2_rx.recv_timeout(t).unwrap();
        queue.enqueue_immediate(snap(2, b"other-s"), &last_err).unwrap();
        let b1 = queue.enqueue_barrier(false).unwrap();
        s2_go.send(()).unwrap();
        b1.recv_timeout(t).unwrap().unwrap();
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"s2");
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"other-s");

        // Empty front barrier blocks crossing and reports last_error.
        let (s3, s3_rx, s3_go) = pause_snapshot(1, Ok(b"s3-bad"));
        queue.enqueue_immediate(s3, &last_err).unwrap();
        s3_rx.recv_timeout(t).unwrap();
        let empty = queue.enqueue_barrier(false).unwrap();
        queue.enqueue_immediate(snap(1, b"after"), &last_err).unwrap();
        let b2 = queue.enqueue_barrier(false).unwrap();
        s3_go.send(()).unwrap();
        assert_eq!(empty.recv_timeout(t).unwrap().unwrap_err(), "write-err");
        b2.recv_timeout(t).unwrap().unwrap();
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"s3-bad");
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"after");

        // Deferred beside immediate in front barrier prevents skipping s4.
        let (s4, s4_rx, s4_go) = pause_snapshot(1, Ok(b"s4"));
        queue.enqueue_immediate(s4, &last_err).unwrap();
        s4_rx.recv_timeout(t).unwrap();
        queue.enqueue_immediate(snap(1, b"s5"), &last_err).unwrap();
        queue.enqueue_deferred(snap(2, b"d1"), long, long, &last_err).unwrap();
        let shut = queue.enqueue_barrier(true).unwrap();
        s4_go.send(()).unwrap();
        shut.recv_timeout(t).unwrap().unwrap();
        handle.join().unwrap();
        let got: Vec<_> = (0..3).map(|_| w_rx.recv_timeout(t).unwrap()).collect();
        assert_eq!(got, vec![b"s4".to_vec(), b"s5".to_vec(), b"d1".to_vec()]);
        assert!(w_rx.try_recv().is_err());
    }

    #[test]
    fn snapshot_in_flight_immediate_failure_propagates_with_original_fallback() {
        let t = std::time::Duration::from_secs(5);
        let (queue, last_err) = (WriterQueue::new(), Arc::new(Mutex::new(None)));
        let (w_tx, w_rx) = mpsc::channel();
        let handle = {
            let (q, e) = (Arc::clone(&queue), Arc::clone(&last_err));
            thread::spawn(move || {
                writer_loop(q, e, move |p| {
                    let _ = w_tx.send(p.to_vec());
                    match p {
                        b"bad-new" => Err("newer-write-err".to_string()),
                        b"bad-orig" => Err("fallback-write-err".to_string()),
                        _ => Ok(()),
                    }
                })
            })
        };

        // 1) Sealed newer serialization failure writes durable original fallback and keeps error.
        let (orig1, orig1_rx, orig1_go) = pause_snapshot(1, Ok(b"orig1"));
        queue.enqueue_immediate(orig1, &last_err).unwrap();
        orig1_rx.recv_timeout(t).unwrap();
        queue
            .enqueue_immediate(
                WriteInput::Snapshot(1, Box::new(|| Err("newer-ser-err".to_string()))),
                &last_err,
            )
            .unwrap();
        let b1 = queue.enqueue_barrier(false).unwrap();
        orig1_go.send(()).unwrap();
        assert_eq!(b1.recv_timeout(t).unwrap().unwrap_err(), "newer-ser-err");
        assert_eq!(last_err.lock().unwrap().as_deref(), Some("newer-ser-err"));
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"orig1");
        assert!(w_rx.try_recv().is_err());

        // 2) Active newer write failure writes durable original fallback and keeps error.
        let (orig2, orig2_rx, orig2_go) = pause_snapshot(1, Ok(b"orig2"));
        let (bad_new, bad_new_rx, bad_new_go) = pause_snapshot(1, Ok(b"bad-new"));
        queue.enqueue_immediate(orig2, &last_err).unwrap();
        orig2_rx.recv_timeout(t).unwrap();
        queue.enqueue_immediate(bad_new, &last_err).unwrap();
        orig2_go.send(()).unwrap();
        bad_new_rx.recv_timeout(t).unwrap();
        bad_new_go.send(()).unwrap();
        let b2 = queue.enqueue_barrier(false).unwrap();
        assert_eq!(b2.recv_timeout(t).unwrap().unwrap_err(), "newer-write-err");
        assert_eq!(last_err.lock().unwrap().as_deref(), Some("newer-write-err"));
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"bad-new");
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"orig2");
        assert!(w_rx.try_recv().is_err());

        // 3) Newer failure plus fallback write failure preserves the latest failure.
        let (orig3, orig3_rx, orig3_go) = pause_snapshot(1, Ok(b"bad-orig"));
        queue.enqueue_immediate(orig3, &last_err).unwrap();
        orig3_rx.recv_timeout(t).unwrap();
        queue
            .enqueue_immediate(
                WriteInput::Snapshot(1, Box::new(|| Err("newer-ser-err-2".to_string()))),
                &last_err,
            )
            .unwrap();
        let b3 = queue.enqueue_barrier(false).unwrap();
        orig3_go.send(()).unwrap();
        let error = b3.recv_timeout(t).unwrap().unwrap_err();
        assert!(error.contains("newer-ser-err-2") && error.contains("fallback-write-err"));
        assert_eq!(last_err.lock().unwrap().as_ref(), Some(&error));
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"bad-orig");

        // 4) Subsequent successful superseding immediate clears error and exits cleanly.
        let (orig4, orig4_rx, orig4_go) = pause_snapshot(1, Ok(b"orig4"));
        queue.enqueue_immediate(orig4, &last_err).unwrap();
        orig4_rx.recv_timeout(t).unwrap();
        queue.enqueue_immediate(snap(1, b"ok-new"), &last_err).unwrap();
        let shut = queue.enqueue_barrier(true).unwrap();
        orig4_go.send(()).unwrap();
        shut.recv_timeout(t).unwrap().unwrap();
        handle.join().unwrap();
        assert_eq!(*last_err.lock().unwrap(), None);
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"ok-new");
        assert!(w_rx.try_recv().is_err());
    }

    fn verified(store: u64, bytes: &'static [u8]) -> WriteInput {
        WriteInput::Verified(store, Box::new(move || Ok(bytes.to_vec())))
    }

    fn pause_verified(
        store: u64,
        res: Result<&'static [u8], &'static str>,
    ) -> (WriteInput, Receiver<()>, Sender<()>) {
        let ((in_tx, in_rx), (go_tx, go_rx)) = (mpsc::channel(), mpsc::channel());
        let input = WriteInput::Verified(
            store,
            Box::new(move || {
                let _ = in_tx.send(());
                go_rx.recv_timeout(std::time::Duration::from_secs(5)).expect("gate");
                res.map(|b| b.to_vec()).map_err(str::to_string)
            }),
        );
        (input, in_rx, go_tx)
    }

    #[test]
    fn verified_supersedes_snapshot_active_and_sealed_and_blocks_invalid_cases() {
        let (t, long) = (std::time::Duration::from_secs(5), std::time::Duration::from_secs(60));
        let (queue, last_err) = (WriterQueue::new(), Arc::new(Mutex::new(None)));
        let (w_tx, w_rx) = mpsc::channel();
        let handle = spawn_test_writer(&queue, &last_err, w_tx, Some(b"s-err"));

        // Positive active: skips s1 write, runs v1 immediately, and v2 cannot starve v1.
        let (s1, s1_rx, s1_go) = pause_snapshot(1, Ok(b"s1"));
        let (v1, v1_rx, v1_go) = pause_verified(1, Ok(b"v1"));
        queue.enqueue_immediate(s1, &last_err).unwrap();
        s1_rx.recv_timeout(t).unwrap();
        queue.enqueue_immediate(v1, &last_err).unwrap();
        s1_go.send(()).unwrap();
        v1_rx.recv_timeout(t).unwrap();
        assert!(w_rx.try_recv().is_err());
        queue.enqueue_immediate(verified(1, b"v2"), &last_err).unwrap();
        v1_go.send(()).unwrap();
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"v1");
        queue.enqueue_barrier(false).unwrap().recv_timeout(t).unwrap().unwrap();
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"v2");

        // Positive sealed: skips s2 write and keeps front-barrier waiters intact.
        let (s2, s2_rx, s2_go) = pause_snapshot(1, Ok(b"s2"));
        queue.enqueue_immediate(s2, &last_err).unwrap();
        s2_rx.recv_timeout(t).unwrap();
        queue.enqueue_immediate(verified(1, b"v3"), &last_err).unwrap();
        let b_sealed = queue.enqueue_barrier(false).unwrap();
        assert_eq!(queue.pending_counts(), (0, 0, 1));
        s2_go.send(()).unwrap();
        b_sealed.recv_timeout(t).unwrap().unwrap();
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"v3");
        assert!(w_rx.try_recv().is_err());

        // Negative other-store (active and sealed): never supersedes.
        let (s3, s3_rx, s3_go) = pause_snapshot(1, Ok(b"s3"));
        queue.enqueue_immediate(s3, &last_err).unwrap();
        s3_rx.recv_timeout(t).unwrap();
        queue.enqueue_immediate(verified(2, b"other-a"), &last_err).unwrap();
        s3_go.send(()).unwrap();
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"s3");
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"other-a");

        let (s4, s4_rx, s4_go) = pause_snapshot(1, Ok(b"s4"));
        queue.enqueue_immediate(s4, &last_err).unwrap();
        s4_rx.recv_timeout(t).unwrap();
        queue.enqueue_immediate(verified(2, b"other-s"), &last_err).unwrap();
        let b_other = queue.enqueue_barrier(false).unwrap();
        s4_go.send(()).unwrap();
        b_other.recv_timeout(t).unwrap().unwrap();
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"s4");
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"other-s");

        // Negative verified predecessor: active Snapshot and sealed Verified never skip it.
        let (vp1, vp1_rx, vp1_go) = pause_verified(1, Ok(b"vp1"));
        queue.enqueue_immediate(vp1, &last_err).unwrap();
        vp1_rx.recv_timeout(t).unwrap();
        queue.enqueue_immediate(snap(1, b"after-vp1"), &last_err).unwrap();
        vp1_go.send(()).unwrap();
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"vp1");
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"after-vp1");

        let (vp2, vp2_rx, vp2_go) = pause_verified(1, Ok(b"vp2"));
        queue.enqueue_immediate(vp2, &last_err).unwrap();
        vp2_rx.recv_timeout(t).unwrap();
        queue.enqueue_immediate(verified(1, b"after-vp2"), &last_err).unwrap();
        let b_vp2 = queue.enqueue_barrier(false).unwrap();
        vp2_go.send(()).unwrap();
        b_vp2.recv_timeout(t).unwrap().unwrap();
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"vp2");
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"after-vp2");

        // Negative deferred title coalescing: deferred Snapshot must not promote over Verified,
        // and verified predecessor must not skip deferred Snapshot.
        let (vp3, vp3_rx, vp3_go) = pause_verified(1, Ok(b"vp3"));
        queue.enqueue_immediate(vp3, &last_err).unwrap();
        vp3_rx.recv_timeout(t).unwrap();
        queue.enqueue_immediate(verified(1, b"v-keep"), &last_err).unwrap();
        queue.enqueue_deferred(snap(1, b"def-keep"), long, long, &last_err).unwrap();
        assert_eq!(queue.pending_counts(), (1, 1, 0));
        vp3_go.send(()).unwrap();
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"vp3");
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"v-keep");
        queue.enqueue_barrier(false).unwrap().recv_timeout(t).unwrap().unwrap();
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"def-keep");

        // Negative empty front barrier: blocks crossing and preserves predecessor error.
        let (s5, s5_rx, s5_go) = pause_snapshot(1, Ok(b"s-err"));
        queue.enqueue_immediate(s5, &last_err).unwrap();
        s5_rx.recv_timeout(t).unwrap();
        let empty = queue.enqueue_barrier(false).unwrap();
        queue.enqueue_immediate(verified(1, b"after-b"), &last_err).unwrap();
        let b_after = queue.enqueue_barrier(false).unwrap();
        s5_go.send(()).unwrap();
        assert_eq!(empty.recv_timeout(t).unwrap().unwrap_err(), "write-err");
        b_after.recv_timeout(t).unwrap().unwrap();
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"s-err");
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"after-b");

        // Negative deferred beside verified (sealed) prevents skipping s6.
        let (s6, s6_rx, s6_go) = pause_snapshot(1, Ok(b"s6"));
        queue.enqueue_immediate(s6, &last_err).unwrap();
        s6_rx.recv_timeout(t).unwrap();
        queue.enqueue_immediate(verified(1, b"v6"), &last_err).unwrap();
        queue.enqueue_deferred(snap(1, b"d6"), long, long, &last_err).unwrap();
        let shut = queue.enqueue_barrier(true).unwrap();
        s6_go.send(()).unwrap();
        shut.recv_timeout(t).unwrap().unwrap();
        handle.join().unwrap();
        let got: Vec<_> = (0..3).map(|_| w_rx.recv_timeout(t).unwrap()).collect();
        assert_eq!(got, vec![b"s6".to_vec(), b"v6".to_vec(), b"d6".to_vec()]);
        assert!(w_rx.try_recv().is_err());
    }

    #[test]
    fn verified_superseding_failure_propagates_with_original_fallback() {
        let t = std::time::Duration::from_secs(5);
        let (queue, last_err) = (WriterQueue::new(), Arc::new(Mutex::new(None)));
        let (w_tx, w_rx) = mpsc::channel();
        let handle = {
            let (q, e) = (Arc::clone(&queue), Arc::clone(&last_err));
            thread::spawn(move || {
                writer_loop(q, e, move |p| {
                    let _ = w_tx.send(p.to_vec());
                    match p {
                        b"bad-v" => Err("verified-write-err".to_string()),
                        b"bad-orig" => Err("fallback-write-err".to_string()),
                        _ => Ok(()),
                    }
                })
            })
        };

        // 1) Sealed newer Verified serialization failure writes original fallback and keeps error.
        let (orig1, orig1_rx, orig1_go) = pause_snapshot(1, Ok(b"orig1"));
        queue.enqueue_immediate(orig1, &last_err).unwrap();
        orig1_rx.recv_timeout(t).unwrap();
        queue
            .enqueue_immediate(
                WriteInput::Verified(1, Box::new(|| Err("verified-ser-err".to_string()))),
                &last_err,
            )
            .unwrap();
        let b1 = queue.enqueue_barrier(false).unwrap();
        orig1_go.send(()).unwrap();
        assert_eq!(b1.recv_timeout(t).unwrap().unwrap_err(), "verified-ser-err");
        assert_eq!(last_err.lock().unwrap().as_deref(), Some("verified-ser-err"));
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"orig1");
        assert!(w_rx.try_recv().is_err());

        // 2) Active newer Verified write failure writes original fallback and keeps error.
        let (orig2, orig2_rx, orig2_go) = pause_snapshot(1, Ok(b"orig2"));
        let (bad_v, bad_v_rx, bad_v_go) = pause_verified(1, Ok(b"bad-v"));
        queue.enqueue_immediate(orig2, &last_err).unwrap();
        orig2_rx.recv_timeout(t).unwrap();
        queue.enqueue_immediate(bad_v, &last_err).unwrap();
        orig2_go.send(()).unwrap();
        bad_v_rx.recv_timeout(t).unwrap();
        bad_v_go.send(()).unwrap();
        let b2 = queue.enqueue_barrier(false).unwrap();
        assert_eq!(b2.recv_timeout(t).unwrap().unwrap_err(), "verified-write-err");
        assert_eq!(last_err.lock().unwrap().as_deref(), Some("verified-write-err"));
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"bad-v");
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"orig2");
        assert!(w_rx.try_recv().is_err());

        // 3) Newer Verified failure plus fallback write failure preserves both errors.
        let (orig3, orig3_rx, orig3_go) = pause_snapshot(1, Ok(b"bad-orig"));
        queue.enqueue_immediate(orig3, &last_err).unwrap();
        orig3_rx.recv_timeout(t).unwrap();
        queue
            .enqueue_immediate(
                WriteInput::Verified(1, Box::new(|| Err("verified-ser-err-2".to_string()))),
                &last_err,
            )
            .unwrap();
        let b3 = queue.enqueue_barrier(false).unwrap();
        orig3_go.send(()).unwrap();
        let error = b3.recv_timeout(t).unwrap().unwrap_err();
        assert!(error.contains("verified-ser-err-2") && error.contains("fallback-write-err"));
        assert_eq!(last_err.lock().unwrap().as_ref(), Some(&error));
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"bad-orig");

        // 4) Subsequent successful superseding Verified clears error and exits cleanly.
        let (orig4, orig4_rx, orig4_go) = pause_snapshot(1, Ok(b"orig4"));
        queue.enqueue_immediate(orig4, &last_err).unwrap();
        orig4_rx.recv_timeout(t).unwrap();
        queue.enqueue_immediate(verified(1, b"ok-v"), &last_err).unwrap();
        let shut = queue.enqueue_barrier(true).unwrap();
        orig4_go.send(()).unwrap();
        shut.recv_timeout(t).unwrap().unwrap();
        handle.join().unwrap();
        assert_eq!(*last_err.lock().unwrap(), None);
        assert_eq!(w_rx.recv_timeout(t).unwrap(), b"ok-v");
        assert!(w_rx.try_recv().is_err());
    }

    #[test]
    fn build_browser_launch_args_merges_single_enable_features_for_all_combos() {
        for hw in HwAccelProfile::ALL {
            for dns in crate::dns::DnsProvider::ALL {
                let args = build_browser_launch_args(hw, dns);
                assert!(args.contains(WRY_DEFAULT_DISABLE_FEATURES));
                assert_eq!(args.matches("--disable-features=").count(), 1);
                assert!(
                    args.matches("--enable-features=").count() <= 1,
                    "Tekrarlanan --enable-features tespit edildi ({hw:?}, {dns:?}): {args}"
                );
                if let Some(tpl) = dns.doh_template() {
                    let encoded = crate::dns::encode_doh_field_trial_param(tpl);
                    assert!(args.contains("dns-over-https<DoHTrial"));
                    assert!(args.contains(&format!("server/{encoded}/method/POST")));
                } else {
                    assert!(!args.contains("DoHTrial"));
                }
            }
        }
    }

    #[test]
    fn build_browser_launch_args_disables_privacy_sandbox_once_without_dupes() {
        for dns in [crate::dns::DnsProvider::Cloudflare, crate::dns::DnsProvider::System] {
            for hw in HwAccelProfile::ALL {
                let args = build_browser_launch_args(hw, dns);
                assert_eq!(args.matches("--disable-features=").count(), 1);
                let flag = args
                    .split_whitespace()
                    .find_map(|tok| tok.strip_prefix("--disable-features="))
                    .expect("--disable-features= bulunmalı");
                let feats: Vec<&str> = flag.split(',').collect();
                let mut unique = std::collections::HashSet::new();
                for f in &feats {
                    assert!(
                        unique.insert(*f),
                        "Tekrarlanan disabled feature '{f}' ({hw:?}, {dns:?}): {flag}"
                    );
                }
                for required in [
                    "msWebOOUI",
                    "msPdfOOUI",
                    "msSmartScreenProtection",
                    "PrivacySandboxAdsAPIsOverride",
                    "Topics",
                    "Fledge",
                    "InterestGroupStorage",
                ] {
                    assert!(
                        feats.contains(&required),
                        "Eksik disabled feature '{required}' ({hw:?}, {dns:?}): {flag}"
                    );
                }
            }
        }
    }
}
