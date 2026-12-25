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

pub fn hit_test_tab_slots(mx: f32, my: f32, slots: &[TabSlot]) -> Option<usize> {
    slots.iter().find(|s| s.contains(mx, my)).map(|s| s.index)
}

pub fn hit_test_tab_close_slots(mx: f32, my: f32, slots: &[TabSlot]) -> Option<usize> {
    slots
        .iter()
        .find(|s| s.close_contains(mx, my))
        .map(|s| s.index)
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
}
