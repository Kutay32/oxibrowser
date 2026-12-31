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
    #[serde(skip)]
    group_index: HashMap<u32, usize>,
}

impl TabGroupRegistry {
    fn rebuild_group_index(&mut self) {
        self.group_index.clear();
        self.group_index.reserve(self.groups.len());
        for (idx, group) in self.groups.iter().enumerate() {
            self.group_index.entry(group.id).or_insert(idx);
        }
    }

    pub fn restore(groups: &[TabGroup], tabs: &mut [crate::browser::Tab]) -> Self {
        let mut reg = Self::default();
        for group in groups {
            if group.id != 0 && reg.group(group.id).is_none() {
                reg.next_id = reg.next_id.max(group.id);
                let idx = reg.groups.len();
                reg.groups.push(group.clone());
                reg.group_index.insert(group.id, idx);
            }
        }
        for tab in tabs {
            tab.group_id = tab.group_id.filter(|&id| reg.assign_tab(tab.id, id));
        }
        reg.groups.retain(|g| reg.tab_to_group.values().any(|id| *id == g.id));
        reg.rebuild_group_index();
        reg
    }

    /// `restore` ile aynı değişmezleri koruyarak, temiz durumlarda klon/tahsis
    /// yapmadan sekme grubu kaydını `tabs` dilimiyle eşler.
    pub fn sync_with_tabs(&mut self, tabs: &mut [crate::browser::Tab]) {
        if self.groups.is_empty() {
            for tab in tabs {
                if tab.group_id.is_some() {
                    tab.group_id = None;
                }
            }
            if !self.tab_to_group.is_empty() {
                self.tab_to_group.clear();
            }
            if !self.group_index.is_empty() {
                self.group_index.clear();
            }
            return;
        }

        let mut max_id = 0u32;
        let has_invalid_groups = if self.groups.len() <= 16 {
            let mut invalid = false;
            for (i, group) in self.groups.iter().enumerate() {
                if group.id == 0 || self.groups[..i].iter().any(|prev| prev.id == group.id) {
                    invalid = true;
                    break;
                }
                max_id = max_id.max(group.id);
            }
            invalid
        } else {
            let mut seen = std::collections::HashSet::with_capacity(self.groups.len());
            let mut invalid = false;
            for group in &self.groups {
                if group.id == 0 || !seen.insert(group.id) {
                    invalid = true;
                    break;
                }
                max_id = max_id.max(group.id);
            }
            invalid
        };
        if has_invalid_groups {
            let restored = Self::restore(&self.groups, tabs);
            *self = restored;
            return;
        }
        if self.next_id < max_id {
            self.next_id = max_id;
        }
        if self.group_index.len() != self.groups.len() {
            self.rebuild_group_index();
        }

        let mut assigned_count = 0usize;
        let mut map_matches = true;
        let mut all_valid_tabs = true;
        let mut seen_small = [0u32; 8];
        let mut seen_small_len = 0usize;
        let use_small = self.groups.len() <= seen_small.len();
        let mut seen_set = std::collections::HashSet::new();

        for tab in tabs.iter() {
            if let Some(gid) = tab.group_id {
                if self.group(gid).is_none() {
                    all_valid_tabs = false;
                    map_matches = false;
                    continue;
                }
                assigned_count += 1;
                if self.tab_to_group.get(&tab.id) != Some(&gid) {
                    map_matches = false;
                }
                if use_small {
                    if !seen_small[..seen_small_len].contains(&gid) {
                        seen_small[seen_small_len] = gid;
                        seen_small_len += 1;
                    }
                } else {
                    seen_set.insert(gid);
                }
            } else if self.tab_to_group.contains_key(&tab.id) {
                map_matches = false;
            }
        }

        let used_group_count = if use_small { seen_small_len } else { seen_set.len() };
        if map_matches
            && all_valid_tabs
            && assigned_count == self.tab_to_group.len()
            && used_group_count == self.groups.len()
        {
            return;
        }

        self.tab_to_group.clear();
        for tab in tabs.iter_mut() {
            if let Some(gid) = tab.group_id {
                if self.group(gid).is_some() {
                    self.tab_to_group.insert(tab.id, gid);
                } else {
                    tab.group_id = None;
                }
            }
        }
        self.groups.retain(|g| self.tab_to_group.values().any(|&id| id == g.id));
        self.rebuild_group_index();
    }

    pub fn groups(&self) -> &[TabGroup] { &self.groups }

    pub fn group_mut(&mut self, id: u32) -> Option<&mut TabGroup> {
        let idx = self.group_position(id)?;
        // Caller may mutate `TabGroup.id`; invalidate so lookups fall back safely.
        self.group_index.clear();
        self.groups.get_mut(idx)
    }

    pub fn sidebar(&self, ids: &[u32], active: Option<u32>, width: f32, top: f32, height: f32, scroll: f32) -> Sidebar {
        self.sidebar_with_options(ids, active, width, top, height, scroll, false)
    }

    fn for_each_sidebar_entry<F>(&self, ids: &[u32], active: Option<u32>, mut f: F)
    where
        F: FnMut(usize, SidebarEntry),
    {
        if self.groups.is_empty() || self.tab_to_group.is_empty() {
            for (index, &id) in ids.iter().enumerate() {
                f(index, SidebarEntry { index: Some(index), tab_id: Some(id), header: None });
            }
            return;
        }

        let indexed = self.group_index.len() == self.groups.len();
        let use_mask = indexed && self.groups.len() <= 64;
        let mut seen_mask = 0u64;
        let mut seen_vec = if indexed && !use_mask {
            vec![false; self.groups.len()]
        } else {
            Vec::new()
        };
        let mut seen_set = if !indexed {
            std::collections::HashSet::with_capacity(self.groups.len())
        } else {
            std::collections::HashSet::new()
        };

        let mut row_idx = 0usize;
        for (index, &id) in ids.iter().enumerate() {
            if let Some(&gid) = self.tab_to_group.get(&id) {
                if let Some(gidx) = self.group_position(gid) {
                    let g = &self.groups[gidx];
                    let first_seen = if !indexed {
                        seen_set.insert(g.id)
                    } else if use_mask {
                        let bit = 1u64 << gidx;
                        let unseen = (seen_mask & bit) == 0;
                        seen_mask |= bit;
                        unseen
                    } else {
                        let unseen = !seen_vec[gidx];
                        seen_vec[gidx] = true;
                        unseen
                    };
                    if first_seen {
                        f(row_idx, SidebarEntry { index: None, tab_id: None, header: Some(g.id) });
                        row_idx += 1;
                    }
                    if g.collapsed && Some(id) != active {
                        continue;
                    }
                }
            }
            f(row_idx, SidebarEntry { index: Some(index), tab_id: Some(id), header: None });
            row_idx += 1;
        }
    }

    pub fn sidebar_entries(&self, ids: &[u32], active: Option<u32>) -> Vec<SidebarEntry> {
        let mut entries = Vec::with_capacity(ids.len());
        self.for_each_sidebar_entry(ids, active, |_, entry| {
            entries.push(entry);
        });
        entries
    }

    fn resolve_scroll_from_pos(
        entry_count: usize,
        active_entry_idx: Option<usize>,
        content_h: f32,
        scroll: f32,
        ensure_active_visible: bool,
    ) -> f32 {
        let h = if content_h.is_finite() { content_h.max(0.0) } else { 0.0 };
        let max_scroll = (entry_count as f32 * VERTICAL_TAB_HEIGHT - h).max(0.0);
        let mut next = if scroll.is_finite() { scroll } else { 0.0 };
        if ensure_active_visible && h > 0.0 {
            if let Some(entry_idx) = active_entry_idx {
                let row_top = entry_idx as f32 * VERTICAL_TAB_HEIGHT;
                let row_bottom = row_top + VERTICAL_TAB_HEIGHT;
                if row_bottom > next + h {
                    next = row_bottom - h;
                }
                if row_top < next {
                    next = row_top;
                }
            }
        }
        next.clamp(0.0, max_scroll)
    }

    pub fn resolve_sidebar_scroll(
        entries: &[SidebarEntry],
        active: Option<u32>,
        content_h: f32,
        scroll: f32,
        ensure_active_visible: bool,
    ) -> f32 {
        let active_idx = if ensure_active_visible && content_h.is_finite() && content_h > 0.0 {
            active.and_then(|active_id| entries.iter().position(|e| e.tab_id == Some(active_id)))
        } else {
            None
        };
        Self::resolve_scroll_from_pos(entries.len(), active_idx, content_h, scroll, ensure_active_visible)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn sidebar_with_options(
        &self,
        ids: &[u32],
        active: Option<u32>,
        width: f32,
        top: f32,
        height: f32,
        scroll: f32,
        ensure_active_visible: bool,
    ) -> Sidebar {
        let list_top = top + 42.0;
        let h = (height - list_top).max(0.0);
        if self.groups.is_empty() || self.tab_to_group.is_empty() {
            let active_idx = if ensure_active_visible && h > 0.0 {
                active.and_then(|aid| ids.iter().position(|&id| id == aid))
            } else {
                None
            };
            let safe_scroll = Self::resolve_scroll_from_pos(
                ids.len(),
                active_idx,
                h,
                scroll,
                ensure_active_visible,
            );
            let rows = compute_vertical_tab_slots(ids.len(), width, list_top, h, safe_scroll)
                .into_iter()
                .map(|slot| SidebarRow {
                    slot,
                    index: Some(slot.index),
                    tab_id: Some(ids[slot.index]),
                    header: None,
                })
                .collect();
            return Sidebar { rows, scroll: safe_scroll, top: list_top, bottom: height };
        }

        let entries = self.sidebar_entries(ids, active);
        let safe_scroll =
            Self::resolve_sidebar_scroll(&entries, active, h, scroll, ensure_active_visible);
        let rows = compute_vertical_tab_slots(entries.len(), width, list_top, h, safe_scroll)
            .into_iter()
            .map(|slot| {
                let entry = entries[slot.index];
                SidebarRow {
                    slot,
                    index: entry.index,
                    tab_id: entry.tab_id,
                    header: entry.header,
                }
            })
            .collect();
        Sidebar { rows, scroll: safe_scroll, top: list_top, bottom: height }
    }

    pub fn create_group(&mut self, title: &str, color: TabGroupColor) -> u32 {
        loop {
            self.next_id = self.next_id.wrapping_add(1).max(1);
            if self.group(self.next_id).is_none() { break; }
        }
        let id = self.next_id;
        let idx = self.groups.len();
        self.groups.push(TabGroup {
            id,
            title: title.trim().to_string(),
            color,
            collapsed: false,
        });
        if self.group_index.len() == idx {
            self.group_index.insert(id, idx);
        } else {
            self.rebuild_group_index();
        }
        id
    }

    pub fn assign_tab(&mut self, tab_id: u32, group_id: u32) -> bool {
        if self.group(group_id).is_none() {
            return false;
        }
        self.tab_to_group.insert(tab_id, group_id);
        true
    }

    pub fn unassign_tab(&mut self, tab_id: u32) {
        self.tab_to_group.remove(&tab_id);
    }

    fn group_position(&self, id: u32) -> Option<usize> {
        if self.groups.is_empty() {
            return None;
        }
        if self.group_index.len() == self.groups.len() {
            if let Some(&idx) = self.group_index.get(&id) {
                if self.groups.get(idx).is_some_and(|g| g.id == id) {
                    return Some(idx);
                }
            } else {
                return None;
            }
        }
        self.groups.iter().position(|g| g.id == id)
    }

    pub fn toggle_collapse(&mut self, group_id: u32) -> bool {
        if let Some(idx) = self.group_position(group_id) {
            self.groups[idx].collapsed = !self.groups[idx].collapsed;
            return true;
        }
        false
    }

    pub fn expand_group(&mut self, group_id: u32) -> bool {
        if let Some(idx) = self.group_position(group_id) {
            if self.groups[idx].collapsed {
                self.groups[idx].collapsed = false;
                return true;
            }
        }
        false
    }

    /// Verilen sekmeyi içeren daraltılmış grubu genişletir; değişiklik olduysa `true` döndürür.
    pub fn expand_group_for_tab(&mut self, tab_id: u32) -> bool {
        let Some(&gid) = self.tab_to_group.get(&tab_id) else {
            return false;
        };
        self.expand_group(gid)
    }

    pub fn remove_tab(&mut self, tab_id: u32) {
        self.unassign_tab(tab_id);
    }

    pub fn group_for_tab(&self, tab_id: u32) -> Option<&TabGroup> {
        if self.groups.is_empty() || self.tab_to_group.is_empty() {
            return None;
        }
        let gid = self.tab_to_group.get(&tab_id)?;
        self.group(*gid)
    }

    pub fn group(&self, id: u32) -> Option<&TabGroup> {
        self.group_position(id).and_then(|idx| self.groups.get(idx))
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SidebarEntry {
    pub index: Option<usize>,
    pub tab_id: Option<u32>,
    pub header: Option<u32>,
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

    pub fn close_hit_if_closable(&self, x: f32, y: f32, pinned: bool) -> bool {
        !pinned && self.close_hit(x, y)
    }

    pub fn mute_hit(&self, x: f32, y: f32) -> bool {
        (self.slot.close_x - 24.0..self.slot.close_x - 6.0).contains(&x)
            && (y - self.slot.close_y).abs() <= 10.0
    }
}

fn visible_slot_range(
    tab_count: usize,
    top_y: f32,
    content_h: f32,
    safe_scroll: f32,
) -> (usize, usize) {
    if !top_y.is_finite()
        || !content_h.is_finite()
        || !safe_scroll.is_finite()
        || top_y.abs() > 1_000_000.0
        || content_h > 1_000_000.0
        || safe_scroll > 1_000_000.0
        || safe_scroll < 0.0
        || content_h <= 0.0
    {
        return (0, tab_count);
    }
    let approx_start = (safe_scroll / VERTICAL_TAB_HEIGHT).floor().max(0.0) as usize;
    let approx_end = ((safe_scroll + content_h) / VERTICAL_TAB_HEIGHT).ceil().max(0.0) as usize;
    (approx_start.saturating_sub(2).min(tab_count), approx_end.saturating_add(2).min(tab_count))
}

fn make_vertical_tab_slot(index: usize, pad_x: f32, slot_w: f32, y: f32) -> VerticalTabSlot {
    VerticalTabSlot {
        index,
        x: pad_x,
        y,
        w: slot_w,
        h: VERTICAL_TAB_HEIGHT,
        close_x: pad_x + slot_w - 16.0,
        close_y: y + VERTICAL_TAB_HEIGHT * 0.5,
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
    let (start, end) = visible_slot_range(tab_count, top_y, content_h, safe_scroll);

    let mut slots = Vec::with_capacity(end.saturating_sub(start).min(128));
    for index in start..end {
        let y = top_y + (index as f32) * VERTICAL_TAB_HEIGHT - safe_scroll;
        if y + VERTICAL_TAB_HEIGHT <= top_y {
            continue;
        }
        if y >= bottom_y {
            break;
        }
        slots.push(make_vertical_tab_slot(index, pad_x, slot_w, y));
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
    fn sync_with_tabs_matches_restore_for_clean_stale_and_invalid_states() {
        let make_tab = |id, group_id| crate::browser::Tab {
            id,
            title: String::new(),
            url: "https://example.test".to_string(),
            history: vec!["https://example.test".to_string()],
            history_pos: 0,
            zoom_percent: 100,
            loading: false,
            incognito: false,
            pinned: false,
            group_id,
            audible: false,
            muted: false,
            favicon_url: None,
        };

        let mut reg = TabGroupRegistry::default();
        let g1 = reg.create_group("Bir", TabGroupColor::Blue);
        let g2 = reg.create_group("İki", TabGroupColor::Teal);
        reg.assign_tab(1, g1);
        reg.assign_tab(99, g2); // kapalı/eksik sekme
        let mut tabs_a = vec![make_tab(1, Some(g1)), make_tab(2, Some(777))];
        let mut tabs_b = tabs_a.clone();

        let restored = TabGroupRegistry::restore(reg.groups(), &mut tabs_a);
        reg.sync_with_tabs(&mut tabs_b);
        assert_eq!(tabs_a.iter().map(|t| t.group_id).collect::<Vec<_>>(), tabs_b.iter().map(|t| t.group_id).collect::<Vec<_>>());
        assert_eq!(restored.groups(), reg.groups());
        assert_eq!(reg.group_for_tab(1).unwrap().id, g1);
        assert!(reg.group_for_tab(99).is_none());

        // Temiz durum ikinci çağrıda değişmeden kalmalı.
        reg.sync_with_tabs(&mut tabs_b);
        assert_eq!(reg.groups().len(), 1);
        assert_eq!(reg.group_for_tab(1).unwrap().id, g1);

        // Geçersiz (0) ve tekrarlı grup kimlikleri de `restore` ile aynı temizlenmeli.
        reg.groups.push(TabGroup { id: 0, title: "Sıfır".into(), color: TabGroupColor::Slate, collapsed: false });
        reg.groups.push(TabGroup { id: g1, title: "Kopya".into(), color: TabGroupColor::Rose, collapsed: true });
        let mut tabs_c = vec![make_tab(1, Some(g1)), make_tab(2, Some(0))];
        let mut tabs_d = tabs_c.clone();
        let restored_bad = TabGroupRegistry::restore(reg.groups(), &mut tabs_c);
        reg.sync_with_tabs(&mut tabs_d);
        assert_eq!(tabs_c.iter().map(|t| t.group_id).collect::<Vec<_>>(), tabs_d.iter().map(|t| t.group_id).collect::<Vec<_>>());
        assert_eq!(restored_bad.groups(), reg.groups());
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

    #[test]
    fn fifty_vertical_tabs_keep_active_visible_and_preserve_manual_scroll() {
        let ids: Vec<u32> = (1..=50).collect();
        let mut groups = TabGroupRegistry::default();
        let top_chrome = 86.0;
        let window_h = 800.0;
        let list_top = top_chrome + 42.0;

        // Başlangıçta scroll=0 iken 50. etkin sekme görünür olmalı
        let initial = groups.sidebar_with_options(
            &ids,
            Some(50),
            VERTICAL_SIDEBAR_WIDTH,
            top_chrome,
            window_h,
            0.0,
            true,
        );
        let last_row = initial.rows.iter().find(|r| r.tab_id == Some(50)).expect("50. sekme görünür olmalı");
        assert!(last_row.slot.y >= list_top - 0.01);
        assert!(last_row.slot.y + last_row.slot.h <= window_h + 0.01);
        assert!(initial.scroll > 0.0);

        // Elle kaydırma: ensure_active_visible=false iken scroll geri zıplamamalı
        let manual = groups.sidebar_with_options(
            &ids,
            Some(50),
            VERTICAL_SIDEBAR_WIDTH,
            top_chrome,
            window_h,
            0.0,
            false,
        );
        assert_eq!(manual.scroll, 0.0);
        assert_eq!(manual.rows[0].tab_id, Some(1));

        // 1. sekme seçildiğinde yukarı kaydırıp görünür kılmalı
        let back_top = groups.sidebar_with_options(
            &ids,
            Some(1),
            VERTICAL_SIDEBAR_WIDTH,
            top_chrome,
            window_h,
            initial.scroll,
            true,
        );
        assert_eq!(back_top.scroll, 0.0);
        assert_eq!(back_top.rows[0].tab_id, Some(1));

        // Zaten görünür bir sekme seçildiğinde gereksiz kaydırma yapmamalı
        let mid_scroll = 200.0;
        let visible_mid = groups.sidebar_with_options(
            &ids,
            Some(12),
            VERTICAL_SIDEBAR_WIDTH,
            top_chrome,
            window_h,
            mid_scroll,
            true,
        );
        assert_eq!(visible_mid.scroll, mid_scroll);

        // Daraltılmış grup içinde etkin sekme yine görünür kalmalı, pasifler gizlenmeli
        let g = groups.create_group("İş", TabGroupColor::Teal);
        for id in 1..=20 {
            groups.assign_tab(id, g);
        }
        groups.toggle_collapse(g);
        let entries = groups.sidebar_entries(&ids, Some(5));
        assert_eq!(entries.len(), 1 + 1 + 30); // başlık + etkin sekme(5) + 21..=50
        let collapsed = groups.sidebar_with_options(
            &ids,
            Some(5),
            VERTICAL_SIDEBAR_WIDTH,
            top_chrome,
            window_h,
            9999.0,
            true,
        );
        assert!(collapsed.rows.iter().any(|r| r.tab_id == Some(5)));

        // Geçersiz/dar yükseklikte güvenli davranış
        let tiny_entries = groups.sidebar_entries(&ids, Some(50));
        assert_eq!(TabGroupRegistry::resolve_sidebar_scroll(&tiny_entries, Some(50), 0.0, f32::NAN, true), 0.0);
        let narrow = TabGroupRegistry::resolve_sidebar_scroll(&tiny_entries, Some(25), 20.0, 0.0, true);
        let idx_25 = tiny_entries.iter().position(|e| e.tab_id == Some(25)).unwrap();
        assert_eq!(narrow, idx_25 as f32 * VERTICAL_TAB_HEIGHT);
    }

    #[test]
    fn sidebar_row_blocks_close_hit_for_pinned_tab() {
        let groups = TabGroupRegistry::default();
        let list = groups.sidebar(&[1, 2], Some(1), VERTICAL_SIDEBAR_WIDTH, 0.0, 200.0, 0.0);
        let row = &list.rows[0];
        assert!(row.close_hit(row.slot.close_x, row.slot.close_y));
        assert!(!row.close_hit_if_closable(row.slot.close_x, row.slot.close_y, true));
        assert!(row.close_hit_if_closable(row.slot.close_x, row.slot.close_y, false));
    }

    #[test]
    fn grouped_sidebar_and_slot_range_match_reference_across_modes() {
        let assert_sidebar_eq = |reg: &TabGroupRegistry, ids: &[u32], active: Option<u32>, height: f32, scroll: f32, follow: bool| {
            let entries = reg.sidebar_entries(ids, active);
            let list_top = 86.0 + 42.0;
            let h = (height - list_top).max(0.0);
            let expected_scroll = TabGroupRegistry::resolve_sidebar_scroll(&entries, active, h, scroll, follow);
            let expected_slots: Vec<VerticalTabSlot> = (0..entries.len())
                .filter_map(|index| {
                    if h <= 0.0 || !expected_scroll.is_finite() {
                        return None;
                    }
                    let y = list_top + index as f32 * VERTICAL_TAB_HEIGHT - expected_scroll;
                    if y + VERTICAL_TAB_HEIGHT <= list_top || y >= list_top + h {
                        return None;
                    }
                    Some(make_vertical_tab_slot(index, 6.0, VERTICAL_SIDEBAR_WIDTH - 12.0, y))
                })
                .collect();
            let got = reg.sidebar_with_options(ids, active, VERTICAL_SIDEBAR_WIDTH, 86.0, height, scroll, follow);
            assert_eq!(got.scroll, expected_scroll);
            assert_eq!(got.rows.len(), expected_slots.len());
            for (row, exp_slot) in got.rows.iter().zip(expected_slots.iter()) {
                let entry = entries[exp_slot.index];
                assert_eq!(row.slot, *exp_slot);
                assert_eq!(row.index, entry.index);
                assert_eq!(row.tab_id, entry.tab_id);
                assert_eq!(row.header, entry.header);
            }
        };

        let ids: Vec<u32> = (1..=200).collect();
        let ungrouped = TabGroupRegistry::default();
        for (scroll, follow) in [(0.0, false), (340.0, false), (9999.0, false), (f32::NAN, false), (-20.0, false), (0.0, true)] {
            assert_sidebar_eq(&ungrouped, &ids, Some(150), 500.0, scroll, follow);
        }

        // > 64 groups exercises Vec<bool> path, collapsed groups, and raw deserialization fallback.
        let mut many = TabGroupRegistry::default();
        for g_idx in 0..70u32 {
            let gid = many.create_group(&format!("G{g_idx}"), TabGroupColor::Blue);
            many.assign_tab(g_idx * 2 + 1, gid);
            many.assign_tab(g_idx * 2 + 2, gid);
            if g_idx % 3 == 0 {
                many.toggle_collapse(gid);
            }
        }
        assert_eq!(many.group_index.len(), 70);
        for (scroll, follow) in [(0.0, false), (250.0, false), (9999.0, false), (f32::INFINITY, false), (0.0, true)] {
            assert_sidebar_eq(&many, &ids, Some(1), 460.0, scroll, follow);
            assert_sidebar_eq(&many, &ids, Some(135), 460.0, scroll, follow);
        }
        let json = serde_json::to_string(&many).unwrap();
        let deser: TabGroupRegistry = serde_json::from_str(&json).unwrap();
        assert!(deser.group_index.is_empty());
        assert_sidebar_eq(&deser, &ids, Some(1), 460.0, 250.0, false);
        assert_eq!(deser.group(1).unwrap().title, "G0");
        assert!(deser.group(9999).is_none());

        // Extreme top_y triggers safe fallback range without dropping visible slots.
        let extreme = compute_vertical_tab_slots(5, VERTICAL_SIDEBAR_WIDTH, 2_000_000.0, 100.0, 34.0);
        let expected_extreme: Vec<VerticalTabSlot> = (0..5)
            .filter_map(|index| {
                let y = 2_000_000.0 + index as f32 * VERTICAL_TAB_HEIGHT - 34.0;
                if y + VERTICAL_TAB_HEIGHT <= 2_000_000.0 || y >= 2_000_100.0 {
                    return None;
                }
                Some(make_vertical_tab_slot(index, 6.0, VERTICAL_SIDEBAR_WIDTH - 12.0, y))
            })
            .collect();
        assert_eq!(extreme, expected_extreme);
        assert_eq!(extreme[0].index, 1);
    }

    #[test]
    fn group_mut_id_change_invalidates_index_for_reassign_lookup_and_sidebar() {
        let mut reg = TabGroupRegistry::default();
        let g1 = reg.create_group("İlk", TabGroupColor::Blue);
        let g2 = reg.create_group("İkinci", TabGroupColor::Teal);
        assert!(reg.assign_tab(10, g1));
        assert!(reg.assign_tab(20, g2));
        assert!(reg.toggle_collapse(g1));
        assert_eq!(reg.group_index.len(), 2);

        // Missing group_mut keeps index valid.
        assert!(reg.group_mut(999).is_none());
        assert_eq!(reg.group_index.len(), 2);

        // Mutating id through group_mut invalidates group_index so lookup/assign/sidebar stay accurate.
        let new_id = 42u32;
        reg.group_mut(g1).unwrap().id = new_id;
        assert!(reg.group_index.is_empty());
        assert!(reg.group(g1).is_none());
        assert_eq!(reg.group(new_id).unwrap().title, "İlk");
        assert!(!reg.assign_tab(30, g1));
        assert!(reg.assign_tab(30, new_id));
        assert_eq!(reg.group_for_tab(30).unwrap().id, new_id);

        // Un-reassigned tab 10 no longer resolves to stale g1; newly assigned tab 30 uses new_id.
        let stale_entries = reg.sidebar_entries(&[10, 20, 30], Some(20));
        assert_eq!(
            stale_entries,
            vec![
                SidebarEntry { index: Some(0), tab_id: Some(10), header: None },
                SidebarEntry { index: None, tab_id: None, header: Some(g2) },
                SidebarEntry { index: Some(1), tab_id: Some(20), header: None },
                SidebarEntry { index: None, tab_id: None, header: Some(new_id) },
            ]
        );

        assert!(reg.assign_tab(10, new_id));
        let list = reg.sidebar(&[10, 20, 30], Some(20), VERTICAL_SIDEBAR_WIDTH, 86.0, 400.0, 0.0);
        assert_eq!(list.rows.len(), 3);
        assert_eq!(list.rows[0].header, Some(new_id));
        assert_eq!(list.rows[1].header, Some(g2));
        assert_eq!(list.rows[2].tab_id, Some(20));

        assert!(reg.toggle_collapse(new_id));
        let expanded = reg.sidebar_entries(&[10, 20, 30], Some(20));
        assert_eq!(expanded.len(), 5);
        assert_eq!(expanded[1].tab_id, Some(10));
        assert_eq!(expanded[4].tab_id, Some(30));

        let g3 = reg.create_group("Üçüncü", TabGroupColor::Amber);
        assert_ne!(g3, new_id);
        assert_eq!(reg.group(g3).unwrap().title, "Üçüncü");
    }

    #[test]
    fn expand_group_for_tab_reveals_collapsed_members_only_when_needed() {
        let mut reg = TabGroupRegistry::default();
        let g1 = reg.create_group("Araştırma", TabGroupColor::Blue);
        let g2 = reg.create_group("Medya", TabGroupColor::Teal);
        assert!(reg.assign_tab(10, g1));
        assert!(reg.assign_tab(20, g1));
        assert!(reg.assign_tab(30, g2));
        assert!(reg.toggle_collapse(g1));

        assert!(!reg.expand_group_for_tab(999));
        assert!(!reg.expand_group_for_tab(30));
        assert!(reg.group(g1).unwrap().collapsed);

        assert!(reg.expand_group_for_tab(20));
        assert!(!reg.group(g1).unwrap().collapsed);
        assert!(!reg.expand_group_for_tab(10));
        assert_eq!(reg.visible_tab_indices(&[10, 20, 30], Some(30)), vec![0, 1, 2]);
        assert!(!reg.expand_group(999));
    }
}
