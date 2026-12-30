//! Yerel açılış süresi ve bellek gözlem metrikleri (ağa hiçbir veri gönderilmez).

use std::time::Instant;

/// Ortak süreç-içi açılış ölçüm kökeni etiketi.
/// `src/main.rs` başında yakalanan tek monotonik `Instant::now()` anından itibaren
/// `window_ready_ms`, `first_webview_ms` (`webview_created_ms`) ve `first_page_ready_ms` (`page_ready_ms`)
/// bağımsız olarak ölçülür; birbirine göre clamp veya zorla sıralama yapılmaz.
pub const STARTUP_TIMING_ORIGIN: &str = "in_process_main_monotonic_instant";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartupViewIdentity {
    pub tab_id: u32,
    pub instance_id: u64,
    pub env_generation: u64,
}

#[derive(Debug, Clone)]
pub struct StartupMetrics {
    started_at: Instant,
    startup_view: Option<StartupViewIdentity>,
    startup_view_aborted: bool,
    pub window_ready_ms: Option<u64>,
    pub first_webview_ms: Option<u64>,
    pub first_page_ready_ms: Option<u64>,
}

impl Default for StartupMetrics {
    fn default() -> Self {
        Self::new()
    }
}

impl StartupMetrics {
    pub fn new() -> Self {
        Self {
            started_at: Instant::now(),
            startup_view: None,
            startup_view_aborted: false,
            window_ready_ms: None,
            first_webview_ms: None,
            first_page_ready_ms: None,
        }
    }

    /// Tekil süreç-içi monotonik kökeni (`src/main.rs` başı) ayarlar.
    /// Herhangi bir ölçüm kaydedildikten veya ilk view sahiplenildikten sonra kökeni kaydırmaz.
    pub fn set_origin(&mut self, origin: Instant) {
        if self.startup_view.is_none()
            && !self.startup_view_aborted
            && self.window_ready_ms.is_none()
            && self.first_webview_ms.is_none()
            && self.first_page_ready_ms.is_none()
        {
            self.started_at = origin;
        }
    }

    pub fn origin(&self) -> Instant {
        self.started_at
    }

    pub fn timing_origin_label(&self) -> &'static str {
        STARTUP_TIMING_ORIGIN
    }

    pub fn startup_view(&self) -> Option<StartupViewIdentity> {
        self.startup_view
    }

    pub fn elapsed_ms_at(&self, now: Instant) -> u64 {
        now.saturating_duration_since(self.started_at).as_millis() as u64
    }

    fn elapsed_ms(&self) -> u64 {
        self.elapsed_ms_at(Instant::now())
    }

    /// Yalnızca ilk başlangıç view'i (`env_generation == 0 && !is_recovering`) için
    /// `(tab_id, instance_id, env_generation)` kimliğini `build_as_child` öncesinde sabitler.
    pub fn try_claim_startup_view(
        &mut self,
        tab_id: u32,
        instance_id: u64,
        env_generation: u64,
        is_recovering: bool,
    ) -> bool {
        if env_generation != 0
            || is_recovering
            || self.startup_view.is_some()
            || self.startup_view_aborted
            || self.first_webview_ms.is_some()
            || self.first_page_ready_ms.is_some()
        {
            return false;
        }
        self.startup_view = Some(StartupViewIdentity {
            tab_id,
            instance_id,
            env_generation,
        });
        true
    }

    /// `build_as_child` veya oluşturma adımı başarısız olduğunda/kapanırken
    /// sahiplenilmiş ilk view kaydını yayınlamadan kapatır; sonraki view'lerin devralmasını engeller.
    pub fn abort_startup_view(&mut self, tab_id: u32, instance_id: u64, env_generation: u64) {
        if self.startup_view
            == Some(StartupViewIdentity {
                tab_id,
                instance_id,
                env_generation,
            })
            && self.first_webview_ms.is_none()
        {
            self.startup_view_aborted = true;
        }
    }

    pub fn record_window_ready(&mut self) {
        if self.window_ready_ms.is_none() {
            self.window_ready_ms = Some(self.elapsed_ms());
        }
    }

    pub fn record_first_webview(&mut self) {
        if !self.startup_view_aborted && self.first_webview_ms.is_none() {
            self.first_webview_ms = Some(self.elapsed_ms());
        }
    }

    pub fn record_first_webview_at(
        &mut self,
        tab_id: u32,
        instance_id: u64,
        env_generation: u64,
        elapsed_ms: u64,
    ) -> bool {
        if self.startup_view_aborted || env_generation != 0 || self.first_webview_ms.is_some() {
            return false;
        }
        if self.startup_view
            != Some(StartupViewIdentity {
                tab_id,
                instance_id,
                env_generation,
            })
        {
            return false;
        }
        self.first_webview_ms = Some(elapsed_ms);
        true
    }

    pub fn record_first_page_ready(&mut self) {
        if !self.startup_view_aborted && self.first_page_ready_ms.is_none() {
            self.first_page_ready_ms = Some(self.elapsed_ms());
        }
    }

    /// Gerçek monotonik `elapsed_ms` değerini olduğu gibi kaydeder;
    /// `first_webview_ms` ile kıyaslayıp clamp/sıralama yapmaz.
    pub fn record_first_page_ready_at(
        &mut self,
        tab_id: u32,
        instance_id: u64,
        env_generation: u64,
        elapsed_ms: u64,
    ) -> bool {
        if self.startup_view_aborted || env_generation != 0 || self.first_page_ready_ms.is_some() {
            return false;
        }
        if self.startup_view
            != Some(StartupViewIdentity {
                tab_id,
                instance_id,
                env_generation,
            })
        {
            return false;
        }
        self.first_page_ready_ms = Some(elapsed_ms);
        true
    }

    pub fn summary_tr(&self) -> String {
        let fmt = |v: Option<u64>| match v {
            Some(ms) => format!("{ms} ms"),
            None => "—".to_string(),
        };
        format!(
            "Pencere: {} · İlk WebView: {} · İlk sayfa: {}",
            fmt(self.window_ready_ms),
            fmt(self.first_webview_ms),
            fmt(self.first_page_ready_ms)
        )
    }
}

/// Ana OxiBrowser kabuk sürecinin çalışma kümesi (Working Set / RSS) değerini MB cinsinden okur.
/// WebView2 alt süreçlerinin (`msedgewebview2.exe`) toplam ölçümü için `scripts/bench_startup_memory.ps1` kullanılır.
pub fn current_shell_rss_mb() -> Option<f64> {
    #[cfg(target_os = "windows")]
    {
        #[repr(C)]
        #[allow(non_snake_case)]
        struct ProcessMemoryCounters {
            cb: u32,
            PageFaultCount: u32,
            PeakWorkingSetSize: usize,
            WorkingSetSize: usize,
            QuotaPeakPagedPoolUsage: usize,
            QuotaPagedPoolUsage: usize,
            QuotaPeakNonPagedPoolUsage: usize,
            QuotaNonPagedPoolUsage: usize,
            PagefileUsage: usize,
            PeakPagefileUsage: usize,
        }

        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentProcess() -> *mut core::ffi::c_void;
            fn K32GetProcessMemoryInfo(
                process: *mut core::ffi::c_void,
                ppsmem_counters: *mut ProcessMemoryCounters,
                cb: u32,
            ) -> i32;
        }

        let mut counters = ProcessMemoryCounters {
            cb: core::mem::size_of::<ProcessMemoryCounters>() as u32,
            PageFaultCount: 0,
            PeakWorkingSetSize: 0,
            WorkingSetSize: 0,
            QuotaPeakPagedPoolUsage: 0,
            QuotaPagedPoolUsage: 0,
            QuotaPeakNonPagedPoolUsage: 0,
            QuotaNonPagedPoolUsage: 0,
            PagefileUsage: 0,
            PeakPagefileUsage: 0,
        };
        let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
        if ok != 0 {
            return Some(counters.WorkingSetSize as f64 / (1024.0 * 1024.0));
        }
    }
    None
}

pub fn estimate_shell_mb_per_live_tab(shell_mb: Option<f64>, live_webviews: usize) -> Option<f64> {
    if live_webviews == 0 {
        return None;
    }
    shell_mb.map(|mb| mb / live_webviews as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_metrics_record_once_and_format() {
        let mut m = StartupMetrics::new();
        assert!(m.summary_tr().contains('—'));
        m.record_window_ready();
        let first = m.window_ready_ms;
        assert!(first.is_some());
        std::thread::sleep(std::time::Duration::from_millis(5));
        m.record_window_ready();
        assert_eq!(m.window_ready_ms, first);
        m.record_first_webview();
        m.record_first_page_ready();
        assert!(m.summary_tr().contains("ms"));
    }

    #[test]
    fn estimate_per_tab_handles_zero_and_positive_counts() {
        assert_eq!(estimate_shell_mb_per_live_tab(Some(60.0), 0), None);
        assert_eq!(estimate_shell_mb_per_live_tab(None, 3), None);
        assert_eq!(estimate_shell_mb_per_live_tab(Some(60.0), 3), Some(20.0));
    }

    #[test]
    fn shared_monotonic_origin_and_locked_after_claim() {
        let origin = Instant::now();
        std::thread::sleep(std::time::Duration::from_millis(12));
        let mut m = StartupMetrics::new();
        m.set_origin(origin);
        assert_eq!(m.origin(), origin);
        assert_eq!(m.timing_origin_label(), STARTUP_TIMING_ORIGIN);
        assert!(m.elapsed_ms_at(origin + std::time::Duration::from_millis(42)) == 42);

        assert!(m.try_claim_startup_view(2, 1, 0, false));
        let shifted = Instant::now();
        m.set_origin(shifted);
        assert_eq!(m.origin(), origin);
        assert_eq!(
            m.startup_view(),
            Some(StartupViewIdentity {
                tab_id: 2,
                instance_id: 1,
                env_generation: 0,
            })
        );
    }

    #[test]
    fn startup_view_identity_rejects_recovery_second_view_and_mismatch() {
        let mut rec = StartupMetrics::new();
        assert!(!rec.try_claim_startup_view(1, 1, 1, false));
        assert!(!rec.try_claim_startup_view(1, 1, 0, true));
        assert!(rec.startup_view().is_none());

        let mut m = StartupMetrics::new();
        assert!(m.try_claim_startup_view(2, 7, 0, false));
        // İkinci view / sekme kimliği sahiplenemez.
        assert!(!m.try_claim_startup_view(3, 8, 0, false));
        assert!(!m.try_claim_startup_view(2, 8, 0, false));
        // Yanlış tab_id / inst / env_gen kayıtları reddedilir.
        assert!(!m.record_first_webview_at(3, 7, 0, 100));
        assert!(!m.record_first_webview_at(2, 8, 0, 100));
        assert!(!m.record_first_webview_at(2, 7, 1, 100));
        assert!(!m.record_first_page_ready_at(3, 7, 0, 90));
        assert!(!m.record_first_page_ready_at(2, 8, 0, 90));
        assert!(!m.record_first_page_ready_at(2, 7, 1, 90));
        assert_eq!(m.first_webview_ms, None);
        assert_eq!(m.first_page_ready_ms, None);

        // ready_ms < created_ms ise clamp/sıralama yapılmadan gerçek değerler korunur.
        assert!(m.record_first_webview_at(2, 7, 0, 150));
        assert!(m.record_first_page_ready_at(2, 7, 0, 138));
        assert_eq!(m.first_webview_ms, Some(150));
        assert_eq!(m.first_page_ready_ms, Some(138));
        // Tekil kayıt: ikinci çağrı üzerine yazmaz.
        assert!(!m.record_first_webview_at(2, 7, 0, 200));
        assert!(!m.record_first_page_ready_at(2, 7, 0, 250));
        assert_eq!(m.first_webview_ms, Some(150));
        assert_eq!(m.first_page_ready_ms, Some(138));
    }

    #[test]
    fn aborted_startup_view_does_not_publish_or_allow_takeover() {
        let mut m = StartupMetrics::new();
        assert!(m.try_claim_startup_view(1, 1, 0, false));
        m.abort_startup_view(1, 1, 0);
        assert!(!m.record_first_webview_at(1, 1, 0, 100));
        assert!(!m.record_first_page_ready_at(1, 1, 0, 80));
        assert!(!m.try_claim_startup_view(1, 2, 0, false));
        assert!(!m.try_claim_startup_view(2, 2, 0, false));
        m.record_first_webview();
        m.record_first_page_ready();
        assert_eq!(m.first_webview_ms, None);
        assert_eq!(m.first_page_ready_ms, None);
    }
}
