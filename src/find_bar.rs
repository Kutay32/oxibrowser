//! Sayfa içi bulma çubuğu (Find Bar) durumu, geometrisi, JS arama betiği ve çizimi.

use crate::render::{fill_rounded_rect, stroke_rounded_rect};
use crate::types::{Color, TextAlign};
use crate::url_input::UrlInputState;
use tiny_skia::Pixmap;

/// Find Bar mantıksal piksel yüksekliği.
pub const FIND_BAR_HEIGHT: f32 = 40.0;

/// Find Bar durum modeli.
#[derive(Debug, Clone, Default)]
pub struct FindBarState {
    pub open: bool,
    pub input: UrlInputState,
    pub total_matches: Option<usize>,
    pub active_match: Option<usize>,
    pub case_sensitive: bool,
}

impl FindBarState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Find Bar'ı açar, son sorguyu doldurur ve tümünü seçer.
    pub fn open_with_last(&mut self, last: &str) {
        self.open = true;
        self.input.set_text(last, true);
        self.clear_counts();
    }

    /// Find Bar'ı kapatır ve eşleşme sayaçlarını sıfırlar.
    pub fn close(&mut self) {
        self.open = false;
        self.input.anchor = None;
        self.clear_counts();
    }

    pub fn query(&self) -> &str {
        &self.input.text
    }

    pub fn clear_counts(&mut self) {
        self.total_matches = None;
        self.active_match = None;
    }

    pub fn set_match_counts(&mut self, active: usize, total: usize) {
        self.total_matches = Some(total);
        if total == 0 {
            self.active_match = Some(0);
        } else {
            self.active_match = Some(active.clamp(1, total));
        }
    }

    /// Eşleşme durum etiketini döndürür.
    pub fn status_label(&self) -> String {
        if self.input.text.trim().is_empty() {
            return String::new();
        }
        match (self.active_match, self.total_matches) {
            (_, Some(0)) => "Sonuç yok".to_string(),
            (Some(active), Some(total)) => format!("{} / {}", active.clamp(1, total), total),
            _ => String::new(),
        }
    }
}

/// Find Bar tıklanabilir bölgeleri.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FindBarHit {
    Input,
    Prev,
    Next,
    Close,
}

impl FindBarHit {
    /// Klavye Tab sırasını döndürür (çizim, fare isabeti ve erişilebilirlik tek kaynak).
    pub const fn focus_order() -> [Self; 4] {
        [Self::Input, Self::Prev, Self::Next, Self::Close]
    }

    pub fn step_focus(current: Option<Self>, forward: bool) -> Self {
        let order = Self::focus_order();
        let len = order.len();
        let idx = match current.and_then(|c| order.iter().position(|&h| h == c)) {
            Some(i) if forward => (i + 1) % len,
            Some(i) => (i + len - 1) % len,
            None if forward => 0,
            None => len - 1,
        };
        order[idx]
    }
}

/// Find Bar yerleşim dikdörtgenleri (mantıksal piksel).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FindBarRects {
    pub bar_x: f32,
    pub bar_y: f32,
    pub bar_w: f32,
    pub bar_h: f32,
    pub input_x: f32,
    pub input_y: f32,
    pub input_w: f32,
    pub input_h: f32,
    pub prev_x: f32,
    pub prev_y: f32,
    pub prev_w: f32,
    pub prev_h: f32,
    pub next_x: f32,
    pub next_y: f32,
    pub next_w: f32,
    pub next_h: f32,
    pub close_x: f32,
    pub close_y: f32,
    pub close_w: f32,
    pub close_h: f32,
}

impl FindBarRects {
    pub fn compute(logical_width: f32, bar_y: f32) -> Self {
        let bar_w = logical_width.max(320.0);
        let pad_x = 12.0;
        let btn_size = 26.0;
        let btn_gap = 4.0;
        let btn_y = bar_y + (FIND_BAR_HEIGHT - btn_size) * 0.5;

        let close_w = btn_size;
        let close_x = bar_w - pad_x - close_w;
        let next_w = btn_size;
        let next_x = close_x - btn_gap - next_w;
        let prev_w = btn_size;
        let prev_x = next_x - btn_gap - prev_w;

        let status_reserve = 88.0;
        let input_x = pad_x;
        let input_h = 28.0;
        let input_y = bar_y + (FIND_BAR_HEIGHT - input_h) * 0.5;
        let max_input_w = (prev_x - status_reserve - input_x).max(120.0);
        let input_w = max_input_w.min(420.0);

        Self {
            bar_x: 0.0,
            bar_y,
            bar_w,
            bar_h: FIND_BAR_HEIGHT,
            input_x,
            input_y,
            input_w,
            input_h,
            prev_x,
            prev_y: btn_y,
            prev_w,
            prev_h: btn_size,
            next_x,
            next_y: btn_y,
            next_w,
            next_h: btn_size,
            close_x,
            close_y: btn_y,
            close_w,
            close_h: btn_size,
        }
    }
}

fn contains(mx: f32, my: f32, x: f32, y: f32, w: f32, h: f32) -> bool {
    mx >= x && mx < x + w && my >= y && my < y + h
}

/// Verilen mantıksal koordinatlarda Find Bar içindeki öğeyi bulur.
pub fn hit_test(mx: f32, my: f32, logical_width: f32, bar_y: f32) -> Option<FindBarHit> {
    let r = FindBarRects::compute(logical_width, bar_y);
    if !contains(mx, my, r.bar_x, r.bar_y, r.bar_w, r.bar_h) {
        return None;
    }
    if contains(mx, my, r.close_x, r.close_y, r.close_w, r.close_h) {
        return Some(FindBarHit::Close);
    }
    if contains(mx, my, r.next_x, r.next_y, r.next_w, r.next_h) {
        return Some(FindBarHit::Next);
    }
    if contains(mx, my, r.prev_x, r.prev_y, r.prev_w, r.prev_h) {
        return Some(FindBarHit::Prev);
    }
    if contains(mx, my, r.input_x, r.input_y, r.input_w, r.input_h) {
        return Some(FindBarHit::Input);
    }
    None
}

/// JS string sabiti için güvenli kaçış uygular (`"` / `\` / `<` / satır ayırıcılar).
fn escape_js_string(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '<' => out.push_str("\\u003c"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// WebView içinde `window.find(...)` çalıştıran ve eşleşme sayısını IPC ile bildiren JS betiği üretir.
pub fn build_find_script(query: &str, backwards: bool) -> String {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return "(function(){try{var s=window.getSelection();if(s)s.removeAllRanges();window.ipc.postMessage(JSON.stringify({kind:'find-result',active:0,total:0}));}catch(_){}})();".to_string();
    }

    let escaped = escape_js_string(trimmed);
    let back_flag = if backwards { "true" } else { "false" };

    format!(
        r#"(function () {{
  var q = {escaped};
  var backwards = {back_flag};
  try {{
    if (!document.body) return;
    function foldTr(s) {{
      return s.toLocaleLowerCase('tr-TR');
    }}
    window.find(q, false, backwards, true, false, false, false);
    var bodyText = document.body.innerText ? foldTr(document.body.innerText) : '';
    var needle = foldTr(q);
    var total = 0;
    if (needle.length > 0 && bodyText.length > 0) {{
      var pos = 0;
      while ((pos = bodyText.indexOf(needle, pos)) !== -1) {{
        total += 1;
        pos += needle.length;
      }}
    }}
    var active = 0;
    if (total > 0) {{
      var sel = window.getSelection();
      if (sel && sel.rangeCount > 0) {{
        var r = sel.getRangeAt(0);
        var pre = document.createRange();
        pre.selectNodeContents(document.body);
        pre.setEnd(r.startContainer, r.startOffset);
        var beforeText = foldTr(pre.toString());
        var count = 0;
        var bpos = 0;
        while ((bpos = beforeText.indexOf(needle, bpos)) !== -1) {{
          count += 1;
          bpos += needle.length;
        }}
        active = Math.min(count + 1, total);
      }} else {{
        active = 1;
      }}
    }}
    window.ipc.postMessage(JSON.stringify({{ kind: 'find-result', active: active, total: total }}));
  }} catch (_) {{}}
}})();"#,
        escaped = escaped,
        back_flag = back_flag
    )
}

/// Find Bar şeridini verilen `pixmap` üzerine `tiny-skia` ile çizer.
#[allow(clippy::too_many_arguments)]
pub fn draw_find_bar(
    pixmap: &mut Pixmap,
    width: u32,
    bar_y: f32,
    state: &FindBarState,
    focused: bool,
    hovered_hit: Option<FindBarHit>,
    scale: f32,
    logical_width: f32,
    palette: &crate::theme::ThemePalette,
) {
    draw_find_bar_with_focus(
        pixmap,
        width,
        bar_y,
        state,
        focused.then_some(FindBarHit::Input),
        hovered_hit,
        scale,
        logical_width,
        palette,
    );
}

/// Find Bar şeridini belirli bir kontrolün klavye odak halkasıyla çizer.
#[allow(clippy::too_many_arguments)]
pub fn draw_find_bar_with_focus(
    pixmap: &mut Pixmap,
    width: u32,
    bar_y: f32,
    state: &FindBarState,
    focused_hit: Option<FindBarHit>,
    hovered_hit: Option<FindBarHit>,
    scale: f32,
    logical_width: f32,
    palette: &crate::theme::ThemePalette,
) {
    let focused = focused_hit == Some(FindBarHit::Input);
    let r = FindBarRects::compute(logical_width, bar_y);

    // Arka plan şeridi
    crate::render::fill_solid_rect(
        pixmap,
        0.0,
        r.bar_y * scale,
        width as f32,
        r.bar_h * scale,
        palette.toolbar_bg,
    );
    // Üst ayırıcı çizgi
    crate::render::fill_solid_rect(
        pixmap,
        0.0,
        r.bar_y * scale,
        width as f32,
        1.0 * scale,
        palette.toolbar_border,
    );
    // Alt ayırıcı çizgi
    crate::render::fill_solid_rect(
        pixmap,
        0.0,
        (r.bar_y + r.bar_h - 1.0) * scale,
        width as f32,
        1.0 * scale,
        palette.toolbar_border,
    );

    // Input kutusu arka planı + kenarlık
    let ix = r.input_x * scale;
    let iy = r.input_y * scale;
    let iw = r.input_w * scale;
    let ih = r.input_h * scale;
    let border_color = if focused {
        palette.url_bar_focus_border
    } else {
        palette.url_bar_border
    };
    fill_rounded_rect(pixmap, ix, iy, iw, ih, 6.0 * scale, border_color);
    let bw = (if focused { 1.5 } else { 1.0 }) * scale;
    fill_rounded_rect(
        pixmap,
        ix + bw,
        iy + bw,
        (iw - bw * 2.0).max(0.0),
        (ih - bw * 2.0).max(0.0),
        (6.0 * scale - bw).max(0.0),
        if palette.is_dark {
            palette.url_bar_bg
        } else {
            Color::WHITE
        },
    );

    // Arama metni / yer tutucu / seçim / imleç
    let font_px = 12.5 * scale;
    let text_x = ix + 10.0 * scale;
    let text_y = iy + 7.0 * scale;
    let max_text_w = (iw - 20.0 * scale).max(0.0);
    let query = state.query();

    if query.is_empty() {
        crate::render::draw_ui_text(
            pixmap,
            "Sayfada bul...",
            text_x,
            text_y,
            max_text_w,
            font_px,
            palette.text_muted,
            TextAlign::Left,
        );
    } else {
        if focused {
            if let Some((sel_start, sel_end)) = state.input.selection_range() {
                let before_sel: String = query.chars().take(sel_start).collect();
                let sel_str: String = query
                    .chars()
                    .skip(sel_start)
                    .take(sel_end.saturating_sub(sel_start))
                    .collect();
                let sx = crate::render::measure_ui_text_width(&before_sel, font_px).min(max_text_w);
                let sw = crate::render::measure_ui_text_width(&sel_str, font_px)
                    .min((max_text_w - sx).max(0.0));
                if sw > 0.0 {
                    crate::render::fill_solid_rect(
                        pixmap,
                        text_x + sx,
                        text_y - 1.0 * scale,
                        sw,
                        15.0 * scale,
                        if palette.is_dark {
                            palette.accent_soft
                        } else {
                            Color::new(174, 203, 250, 180)
                        },
                    );
                }
            }
        }
        crate::render::draw_ui_text(
            pixmap,
            query,
            text_x,
            text_y,
            max_text_w,
            font_px,
            palette.text_primary,
            TextAlign::Left,
        );
    }

    if focused {
        let before_cursor = state.input.text_before_cursor();
        let caret_offset =
            crate::render::measure_ui_text_width(before_cursor, font_px).min(max_text_w);
        crate::render::fill_solid_rect(
            pixmap,
            text_x + caret_offset,
            text_y,
            1.5 * scale,
            14.0 * scale,
            palette.text_primary,
        );
    }

    // Eşleşme sayısı etiketi (input sağında, Prev butonunun solunda)
    let status = state.status_label();
    if !status.is_empty() {
        let status_color = if state.total_matches == Some(0) {
            palette.danger
        } else {
            palette.text_muted
        };
        let label_x = (r.input_x + r.input_w + 8.0) * scale;
        let label_w = ((r.prev_x - 8.0) - (r.input_x + r.input_w + 8.0)).max(0.0) * scale;
        if label_w > 12.0 * scale {
            crate::render::draw_ui_text(
                pixmap,
                &status,
                label_x,
                (r.bar_y + 13.0) * scale,
                label_w,
                12.0 * scale,
                status_color,
                TextAlign::Left,
            );
        }
    }

    // Prev (▲), Next (▼), Close (×) butonları
    draw_bar_button(
        pixmap,
        r.prev_x * scale,
        r.prev_y * scale,
        r.prev_w * scale,
        r.prev_h * scale,
        "▲",
        hovered_hit == Some(FindBarHit::Prev),
        focused_hit == Some(FindBarHit::Prev),
        scale,
        palette,
    );
    draw_bar_button(
        pixmap,
        r.next_x * scale,
        r.next_y * scale,
        r.next_w * scale,
        r.next_h * scale,
        "▼",
        hovered_hit == Some(FindBarHit::Next),
        focused_hit == Some(FindBarHit::Next),
        scale,
        palette,
    );
    draw_bar_button(
        pixmap,
        r.close_x * scale,
        r.close_y * scale,
        r.close_w * scale,
        r.close_h * scale,
        "×",
        hovered_hit == Some(FindBarHit::Close),
        focused_hit == Some(FindBarHit::Close),
        scale,
        palette,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_bar_button(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    label: &str,
    hovered: bool,
    focused: bool,
    scale: f32,
    palette: &crate::theme::ThemePalette,
) {
    let bg = if hovered || focused {
        palette.popup_hover_bg
    } else {
        palette.toolbar_bg
    };
    fill_rounded_rect(pixmap, x, y, w, h, 4.0 * scale, bg);
    if focused {
        stroke_rounded_rect(
            pixmap,
            x,
            y,
            w,
            h,
            4.0 * scale,
            1.5 * scale,
            palette.url_bar_focus_border,
        );
    }
    crate::render::draw_ui_text(
        pixmap,
        label,
        x,
        y + 5.5 * scale,
        w,
        12.0 * scale,
        palette.text_secondary,
        TextAlign::Center,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_close_and_query_state_lifecycle() {
        let mut bar = FindBarState::new();
        assert!(!bar.open);
        assert_eq!(bar.query(), "");

        bar.open_with_last("türkçe");
        assert!(bar.open);
        assert_eq!(bar.query(), "türkçe");
        assert_eq!(bar.input.selection_range(), Some((0, 6)));
        assert_eq!(bar.total_matches, None);
        assert_eq!(bar.active_match, None);

        bar.set_match_counts(2, 5);
        assert_eq!(bar.active_match, Some(2));
        assert_eq!(bar.total_matches, Some(5));

        bar.close();
        assert!(!bar.open);
        assert_eq!(bar.input.anchor, None);
        assert_eq!(bar.total_matches, None);
        assert_eq!(bar.active_match, None);
    }

    #[test]
    fn status_label_formats_empty_none_and_matches() {
        let mut bar = FindBarState::new();
        assert_eq!(bar.status_label(), "");

        bar.open_with_last("rust");
        assert_eq!(bar.status_label(), "");

        bar.set_match_counts(0, 0);
        assert_eq!(bar.status_label(), "Sonuç yok");

        bar.set_match_counts(3, 7);
        assert_eq!(bar.status_label(), "3 / 7");

        bar.set_match_counts(99, 7);
        assert_eq!(bar.status_label(), "7 / 7");
    }

    #[test]
    fn rects_do_not_overlap_at_800_and_1200_widths() {
        for w in [800.0_f32, 1200.0_f32] {
            let r = FindBarRects::compute(w, 93.0);
            assert!(r.input_x + r.input_w <= r.prev_x, "input/prev çakıştı (w={})", w);
            assert!(r.prev_x + r.prev_w <= r.next_x, "prev/next çakıştı (w={})", w);
            assert!(r.next_x + r.next_w <= r.close_x, "next/close çakıştı (w={})", w);
            assert!(r.close_x + r.close_w <= r.bar_w, "close dışarı taştı (w={})", w);
        }
    }

    #[test]
    fn hit_test_identifies_all_regions() {
        let w = 1200.0;
        let y = 93.0;
        let r = FindBarRects::compute(w, y);

        assert_eq!(
            hit_test(r.input_x + 10.0, r.input_y + 10.0, w, y),
            Some(FindBarHit::Input)
        );
        assert_eq!(
            hit_test(r.prev_x + 10.0, r.prev_y + 10.0, w, y),
            Some(FindBarHit::Prev)
        );
        assert_eq!(
            hit_test(r.next_x + 10.0, r.next_y + 10.0, w, y),
            Some(FindBarHit::Next)
        );
        assert_eq!(
            hit_test(r.close_x + 10.0, r.close_y + 10.0, w, y),
            Some(FindBarHit::Close)
        );
        assert_eq!(hit_test(10.0, y - 5.0, w, y), None);
        assert_eq!(hit_test(10.0, y + FIND_BAR_HEIGHT + 5.0, w, y), None);
    }

    #[test]
    fn build_find_script_escapes_quotes_and_script_tags() {
        let script = build_find_script("a\"b</script>c", false);
        assert!(!script.contains("</script>"));
        assert!(script.contains("\\u003c/script>"));
        assert!(script.contains("a\\\"b"));
        assert!(script.contains("var backwards = false;"));
        assert!(script.contains("find-result"));
    }

    #[test]
    fn build_find_script_preserves_turkish_and_backwards_flag() {
        let script = build_find_script("istanbul çğışöü", true);
        assert!(script.contains("istanbul çğışöü"));
        assert!(script.contains("var backwards = true;"));
    }

    #[test]
    fn build_find_script_handles_empty_query_safely() {
        let script = build_find_script("   ", false);
        assert!(script.contains("removeAllRanges"));
        assert!(script.contains("active:0,total:0"));
        assert!(!script.contains("window.find("));
    }

    #[test]
    fn build_find_script_guards_null_body_and_uses_turkish_case_folding() {
        let script = build_find_script("İSTANBUL", false);
        assert!(script.contains("if (!document.body) return;"));
        assert!(script.contains("toLocaleLowerCase('tr-TR')"));
        assert!(!script.contains("toLocaleLowerCase()"));
    }

    #[test]
    fn focus_order_cycles_forward_and_backward() {
        assert_eq!(FindBarHit::step_focus(None, true), FindBarHit::Input);
        assert_eq!(FindBarHit::step_focus(None, false), FindBarHit::Close);
        assert_eq!(FindBarHit::step_focus(Some(FindBarHit::Input), true), FindBarHit::Prev);
        assert_eq!(FindBarHit::step_focus(Some(FindBarHit::Prev), true), FindBarHit::Next);
        assert_eq!(FindBarHit::step_focus(Some(FindBarHit::Next), true), FindBarHit::Close);
        assert_eq!(FindBarHit::step_focus(Some(FindBarHit::Close), true), FindBarHit::Input);
        assert_eq!(FindBarHit::step_focus(Some(FindBarHit::Input), false), FindBarHit::Close);
    }
}
