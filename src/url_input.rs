/// UTF-8 güvenli, seçim ve imleç destekli adres çubuğu metin durumu.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UrlInputState {
    pub text: String,
    /// Karakter (char) indeksi olarak imleç konumu.
    pub cursor: usize,
    /// Karakter (char) indeksi olarak seçim başlangıcı.
    pub anchor: Option<usize>,
}

impl UrlInputState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_text(&mut self, text: impl Into<String>, select_all: bool) {
        self.text = text.into();
        let len = self.char_len();
        self.cursor = len;
        if select_all && len > 0 {
            self.anchor = Some(0);
        } else {
            self.anchor = None;
        }
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.anchor = None;
    }

    pub fn insert_str(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        self.delete_selection();
        let byte_idx = self.char_to_byte(self.cursor);
        self.text.insert_str(byte_idx, s);
        self.cursor += s.chars().count();
        self.anchor = None;
    }

    pub fn backspace(&mut self) {
        if self.delete_selection() {
            return;
        }
        if self.cursor == 0 {
            return;
        }
        let end = self.char_to_byte(self.cursor);
        let start = self.char_to_byte(self.cursor - 1);
        self.text.replace_range(start..end, "");
        self.cursor -= 1;
    }

    pub fn delete(&mut self) {
        if self.delete_selection() {
            return;
        }
        let len = self.char_len();
        if self.cursor >= len {
            return;
        }
        let start = self.char_to_byte(self.cursor);
        let end = self.char_to_byte(self.cursor + 1);
        self.text.replace_range(start..end, "");
    }

    pub fn move_left(&mut self, extend_sel: bool) {
        if !extend_sel {
            if let Some((start, _)) = self.selection_range() {
                self.cursor = start;
                self.anchor = None;
                return;
            }
            self.anchor = None;
        } else if self.anchor.is_none() {
            self.anchor = Some(self.cursor);
        }

        if self.cursor > 0 {
            self.cursor -= 1;
        }
        self.normalize_anchor();
    }

    pub fn move_right(&mut self, extend_sel: bool) {
        let len = self.char_len();
        if !extend_sel {
            if let Some((_, end)) = self.selection_range() {
                self.cursor = end;
                self.anchor = None;
                return;
            }
            self.anchor = None;
        } else if self.anchor.is_none() {
            self.anchor = Some(self.cursor);
        }

        if self.cursor < len {
            self.cursor += 1;
        }
        self.normalize_anchor();
    }

    pub fn move_home(&mut self, extend_sel: bool) {
        if extend_sel {
            if self.anchor.is_none() {
                self.anchor = Some(self.cursor);
            }
        } else {
            self.anchor = None;
        }
        self.cursor = 0;
        self.normalize_anchor();
    }

    pub fn move_end(&mut self, extend_sel: bool) {
        if extend_sel {
            if self.anchor.is_none() {
                self.anchor = Some(self.cursor);
            }
        } else {
            self.anchor = None;
        }
        self.cursor = self.char_len();
        self.normalize_anchor();
    }

    pub fn select_all(&mut self) {
        let len = self.char_len();
        if len == 0 {
            self.cursor = 0;
            self.anchor = None;
        } else {
            self.anchor = Some(0);
            self.cursor = len;
        }
    }

    pub fn selection_range(&self) -> Option<(usize, usize)> {
        let anchor = self.anchor?;
        let len = self.char_len();
        let a = anchor.min(len);
        let c = self.cursor.min(len);
        if a == c {
            None
        } else if a < c {
            Some((a, c))
        } else {
            Some((c, a))
        }
    }

    pub fn selected_text(&self) -> Option<String> {
        let (start, end) = self.selection_range()?;
        let s = self.char_to_byte(start);
        let e = self.char_to_byte(end);
        Some(self.text[s..e].to_string())
    }

    pub fn delete_selection(&mut self) -> bool {
        let Some((start, end)) = self.selection_range() else {
            self.anchor = None;
            return false;
        };
        let s = self.char_to_byte(start);
        let e = self.char_to_byte(end);
        self.text.replace_range(s..e, "");
        self.cursor = start;
        self.anchor = None;
        true
    }

    pub fn text_before_cursor(&self) -> &str {
        self.text_before_char(self.cursor)
    }

    pub fn text_before_char(&self, idx: usize) -> &str {
        let byte_idx = self.char_to_byte(idx);
        &self.text[..byte_idx]
    }

    fn char_len(&self) -> usize {
        self.text.chars().count()
    }

    fn char_to_byte(&self, char_idx: usize) -> usize {
        self.text
            .char_indices()
            .nth(char_idx)
            .map(|(byte_idx, _)| byte_idx)
            .unwrap_or(self.text.len())
    }

    fn normalize_anchor(&mut self) {
        if self.anchor == Some(self.cursor) {
            self.anchor = None;
        }
    }
}

/// Return the first visible character index and a slice ending at a UTF-8
/// boundary. Text, selection and caret all use this same origin.
pub fn address_view(text: &str, cursor: usize, width: f32, measure: impl Fn(&str) -> f32) -> (usize, &str) {
    let mut offsets: Vec<_> = text.char_indices().map(|(i, _)| i).collect();
    offsets.push(text.len());
    let cursor = cursor.min(offsets.len() - 1);
    let start = offsets[..cursor].partition_point(|&i| measure(&text[i..offsets[cursor]]) > width);
    let end = cursor + offsets[cursor+1..].partition_point(|&i| measure(&text[offsets[start]..i]) <= width);
    (start, &text[offsets[start]..offsets[end]])
}

#[cfg(test)]
mod tests {
    #[test]
    fn long_unicode_address_tracks_home_end_and_selection() {
        let text = "https://örnek.com/ışık?q=İstanbul@1";
        let len = text.chars().count();
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let view = |cursor| super::address_view(text, cursor, 8.0 * scale, |s| s.chars().count() as f32 * scale);
            assert_eq!(view(0), (0, "https://"));
            let (start, visible) = view(len);
            assert_eq!(visible, "tanbul@1");
            assert_eq!(start + visible.chars().count(), len);
            let (mid, visible) = view(18);
            assert!(mid <= 18 && mid + visible.chars().count() >= 18);
        }
    }
    use super::*;

    #[test]
    fn turkish_utf8_insert_backspace_and_delete() {
        let mut input = UrlInputState::new();
        input.insert_str("ğüşıöçİ");
        assert_eq!(input.text, "ğüşıöçİ");
        assert_eq!(input.cursor, 7);
        assert_eq!(input.text_before_cursor(), "ğüşıöçİ");

        input.backspace();
        assert_eq!(input.text, "ğüşıöç");
        assert_eq!(input.cursor, 6);

        input.move_home(false);
        assert_eq!(input.cursor, 0);
        input.delete();
        assert_eq!(input.text, "üşıöç");
        assert_eq!(input.cursor, 0);
    }

    #[test]
    fn select_all_replace_works() {
        let mut input = UrlInputState::new();
        input.set_text("https://example.com", true);
        assert_eq!(input.selection_range(), Some((0, 19)));
        assert_eq!(input.selected_text().as_deref(), Some("https://example.com"));

        input.insert_str("about:security");
        assert_eq!(input.text, "about:security");
        assert_eq!(input.selection_range(), None);
        assert_eq!(input.cursor, 14);
    }

    #[test]
    fn partial_selection_copy_cut_delete_and_backspace() {
        let mut input = UrlInputState::new();
        input.set_text("merhaba dünya", false);
        // "dünya" kelimesini seç
        for _ in 0..5 {
            input.move_left(true);
        }
        assert_eq!(input.selected_text().as_deref(), Some("dünya"));
        assert_eq!(input.selection_range(), Some((8, 13)));

        // Cut benzeri silme
        let cut = input.selected_text();
        assert_eq!(cut.as_deref(), Some("dünya"));
        assert!(input.delete_selection());
        assert_eq!(input.text, "merhaba ");
        assert_eq!(input.cursor, 8);

        // Tekrar seçip backspace ile silme
        input.move_left(true);
        input.move_left(true);
        input.backspace();
        assert_eq!(input.text, "merhab");
        assert_eq!(input.cursor, 6);

        // Tekrar seçip delete ile silme
        input.move_home(true);
        input.delete();
        assert_eq!(input.text, "");
        assert_eq!(input.cursor, 0);
    }

    #[test]
    fn arrow_movement_and_collapse_selection() {
        let mut input = UrlInputState::new();
        input.set_text("abcdef", false);
        input.move_left(false);
        assert_eq!(input.cursor, 5);
        input.move_left(true);
        input.move_left(true);
        assert_eq!(input.selection_range(), Some((3, 5)));

        // Genişletmeden sola basmak seçimin başına katlar
        input.move_left(false);
        assert_eq!(input.cursor, 3);
        assert_eq!(input.selection_range(), None);

        // Tekrar sağa seç, sonra genişletmeden sağa basınca sonuna katlar
        input.move_right(true);
        input.move_right(true);
        assert_eq!(input.selection_range(), Some((3, 5)));
        input.move_right(false);
        assert_eq!(input.cursor, 5);
        assert_eq!(input.selection_range(), None);
    }

    #[test]
    fn home_and_end_with_and_without_selection() {
        let mut input = UrlInputState::new();
        input.set_text("oxibrowser", false);
        input.move_home(false);
        assert_eq!(input.cursor, 0);
        assert_eq!(input.selection_range(), None);

        input.move_end(true);
        assert_eq!(input.cursor, 10);
        assert_eq!(input.selection_range(), Some((0, 10)));

        input.move_home(true);
        assert_eq!(input.cursor, 0);
        assert_eq!(input.selection_range(), None);

        input.move_end(false);
        assert_eq!(input.cursor, 10);
        assert_eq!(input.selection_range(), None);
    }

    #[test]
    fn empty_bounds_are_safe() {
        let mut input = UrlInputState::new();
        input.backspace();
        input.delete();
        input.move_left(false);
        input.move_left(true);
        input.move_right(false);
        input.move_right(true);
        input.move_home(false);
        input.move_home(true);
        input.move_end(false);
        input.move_end(true);
        input.select_all();
        assert!(!input.delete_selection());
        assert_eq!(input.selected_text(), None);
        assert_eq!(input.selection_range(), None);
        assert_eq!(input.text_before_cursor(), "");
    }

    #[test]
    fn char_boundary_safety_with_multibyte_chars() {
        let mut input = UrlInputState::new();
        input.set_text("çğışöü", false);
        assert_eq!(input.text_before_char(0), "");
        assert_eq!(input.text_before_char(3), "çğı");
        assert_eq!(input.text_before_char(6), "çğışöü");
        // Sınır dışına taşan indeks panik üretmemeli
        assert_eq!(input.text_before_char(99), "çğışöü");
    }

    #[test]
    fn clear_resets_text_cursor_and_anchor() {
        let mut input = UrlInputState::new();
        input.set_text("https://oxibrowser.local", true);
        assert!(input.selection_range().is_some());
        input.clear();
        assert_eq!(input.text, "");
        assert_eq!(input.cursor, 0);
        assert_eq!(input.anchor, None);
    }
}
