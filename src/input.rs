//! Klavye odağı, Windows Türkçe-Q AltGr/IME güvenliği ve kısayol hız sınırlayıcı.

use std::collections::VecDeque;
use std::time::{Duration, Instant};
use winit::keyboard::{Key, ModifiersState};

/// Uygulama içinde klavye girdisinin hangi alana yönlendirileceğini belirtir.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusTarget {
    WebPage,
    UrlBar,
    FindBar,
}

/// Platform bağımsız değiştirici tuş bayrakları.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ModifierFlags {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub cmd: bool,
}

impl ModifierFlags {
    pub fn from_winit(state: ModifiersState) -> Self {
        Self {
            ctrl: state.contains(ModifiersState::CONTROL),
            alt: state.contains(ModifiersState::ALT),
            shift: state.contains(ModifiersState::SHIFT),
            cmd: state.contains(ModifiersState::SUPER),
        }
    }

    /// Windows'ta AltGr tuşu `Ctrl + Alt` kombinasyonu olarak raporlanır.
    /// Türkçe-Q klavyede `@`, `€`, `₺`, `{`, `[`, `]`, `}`, `\`, `|` karakterleri için kullanılır.
    pub fn is_alt_gr(&self) -> bool {
        self.ctrl && self.alt && !self.cmd
    }

    /// Gerçek bir birincil kısayol değiştiricisi (`Cmd` veya `Alt` olmadan `Ctrl`) basılı mı?
    pub fn is_shortcut_primary(&self) -> bool {
        self.cmd || (self.ctrl && !self.alt)
    }
}

/// `KeyEvent.text` içinden yazdırılabilir karakterleri çıkarır.
/// `event_text` boş veya `None` ise `logical_key` (`Key::Character`) varyantına geri düşer.
/// Bu geri dönüş, hızlı yazma veya otomasyon (`SendKeys`) sırasında düşebilen Türkçe `'i'` gibi
/// karakterleri kurtarır.
pub fn extract_printable_text(event_text: Option<&str>, logical_key: &Key) -> Option<String> {
    if let Some(raw) = event_text {
        let filtered = filter_printable(raw);
        if !filtered.is_empty() {
            return Some(filtered);
        }
    }

    if let Key::Character(ch_str) = logical_key {
        let filtered = filter_printable(ch_str.as_str());
        if !filtered.is_empty() {
            return Some(filtered);
        }
    }

    None
}

/// Yapıştırılan veya IME ile gelen metinden satır sonu ve kontrol karakterlerini temizler.
pub fn sanitize_pasted_text(text: &str) -> String {
    filter_printable(text)
}

fn filter_printable(text: &str) -> String {
    text.chars()
        .filter(|&ch| ch >= ' ' && ch != '\x7f')
        .collect()
}

/// Harici web sayfalarından gelen `"shortcut"` IPC mesajları için kayan pencereli hız sınırlayıcı.
pub struct ShortcutRateLimiter {
    window: Duration,
    max_events: usize,
    timestamps: VecDeque<Instant>,
}

impl Default for ShortcutRateLimiter {
    fn default() -> Self {
        Self::new(Duration::from_millis(1000), 8)
    }
}

impl ShortcutRateLimiter {
    pub fn new(window: Duration, max_events: usize) -> Self {
        Self {
            window,
            max_events,
            timestamps: VecDeque::new(),
        }
    }

    /// Belirtilen zaman damgasında yeni bir kısayol olayına izin verilip verilmediğini kontrol eder.
    pub fn allow_at(&mut self, now: Instant) -> bool {
        while let Some(&oldest) = self.timestamps.front() {
            if now.saturating_duration_since(oldest) >= self.window {
                self.timestamps.pop_front();
            } else {
                break;
            }
        }

        if self.timestamps.len() >= self.max_events {
            return false;
        }

        self.timestamps.push_back(now);
        true
    }

    /// Şu anki zaman için kısayol olayına izin verilip verilmediğini kontrol eder.
    pub fn allow(&mut self) -> bool {
        self.allow_at(Instant::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::keyboard::{NamedKey, NativeKey};

    #[test]
    fn alt_gr_is_detected_and_not_treated_as_shortcut_primary() {
        let alt_gr = ModifierFlags {
            ctrl: true,
            alt: true,
            shift: false,
            cmd: false,
        };
        assert!(alt_gr.is_alt_gr());
        assert!(!alt_gr.is_shortcut_primary());
    }

    #[test]
    fn ctrl_only_is_shortcut_primary() {
        let ctrl = ModifierFlags {
            ctrl: true,
            alt: false,
            shift: false,
            cmd: false,
        };
        assert!(!ctrl.is_alt_gr());
        assert!(ctrl.is_shortcut_primary());
    }

    #[test]
    fn cmd_overrides_ctrl_alt_as_shortcut_primary() {
        let cmd = ModifierFlags {
            ctrl: true,
            alt: true,
            shift: false,
            cmd: true,
        };
        assert!(!cmd.is_alt_gr());
        assert!(cmd.is_shortcut_primary());
    }

    #[test]
    fn no_modifiers_or_alt_only_are_neither_alt_gr_nor_primary() {
        let none = ModifierFlags::default();
        assert!(!none.is_alt_gr());
        assert!(!none.is_shortcut_primary());

        let alt_only = ModifierFlags {
            ctrl: false,
            alt: true,
            shift: false,
            cmd: false,
        };
        assert!(!alt_only.is_alt_gr());
        assert!(!alt_only.is_shortcut_primary());
    }

    #[test]
    fn extract_printable_preserves_turkish_and_alt_gr_symbols() {
        let turkish = "çğıİöşüÇĞÖŞÜ";
        assert_eq!(
            extract_printable_text(Some(turkish), &Key::Unidentified(NativeKey::Unidentified)),
            Some(turkish.to_string())
        );

        let symbols = "@\\[]{}|€₺";
        assert_eq!(
            extract_printable_text(Some(symbols), &Key::Unidentified(NativeKey::Unidentified)),
            Some(symbols.to_string())
        );
    }

    #[test]
    fn extract_printable_falls_back_to_logical_key_character() {
        let key_i = Key::Character("i".into());
        assert_eq!(extract_printable_text(None, &key_i), Some("i".to_string()));
        assert_eq!(
            extract_printable_text(Some(""), &key_i),
            Some("i".to_string())
        );
    }

    #[test]
    fn extract_printable_filters_control_chars_and_falls_back() {
        let key_a = Key::Character("a".into());
        assert_eq!(
            extract_printable_text(Some("\r\n\t\x7f"), &key_a),
            Some("a".to_string())
        );
        assert_eq!(
            extract_printable_text(Some("ab\x00cd\x1f!"), &Key::Unidentified(NativeKey::Unidentified)),
            Some("abcd!".to_string())
        );
        assert_eq!(
            extract_printable_text(Some("\n\r"), &Key::Named(NamedKey::Enter)),
            None
        );
    }

    #[test]
    fn sanitize_pasted_text_strips_newlines_and_controls() {
        assert_eq!(
            sanitize_pasted_text("merhaba\r\ndünya\t!\x7f\x01"),
            "merhabadünya!"
        );
        assert_eq!(sanitize_pasted_text("https://örnek.tr/yol?a=1"), "https://örnek.tr/yol?a=1");
    }

    #[test]
    fn shortcut_rate_limiter_allows_up_to_limit_then_blocks() {
        let mut limiter = ShortcutRateLimiter::default();
        let t0 = Instant::now();
        for i in 0..8 {
            assert!(
                limiter.allow_at(t0 + Duration::from_millis(i * 50)),
                "{}. kısayol kabul edilmeli",
                i + 1
            );
        }
        assert!(!limiter.allow_at(t0 + Duration::from_millis(500)));
        assert!(!limiter.allow_at(t0 + Duration::from_millis(999)));
    }

    #[test]
    fn shortcut_rate_limiter_recovers_after_window_elapses() {
        let mut limiter = ShortcutRateLimiter::default();
        let t0 = Instant::now();
        for i in 0..8 {
            assert!(limiter.allow_at(t0 + Duration::from_millis(i * 20)));
        }
        assert!(!limiter.allow_at(t0 + Duration::from_millis(200)));

        // İlk olayın üzerinden 1000ms geçince bir slot açılır
        assert!(limiter.allow_at(t0 + Duration::from_millis(1000)));
        // İkinci olay henüz 1000ms doldurmadı
        assert!(!limiter.allow_at(t0 + Duration::from_millis(1010)));
        // Tüm pencere geçince tekrar 8 slot açılır
        let later = t0 + Duration::from_millis(2500);
        for _ in 0..8 {
            assert!(limiter.allow_at(later));
        }
        assert!(!limiter.allow_at(later));
    }
}
