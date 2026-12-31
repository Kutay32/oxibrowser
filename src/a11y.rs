//! AccessKit tabanlı çapraz platform erişilebilirlik ağacı oluşturucu.
//!
//! Windows (UI Automation), macOS (NSAccessibility) ve Linux (AT-SPI) ekran
//! okuyucuları için saf, yan etkisiz ve birim testlenebilir `TreeUpdate` üretir.

use accesskit::{Node, NodeId, Rect, Role, TreeId, TreeInfo, TreeUpdate};
use std::collections::HashSet;

pub mod panels;
pub use panels::*;

pub const WINDOW_ROOT_ID: u64 = 1;
pub const TABLIST_ID: u64 = 2;
pub const BTN_BACK_ID: u64 = 3;
pub const BTN_FORWARD_ID: u64 = 4;
pub const BTN_RELOAD_ID: u64 = 5;
pub const BTN_HOME_ID: u64 = 6;
pub const BTN_NEW_TAB_ID: u64 = 7;
pub const BTN_MENU_ID: u64 = 8;
pub const URL_BAR_ID: u64 = 9;
pub const BTN_TAB_SCROLL_LEFT_ID: u64 = 10;
pub const BTN_TAB_SCROLL_RIGHT_ID: u64 = 11;
pub const BTN_FIND_ID: u64 = 12;
pub const BTN_QUICK_TAB_SEARCH_ID: u64 = 13;
pub const BTN_QUICK_DOWNLOADS_ID: u64 = 14;
pub const BTN_QUICK_SETTINGS_ID: u64 = 15;
pub const BTN_QUICK_HISTORY_ID: u64 = 16;
pub const BTN_VAULT_ID: u64 = 17;
pub const BTN_PROFILE_ID: u64 = 18;
pub const BTN_SEARCH_ACTION_ID: u64 = 19;
pub const BTN_BOOKMARK_ID: u64 = 20;
pub const BTN_MEDIA_ID: u64 = 21;
pub const EXT_ID_BASE: u64 = 100;
pub const EXT_ID_COUNT: u64 = 8;
pub const TAB_ID_BASE: u64 = 1000;
pub const GROUP_ID_BASE: u64 = 1 << 34;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct A11yTabScrollButton {
    pub bounds: (f64, f64, f64, f64),
    pub enabled: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct A11yTabScrollControls {
    pub left: Option<A11yTabScrollButton>,
    pub right: Option<A11yTabScrollButton>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct A11yToolbarButton {
    pub id: u64,
    pub label: String,
    pub shortcut: String,
    pub bounds: (f64, f64, f64, f64),
    pub enabled: bool,
    pub focused: bool,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChromeA11yState {
    pub snapshot: ChromeA11ySnapshot,
    pub tab_scroll: A11yTabScrollControls,
    pub toolbar_controls: Vec<A11yToolbarButton>,
    pub focused_node_id: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct A11yTabSnapshot {
    pub is_group: bool,
    pub id: u32,
    pub title: String,
    pub selected: bool,
    pub bounds: (f64, f64, f64, f64), // x, y, w, h
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChromeA11ySnapshot {
    pub scale: f64,
    pub menu_focused: bool,
    pub window_title: String,
    pub url_value: String,
    pub url_focused: bool,
    pub url_bounds: (f64, f64, f64, f64),
    pub tabs: Vec<A11yTabSnapshot>,
    pub back_bounds: (f64, f64, f64, f64),
    pub forward_bounds: (f64, f64, f64, f64),
    pub reload_bounds: (f64, f64, f64, f64),
    pub home_bounds: (f64, f64, f64, f64),
    pub new_tab_bounds: (f64, f64, f64, f64),
    pub menu_bounds: (f64, f64, f64, f64),
    pub tablist_bounds: (f64, f64, f64, f64),
}

/// Sonlu olmayan koordinatları `0.0` yapar, genişlik/yüksekliği negatiften korur
/// ve her zaman `x1 >= x0`, `y1 >= y0` değişmezini sağlar.
pub fn sanitize_a11y_rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
    let sx = if x.is_finite() { x } else { 0.0 };
    let sy = if y.is_finite() { y } else { 0.0 };
    let sw = if w.is_finite() { w.max(0.0) } else { 0.0 };
    let sh = if h.is_finite() { h.max(0.0) } else { 0.0 };
    Rect {
        x0: sx,
        y0: sy,
        x1: sx + sw,
        y1: sy + sh,
    }
}

fn button_node(label: &str, bounds: (f64, f64, f64, f64)) -> Node {
    let mut node = Node::new(Role::Button);
    node.add_action(accesskit::Action::Click);
    node.set_label(label.to_string());
    node.set_bounds(sanitize_a11y_rect(bounds.0, bounds.1, bounds.2, bounds.3));
    node
}

fn scroll_button_node(label: &str, button: A11yTabScrollButton) -> Node {
    let mut node = Node::new(Role::Button);
    if button.enabled {
        node.add_action(accesskit::Action::Click);
    }
    node.set_label(label.to_string());
    node.set_bounds(sanitize_a11y_rect(
        button.bounds.0,
        button.bounds.1,
        button.bounds.2,
        button.bounds.3,
    ));
    node
}

fn is_reserved_node_id(id: NodeId) -> bool {
    (EXT_ID_BASE..EXT_ID_BASE + EXT_ID_COUNT).contains(&id.0)
        || matches!(
            id.0,
            WINDOW_ROOT_ID
                | TABLIST_ID
                | BTN_BACK_ID
                | BTN_FORWARD_ID
                | BTN_RELOAD_ID
                | BTN_HOME_ID
                | BTN_NEW_TAB_ID
                | BTN_MENU_ID
                | URL_BAR_ID
                | BTN_TAB_SCROLL_LEFT_ID
                | BTN_TAB_SCROLL_RIGHT_ID
                | BTN_FIND_ID
                | BTN_QUICK_TAB_SEARCH_ID
                | BTN_QUICK_DOWNLOADS_ID
                | BTN_QUICK_SETTINGS_ID
                | BTN_QUICK_HISTORY_ID
                | BTN_VAULT_ID
                | BTN_PROFILE_ID
                | BTN_SEARCH_ACTION_ID
                | BTN_BOOKMARK_ID
                | BTN_MEDIA_ID
        )
}

fn toolbar_button_node(button: &A11yToolbarButton) -> Node {
    let mut node = Node::new(Role::Button);
    node.add_action(accesskit::Action::Focus);
    if button.enabled {
        node.add_action(accesskit::Action::Click);
    } else {
        node.set_disabled();
    }
    if button.selected {
        node.set_toggled(accesskit::Toggled::True);
    }
    if !button.shortcut.is_empty() {
        node.set_keyboard_shortcut(button.shortcut.clone());
    }
    node.set_label(button.label.clone());
    node.set_bounds(sanitize_a11y_rect(
        button.bounds.0,
        button.bounds.1,
        button.bounds.2,
        button.bounds.3,
    ));
    node
}

/// Erişilebilirlik ağacında sekme için boş başlık yedeğini döndürür.
pub fn a11y_tab_label(title: &str) -> &str {
    if title.trim().is_empty() {
        "Yeni Sekme"
    } else {
        title
    }
}

fn allocate_tab_node_id(raw_id: u32, fallback_index: usize, used: &mut HashSet<NodeId>) -> NodeId {
    let candidate = NodeId(TAB_ID_BASE.saturating_add(raw_id as u64));
    if !is_reserved_node_id(candidate) && used.insert(candidate) {
        return candidate;
    }
    let mut next = TAB_ID_BASE.saturating_add(fallback_index as u64);
    loop {
        let id = NodeId(next);
        if !is_reserved_node_id(id) && used.insert(id) {
            return id;
        }
        next = next.saturating_add(1);
    }
}

/// Tarayıcı kabuğunun anlık görünümünden tam ve geçerli bir AccessKit `TreeUpdate` üretir.
pub fn build_chrome_a11y_tree(snapshot: &ChromeA11ySnapshot) -> TreeUpdate {
    build_chrome_a11y_tree_with_scroll(snapshot, &A11yTabScrollControls::default())
}

/// Yatay sekme taşma oklarını da içerecek şekilde tam ve geçerli bir AccessKit `TreeUpdate` üretir.
pub fn build_chrome_a11y_tree_with_scroll(
    snapshot: &ChromeA11ySnapshot,
    tab_scroll: &A11yTabScrollControls,
) -> TreeUpdate {
    build_chrome_a11y_tree_with_controls(snapshot, tab_scroll, &[], None)
}

/// Tam `ChromeA11yState` (hızlı erişim, durum ve klavye odağı dahil) için AccessKit `TreeUpdate` üretir.
pub fn build_chrome_a11y_tree_full(state: &ChromeA11yState) -> TreeUpdate {
    build_chrome_a11y_tree_with_controls(
        &state.snapshot,
        &state.tab_scroll,
        &state.toolbar_controls,
        state.focused_node_id,
    )
}

fn build_chrome_a11y_tree_with_controls(
    snapshot: &ChromeA11ySnapshot,
    tab_scroll: &A11yTabScrollControls,
    toolbar_controls: &[A11yToolbarButton],
    focused_node_id: Option<u64>,
) -> TreeUpdate {
    let root_id = NodeId(WINDOW_ROOT_ID);
    let tablist_id = NodeId(TABLIST_ID);
    let back_id = NodeId(BTN_BACK_ID);
    let forward_id = NodeId(BTN_FORWARD_ID);
    let reload_id = NodeId(BTN_RELOAD_ID);
    let home_id = NodeId(BTN_HOME_ID);
    let new_tab_id = NodeId(BTN_NEW_TAB_ID);
    let menu_id = NodeId(BTN_MENU_ID);
    let url_bar_id = NodeId(URL_BAR_ID);
    let scroll_left_id = NodeId(BTN_TAB_SCROLL_LEFT_ID);
    let scroll_right_id = NodeId(BTN_TAB_SCROLL_RIGHT_ID);

    let mut used_ids: HashSet<NodeId> = HashSet::with_capacity(snapshot.tabs.len());

    let mut tab_ids = Vec::with_capacity(snapshot.tabs.len());
    let mut tab_nodes = Vec::with_capacity(snapshot.tabs.len());
    let mut selected_tab_id: Option<NodeId> = None;

    for (idx, tab) in snapshot.tabs.iter().enumerate() {
        if tab.is_group {
            let id = NodeId(GROUP_ID_BASE + u64::from(tab.id));
            if !is_reserved_node_id(id) && used_ids.insert(id) {
                let mut node = button_node(&tab.title, tab.bounds);
                node.set_expanded(tab.selected);
                tab_ids.push(id);
                tab_nodes.push((id, node));
            }
            continue;
        }
        let tab_node_id = allocate_tab_node_id(tab.id, idx, &mut used_ids);
        let label = a11y_tab_label(&tab.title).to_string();
        let mut node = Node::new(Role::Tab);
        node.add_action(accesskit::Action::Focus);
        node.add_action(accesskit::Action::Click);
        node.set_label(label);
        node.set_selected(tab.selected);
        node.set_bounds(sanitize_a11y_rect(
            tab.bounds.0,
            tab.bounds.1,
            tab.bounds.2,
            tab.bounds.3,
        ));
        if tab.selected && selected_tab_id.is_none() {
            selected_tab_id = Some(tab_node_id);
        }
        tab_ids.push(tab_node_id);
        tab_nodes.push((tab_node_id, node));
    }

    let mut root = Node::new(Role::Window);
    if snapshot.scale.is_finite() && snapshot.scale > 0.0 && snapshot.scale != 1.0 {
        root.set_transform(accesskit::Affine::scale(snapshot.scale));
    }
    let win_title = if snapshot.window_title.trim().is_empty() {
        "OxiBrowser".to_string()
    } else {
        snapshot.window_title.clone()
    };
    root.set_label(win_title);
    let has_positive_finite_size =
        |b: (f64, f64, f64, f64)| b.2.is_finite() && b.3.is_finite() && b.2 > 0.0 && b.3 > 0.0;
    let find_override = |id: u64| toolbar_controls.iter().find(|c| c.id == id);
    let builtin_ids = [
        BTN_BACK_ID,
        BTN_FORWARD_ID,
        BTN_RELOAD_ID,
        BTN_HOME_ID,
        BTN_MENU_ID,
    ];
    let fixed_non_toolbar_ids = [
        WINDOW_ROOT_ID,
        TABLIST_ID,
        BTN_NEW_TAB_ID,
        URL_BAR_ID,
        BTN_TAB_SCROLL_LEFT_ID,
        BTN_TAB_SCROLL_RIGHT_ID,
    ];
    let mut seen_extra_ids: HashSet<NodeId> = HashSet::new();
    let extra_controls: Vec<&A11yToolbarButton> = toolbar_controls
        .iter()
        .filter(|c| {
            !builtin_ids.contains(&c.id)
                && !fixed_non_toolbar_ids.contains(&c.id)
                && c.id < TAB_ID_BASE
                && has_positive_finite_size(c.bounds)
                && seen_extra_ids.insert(NodeId(c.id))
        })
        .collect();
    let include_home = find_override(BTN_HOME_ID)
        .map(|c| has_positive_finite_size(c.bounds))
        .unwrap_or(true);

    let mut root_children = Vec::with_capacity(10 + extra_controls.len());
    if tab_scroll.left.is_some() {
        root_children.push(scroll_left_id);
    }
    root_children.push(tablist_id);
    if tab_scroll.right.is_some() {
        root_children.push(scroll_right_id);
    }
    root_children.extend_from_slice(&[back_id, forward_id, reload_id]);
    if include_home {
        root_children.push(home_id);
    }
    for ctrl in &extra_controls {
        root_children.push(NodeId(ctrl.id));
    }
    root_children.extend_from_slice(&[new_tab_id, menu_id, url_bar_id]);
    root.set_children(root_children);

    let mut tablist = Node::new(Role::TabList);
    tablist.set_label("Sekmeler".to_string());
    tablist.set_bounds(sanitize_a11y_rect(
        snapshot.tablist_bounds.0,
        snapshot.tablist_bounds.1,
        snapshot.tablist_bounds.2,
        snapshot.tablist_bounds.3,
    ));
    tablist.set_children(tab_ids);

    let mut url_bar = Node::new(Role::TextInput);
    url_bar.add_action(accesskit::Action::Focus);
    url_bar.add_action(accesskit::Action::SetValue);
    url_bar.set_label("Adres çubuğu".to_string());
    url_bar.set_value(snapshot.url_value.clone());
    url_bar.set_bounds(sanitize_a11y_rect(
        snapshot.url_bounds.0,
        snapshot.url_bounds.1,
        snapshot.url_bounds.2,
        snapshot.url_bounds.3,
    ));

    let extra_scroll = usize::from(tab_scroll.left.is_some()) + usize::from(tab_scroll.right.is_some());
    let mut nodes =
        Vec::with_capacity(9 + extra_scroll + extra_controls.len() + tab_nodes.len());
    nodes.push((root_id, root));
    if let Some(left) = tab_scroll.left {
        nodes.push((scroll_left_id, scroll_button_node("Sekmeleri sola kaydır", left)));
    }
    nodes.push((tablist_id, tablist));
    if let Some(right) = tab_scroll.right {
        nodes.push((scroll_right_id, scroll_button_node("Sekmeleri sağa kaydır", right)));
    }
    nodes.push((
        back_id,
        find_override(BTN_BACK_ID)
            .map(toolbar_button_node)
            .unwrap_or_else(|| button_node("Geri", snapshot.back_bounds)),
    ));
    nodes.push((
        forward_id,
        find_override(BTN_FORWARD_ID)
            .map(toolbar_button_node)
            .unwrap_or_else(|| button_node("İleri", snapshot.forward_bounds)),
    ));
    nodes.push((
        reload_id,
        find_override(BTN_RELOAD_ID)
            .map(toolbar_button_node)
            .unwrap_or_else(|| button_node("Yenile", snapshot.reload_bounds)),
    ));
    if include_home {
        nodes.push((
            home_id,
            find_override(BTN_HOME_ID)
                .map(toolbar_button_node)
                .unwrap_or_else(|| button_node("Ana Sayfa", snapshot.home_bounds)),
        ));
    }
    for ctrl in extra_controls {
        nodes.push((NodeId(ctrl.id), toolbar_button_node(ctrl)));
    }
    nodes.push((new_tab_id, button_node("Yeni Sekme", snapshot.new_tab_bounds)));
    nodes.push((
        menu_id,
        find_override(BTN_MENU_ID)
            .map(toolbar_button_node)
            .unwrap_or_else(|| button_node("Menü", snapshot.menu_bounds)),
    ));
    nodes.push((url_bar_id, url_bar));
    nodes.extend(tab_nodes);

    let is_emitted_focusable = |candidate: NodeId| {
        nodes
            .iter()
            .any(|(id, node)| *id == candidate && !node.is_disabled())
    };
    let focus_override = focused_node_id
        .map(NodeId)
        .filter(|&id| is_emitted_focusable(id))
        .or_else(|| {
            toolbar_controls
                .iter()
                .filter(|c| c.focused)
                .map(|c| NodeId(c.id))
                .find(|&id| is_emitted_focusable(id))
        });
    let focus = if let Some(fid) = focus_override {
        fid
    } else if snapshot.menu_focused && is_emitted_focusable(menu_id) {
        menu_id
    } else if snapshot.url_focused && is_emitted_focusable(url_bar_id) {
        url_bar_id
    } else {
        selected_tab_id
            .filter(|&id| nodes.iter().any(|(nid, _)| *nid == id))
            .unwrap_or(root_id)
    };

    TreeUpdate {
        nodes,
        tree: Some(TreeInfo::new(root_id)),
        tree_id: TreeId::ROOT,
        focus,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_snapshot(tabs: Vec<A11yTabSnapshot>, url_focused: bool) -> ChromeA11ySnapshot {
        ChromeA11ySnapshot {
            scale: 1.0,
            menu_focused: false,
            window_title: "OxiBrowser".to_string(),
            url_value: "https://example.com".to_string(),
            url_focused,
            url_bounds: (194.0, 47.0, 800.0, 32.0),
            tabs,
            back_bounds: (12.0, 48.0, 30.0, 30.0),
            forward_bounds: (48.0, 48.0, 30.0, 30.0),
            reload_bounds: (84.0, 48.0, 30.0, 30.0),
            home_bounds: (120.0, 48.0, 30.0, 30.0),
            new_tab_bounds: (460.0, 8.0, 28.0, 28.0),
            menu_bounds: (1158.0, 48.0, 30.0, 30.0),
            tablist_bounds: (0.0, 0.0, 1062.0, 40.0),
        }
    }

    #[test]
    fn chrome_exposes_actionable_controls() {
        use accesskit::Action;
        let tree = build_chrome_a11y_tree(&sample_snapshot(vec![A11yTabSnapshot {
            id: 42, is_group: false, title: "Araştırma".to_string(), selected: true, bounds: (0.0,0.0,80.0,34.0)
        }], false));
        for (id, action) in [(BTN_NEW_TAB_ID,Action::Click), (BTN_MENU_ID,Action::Click),
            (TAB_ID_BASE+42,Action::Focus), (URL_BAR_ID,Action::SetValue), (URL_BAR_ID,Action::Focus)] {
            assert!(tree.nodes.iter().find(|(n,_)| n.0 == id).unwrap().1.supports_action(action));
        }
    }

    #[test]
    fn menu_focus_and_tab_bounds_follow_display_scale() {
        let mut snap = sample_snapshot(vec![], false);
        snap.menu_focused = true;
        for scale in [1.25, 1.5, 2.0] {
            snap.scale = scale;
            let tree = build_chrome_a11y_tree(&snap);
            assert_eq!(tree.focus, NodeId(BTN_MENU_ID));
            assert_eq!(tree.nodes[0].1.transform(), Some(&accesskit::Affine::scale(scale)));
        }
    }

    #[test]
    fn empty_tabs_fall_back_to_window_root_focus() {
        let update = build_chrome_a11y_tree(&sample_snapshot(vec![], false));
        assert_eq!(update.tree.as_ref().map(|t| t.root), Some(NodeId(WINDOW_ROOT_ID)));
        assert_eq!(update.tree_id, TreeId::ROOT);
        assert_eq!(update.focus, NodeId(WINDOW_ROOT_ID));
        assert_eq!(update.nodes.len(), 9);
    }

    #[test]
    fn multiple_tabs_and_duplicate_ids_remain_unique() {
        let tabs = vec![
            A11yTabSnapshot {
                is_group: false,
                id: 5,
                title: "   ".to_string(),
                selected: false,
                bounds: (8.0, 6.0, 180.0, 34.0),
            },
            A11yTabSnapshot {
                is_group: false,
                id: 5,
                title: "Rust".to_string(),
                selected: true,
                bounds: (192.0, 6.0, 180.0, 34.0),
            },
            A11yTabSnapshot {
                is_group: false,
                id: 9,
                title: "OxiBrowser".to_string(),
                selected: false,
                bounds: (376.0, 6.0, 180.0, 34.0),
            },
        ];
        let update = build_chrome_a11y_tree(&sample_snapshot(tabs, false));
        let unique: HashSet<NodeId> = update.nodes.iter().map(|(id, _)| *id).collect();
        assert_eq!(unique.len(), update.nodes.len());

        let first_tab = update.nodes.iter().find(|(id, _)| *id == NodeId(TAB_ID_BASE + 5)).unwrap();
        assert_eq!(first_tab.1.label(), Some("Yeni Sekme"));
        assert_eq!(first_tab.1.role(), Role::Tab);

        // İkinci sekme duplicate id=5 olsa bile farklı NodeId alır ve selected olduğu için odak alır.
        assert_ne!(update.focus, NodeId(WINDOW_ROOT_ID));
        assert_ne!(update.focus, NodeId(URL_BAR_ID));
        assert_ne!(update.focus, NodeId(TAB_ID_BASE + 5));
        assert!(unique.contains(&update.focus));
    }

    #[test]
    fn offscreen_tabs_and_max_id_remain_accessible_without_group_collision() {
        let tabs = vec![
            A11yTabSnapshot {
                is_group: true,
                id: 0,
                title: "Grup".to_string(),
                selected: true,
                bounds: (0.0, 0.0, 200.0, 0.0),
            },
            A11yTabSnapshot {
                is_group: false,
                id: u32::MAX,
                title: "Ekran Dışı".to_string(),
                selected: false,
                bounds: (0.0, 6.0, 0.0, 34.0),
            },
            A11yTabSnapshot {
                is_group: false,
                id: 7,
                title: "Seçili".to_string(),
                selected: true,
                bounds: (100.0, 6.0, 160.0, 34.0),
            },
        ];
        let tree = build_chrome_a11y_tree(&sample_snapshot(tabs, false));
        let unique: HashSet<NodeId> = tree.nodes.iter().map(|(id, _)| *id).collect();
        assert_eq!(unique.len(), tree.nodes.len());
        assert_eq!(tree.focus, NodeId(TAB_ID_BASE + 7));
        let offscreen = &tree
            .nodes
            .iter()
            .find(|(id, _)| *id == NodeId(TAB_ID_BASE + u64::from(u32::MAX)))
            .unwrap()
            .1;
        assert!(offscreen.supports_action(accesskit::Action::Click));
        assert!(offscreen.supports_action(accesskit::Action::Focus));
        assert!(tree.nodes.iter().any(|(id, _)| *id == NodeId(GROUP_ID_BASE)));
    }

    #[test]
    fn url_focus_overrides_selected_tab_focus() {
        let tabs = vec![A11yTabSnapshot {
            is_group: false,
            id: 1,
            title: "Ana Sayfa".to_string(),
            selected: true,
            bounds: (8.0, 6.0, 180.0, 34.0),
        }];
        let update = build_chrome_a11y_tree(&sample_snapshot(tabs, true));
        assert_eq!(update.focus, NodeId(URL_BAR_ID));

        let url_node = update.nodes.iter().find(|(id, _)| *id == NodeId(URL_BAR_ID)).unwrap();
        assert_eq!(url_node.1.role(), Role::TextInput);
        assert_eq!(url_node.1.label(), Some("Adres çubuğu"));
        assert_eq!(url_node.1.value(), Some("https://example.com"));
    }

    #[test]
    fn sanitize_a11y_rect_handles_nan_inf_and_negative_sizes() {
        let r1 = sanitize_a11y_rect(f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -42.0);
        assert_eq!(r1.x0, 0.0);
        assert_eq!(r1.y0, 0.0);
        assert!(r1.x1 >= r1.x0);
        assert!(r1.y1 >= r1.y0);
        assert_eq!(r1.x1, 0.0);
        assert_eq!(r1.y1, 0.0);

        let r2 = sanitize_a11y_rect(10.0, 20.0, 30.0, 40.0);
        assert_eq!(r2.x0, 10.0);
        assert_eq!(r2.y0, 20.0);
        assert_eq!(r2.x1, 40.0);
        assert_eq!(r2.y1, 60.0);
    }

    #[test]
    fn overflow_scroll_buttons_expose_nodes_and_actions_when_enabled() {
        use accesskit::Action;
        let snap = sample_snapshot(vec![], false);
        let controls = A11yTabScrollControls {
            left: Some(A11yTabScrollButton {
                bounds: (10.0, 10.0, 24.0, 26.0),
                enabled: true,
            }),
            right: Some(A11yTabScrollButton {
                bounds: (690.0, 10.0, 24.0, 26.0),
                enabled: false,
            }),
        };
        let tree = build_chrome_a11y_tree_with_scroll(&snap, &controls);
        let unique: HashSet<NodeId> = tree.nodes.iter().map(|(id, _)| *id).collect();
        assert_eq!(unique.len(), tree.nodes.len());
        assert_eq!(tree.nodes.len(), 11);

        let left = &tree.nodes.iter().find(|(id, _)| id.0 == BTN_TAB_SCROLL_LEFT_ID).unwrap().1;
        assert_eq!(left.role(), Role::Button);
        assert!(left.supports_action(Action::Click));

        let right = &tree.nodes.iter().find(|(id, _)| id.0 == BTN_TAB_SCROLL_RIGHT_ID).unwrap().1;
        assert_eq!(right.role(), Role::Button);
        assert!(!right.supports_action(Action::Click));

        let root_children = tree.nodes[0].1.children();
        assert!(root_children.contains(&NodeId(BTN_TAB_SCROLL_LEFT_ID)));
        assert!(root_children.contains(&NodeId(BTN_TAB_SCROLL_RIGHT_ID)));
    }

    #[test]
    fn full_a11y_tree_exposes_quick_access_disabled_toggled_and_focus() {
        use accesskit::{Action, Toggled};
        let state = ChromeA11yState {
            snapshot: sample_snapshot(vec![], false),
            tab_scroll: A11yTabScrollControls::default(),
            toolbar_controls: vec![
                A11yToolbarButton {
                    id: BTN_BACK_ID,
                    label: "Geri".to_string(),
                    shortcut: "Alt+Left".to_string(),
                    bounds: (8.0, 47.0, 32.0, 32.0),
                    enabled: false,
                    focused: false,
                    selected: false,
                },
                A11yToolbarButton {
                    id: BTN_QUICK_DOWNLOADS_ID,
                    label: "İndirilenler (2 etkin)".to_string(),
                    shortcut: "Ctrl+J".to_string(),
                    bounds: (700.0, 47.0, 32.0, 32.0),
                    enabled: true,
                    focused: true,
                    selected: true,
                },
                A11yToolbarButton {
                    id: BTN_QUICK_SETTINGS_ID,
                    label: "Ayarlar".to_string(),
                    shortcut: "Ctrl+,".to_string(),
                    bounds: (736.0, 47.0, 32.0, 32.0),
                    enabled: true,
                    focused: false,
                    selected: false,
                },
            ],
            focused_node_id: Some(BTN_QUICK_DOWNLOADS_ID),
        };
        let tree = build_chrome_a11y_tree_full(&state);
        let unique: HashSet<NodeId> = tree.nodes.iter().map(|(id, _)| *id).collect();
        assert_eq!(unique.len(), tree.nodes.len());
        assert_eq!(tree.focus, NodeId(BTN_QUICK_DOWNLOADS_ID));

        let back = &tree.nodes.iter().find(|(id, _)| id.0 == BTN_BACK_ID).unwrap().1;
        assert!(back.is_disabled());
        assert!(!back.supports_action(Action::Click));
        assert_eq!(back.keyboard_shortcut(), Some("Alt+Left"));

        let dl = &tree
            .nodes
            .iter()
            .find(|(id, _)| id.0 == BTN_QUICK_DOWNLOADS_ID)
            .unwrap()
            .1;
        assert!(dl.supports_action(Action::Click));
        assert!(dl.supports_action(Action::Focus));
        assert_eq!(dl.toggled(), Some(Toggled::True));
        assert_eq!(dl.keyboard_shortcut(), Some("Ctrl+J"));
        assert_eq!(dl.label(), Some("İndirilenler (2 etkin)"));
    }

    #[test]
    fn dangling_focus_falls_back_when_unpinned_hidden_or_disabled() {
        let tabs = vec![A11yTabSnapshot {
            is_group: false,
            id: 7,
            title: "Aktif".to_string(),
            selected: true,
            bounds: (8.0, 6.0, 120.0, 32.0),
        }];
        let base_state = |controls: Vec<A11yToolbarButton>, focused_node_id: Option<u64>| {
            ChromeA11yState {
                snapshot: sample_snapshot(tabs.clone(), false),
                tab_scroll: A11yTabScrollControls::default(),
                toolbar_controls: controls,
                focused_node_id,
            }
        };

        // Unpinned / missing quick access ID falls back to selected tab instead of dangling.
        let unpinned = build_chrome_a11y_tree_full(&base_state(vec![], Some(BTN_QUICK_HISTORY_ID)));
        assert_eq!(unpinned.focus, NodeId(TAB_ID_BASE + 7));
        assert!(unpinned.nodes.iter().any(|(id, _)| *id == unpinned.focus));

        // Hidden Home (zero size) is omitted and cannot keep focus.
        let hidden_home = build_chrome_a11y_tree_full(&base_state(
            vec![A11yToolbarButton {
                id: BTN_HOME_ID,
                label: "Ana Sayfa".to_string(),
                shortcut: "Alt+Home".to_string(),
                bounds: (0.0, 0.0, 0.0, 0.0),
                enabled: false,
                focused: true,
                selected: false,
            }],
            Some(BTN_HOME_ID),
        ));
        assert!(!hidden_home.nodes.iter().any(|(id, _)| id.0 == BTN_HOME_ID));
        assert_eq!(hidden_home.focus, NodeId(TAB_ID_BASE + 7));

        // Disabled Back is emitted as disabled and focus falls back to a focusable emitted node.
        let disabled_back = build_chrome_a11y_tree_full(&base_state(
            vec![A11yToolbarButton {
                id: BTN_BACK_ID,
                label: "Geri".to_string(),
                shortcut: "Alt+Left".to_string(),
                bounds: (8.0, 47.0, 32.0, 32.0),
                enabled: false,
                focused: true,
                selected: false,
            }],
            Some(BTN_BACK_ID),
        ));
        assert_eq!(disabled_back.focus, NodeId(TAB_ID_BASE + 7));
    }

    #[test]
    fn search_bookmark_and_extension_nodes_emit_metadata_and_deduplicate() {
        use accesskit::{Action, Toggled};
        let state = ChromeA11yState {
            snapshot: sample_snapshot(vec![], false),
            tab_scroll: A11yTabScrollControls::default(),
            toolbar_controls: vec![
                A11yToolbarButton {
                    id: BTN_SEARCH_ACTION_ID,
                    label: "Ara veya git · Enter".to_string(),
                    shortcut: "Enter".to_string(),
                    bounds: (600.0, 47.0, 32.0, 32.0),
                    enabled: true,
                    focused: false,
                    selected: false,
                },
                A11yToolbarButton {
                    id: BTN_BOOKMARK_ID,
                    label: "Yer iminden kaldır · Ctrl+D".to_string(),
                    shortcut: "Ctrl+D".to_string(),
                    bounds: (632.0, 47.0, 32.0, 32.0),
                    enabled: true,
                    focused: false,
                    selected: true,
                },
                A11yToolbarButton {
                    id: EXT_ID_BASE,
                    label: "Uzantı: uBlock Origin".to_string(),
                    shortcut: String::new(),
                    bounds: (800.0, 47.0, 32.0, 32.0),
                    enabled: true,
                    focused: true,
                    selected: false,
                },
                // Duplicate extension slot and reserved URL_BAR_ID must be filtered out.
                A11yToolbarButton {
                    id: EXT_ID_BASE,
                    label: "Duplicate".to_string(),
                    shortcut: String::new(),
                    bounds: (800.0, 47.0, 32.0, 32.0),
                    enabled: true,
                    focused: false,
                    selected: false,
                },
                A11yToolbarButton {
                    id: URL_BAR_ID,
                    label: "Collision".to_string(),
                    shortcut: String::new(),
                    bounds: (200.0, 47.0, 32.0, 32.0),
                    enabled: true,
                    focused: false,
                    selected: false,
                },
            ],
            focused_node_id: Some(EXT_ID_BASE),
        };
        let tree = build_chrome_a11y_tree_full(&state);
        let unique: HashSet<NodeId> = tree.nodes.iter().map(|(id, _)| *id).collect();
        assert_eq!(unique.len(), tree.nodes.len());
        assert_eq!(tree.focus, NodeId(EXT_ID_BASE));

        let search = &tree
            .nodes
            .iter()
            .find(|(id, _)| id.0 == BTN_SEARCH_ACTION_ID)
            .unwrap()
            .1;
        assert_eq!(search.role(), Role::Button);
        assert_eq!(search.keyboard_shortcut(), Some("Enter"));
        assert!(search.supports_action(Action::Click));

        let bm = &tree
            .nodes
            .iter()
            .find(|(id, _)| id.0 == BTN_BOOKMARK_ID)
            .unwrap()
            .1;
        assert_eq!(bm.toggled(), Some(Toggled::True));
        assert_eq!(bm.keyboard_shortcut(), Some("Ctrl+D"));

        let ext = &tree.nodes.iter().find(|(id, _)| id.0 == EXT_ID_BASE).unwrap().1;
        assert_eq!(ext.label(), Some("Uzantı: uBlock Origin"));
        assert!(ext.supports_action(Action::Click));
        assert!(ext.supports_action(Action::Focus));

        let url = &tree.nodes.iter().find(|(id, _)| id.0 == URL_BAR_ID).unwrap().1;
        assert_eq!(url.role(), Role::TextInput);
    }
}
