//! Sekme çubuğu yerleşimi (tek kaynak) ve sürükle-bırak (drag-and-drop) yeniden sıralama durum makinesi.

pub const TAB_X_START: f32 = 10.0;
pub const TAB_Y: f32 = 6.0;
pub const TAB_HEIGHT: f32 = 34.0;
pub const TAB_GAP: f32 = 2.0;
pub const TAB_MIN_WIDTH: f32 = 60.0;
pub const TAB_MAX_WIDTH: f32 = 220.0;
pub const TAB_DRAG_THRESHOLD_PX: f32 = 6.0;
pub const NEW_TAB_BTN_SIZE: f32 = 26.0;
pub const CLOSE_BTN_SIZE: f32 = 16.0;
pub const TAB_SCROLL_BTN_WIDTH: f32 = 24.0;
pub const TAB_SCROLL_BTN_GAP: f32 = 2.0;

#[derive(Debug, Clone, PartialEq)]
pub struct TabStripLayout {
    pub slots: Vec<TabSlot>,
    pub plus_x: f32,
    pub overflow: bool,
    pub first_index: usize,
    pub visible_count: usize,
    pub max_first: usize,
    pub viewport_left: f32,
    pub viewport_right: f32,
    pub scroll_left_btn: Option<(f32, f32, f32, f32)>,
    pub scroll_right_btn: Option<(f32, f32, f32, f32)>,
}

impl TabStripLayout {
    pub fn can_scroll_left(&self) -> bool {
        self.overflow && self.first_index > 0
    }

    pub fn can_scroll_right(&self) -> bool {
        self.overflow && self.first_index < self.max_first
    }

    pub fn hit_scroll_left(&self, mx: f32, my: f32) -> bool {
        let Some((x, y, w, h)) = self.scroll_left_btn else {
            return false;
        };
        mx >= x && mx < x + w && my >= y && my < y + h
    }

    pub fn hit_scroll_right(&self, mx: f32, my: f32) -> bool {
        let Some((x, y, w, h)) = self.scroll_right_btn else {
            return false;
        };
        mx >= x && mx < x + w && my >= y && my < y + h
    }

    pub fn scrolled_first(&self, delta_steps: isize) -> usize {
        if !self.overflow || self.max_first == 0 {
            return 0;
        }
        let next = self.first_index as isize + delta_steps;
        next.clamp(0, self.max_first as isize) as usize
    }

    /// Sürüklenen sekmenin görsel ofsetini görünür sekme alanı içinde sınırlar.
    pub fn clamp_drag_offset(&self, slot: &TabSlot, offset_px: f32) -> f32 {
        if !offset_px.is_finite() {
            return 0.0;
        }
        let min_off = (self.viewport_left - slot.x).min(0.0);
        let max_off = (self.viewport_right - (slot.x + slot.w)).max(0.0);
        offset_px.clamp(min_off, max_off)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TabSlot {
    pub index: usize,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub close_x: f32,
    pub close_y: f32,
    pub close_size: f32,
}

impl TabSlot {
    pub fn contains(&self, mx: f32, my: f32) -> bool {
        mx >= self.x && mx < self.x + self.w && my >= self.y && my < self.y + self.h
    }

    pub fn close_contains(&self, mx: f32, my: f32) -> bool {
        mx >= self.close_x
            && mx < self.close_x + self.close_size
            && my >= self.close_y
            && my < self.close_y + self.close_size
    }

    pub fn center_x(&self) -> f32 {
        self.x + self.w * 0.5
    }
}

/// Chrome benzeri orantılı daralan sekme yuvalarını ve `+` yeni sekme düğmesinin `x` konumunu döndürür.
/// Tüm sekmeler görünür ve sürüklenebilir kalır (çizim, tıklama, orta-tık, kapat ve sürükleme tek kaynak).
pub fn compute_tab_slots(
    tab_count: usize,
    logical_width: f32,
    right_reserved: f32,
) -> (Vec<TabSlot>, f32) {
    let max_x = (logical_width - right_reserved).max(TAB_X_START + TAB_MIN_WIDTH);
    if tab_count == 0 {
        return (Vec::new(), TAB_X_START + 2.0);
    }

    let usable = (max_x - TAB_X_START).max(TAB_MIN_WIDTH);
    let ideal_w = (logical_width * 0.22).clamp(120.0, TAB_MAX_WIDTH);
    let total_gap = TAB_GAP * (tab_count.saturating_sub(1)) as f32;
    let fitted_w = ((usable - total_gap) / tab_count as f32).clamp(TAB_MIN_WIDTH, ideal_w);

    let mut slots = Vec::with_capacity(tab_count);
    let mut x = TAB_X_START;
    for index in 0..tab_count {
        if x + TAB_MIN_WIDTH > max_x + 0.5 && index > 0 {
            break;
        }
        let w = fitted_w.min((max_x - x).max(TAB_MIN_WIDTH));
        let close_x = x + w - 22.0;
        let close_y = TAB_Y + 9.0;
        slots.push(TabSlot {
            index,
            x,
            y: TAB_Y,
            w,
            h: TAB_HEIGHT,
            close_x,
            close_y,
            close_size: CLOSE_BTN_SIZE,
        });
        x += w + TAB_GAP;
    }

    let plus_max_x = (logical_width - right_reserved + 10.0).max(TAB_X_START);
    let plus_x = (x + 2.0).min(plus_max_x);
    (slots, plus_x)
}

/// Taşma (overflow) destekli tek kaynak sekme şeridi yerleşimi.
/// - Tüm sekmeler sığıyorsa `compute_tab_slots` ile birebir aynı geometriyi üretir.
/// - Taşmada `<` ve `>` kaydırma düğmeleri ayırır, aktif sekme istenirse görünür alana getirilir,
///   görünür sekme yuvaları kırpılmadan `[viewport_left, viewport_right]` içine sığdırılır.
pub fn compute_tab_strip_layout(
    tab_count: usize,
    logical_width: f32,
    right_reserved: f32,
    first_index: usize,
    active_index: usize,
    ensure_active_visible: bool,
) -> TabStripLayout {
    let lw = if logical_width.is_finite() && logical_width > 0.0 {
        logical_width
    } else {
        1024.0
    };
    let rr = if right_reserved.is_finite() && right_reserved >= 0.0 {
        right_reserved
    } else {
        0.0
    };
    let max_x = (lw - rr).max(TAB_X_START + TAB_MIN_WIDTH);
    let plus_max_x = (lw - rr + 10.0).max(TAB_X_START);

    if tab_count == 0 {
        return TabStripLayout {
            slots: Vec::new(),
            plus_x: TAB_X_START + 2.0,
            overflow: false,
            first_index: 0,
            visible_count: 0,
            max_first: 0,
            viewport_left: TAB_X_START,
            viewport_right: max_x,
            scroll_left_btn: None,
            scroll_right_btn: None,
        };
    }

    let usable = (max_x - TAB_X_START).max(TAB_MIN_WIDTH);
    let ideal_w = (lw * 0.22).clamp(120.0, TAB_MAX_WIDTH);
    let total_gap = TAB_GAP * (tab_count.saturating_sub(1)) as f32;
    let min_total_w = tab_count as f32 * TAB_MIN_WIDTH + total_gap;
    let overflow = tab_count > 1 && min_total_w > usable + 0.5;

    if !overflow {
        let (slots, plus_x) = compute_tab_slots(tab_count, lw, rr);
        let visible_count = slots.len();
        return TabStripLayout {
            slots,
            plus_x,
            overflow: false,
            first_index: 0,
            visible_count,
            max_first: 0,
            viewport_left: TAB_X_START,
            viewport_right: max_x,
            scroll_left_btn: None,
            scroll_right_btn: None,
        };
    }

    let min_reserve = 2.0 * (TAB_SCROLL_BTN_WIDTH + TAB_SCROLL_BTN_GAP);
    let btn_w = if usable < TAB_MIN_WIDTH + min_reserve {
        ((usable - TAB_MIN_WIDTH) * 0.5 - TAB_SCROLL_BTN_GAP).clamp(16.0, TAB_SCROLL_BTN_WIDTH)
    } else {
        TAB_SCROLL_BTN_WIDTH
    };
    let btn_h = NEW_TAB_BTN_SIZE;
    let btn_y = TAB_Y + (TAB_HEIGHT - btn_h) * 0.5;
    let left_btn = (TAB_X_START, btn_y, btn_w, btn_h);
    let viewport_left = TAB_X_START + btn_w + TAB_SCROLL_BTN_GAP;
    let right_btn_x = (max_x - btn_w).max(viewport_left);
    let right_btn = (right_btn_x, btn_y, btn_w, btn_h);
    let viewport_right = (right_btn_x - TAB_SCROLL_BTN_GAP).max(viewport_left);
    let viewport_w = (viewport_right - viewport_left).max(1.0);

    let visible_count = (((viewport_w + TAB_GAP) / (TAB_MIN_WIDTH + TAB_GAP)).floor() as usize)
        .clamp(1, tab_count);
    let max_first = tab_count.saturating_sub(visible_count);
    let mut first = first_index.min(max_first);
    if ensure_active_visible && active_index < tab_count {
        if active_index < first {
            first = active_index;
        } else if active_index >= first + visible_count {
            first = active_index + 1 - visible_count;
        }
    }
    first = first.min(max_first);

    let vis_gap = TAB_GAP * visible_count.saturating_sub(1) as f32;
    let tab_w = ((viewport_w - vis_gap) / visible_count as f32).clamp(1.0, ideal_w);
    let mut slots = Vec::with_capacity(visible_count);
    let mut x = viewport_left;
    for index in first..(first + visible_count) {
        let w = tab_w.min((viewport_right - x).max(1.0));
        let close_size = CLOSE_BTN_SIZE.min((w - 4.0).max(0.0));
        let close_x = (x + w - 22.0).clamp(x, (x + w - close_size).max(x));
        let close_y = TAB_Y + 9.0;
        slots.push(TabSlot {
            index,
            x,
            y: TAB_Y,
            w,
            h: TAB_HEIGHT,
            close_x,
            close_y,
            close_size,
        });
        x += w + TAB_GAP;
    }

    let plus_x = (max_x + 2.0).min(plus_max_x);
    TabStripLayout {
        slots,
        plus_x,
        overflow: true,
        first_index: first,
        visible_count,
        max_first,
        viewport_left,
        viewport_right,
        scroll_left_btn: Some(left_btn),
        scroll_right_btn: Some(right_btn),
    }
}

pub fn hit_test_tab_slots(mx: f32, my: f32, slots: &[TabSlot]) -> Option<usize> {
    slots.iter().find(|s| s.contains(mx, my)).map(|s| s.index)
}

pub fn hit_test_tab_close_slots(mx: f32, my: f32, slots: &[TabSlot]) -> Option<usize> {
    slots
        .iter()
        .find(|s| s.close_contains(mx, my))
        .map(|s| s.index)
}

pub fn hit_test_tab_close_slots_unpinned(
    mx: f32,
    my: f32,
    slots: &[TabSlot],
    pinned_flags: &[bool],
) -> Option<usize> {
    hit_test_tab_close_slots(mx, my, slots)
        .filter(|&idx| !pinned_flags.get(idx).copied().unwrap_or(false))
}

/// Sabitlenmiş (pinned) sekmeler `[0, pinned_count)`, normal sekmeler `[pinned_count, len)`
/// aralığında kalır; sürükleme bu sınırı aşamaz.
pub fn compute_pinned_move_bounds(pinned_flags: &[bool], from_idx: usize) -> Option<(usize, usize)> {
    let len = pinned_flags.len();
    if from_idx >= len {
        return None;
    }
    let pinned_count = pinned_flags.iter().filter(|&&p| p).count();
    if pinned_flags[from_idx] {
        if pinned_count == 0 {
            None
        } else {
            Some((0, pinned_count))
        }
    } else if pinned_count >= len {
        None
    } else {
        Some((pinned_count, len))
    }
}

pub fn clamp_tab_destination(pinned_flags: &[bool], from_idx: usize, to_idx: usize) -> Option<usize> {
    let (start, end) = compute_pinned_move_bounds(pinned_flags, from_idx)?;
    if end <= start {
        return None;
    }
    Some(to_idx.clamp(start, end - 1))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TabDragState {
    pub tab_id: u32,
    pub start_x: f32,
    pub current_x: f32,
    pub dragging: bool,
}

impl TabDragState {
    pub fn start(tab_id: u32, start_x: f32) -> Self {
        Self {
            tab_id,
            start_x,
            current_x: start_x,
            dragging: false,
        }
    }

    /// Fare konumunu günceller; sürükleme eşiği aşıldıysa `true` döner.
    pub fn update(&mut self, current_x: f32) -> bool {
        self.current_x = current_x;
        if !self.dragging && (self.current_x - self.start_x).abs() >= TAB_DRAG_THRESHOLD_PX {
            self.dragging = true;
        }
        self.dragging
    }

    pub fn offset_px(&self) -> f32 {
        if self.dragging {
            self.current_x - self.start_x
        } else {
            0.0
        }
    }

    /// İmleç bir komşu sekmenin merkezini geçtiğinde yeni hedef indeksi döndürür.
    pub fn target_index(
        &self,
        current_idx: usize,
        slots: &[TabSlot],
        pinned_flags: &[bool],
    ) -> Option<usize> {
        if !self.dragging || slots.is_empty() || current_idx >= pinned_flags.len() {
            return None;
        }
        let mut target = current_idx;
        if let Some(left_slot) = current_idx
            .checked_sub(1)
            .and_then(|i| slots.iter().find(|s| s.index == i))
        {
            if self.current_x < left_slot.center_x() {
                target = left_slot.index;
            }
        }
        if target == current_idx {
            if let Some(right_slot) = slots.iter().find(|s| s.index == current_idx + 1) {
                if self.current_x > right_slot.center_x() {
                    target = right_slot.index;
                }
            }
        }
        let clamped = clamp_tab_destination(pinned_flags, current_idx, target)?;
        if clamped != current_idx {
            Some(clamped)
        } else {
            None
        }
    }

    /// Sekme yer değiştirdiğinde yeni slot merkezini başlangıç noktasına senkronize eder (titreme önlenir).
    pub fn rebase_to(&mut self, new_anchor_x: f32) {
        self.start_x = new_anchor_x;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_tab_slots_shrinks_evenly_without_overlap_or_hiding() {
        for count in [1usize, 3, 5, 8, 12] {
            let (slots, plus_x) = compute_tab_slots(count, 1200.0, 182.0);
            assert_eq!(slots.len(), count, "{count} sekmenin tümü görünür kalmalı");
            for pair in slots.windows(2) {
                assert!(
                    pair[0].x + pair[0].w <= pair[1].x + 0.01,
                    "sekme çakışması count={count}"
                );
            }
            let last = slots.last().unwrap();
            assert!(last.x + last.w <= 1200.0 - 182.0 + 0.5);
            assert!(plus_x >= last.x + last.w - 1.0);
        }
    }

    #[test]
    fn tab_drag_threshold_distinguishes_click_from_drag() {
        let mut drag = TabDragState::start(42, 300.0);
        assert!(!drag.update(303.0));
        assert_eq!(drag.offset_px(), 0.0);
        assert!(drag.update(308.0));
        assert_eq!(drag.offset_px(), 8.0);
    }

    #[test]
    fn dragging_new_tab_left_reaches_front_index_zero() {
        let (slots, _) = compute_tab_slots(3, 1200.0, 182.0);
        let pinned = [false, false, false];
        let mut drag = TabDragState::start(3, slots[2].center_x());
        assert!(drag.update(slots[1].center_x() - 10.0));
        assert_eq!(drag.target_index(2, &slots, &pinned), Some(1));
        drag.rebase_to(slots[1].center_x());
        assert!(drag.update(slots[0].center_x() - 10.0));
        assert_eq!(drag.target_index(1, &slots, &pinned), Some(0));
    }

    #[test]
    fn pinned_and_unpinned_zones_never_mix() {
        let pinned = [true, true, false, false];
        assert_eq!(clamp_tab_destination(&pinned, 0, 3), Some(1));
        assert_eq!(clamp_tab_destination(&pinned, 2, 0), Some(2));
        assert_eq!(clamp_tab_destination(&pinned, 3, 0), Some(2));
        assert_eq!(clamp_tab_destination(&pinned, 1, 0), Some(0));
        assert_eq!(clamp_tab_destination(&pinned, 10, 0), None);
    }

    #[test]
    fn overflow_layout_keeps_active_visible_and_never_overlaps_controls() {
        let layout = compute_tab_strip_layout(20, 900.0, 182.0, 0, 19, true);
        assert!(layout.overflow);
        assert!(layout.can_scroll_left());
        assert!(!layout.can_scroll_right());
        assert!(layout.slots.iter().any(|s| s.index == 19), "seçili son sekme görünür olmalı");

        let (lx, _, lw, _) = layout.scroll_left_btn.expect("sol ok olmalı");
        let (rx, _, rw, _) = layout.scroll_right_btn.expect("sağ ok olmalı");
        assert!(lx + lw <= layout.viewport_left + 0.01);
        assert!(layout.viewport_right <= rx + 0.01);
        assert!(rx + rw <= 900.0 - 182.0 + 0.5);
        assert!(layout.plus_x >= rx + rw);

        for pair in layout.slots.windows(2) {
            assert!(pair[0].x + pair[0].w <= pair[1].x + 0.01);
        }
        for s in &layout.slots {
            assert!(s.x >= layout.viewport_left - 0.01);
            assert!(s.x + s.w <= layout.viewport_right + 0.01);
        }

        // Kullanıcı sola kaydırınca ilk sekmelere erişilebilir ve aktif sekmeyi takip kapalıysa geri zıplamaz
        let first_idx = layout.scrolled_first(-(layout.max_first as isize));
        let at_start = compute_tab_strip_layout(20, 900.0, 182.0, first_idx, 19, false);
        assert_eq!(at_start.first_index, 0);
        assert!(at_start.slots.iter().any(|s| s.index == 0));
        assert!(!at_start.can_scroll_left());
        assert!(at_start.can_scroll_right());

        // Sürükleme ofseti viewport içinde kırpılır
        let first_slot = &at_start.slots[0];
        let clamped_left = at_start.clamp_drag_offset(first_slot, -500.0);
        assert!(first_slot.x + clamped_left >= at_start.viewport_left - 0.01);
        let last_slot = at_start.slots.last().unwrap();
        let clamped_right = at_start.clamp_drag_offset(last_slot, 500.0);
        assert!(last_slot.x + last_slot.w + clamped_right <= at_start.viewport_right + 0.01);
    }

    #[test]
    fn overflow_layout_matches_compute_tab_slots_when_not_overflowing() {
        let (expected_slots, expected_plus) = compute_tab_slots(4, 1200.0, 182.0);
        let layout = compute_tab_strip_layout(4, 1200.0, 182.0, 3, 2, true);
        assert!(!layout.overflow);
        assert_eq!(layout.first_index, 0);
        assert_eq!(layout.slots, expected_slots);
        assert_eq!(layout.plus_x, expected_plus);
        assert!(layout.scroll_left_btn.is_none());
        assert!(layout.scroll_right_btn.is_none());
    }

    #[test]
    fn pinned_tab_has_no_close_target_but_remains_selectable_and_draggable() {
        let (slots, _) = compute_tab_slots(3, 1000.0, 182.0);
        let pinned = [true, false, false];
        let p_cx = slots[0].close_x + slots[0].close_size * 0.5;
        let p_cy = slots[0].close_y + slots[0].close_size * 0.5;
        assert_eq!(hit_test_tab_close_slots_unpinned(p_cx, p_cy, &slots, &pinned), None);
        assert_eq!(hit_test_tab_slots(p_cx, p_cy, &slots), Some(0));

        let u_cx = slots[1].close_x + slots[1].close_size * 0.5;
        let u_cy = slots[1].close_y + slots[1].close_size * 0.5;
        assert_eq!(hit_test_tab_close_slots_unpinned(u_cx, u_cy, &slots, &pinned), Some(1));
    }
}
