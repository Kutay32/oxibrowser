//! Donanım hızlandırma profilleri, arka plan sekme uyutma (Memory Saver)
//! ve birleştirilmiş asenkron disk yazıcı (`AsyncProfileWriter`).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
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

enum WriteInput {
    Ready(Result<Vec<u8>, String>),
    Lazy(Box<dyn FnOnce() -> Result<Vec<u8>, String> + Send>),
}

impl WriteInput {
    fn into_bytes(self) -> Result<Vec<u8>, String> {
        match self {
            Self::Ready(res) => res,
            Self::Lazy(serializer) => serializer(),
        }
    }
}

enum WriterMsg {
    Write(Result<Vec<u8>, String>),
    Serialize(Box<dyn FnOnce() -> Result<Vec<u8>, String> + Send>),
    Flush(Sender<Result<(), String>>),
    Shutdown(Sender<Result<(), String>>),
}

/// Arka plan iş parçacığında (`oxibrowser-io`) ardışık profil yazımlarını birleştirip
/// atomik olarak diske kaydeden yazıcı.
pub struct AsyncProfileWriter {
    tx: Sender<WriterMsg>,
    handle: Mutex<Option<JoinHandle<()>>>,
    last_error: Arc<Mutex<Option<String>>>,
}

impl AsyncProfileWriter {
    pub fn new(path: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel::<WriterMsg>();
        let last_error = Arc::new(Mutex::new(None));
        let err_slot = last_error.clone();
        let handle = thread::Builder::new()
            .name("oxibrowser-io".to_string())
            .spawn(move || writer_loop(rx, err_slot, |bytes| write_atomic_with_retry(&path, bytes)))
            .ok();
        Self {
            tx,
            handle: Mutex::new(handle),
            last_error,
        }
    }

    pub fn enqueue(&self, json_bytes: Vec<u8>) -> Result<(), ()> {
        self.enqueue_result(Ok(json_bytes)).map_err(|_| ())
    }

    pub(crate) fn enqueue_result(&self, payload: Result<Vec<u8>, String>) -> Result<(), String> {
        self.send_write_msg(WriterMsg::Write(payload))
    }

    pub(crate) fn enqueue_serialize(
        &self,
        serializer: impl FnOnce() -> Result<Vec<u8>, String> + Send + 'static,
    ) -> Result<(), String> {
        self.send_write_msg(WriterMsg::Serialize(Box::new(serializer)))
    }

    fn send_write_msg(&self, msg: WriterMsg) -> Result<(), String> {
        self.tx.send(msg).map_err(|_| {
            let error = "Arka plan yazıcı kanalı kapalı".to_string();
            if let Ok(mut slot) = self.last_error.lock() {
                *slot = Some(error.clone());
            }
            error
        })
    }

    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().ok().and_then(|g| g.clone())
    }

    pub fn flush(&self) -> Result<(), String> {
        let (ack_tx, ack_rx) = mpsc::channel();
        self.tx
            .send(WriterMsg::Flush(ack_tx))
            .map_err(|_| "Arka plan yazıcı kanalı kapalı".to_string())?;
        ack_rx
            .recv()
            .map_err(|_| "Arka plan yazıcı yanıt vermedi".to_string())?
    }
}

impl Drop for AsyncProfileWriter {
    fn drop(&mut self) {
        let (ack_tx, ack_rx) = mpsc::channel();
        if self.tx.send(WriterMsg::Shutdown(ack_tx)).is_ok() {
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
    match crate::crypto::write_file_atomic(path, bytes, false) {
        Ok(()) => Ok(()),
        Err(first_err) => {
            thread::sleep(std::time::Duration::from_millis(15));
            crate::crypto::write_file_atomic(path, bytes, false).map_err(|retry_err| {
                format!("{retry_err} (ilk deneme: {first_err})")
            })
        }
    }
}

fn writer_loop(
    rx: Receiver<WriterMsg>,
    last_error: Arc<Mutex<Option<String>>>,
    mut write: impl FnMut(&[u8]) -> Result<(), String>,
) {
    while let Ok(msg) = rx.recv() {
        match msg {
            WriterMsg::Write(initial) => {
                if process_write_batch(
                    WriteInput::Ready(initial),
                    &rx,
                    &last_error,
                    &mut write,
                ) {
                    break;
                }
            }
            WriterMsg::Serialize(serializer) => {
                if process_write_batch(
                    WriteInput::Lazy(serializer),
                    &rx,
                    &last_error,
                    &mut write,
                ) {
                    break;
                }
            }
            WriterMsg::Flush(ack) => {
                let current_err = last_error.lock().ok().and_then(|g| g.clone());
                let res = match current_err {
                    Some(err) => Err(err),
                    None => Ok(()),
                };
                let _ = ack.send(res);
            }
            WriterMsg::Shutdown(ack) => {
                let current_err = last_error.lock().ok().and_then(|g| g.clone());
                let res = match current_err {
                    Some(err) => Err(err),
                    None => Ok(()),
                };
                let _ = ack.send(res);
                break;
            }
        }
    }
}

fn process_write_batch(
    mut latest: WriteInput,
    rx: &Receiver<WriterMsg>,
    last_error: &Arc<Mutex<Option<String>>>,
    write: &mut impl FnMut(&[u8]) -> Result<(), String>,
) -> bool {
    // Flush ve Shutdown, kendilerinden sonraki yazımlarla birleştirilemez.
    let barrier = loop {
        match rx.try_recv() {
            Ok(WriterMsg::Write(newer)) => {
                latest = WriteInput::Ready(newer);
            }
            Ok(WriterMsg::Serialize(newer)) => {
                latest = WriteInput::Lazy(newer);
            }
            Ok(msg) => break Some(msg),
            Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break None,
        }
    };

    let res = latest.into_bytes().and_then(|bytes| write(&bytes));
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

    match barrier {
        Some(WriterMsg::Flush(ack)) => {
            let _ = ack.send(res);
            false
        }
        Some(WriterMsg::Shutdown(ack)) => {
            let _ = ack.send(res);
            true
        }
        _ => false,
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
        let (tx, rx) = mpsc::channel();
        let (first_tx, first_rx) = mpsc::channel();
        let (second_tx, second_rx) = mpsc::channel();
        tx.send(WriterMsg::Write(Ok(b"first".to_vec()))).unwrap();
        tx.send(WriterMsg::Flush(first_tx)).unwrap();
        tx.send(WriterMsg::Write(Ok(b"second".to_vec()))).unwrap();
        tx.send(WriterMsg::Flush(second_tx)).unwrap();
        drop(tx);
        let mut writes = Vec::new();
        writer_loop(rx, Arc::new(Mutex::new(None)), |payload| {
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
        let (tx, rx) = mpsc::channel();
        let (first_tx, first_rx) = mpsc::channel();
        let (second_tx, second_rx) = mpsc::channel();
        let calls = Arc::new(Mutex::new(Vec::<&'static str>::new()));

        let c1 = calls.clone();
        tx.send(WriterMsg::Serialize(Box::new(move || {
            c1.lock().unwrap().push("s1");
            Ok(b"s1".to_vec())
        })))
        .unwrap();
        let c2 = calls.clone();
        tx.send(WriterMsg::Serialize(Box::new(move || {
            c2.lock().unwrap().push("s2");
            Err("serileştirme hatası".to_string())
        })))
        .unwrap();
        tx.send(WriterMsg::Flush(first_tx)).unwrap();

        let c3 = calls.clone();
        tx.send(WriterMsg::Serialize(Box::new(move || {
            c3.lock().unwrap().push("s3");
            Ok(b"s3".to_vec())
        })))
        .unwrap();
        tx.send(WriterMsg::Write(Ok(b"w4".to_vec()))).unwrap();
        tx.send(WriterMsg::Flush(second_tx)).unwrap();
        drop(tx);

        let last_err = Arc::new(Mutex::new(None));
        let mut writes = Vec::new();
        writer_loop(rx, last_err.clone(), |payload| {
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
