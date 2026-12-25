//! Yerel açılış süresi ve bellek gözlem metrikleri (ağa hiçbir veri gönderilmez).

use std::time::Instant;

#[derive(Debug, Clone)]
pub struct StartupMetrics {
    started_at: Instant,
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
            window_ready_ms: None,
            first_webview_ms: None,
            first_page_ready_ms: None,
        }
    }

    fn elapsed_ms(&self) -> u64 {
        self.started_at.elapsed().as_millis() as u64
    }

    pub fn record_window_ready(&mut self) {
        if self.window_ready_ms.is_none() {
            self.window_ready_ms = Some(self.elapsed_ms());
        }
    }

    pub fn record_first_webview(&mut self) {
        if self.first_webview_ms.is_none() {
            self.first_webview_ms = Some(self.elapsed_ms());
        }
    }

    pub fn record_first_page_ready(&mut self) {
        if self.first_page_ready_ms.is_none() {
            self.first_page_ready_ms = Some(self.elapsed_ms());
        }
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
}
