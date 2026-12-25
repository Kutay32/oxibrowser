//! Sekme grupları, bölünmüş görünüm (split view), dikey sekme yerleşimi ve yumuşak geçiş animasyonu.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::types::Color;

pub const VERTICAL_SIDEBAR_WIDTH: f32 = 220.0;
pub const VERTICAL_TAB_HEIGHT: f32 = 34.0;
const SPLIT_DIVIDER_WIDTH: f32 = 4.0;
const MIN_SPLIT_USABLE_WIDTH: f32 = 200.0;
const CLOSE_HIT_RADIUS: f32 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TabGroupColor {
    Blue,
    Teal,
    Amber,
    Rose,
    Purple,
    Slate,
}

impl TabGroupColor {
    pub fn rgb(self, is_dark: bool) -> Color {
        match (self, is_dark) {
            (TabGroupColor::Blue, false) => Color::new(37, 99, 235, 255),
            (TabGroupColor::Blue, true) => Color::new(96, 165, 250, 255),
            (TabGroupColor::Teal, false) => Color::new(13, 148, 136, 255),
            (TabGroupColor::Teal, true) => Color::new(45, 212, 191, 255),
            (TabGroupColor::Amber, false) => Color::new(217, 119, 6, 255),
            (TabGroupColor::Amber, true) => Color::new(251, 191, 36, 255),
            (TabGroupColor::Rose, false) => Color::new(225, 29, 72, 255),
            (TabGroupColor::Rose, true) => Color::new(251, 113, 133, 255),
            (TabGroupColor::Purple, false) => Color::new(124, 58, 237, 255),
            (TabGroupColor::Purple, true) => Color::new(167, 139, 250, 255),
            (TabGroupColor::Slate, false) => Color::new(71, 85, 105, 255),
            (TabGroupColor::Slate, true) => Color::new(148, 163, 184, 255),
        }
    }

    pub fn label_tr(self) -> &'static str {
        match self {
            TabGroupColor::Blue => "Mavi",
            TabGroupColor::Teal => "Camgöbeği",
            TabGroupColor::Amber => "Kehribar",
            TabGroupColor::Rose => "Gül",
            TabGroupColor::Purple => "Mor",
            TabGroupColor::Slate => "Kurşun",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabGroup {
    pub id: u32,
    pub title: String,
    pub color: TabGroupColor,
    pub collapsed: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TabGroupRegistry {
    next_id: u32,
    groups: Vec<TabGroup>,
    tab_to_group: HashMap<u32, u32>,
}

impl TabGroupRegistry {
    pub fn restore(groups: &[TabGroup], tabs: &mut [crate::browser::Tab]) -> Self {
        let mut reg = Self::default();
        for group in groups {
            if group.id != 0 && reg.group(group.id).is_none() {
                reg.next_id = reg.next_id.max(group.id);
                reg.groups.push(group.clone());
            }
        }
        for tab in tabs {
            tab.group_id = tab.group_id.filter(|&id| reg.assign_tab(tab.id, id));
        }
        reg.groups.retain(|g| reg.tab_to_group.values().any(|id| *id == g.id));
        reg
    }

    pub fn groups(&self) -> &[TabGroup] { &self.groups }

    pub fn group_mut(&mut self, id: u32) -> Option<&mut TabGroup> {
        self.groups.iter_mut().find(|g| g.id == id)
    }

    pub fn sidebar(&self, ids: &[u32], active: Option<u32>, width: f32, top: f32, height: f32, scroll: f32) -> Sidebar {
        let mut seen = std::collections::HashSet::new();
        let mut entries = Vec::new();
        for (index, &id) in ids.iter().enumerate() {
            if let Some(g) = self.group_for_tab(id) {
                if seen.insert(g.id) { entries.push((None, None, Some(g.id))); }
                if g.collapsed && Some(id) != active { continue; }
            }
            entries.push((Some(index), Some(id), None));
        }
        let top = top + 42.0;
        let h = (height - top).max(0.0);
        let scroll = scroll.clamp(0.0, (entries.len() as f32 * VERTICAL_TAB_HEIGHT - h).max(0.0));
        let rows = compute_vertical_tab_slots(entries.len(), width, top, h, scroll)
            .into_iter().map(|slot| {
                let (index, tab_id, header) = entries[slot.index];
                SidebarRow { slot, index, tab_id, header }
            }).collect();
        Sidebar { rows, scroll, top, bottom: height }
    }

    pub fn create_group(&mut self, title: &str, color: TabGroupColor) -> u32 {
        loop {
            self.next_id = self.next_id.wrapping_add(1).max(1);
            if self.group(self.next_id).is_none() { break; }
        }
        let id = self.next_id;
        self.groups.push(TabGroup {
            id,
            title: title.trim().to_string(),
            color,
            collapsed: false,
        });
        id
    }

    pub fn assign_tab(&mut self, tab_id: u32, group_id: u32) -> bool {
        if !self.groups.iter().any(|g| g.id == group_id) {
            return false;
        }
        self.tab_to_group.insert(tab_id, group_id);
        true
    }

    pub fn unassign_tab(&mut self, tab_id: u32) {
        self.tab_to_group.remove(&tab_id);
    }

    pub fn toggle_collapse(&mut self, group_id: u32) -> bool {
        if let Some(group) = self.groups.iter_mut().find(|g| g.id == group_id) {
            group.collapsed = !group.collapsed;
            return true;
        }
        false
    }

    pub fn remove_tab(&mut self, tab_id: u32) {
        self.unassign_tab(tab_id);
    }

    pub fn group_for_tab(&self, tab_id: u32) -> Option<&TabGroup> {
        let gid = self.tab_to_group.get(&tab_id)?;
        self.group(*gid)
    }

    pub fn group(&self, id: u32) -> Option<&TabGroup> {
        self.groups.iter().find(|g| g.id == id)
    }

    /// Daraltılmış gruplardaki pasif sekmeleri gizler; aktif sekme hiçbir zaman gizlenmez.
    pub fn visible_tab_indices(&self, tab_ids: &[u32], active_tab_id: Option<u32>) -> Vec<usize> {
        tab_ids
            .iter()
            .enumerate()
            .filter_map(|(idx, &tab_id)| {
                if active_tab_id == Some(tab_id) {
                    return Some(idx);
                }
                match self.group_for_tab(tab_id) {
                    Some(g) if g.collapsed => None,
                    _ => Some(idx),
                }
            })
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplitViewState {
    pub focused: Option<u32>,
    pub active: bool,
    pub left_tab_id: Option<u32>,
    pub right_tab_id: Option<u32>,
    pub ratio: f32,
}

impl Default for SplitViewState {
    fn default() -> Self {
        Self {
            focused: None,
            active: false,
            left_tab_id: None,
            right_tab_id: None,
            ratio: 0.5,
        }
    }
}

impl SplitViewState {
    pub fn contains(&self, id: u32) -> bool {
        self.active && (self.left_tab_id == Some(id) || self.right_tab_id == Some(id))
    }

    pub fn other(&self, id: u32) -> Option<u32> {
        if !self.contains(id) { return None; }
        if self.left_tab_id == Some(id) { self.right_tab_id } else { self.left_tab_id }
    }

    pub fn select(&mut self, id: u32) {
        if !self.active { return; }
        if !self.contains(id) {
            if self.focused == self.right_tab_id {
                self.right_tab_id = Some(id);
            } else {
                self.left_tab_id = Some(id);
            }
        }
        self.focused = Some(id);
    }

    /// Bölme oranını `0.25..=0.75` aralığına sıkıştırır; `NaN`/sonsuz değerleri yoksayar.
    pub fn set_ratio(&mut self, ratio: f32) {
        if ratio.is_finite() {
            self.ratio = ratio.clamp(0.25, 0.75);
        } else if !self.ratio.is_finite() {
            self.ratio = 0.5;
        }
    }

    /// Sol/sağ panel dikdörtgenlerini `(x, y, w, h)` ve ayırıcı `divider_x` konumunu döndürür.
    pub fn compute_split_bounds(
        &self,
        total_w: f32,
        total_h: f32,
        top_chrome: f32,
        left_sidebar_w: f32,
    ) -> Option<((f32, f32, f32, f32), (f32, f32, f32, f32), f32)> {
        if !self.active
            || !total_w.is_finite()
            || !total_h.is_finite()
            || !top_chrome.is_finite()
            || !left_sidebar_w.is_finite()
            || top_chrome < 0.0
            || left_sidebar_w < 0.0
        {
            return None;
        }

        let usable_w = total_w - left_sidebar_w - SPLIT_DIVIDER_WIDTH;
        let usable_h = total_h - top_chrome;
        if usable_w < MIN_SPLIT_USABLE_WIDTH || usable_h <= 0.0 {
            return None;
        }

        let safe_ratio = if self.ratio.is_finite() {
            self.ratio.clamp(0.25, 0.75)
        } else {
            0.5
        };

        let left_w = (usable_w * safe_ratio).round();
        let right_w = usable_w - left_w;
        let divider_x = left_sidebar_w + left_w;
        let right_x = divider_x + SPLIT_DIVIDER_WIDTH;

        Some((
            (left_sidebar_w, top_chrome, left_w, usable_h),
            (right_x, top_chrome, right_w, usable_h),
            divider_x,
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VerticalTabSlot {
    pub index: usize,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub close_x: f32,
    pub close_y: f32,
}

pub struct Sidebar {
    pub rows: Vec<SidebarRow>,
    pub scroll: f32,
    top: f32,
    bottom: f32,
}

pub struct SidebarRow {
    pub slot: VerticalTabSlot,
    pub index: Option<usize>,
    pub tab_id: Option<u32>,
    pub header: Option<u32>,
}

impl Sidebar {
    pub fn hit(&self, x: f32, y: f32) -> Option<&SidebarRow> {
        if y < self.top || y >= self.bottom { return None; }
        self.rows.iter().find(|r| hit_test_vertical_tab(x, y, &[r.slot]).is_some())
    }
}

impl SidebarRow {
    pub fn close_hit(&self, x: f32, y: f32) -> bool {
        self.tab_id.is_some() && x >= self.slot.close_x - 6.0
            && hit_test_vertical_close(x, y, &[self.slot]).is_some()
    }

    pub fn mute_hit(&self, x: f32, y: f32) -> bool {
        (self.slot.close_x - 24.0..self.slot.close_x - 6.0).contains(&x)
            && (y - self.slot.close_y).abs() <= 10.0
    }
}

pub fn compute_vertical_tab_slots(
    tab_count: usize,
    sidebar_w: f32,
    top_y: f32,
    content_h: f32,
    scroll_y: f32,
) -> Vec<VerticalTabSlot> {
    if tab_count == 0
        || !sidebar_w.is_finite()
        || !top_y.is_finite()
        || !content_h.is_finite()
        || !scroll_y.is_finite()
        || sidebar_w <= 0.0
        || content_h <= 0.0
    {
        return Vec::new();
    }

    let pad_x = 6.0;
    let slot_w = (sidebar_w - pad_x * 2.0).max(0.0);
    let safe_scroll = scroll_y.clamp(0.0, (tab_count as f32 * VERTICAL_TAB_HEIGHT - content_h).max(0.0));
    let bottom_y = top_y + content_h;

    let mut slots = Vec::new();
    for index in 0..tab_count {
        let y = top_y + (index as f32) * VERTICAL_TAB_HEIGHT - safe_scroll;
        if y + VERTICAL_TAB_HEIGHT <= top_y || y >= bottom_y {
            continue;
        }
        slots.push(VerticalTabSlot {
            index,
            x: pad_x,
            y,
            w: slot_w,
            h: VERTICAL_TAB_HEIGHT,
            close_x: pad_x + slot_w - 16.0,
            close_y: y + VERTICAL_TAB_HEIGHT * 0.5,
        });
    }
    slots
}

pub fn hit_test_vertical_tab(mx: f32, my: f32, slots: &[VerticalTabSlot]) -> Option<usize> {
    if !mx.is_finite() || !my.is_finite() {
        return None;
    }
    slots
        .iter()
        .find(|s| mx >= s.x && mx <= s.x + s.w && my >= s.y && my < s.y + s.h)
        .map(|s| s.index)
}

pub fn hit_test_vertical_close(mx: f32, my: f32, slots: &[VerticalTabSlot]) -> Option<usize> {
    if !mx.is_finite() || !my.is_finite() {
        return None;
    }
    slots
        .iter()
        .find(|s| {
            let dx = mx - s.close_x;
            let dy = my - s.close_y;
            dx * dx + dy * dy <= CLOSE_HIT_RADIUS * CLOSE_HIT_RADIUS
        })
        .map(|s| s.index)
}

/// Kübik ease-out (`1 - (1 - t)^3`) geçiş animasyonu.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EaseAnim {
    pub from: f32,
    pub to: f32,
    pub elapsed: f32,
    pub duration: f32,
}

impl EaseAnim {
    pub fn new(from: f32, to: f32, duration: f32) -> Self {
        Self {
            from,
            to,
            elapsed: 0.0,
            duration: if duration.is_finite() && duration > 0.0 {
                duration
            } else {
                0.0
            },
        }
    }

    pub fn value(&self) -> f32 {
        if !self.duration.is_finite() || self.duration <= 0.0 || !self.elapsed.is_finite() {
            return self.to;
        }
        let t = (self.elapsed / self.duration).clamp(0.0, 1.0);
        let eased = 1.0 - (1.0 - t).powi(3);
        self.from + (self.to - self.from) * eased
    }

    /// Animasyonu `dt` kadar ilerletir; tamamlandıysa `false` döndürür.
    pub fn advance(&mut self, dt: f32) -> bool {
        if !self.duration.is_finite() || self.duration <= 0.0 {
            self.elapsed = 0.0;
            return false;
        }
        if !dt.is_finite() || dt <= 0.0 {
            return self.elapsed < self.duration;
        }
        self.elapsed = (self.elapsed + dt).min(self.duration);
        self.elapsed < self.duration
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolled_sidebar_keeps_identity_and_bounds() {
        let ids: Vec<_> = (1..=30).collect();
        let mut groups = TabGroupRegistry::default();
        for scale in [1.0, 1.5] {
            for scroll in [0.0, 68.0, 340.0, 9999.0] {
                let list = groups.sidebar(&ids, Some(30), 220.0, 0.0, 144.0, scroll);
                let first = &list.rows[0];
                let expected = 1 + (scroll.min(918.0) / 34.0) as u32;
                assert_eq!(first.tab_id, Some(expected));
                let x = first.slot.close_x * scale;
                let y = first.slot.close_y * scale;
                assert_eq!(list.hit(x / scale, y / scale).unwrap().tab_id, Some(expected));
                assert!(first.close_hit(x / scale, y / scale));
                assert!(!first.close_hit(x / scale - 8.0, y / scale));
            }
        }
        let g = groups.create_group("Araştırma", TabGroupColor::Blue);
        for id in 1..=10 { groups.assign_tab(id, g); }
        groups.toggle_collapse(g);
        let list = groups.sidebar(&ids, Some(30), 220.0, 0.0, 144.0, 9999.0);
        assert_eq!(list.rows.last().unwrap().tab_id, Some(30));
        let tall = groups.sidebar(&ids, Some(30), 220.0, 0.0, 1000.0, list.scroll);
        assert_eq!(tall.scroll, 0.0);
        assert_eq!(tall.rows[0].header, Some(g));
        assert_eq!(tall.rows[1].tab_id, Some(11));
    }

    #[test]
    fn split_tracks_focus_and_protects_both_panes() {
        let mut split = SplitViewState { active: true, left_tab_id: Some(1), right_tab_id: Some(2), ..Default::default() };
        split.select(2);
        split.select(3);
        assert_eq!(split.other(3), Some(1));
        assert!(split.contains(1) && split.contains(3) && !split.contains(2));
        assert!(split.compute_split_bounds(180.0, 500.0, 100.0, 0.0).is_none());
        assert_eq!(split.other(3), Some(1));
    }

    #[test]
    fn collapsed_group_hides_inactive_but_keeps_active_tab_visible() {
        let mut reg = TabGroupRegistry::default();
        let g1 = reg.create_group("İş", TabGroupColor::Blue);
        assert!(reg.assign_tab(10, g1));
        assert!(reg.assign_tab(20, g1));
        assert!(!reg.assign_tab(30, 999));

        assert!(reg.toggle_collapse(g1));
        assert_eq!(reg.visible_tab_indices(&[10, 20, 30], Some(30)), vec![2]);
        assert_eq!(reg.visible_tab_indices(&[10, 20, 30], Some(10)), vec![0, 2]);

        reg.remove_tab(10);
        assert!(reg.group_for_tab(10).is_none());
        assert_eq!(reg.group(g1).unwrap().color.label_tr(), "Mavi");
        assert_eq!(reg.group(g1).unwrap().color.rgb(false), Color::new(37, 99, 235, 255));
        assert_eq!(reg.group(g1).unwrap().color.rgb(true), Color::new(96, 165, 250, 255));
    }

    #[test]
    fn split_view_clamps_ratio_and_guards_invalid_inputs() {
        let mut split = SplitViewState::default();
        assert!(split.compute_split_bounds(1280.0, 720.0, 90.0, 0.0).is_none());

        split.active = true;
        split.set_ratio(0.05);
        assert_eq!(split.ratio, 0.25);
        split.set_ratio(0.95);
        assert_eq!(split.ratio, 0.75);
        split.set_ratio(f32::NAN);
        assert_eq!(split.ratio, 0.75);
        split.set_ratio(f32::INFINITY);
        assert_eq!(split.ratio, 0.75);
        split.ratio = f32::NAN;
        split.set_ratio(f32::NAN);
        assert_eq!(split.ratio, 0.5);

        let (left, right, div) = split.compute_split_bounds(1004.0, 700.0, 100.0, 0.0).unwrap();
        assert_eq!(left, (0.0, 100.0, 500.0, 600.0));
        assert_eq!(div, 500.0);
        assert_eq!(right, (504.0, 100.0, 500.0, 600.0));

        assert!(split.compute_split_bounds(180.0, 700.0, 100.0, 0.0).is_none());
        assert!(split.compute_split_bounds(1000.0, 90.0, 100.0, 0.0).is_none());
        assert!(split.compute_split_bounds(1000.0, 700.0, -1.0, 0.0).is_none());
        assert!(split.compute_split_bounds(1000.0, 700.0, 100.0, -10.0).is_none());
        assert!(split.compute_split_bounds(f32::NAN, 700.0, 100.0, 0.0).is_none());
    }

    #[test]
    fn vertical_tab_slots_and_hit_tests() {
        let slots = compute_vertical_tab_slots(5, VERTICAL_SIDEBAR_WIDTH, 50.0, 100.0, 0.0);
        assert_eq!(slots.len(), 3); // 0..34, 34..68, 68..102 (top_y=50)
        assert_eq!(hit_test_vertical_tab(20.0, 55.0, &slots), Some(0));
        assert_eq!(hit_test_vertical_tab(20.0, 90.0, &slots), Some(1));
        assert_eq!(hit_test_vertical_close(slots[1].close_x, slots[1].close_y, &slots), Some(1));
        assert_eq!(hit_test_vertical_close(f32::NAN, 50.0, &slots), None);
        assert!(compute_vertical_tab_slots(5, VERTICAL_SIDEBAR_WIDTH, 50.0, 0.0, 0.0).is_empty());
    }

    #[test]
    fn ease_anim_reaches_target_and_handles_edge_values() {
        let mut anim = EaseAnim::new(0.0, 100.0, 0.2);
        assert_eq!(anim.value(), 0.0);
        assert!(anim.advance(0.1));
        let mid = anim.value();
        assert!(mid > 80.0 && mid < 100.0); // kübik ease-out hızlı başlar
        assert!(anim.advance(0.0)); // dt <= 0 iken hala sürüyor
        assert!(!anim.advance(0.2));
        assert_eq!(anim.value(), 100.0);

        let mut instant = EaseAnim::new(10.0, 50.0, 0.0);
        assert_eq!(instant.value(), 50.0);
        assert!(!instant.advance(0.1));

        let mut nan_anim = EaseAnim::new(0.0, 1.0, f32::NAN);
        assert_eq!(nan_anim.value(), 1.0);
        assert!(!nan_anim.advance(f32::NAN));
    }
}
