//! Faz 51 erişilebilir paneller, ana pencere çubukları, gizlilik temizleme ve
//! kararlı kimlik / oturum doğrulama yardımcıları.
//!
//! Tüm ağaç oluşturucular saf ve yan etkisizdir; çizim, fare isabeti ve klavye
//! ile aynı yerleşim verilerini kullanır ve satır sırasından bağımsız `NodeId`
//! üretir.

use crate::a11y::{
    build_chrome_a11y_tree_full, sanitize_a11y_rect, ChromeA11yState, URL_BAR_ID, WINDOW_ROOT_ID,
};
use crate::browser::Bookmark;
use crate::chrome_menu::{
    self, BookmarksBarChip, MenuAction, MenuPopupState, BOOKMARKS_OVERFLOW_SENTINEL,
};
use crate::command_palette::{self, CommandAction, CommandItem};
use crate::find_bar::FindBarHit;
use crate::media_controls::{self, MediaPanelSnapshot, MediaPlayerKey, MediaTarget};
use crate::omnibox::SuggestionKind;
use crate::quick_panels::{
    self, DownloadIdentity, QuickDownloadsSnapshot, QuickPanelTarget, QuickSettingsSnapshot,
};
use crate::theme::ThemeMode;
use accesskit::{
    Action, Affine, HasPopup, Live, Node, NodeId, Rect, Role, Toggled, TreeId, TreeInfo, TreeUpdate,
};
use std::collections::{HashMap, HashSet};

// --- Ana pencere ek yüzey sabitleri (mevcut 1..=21 ve EXT 100..=107 ile çakışmaz) ---
pub const FIND_BAR_ID: u64 = 30;
pub const FIND_INPUT_ID: u64 = 31;
pub const FIND_STATUS_ID: u64 = 32;
pub const FIND_PREV_ID: u64 = 33;
pub const FIND_NEXT_ID: u64 = 34;
pub const FIND_CLOSE_ID: u64 = 35;

pub const BOOKMARKS_BAR_ID: u64 = 40;
pub const BOOKMARK_VAULT_ID: u64 = 41;
pub const BOOKMARK_OVERFLOW_ID: u64 = 42;

pub const OMNIBOX_LIST_ID: u64 = 50;

pub const AUTOFILL_BANNER_ID: u64 = 60;
pub const AUTOFILL_PRIMARY_ID: u64 = 61;
pub const AUTOFILL_DISMISS_ID: u64 = 62;

/// Ana pencerede dinamik satır/çip aralıkları (`TAB_ID_BASE` ve `GROUP_ID_BASE` = 1<<34'ten ayrık).
pub const BM_CHIP_ID_BASE: u64 = 1u64 << 40;
pub const OMNIBOX_ITEM_ID_BASE: u64 = 1u64 << 41;
const MAIN_DYNAMIC_SLOT_MASK: u64 = (1u64 << 36) - 1;

// --- Açılır pencere yerel sabitleri (her adaptörün kendi `TreeId::ROOT` alanı vardır) ---
pub const POPUP_ROOT_ID: u64 = 1;
pub const POPUP_CLOSE_ID: u64 = 2;
pub const POPUP_NOTICE_ID: u64 = 3;
pub const POPUP_LIST_ID: u64 = 4;
pub const POPUP_INCOGNITO_NOTICE_ID: u64 = 5;

pub const DL_CLEAR_COMPLETED_ID: u64 = 10;
pub const DL_OPEN_FULL_ID: u64 = 11;

pub const SET_THEME_GROUP_ID: u64 = 20;
pub const SET_THEME_SYSTEM_ID: u64 = 21;
pub const SET_THEME_LIGHT_ID: u64 = 22;
pub const SET_THEME_DARK_ID: u64 = 23;
pub const SET_VERTICAL_TABS_ID: u64 = 24;
pub const SET_PICK_DIR_ID: u64 = 25;
pub const SET_RESET_DIR_ID: u64 = 26;
pub const SET_OPEN_FULL_ID: u64 = 27;

pub const PALETTE_INPUT_ID: u64 = 30;
pub const PALETTE_LIST_ID: u64 = 31;
const PALETTE_STATUS_ID: u64 = 32;

pub const OV_MANAGE_ALL_ID: u64 = 40;

pub const MENU_ITEM_ID_BASE: u64 = 100;

const POPUP_DYNAMIC_BASE: u64 = 1u64 << 42;
const POPUP_DYNAMIC_KIND_SHIFT: u32 = 36;
const POPUP_DYNAMIC_SLOT_MASK: u64 = (1u64 << 36) - 1;

const HASH_TAG_BM_CHIP: u64 = 0xB00C_1A90_0000_0001;
const HASH_TAG_OMNIBOX: u64 = 0x0AA1_B000_0000_0002;
const HASH_TAG_DOWNLOAD: u64 = 0xD0A1_0AD0_0000_0003;
const HASH_TAG_MEDIA: u64 = 0xAE01_A000_0000_0004;
const HASH_TAG_PALETTE: u64 = 0xCA11_E7E0_0000_0005;
const HASH_TAG_OVERFLOW: u64 = 0x0F10_B000_0000_0006;

pub const MAX_A11Y_TEXT_INPUT_BYTES: usize = 65_536;

/// Erişilebilirlik yüzeyi türü.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum A11ySurfaceKind {
    Main,
    ChromeMenu,
    BookmarksOverflow,
    CommandPalette,
    DownloadsPanel,
    SettingsPanel,
    MediaPanel,
    /// `WS_EX_NOACTIVATE` odak almayan öneri katmanı: kendi adaptörünü almaz,
    /// ana pencere ağacında temsil edilir.
    OmniboxOverlay,
}

impl A11ySurfaceKind {
    /// Odaklanabilen bağımsız pencereler kendi AccessKit adaptörünü alır;
    /// `WS_EX_NOACTIVATE` öneri katmanı ana pencere ağacına bağlanır.
    pub const fn allows_own_adapter(self) -> bool {
        matches!(
            self,
            Self::Main
                | Self::ChromeMenu
                | Self::BookmarksOverflow
                | Self::CommandPalette
                | Self::DownloadsPanel
                | Self::SettingsPanel
                | Self::MediaPanel
        )
    }

    pub const fn is_focusable_popup(self) -> bool {
        matches!(
            self,
            Self::ChromeMenu
                | Self::BookmarksOverflow
                | Self::CommandPalette
                | Self::DownloadsPanel
                | Self::SettingsPanel
                | Self::MediaPanel
        )
    }
}

/// Esc/kapanış sonrası odak geri dönüş hedefi kararı.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreFocusOutcome {
    Origin,
    MenuFallback,
    WebViewFallback,
}

/// Açan düğme görünürse odağı ona, kaybolduysa erişilebilir Menü düğmesine,
/// o da yoksa WebView'e döndürür.
pub const fn resolve_restore_focus(origin_visible: bool, menu_visible: bool) -> RestoreFocusOutcome {
    if origin_visible {
        RestoreFocusOutcome::Origin
    } else if menu_visible {
        RestoreFocusOutcome::MenuFallback
    } else {
        RestoreFocusOutcome::WebViewFallback
    }
}

/// Kapanıştan sonra veya yanlış pencere/türden gelen eski AccessKit eylemlerini reddeder.
pub fn validate_popup_action_request(
    target_tree: TreeId,
    expected_surface: A11ySurfaceKind,
    active_surface: Option<A11ySurfaceKind>,
    request_generation: u64,
    active_generation: Option<u64>,
) -> bool {
    expected_surface.is_focusable_popup()
        && target_tree == TreeId::ROOT
        && active_surface == Some(expected_surface)
        && active_generation.is_some_and(|active_gen| active_gen != 0 && active_gen == request_generation)
}

/// Aynı yüzeyi iki kez yayımlamamak için önceki ağaçla birebir karşılaştırır.
pub fn should_publish_tree_update(previous: Option<&TreeUpdate>, next: &TreeUpdate) -> bool {
    previous != Some(next)
}

/// FNV-1a 64-bit: süreçten ve satır sırasından bağımsız kararlı özet.
pub fn stable_a11y_hash(tag: u64, parts: &[&[u8]]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325 ^ tag;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    for part in parts {
        for &b in *part {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(PRIME);
        }
        // Alan sınırı ayırıcısı: ("ab","c") ile ("a","bc") aynı özeti üretmesin.
        hash ^= 0xFF;
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

fn allocate_main_dynamic_id(base: u64, hash: u64, used: &mut HashSet<NodeId>) -> NodeId {
    let start = hash & MAIN_DYNAMIC_SLOT_MASK;
    let mut probe = 0u64;
    loop {
        let id = NodeId(base | (start.wrapping_add(probe) & MAIN_DYNAMIC_SLOT_MASK));
        if used.insert(id) {
            return id;
        }
        probe = probe.wrapping_add(1);
    }
}

fn allocate_popup_dynamic_id(kind: u64, hash: u64, used: &mut HashSet<NodeId>) -> NodeId {
    debug_assert!(kind > 0 && kind < 16);
    let start = hash & POPUP_DYNAMIC_SLOT_MASK;
    let kind_bits = kind << POPUP_DYNAMIC_KIND_SHIFT;
    let mut probe = 0u64;
    loop {
        let slot = start.wrapping_add(probe) & POPUP_DYNAMIC_SLOT_MASK;
        let id = NodeId(POPUP_DYNAMIC_BASE | kind_bits | slot);
        if used.insert(id) {
            return id;
        }
        probe = probe.wrapping_add(1);
    }
}

/// Erişilebilirlik metin girişleri için uzunluk ve kontrol karakteri denetimi.
pub fn is_valid_a11y_text_input(value: &str) -> bool {
    value.len() <= MAX_A11Y_TEXT_INPUT_BYTES && !value.chars().any(char::is_control)
}

/// URL authority içindeki `user:pass@` bilgisini maskeler (`https://***@host`).
fn mask_url_userinfo(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;
    while let Some(rel) = input[cursor..].find("://") {
        let scheme_end = cursor + rel + 3;
        out.push_str(&input[cursor..scheme_end]);
        let rest = &input[scheme_end..];
        let auth_end = rest
            .find(|c: char| matches!(c, '/' | '?' | '#' | '\\') || c.is_whitespace())
            .unwrap_or(rest.len());
        let authority = &rest[..auth_end];
        if let Some(at_pos) = authority.rfind('@') {
            out.push_str("***@");
            out.push_str(&authority[at_pos + 1..]);
        } else {
            out.push_str(authority);
        }
        cursor = scheme_end + auth_end;
    }
    out.push_str(&input[cursor..]);
    out
}

/// Parola/jeton gibi gizli değerleri genel bildirim metinlerinden maskeler.
pub fn redact_a11y_secret_text(text: &str) -> String {
    let mut cleaned = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_control() {
            cleaned.push(' ');
        } else {
            cleaned.push(ch);
        }
    }
    let lowered = cleaned.to_lowercase();
    for marker in [
        "password=",
        "password:",
        "parola=",
        "parola:",
        "sifre=",
        "sifre:",
        "şifre=",
        "şifre:",
        "pass=",
        "pwd=",
        "pwd:",
        "api_key=",
        "api_key:",
        "apikey=",
        "apikey:",
        "auth=",
        "auth:",
        "token=",
        "token:",
        "secret=",
        "secret:",
        "bearer ",
    ] {
        if lowered.contains(marker) {
            return "Gizli bilgi korundu".to_string();
        }
    }
    let masked = mask_url_userinfo(&cleaned);
    masked.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Genel ekran okuyucu bildirimlerinde parola değerlerini ve gizli sekme ayrıntılarını çıkarır.
pub fn sanitize_a11y_announcement(text: &str, incognito: bool, is_password: bool) -> String {
    if is_password {
        return "Parola alanı".to_string();
    }
    if incognito {
        return "Gizli sekme bildirimi".to_string();
    }
    redact_a11y_secret_text(text)
}

/// Gizli sekme için başlık/URL/alan adı sızdırmayan güvenli durum etiketi.
pub fn redact_incognito_tab_label(
    pinned: bool,
    audible: bool,
    muted: bool,
    active: bool,
    sleeping: bool,
) -> String {
    let mut parts = vec!["Gizli sekme"];
    if active {
        parts.push("Etkin");
    }
    if pinned {
        parts.push("Sabit");
    }
    if muted {
        parts.push("Sessiz");
    } else if audible {
        parts.push("Ses");
    }
    if sleeping {
        parts.push("Uyku");
    }
    parts.join(" · ")
}

fn apply_popup_root_transform(root: &mut Node, scale: f64) {
    if scale.is_finite() && scale > 0.0 && scale != 1.0 {
        root.set_transform(Affine::scale(scale));
    }
}

fn make_button(label: String, rect: Rect, enabled: bool, shortcut: Option<&str>) -> Node {
    let mut node = Node::new(Role::Button);
    node.add_action(Action::Focus);
    if enabled {
        node.add_action(Action::Click);
    } else {
        node.set_disabled();
    }
    if let Some(sc) = shortcut.filter(|s| !s.is_empty()) {
        node.set_keyboard_shortcut(sc.to_string());
    }
    node.set_label(label);
    node.set_bounds(rect);
    node
}

fn rect_from_nav(r: crate::navbar::NavRect) -> Rect {
    sanitize_a11y_rect(f64::from(r.x), f64::from(r.y), f64::from(r.w), f64::from(r.h))
}

fn zero_height_at_viewport(raw_y: f32, vp: crate::navbar::NavRect) -> Rect {
    let clamped_y = if raw_y < vp.y { vp.y } else { vp.bottom() };
    sanitize_a11y_rect(f64::from(vp.x), f64::from(clamped_y), f64::from(vp.w), 0.0)
}

fn find_bar_node_id(hit: FindBarHit) -> NodeId {
    NodeId(match hit {
        FindBarHit::Input => FIND_INPUT_ID,
        FindBarHit::Prev => FIND_PREV_ID,
        FindBarHit::Next => FIND_NEXT_ID,
        FindBarHit::Close => FIND_CLOSE_ID,
    })
}

// ============================================================================
// Ana pencere ek yüzeyleri (Bul çubuğu, Yer imleri çubuğu, Omnibox, Autofill)
// ============================================================================

#[derive(Debug, Clone, PartialEq)]
pub struct FindBarA11yState {
    pub open: bool,
    pub query: String,
    pub status_label: String,
    pub total_matches: Option<usize>,
    pub focused_hit: Option<FindBarHit>,
    pub bar_bounds: (f64, f64, f64, f64),
    pub input_bounds: (f64, f64, f64, f64),
    pub prev_bounds: (f64, f64, f64, f64),
    pub next_bounds: (f64, f64, f64, f64),
    pub close_bounds: (f64, f64, f64, f64),
}

impl Default for FindBarA11yState {
    fn default() -> Self {
        Self {
            open: false,
            query: String::new(),
            status_label: String::new(),
            total_matches: None,
            focused_hit: None,
            bar_bounds: (0.0, 0.0, 0.0, 0.0),
            input_bounds: (0.0, 0.0, 0.0, 0.0),
            prev_bounds: (0.0, 0.0, 0.0, 0.0),
            next_bounds: (0.0, 0.0, 0.0, 0.0),
            close_bounds: (0.0, 0.0, 0.0, 0.0),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct BookmarksBarA11yState {
    pub open: bool,
    pub bar_bounds: (f64, f64, f64, f64),
    pub chips: Vec<BookmarksBarChip>,
    pub focused_url: Option<String>,
}

impl Default for BookmarksBarA11yState {
    fn default() -> Self {
        Self {
            open: false,
            bar_bounds: (0.0, 0.0, 0.0, 0.0),
            chips: Vec::new(),
            focused_url: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct OmniboxA11yItem {
    pub kind: SuggestionKind,
    pub title: String,
    pub url: String,
    pub bounds: (f64, f64, f64, f64),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct OmniboxA11yState {
    pub open: bool,
    pub list_bounds: (f64, f64, f64, f64),
    pub selected: Option<usize>,
    pub incognito: bool,
    pub items: Vec<OmniboxA11yItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AutofillBannerA11yHit {
    Primary,
    Dismiss,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AutofillBannerA11yState {
    pub origin: String,
    pub credential_count: Option<usize>,
    pub is_unlock_prompt: bool,
    pub incognito: bool,
    pub focused_btn: Option<AutofillBannerA11yHit>,
    pub bar_bounds: (f64, f64, f64, f64),
    pub primary_bounds: (f64, f64, f64, f64),
    pub dismiss_bounds: (f64, f64, f64, f64),
}

/// Ana pencere odak geçişinde `ChromeA11yState` ve `ChromeA11yExtras` alanlarını
/// çakışan eski odak hedeflerini temizleyerek tek seferde günceller.
#[allow(clippy::too_many_arguments)]
pub fn apply_chrome_focus_snapshot(
    state: &mut ChromeA11yState,
    extras: &mut ChromeA11yExtras,
    focused_node_id: Option<u64>,
    menu_focused: bool,
    url_focused: bool,
    focused_bookmark_url: Option<String>,
    find_bar_focused_hit: Option<FindBarHit>,
    focused_autofill_btn: Option<AutofillBannerA11yHit>,
) {
    state.snapshot.menu_focused = menu_focused;
    state.snapshot.url_focused = url_focused;
    state.focused_node_id = focused_node_id;
    for ctrl in &mut state.toolbar_controls {
        ctrl.focused = focused_node_id == Some(ctrl.id)
            && ctrl.enabled
            && ctrl.bounds.2.is_finite()
            && ctrl.bounds.3.is_finite()
            && ctrl.bounds.2 > 0.0
            && ctrl.bounds.3 > 0.0;
    }
    extras.bookmarks_bar.focused_url = focused_bookmark_url;
    extras.find_bar.focused_hit = if extras.find_bar.open {
        find_bar_focused_hit
    } else {
        None
    };
    if let Some(ref mut banner) = extras.autofill_banner {
        banner.focused_btn = focused_autofill_btn;
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChromeA11yExtras {
    pub find_bar: FindBarA11yState,
    pub bookmarks_bar: BookmarksBarA11yState,
    pub omnibox: OmniboxA11yState,
    pub autofill_banner: Option<AutofillBannerA11yState>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MainBookmarkAction {
    Url(String),
    Overflow,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MainOmniboxAction {
    pub kind: SuggestionKind,
    pub url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MainA11yActionMap {
    pub bookmark_chips: HashMap<u64, MainBookmarkAction>,
    pub omnibox_items: HashMap<u64, MainOmniboxAction>,
    pub find_bar_open: bool,
    pub autofill_open: bool,
}

/// Ana pencere ağacına Bul çubuğu, Yer imleri çubuğu, odak almayan Omnibox
/// katmanı ve gizlilik korumalı Autofill şeridini ekler.
pub fn build_chrome_a11y_with_map(
    state: &ChromeA11yState,
    extras: &ChromeA11yExtras,
) -> (TreeUpdate, MainA11yActionMap) {
    let mut tree = build_chrome_a11y_tree_full(state);
    let mut action_map = MainA11yActionMap::default();
    let mut used_ids: HashSet<NodeId> = tree.nodes.iter().map(|(id, _)| *id).collect();
    let mut extra_root_children: Vec<NodeId> = Vec::new();
    let mut extra_nodes: Vec<(NodeId, Node)> = Vec::new();
    let mut focus_override: Option<NodeId> = None;

    // 1. Yer imleri çubuğu
    if extras.bookmarks_bar.open {
        let mut chip_ids = Vec::with_capacity(extras.bookmarks_bar.chips.len());
        let mut focused_chip_id: Option<NodeId> = None;
        for chip in &extras.bookmarks_bar.chips {
            let id = if chip.is_overflow || chip.url == BOOKMARKS_OVERFLOW_SENTINEL {
                let candidate = NodeId(BOOKMARK_OVERFLOW_ID);
                if used_ids.insert(candidate) {
                    candidate
                } else {
                    allocate_main_dynamic_id(
                        BM_CHIP_ID_BASE,
                        stable_a11y_hash(HASH_TAG_BM_CHIP, &[chip.url.as_bytes()]),
                        &mut used_ids,
                    )
                }
            } else if chip.url == "about:vault" {
                let candidate = NodeId(BOOKMARK_VAULT_ID);
                if used_ids.insert(candidate) {
                    candidate
                } else {
                    allocate_main_dynamic_id(
                        BM_CHIP_ID_BASE,
                        stable_a11y_hash(HASH_TAG_BM_CHIP, &[chip.url.as_bytes()]),
                        &mut used_ids,
                    )
                }
            } else {
                allocate_main_dynamic_id(
                    BM_CHIP_ID_BASE,
                    stable_a11y_hash(HASH_TAG_BM_CHIP, &[chip.url.as_bytes()]),
                    &mut used_ids,
                )
            };
            let mut node = make_button(
                chip.label.clone(),
                sanitize_a11y_rect(
                    f64::from(chip.x),
                    f64::from(chip.y),
                    f64::from(chip.w),
                    f64::from(chip.h),
                ),
                true,
                None,
            );
            if chip.is_overflow {
                node.set_has_popup(HasPopup::Menu);
                node.set_description("Taşan yer imleri menüsünü aç".to_string());
                action_map
                    .bookmark_chips
                    .insert(id.0, MainBookmarkAction::Overflow);
            } else {
                action_map
                    .bookmark_chips
                    .insert(id.0, MainBookmarkAction::Url(chip.url.clone()));
            }
            if extras.bookmarks_bar.focused_url.as_deref() == Some(chip.url.as_str()) {
                focused_chip_id = Some(id);
            }
            chip_ids.push(id);
            extra_nodes.push((id, node));
        }

        let bar_id = NodeId(BOOKMARKS_BAR_ID);
        used_ids.insert(bar_id);
        let mut bar_node = Node::new(Role::Toolbar);
        bar_node.set_label("Yer imleri çubuğu".to_string());
        bar_node.set_bounds(sanitize_a11y_rect(
            extras.bookmarks_bar.bar_bounds.0,
            extras.bookmarks_bar.bar_bounds.1,
            extras.bookmarks_bar.bar_bounds.2,
            extras.bookmarks_bar.bar_bounds.3,
        ));
        bar_node.set_children(chip_ids);
        extra_root_children.push(bar_id);
        extra_nodes.push((bar_id, bar_node));
        if focused_chip_id.is_some() {
            focus_override = focused_chip_id;
        }
    }

    // 2. Bul çubuğu
    if extras.find_bar.open {
        action_map.find_bar_open = true;
        let fb = &extras.find_bar;
        let bar_id = NodeId(FIND_BAR_ID);
        let input_id = NodeId(FIND_INPUT_ID);
        let status_id = NodeId(FIND_STATUS_ID);
        let prev_id = NodeId(FIND_PREV_ID);
        let next_id = NodeId(FIND_NEXT_ID);
        let close_id = NodeId(FIND_CLOSE_ID);
        for id in [bar_id, input_id, status_id, prev_id, next_id, close_id] {
            used_ids.insert(id);
        }

        let mut input = Node::new(Role::SearchInput);
        input.add_action(Action::Focus);
        input.add_action(Action::SetValue);
        input.set_label("Sayfada bul".to_string());
        input.set_keyboard_shortcut("Ctrl+F".to_string());
        input.set_value(fb.query.clone());
        input.set_bounds(sanitize_a11y_rect(
            fb.input_bounds.0,
            fb.input_bounds.1,
            fb.input_bounds.2,
            fb.input_bounds.3,
        ));

        let mut bar_children = vec![input_id];
        if !fb.status_label.trim().is_empty() {
            let mut status = Node::new(Role::Status);
            status.set_label("Arama sonucu".to_string());
            status.set_value(fb.status_label.clone());
            status.set_live(Live::Polite);
            let status_x = fb.input_bounds.0 + fb.input_bounds.2 + 8.0;
            let status_w = (fb.prev_bounds.0 - 8.0 - status_x).max(0.0);
            status.set_bounds(sanitize_a11y_rect(
                status_x,
                fb.bar_bounds.1 + 10.0,
                status_w,
                20.0,
            ));
            bar_children.push(status_id);
            extra_nodes.push((status_id, status));
        }
        let has_query = !fb.query.trim().is_empty();
        let prev_enabled = has_query && fb.total_matches != Some(0);
        let next_enabled = prev_enabled;
        let prev = make_button(
            "Önceki eşleşme".to_string(),
            sanitize_a11y_rect(
                fb.prev_bounds.0,
                fb.prev_bounds.1,
                fb.prev_bounds.2,
                fb.prev_bounds.3,
            ),
            prev_enabled,
            Some("Shift+Enter"),
        );
        let next = make_button(
            "Sonraki eşleşme".to_string(),
            sanitize_a11y_rect(
                fb.next_bounds.0,
                fb.next_bounds.1,
                fb.next_bounds.2,
                fb.next_bounds.3,
            ),
            next_enabled,
            Some("Enter"),
        );
        let close = make_button(
            "Bul çubuğunu kapat".to_string(),
            sanitize_a11y_rect(
                fb.close_bounds.0,
                fb.close_bounds.1,
                fb.close_bounds.2,
                fb.close_bounds.3,
            ),
            true,
            Some("Esc"),
        );

        bar_children.extend_from_slice(&[prev_id, next_id, close_id]);
        let mut bar_node = Node::new(Role::Toolbar);
        bar_node.set_label("Sayfada bul çubuğu".to_string());
        bar_node.set_bounds(sanitize_a11y_rect(
            fb.bar_bounds.0,
            fb.bar_bounds.1,
            fb.bar_bounds.2,
            fb.bar_bounds.3,
        ));
        bar_node.set_children(bar_children);
        extra_root_children.push(bar_id);
        extra_nodes.push((bar_id, bar_node));
        extra_nodes.push((input_id, input));
        extra_nodes.push((prev_id, prev));
        extra_nodes.push((next_id, next));
        extra_nodes.push((close_id, close));

        if let Some(hit) = fb.focused_hit {
            let candidate = find_bar_node_id(hit);
            let is_focusable = extra_nodes
                .iter()
                .any(|(id, node)| *id == candidate && !node.is_disabled());
            focus_override = Some(if is_focusable { candidate } else { input_id });
        }
    }

    // 3. Odak almayan WS_EX_NOACTIVATE Omnibox öneri katmanı (ana pencere ağacında)
    if extras.omnibox.open && !extras.omnibox.items.is_empty() {
        let list_id = NodeId(OMNIBOX_LIST_ID);
        used_ids.insert(list_id);
        let mut option_ids = Vec::with_capacity(extras.omnibox.items.len());
        let mut active_descendant: Option<NodeId> = None;
        let total = extras.omnibox.items.len();

        for (idx, item) in extras.omnibox.items.iter().enumerate() {
            let kind_byte = match item.kind {
                SuggestionKind::Bookmark => 1u8,
                SuggestionKind::History => 2u8,
                SuggestionKind::InternalPage => 3u8,
            };
            let id = allocate_main_dynamic_id(
                OMNIBOX_ITEM_ID_BASE,
                stable_a11y_hash(HASH_TAG_OMNIBOX, &[&[kind_byte], item.url.as_bytes()]),
                &mut used_ids,
            );
            let mut opt = Node::new(Role::ListBoxOption);
            opt.add_action(Action::Click);
            opt.add_action(Action::Focus);
            let label = if extras.omnibox.incognito {
                format!("Öneri {}", idx + 1)
            } else if item.title.trim().is_empty() {
                redact_a11y_secret_text(&item.url)
            } else {
                redact_a11y_secret_text(&item.title)
            };
            opt.set_label(label);
            if !extras.omnibox.incognito && !item.url.trim().is_empty() {
                opt.set_description(redact_a11y_secret_text(&item.url));
            }
            opt.set_selected(extras.omnibox.selected == Some(idx));
            opt.set_position_in_set(idx);
            opt.set_size_of_set(total);
            opt.set_bounds(sanitize_a11y_rect(
                item.bounds.0,
                item.bounds.1,
                item.bounds.2,
                item.bounds.3,
            ));
            if extras.omnibox.selected == Some(idx) {
                active_descendant = Some(id);
            }
            action_map.omnibox_items.insert(
                id.0,
                MainOmniboxAction {
                    kind: item.kind,
                    url: item.url.clone(),
                },
            );
            option_ids.push(id);
            extra_nodes.push((id, opt));
        }

        let mut list = Node::new(Role::ListBox);
        list.set_label("Adres çubuğu önerileri".to_string());
        list.set_size_of_set(total);
        list.set_bounds(sanitize_a11y_rect(
            extras.omnibox.list_bounds.0,
            extras.omnibox.list_bounds.1,
            extras.omnibox.list_bounds.2,
            extras.omnibox.list_bounds.3,
        ));
        list.set_children(option_ids);
        if let Some(ad) = active_descendant {
            list.set_active_descendant(ad);
        }
        extra_root_children.push(list_id);
        extra_nodes.push((list_id, list));

        if let Some((_, url_node)) = tree.nodes.iter_mut().find(|(id, _)| id.0 == URL_BAR_ID) {
            url_node.set_has_popup(HasPopup::Listbox);
            url_node.set_expanded(true);
            url_node.set_controls(vec![list_id]);
            if let Some(ad) = active_descendant {
                url_node.set_active_descendant(ad);
            }
        }
    }

    // 4. Gizlilik korumalı Autofill şeridi (parola değeri asla yayımlanmaz)
    if let Some(ref banner) = extras.autofill_banner {
        action_map.autofill_open = true;
        let banner_id = NodeId(AUTOFILL_BANNER_ID);
        let primary_id = NodeId(AUTOFILL_PRIMARY_ID);
        let dismiss_id = NodeId(AUTOFILL_DISMISS_ID);
        for id in [banner_id, primary_id, dismiss_id] {
            used_ids.insert(id);
        }
        let origin_safe = redact_a11y_secret_text(&banner.origin);
        let (banner_label, primary_label) = if banner.is_unlock_prompt {
            let label = if banner.incognito {
                "Kasa kilitli — gizli sekme".to_string()
            } else {
                format!("Kasa kilitli — {origin_safe}")
            };
            (label, "Kasayı aç".to_string())
        } else {
            let label = if banner.incognito {
                "OxiVault otomatik doldurma — gizli sekme".to_string()
            } else {
                let count = banner.credential_count.unwrap_or(0);
                format!("OxiVault otomatik doldurma — {origin_safe} ({count} kayıt)")
            };
            (label, "Doldur".to_string())
        };
        let mut banner_node = Node::new(Role::Region);
        banner_node.set_label(banner_label);
        banner_node.set_live(Live::Polite);
        banner_node.set_bounds(sanitize_a11y_rect(
            banner.bar_bounds.0,
            banner.bar_bounds.1,
            banner.bar_bounds.2,
            banner.bar_bounds.3,
        ));
        banner_node.set_children(vec![primary_id, dismiss_id]);

        let primary = make_button(
            primary_label,
            sanitize_a11y_rect(
                banner.primary_bounds.0,
                banner.primary_bounds.1,
                banner.primary_bounds.2,
                banner.primary_bounds.3,
            ),
            true,
            None,
        );
        let dismiss = make_button(
            "Kapat".to_string(),
            sanitize_a11y_rect(
                banner.dismiss_bounds.0,
                banner.dismiss_bounds.1,
                banner.dismiss_bounds.2,
                banner.dismiss_bounds.3,
            ),
            true,
            None,
        );
        extra_root_children.push(banner_id);
        extra_nodes.push((banner_id, banner_node));
        extra_nodes.push((primary_id, primary));
        extra_nodes.push((dismiss_id, dismiss));
        match banner.focused_btn {
            Some(AutofillBannerA11yHit::Primary) => focus_override = Some(primary_id),
            Some(AutofillBannerA11yHit::Dismiss) => focus_override = Some(dismiss_id),
            None => {}
        }
    }

    if !extra_root_children.is_empty() {
        if let Some((_, root)) = tree.nodes.iter_mut().find(|(id, _)| id.0 == WINDOW_ROOT_ID) {
            let mut children = root.children().to_vec();
            children.extend(extra_root_children);
            root.set_children(children);
        }
        tree.nodes.extend(extra_nodes);
    }
    if let Some(fid) = focus_override {
        if tree.nodes.iter().any(|(id, n)| *id == fid && !n.is_disabled()) {
            tree.focus = fid;
        }
    }

    (tree, action_map)
}

/// Ana pencere `TreeUpdate` döndüren kolaylaştırıcı sarmalayıcı.
pub fn build_chrome_a11y_tree_with_extras(
    state: &ChromeA11yState,
    extras: &ChromeA11yExtras,
) -> TreeUpdate {
    build_chrome_a11y_with_map(state, extras).0
}

// ============================================================================
// İndirilenler hızlı paneli
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadsA11yTarget {
    Close,
    Cancel(DownloadIdentity),
    Reveal(DownloadIdentity),
    Remove(DownloadIdentity),
    ClearCompleted,
    OpenFullDownloads,
}

fn download_identity_hash(identity: &DownloadIdentity) -> u64 {
    let path_str = identity
        .path
        .as_deref()
        .map(|p| p.to_string_lossy())
        .unwrap_or_default();
    let started = identity.started_at.to_le_bytes();
    stable_a11y_hash(
        HASH_TAG_DOWNLOAD,
        &[identity.url.as_bytes(), path_str.as_bytes(), &started],
    )
}

pub fn build_downloads_a11y_tree(
    snapshot: &QuickDownloadsSnapshot,
    scroll_offset: f32,
    focused: Option<QuickPanelTarget>,
    scale: f64,
) -> (TreeUpdate, HashMap<u64, DownloadsA11yTarget>) {
    let layout = quick_panels::downloads_layout(snapshot, scroll_offset);
    let mut used = HashSet::new();
    let mut actions = HashMap::new();
    let mut nodes = Vec::new();
    let mut root_children = Vec::new();

    let root_id = NodeId(POPUP_ROOT_ID);
    let close_id = NodeId(POPUP_CLOSE_ID);
    used.insert(root_id);
    used.insert(close_id);

    let close_rect = layout
        .rect_of(QuickPanelTarget::Close)
        .map(rect_from_nav)
        .unwrap_or_else(|| sanitize_a11y_rect(0.0, 0.0, 24.0, 24.0));
    let close_node = make_button("İndirilenler panelini kapat".to_string(), close_rect, true, Some("Esc"));
    actions.insert(close_id.0, DownloadsA11yTarget::Close);
    root_children.push(close_id);
    nodes.push((close_id, close_node));

    let mut focus_node = (focused == Some(QuickPanelTarget::Close)).then_some(close_id);

    let mut ny = quick_panels::PANEL_HEADER_HEIGHT + 1.0;
    if snapshot.incognito {
        let inc_id = NodeId(POPUP_INCOGNITO_NOTICE_ID);
        used.insert(inc_id);
        let mut inc = Node::new(Role::Status);
        inc.set_label("Gizli sekme bildirimi".to_string());
        inc.set_value("Gizli sekme indirmeleri listeye eklenmez".to_string());
        inc.set_live(Live::Polite);
        inc.set_bounds(sanitize_a11y_rect(
            f64::from(quick_panels::PANEL_PAD_X),
            f64::from(ny),
            f64::from(layout.width - quick_panels::PANEL_PAD_X * 2.0),
            f64::from(quick_panels::NOTICE_BAR_HEIGHT),
        ));
        root_children.push(inc_id);
        nodes.push((inc_id, inc));
        ny += quick_panels::NOTICE_BAR_HEIGHT;
    }
    if let Some(ref notice) = snapshot.notice {
        let notice_id = NodeId(POPUP_NOTICE_ID);
        used.insert(notice_id);
        let mut n = Node::new(Role::Status);
        n.set_label("İndirme durumu".to_string());
        n.set_value(sanitize_a11y_announcement(notice, snapshot.incognito, false));
        n.set_live(Live::Polite);
        n.set_bounds(sanitize_a11y_rect(
            f64::from(quick_panels::PANEL_PAD_X),
            f64::from(ny),
            f64::from(layout.width - quick_panels::PANEL_PAD_X * 2.0),
            f64::from(quick_panels::NOTICE_BAR_HEIGHT),
        ));
        root_children.push(notice_id);
        nodes.push((notice_id, n));
    }

    let vp = layout.viewport.unwrap_or(crate::navbar::NavRect::new(
        quick_panels::PANEL_PAD_X,
        quick_panels::PANEL_HEADER_HEIGHT + 9.0,
        layout.width - quick_panels::PANEL_PAD_X * 2.0,
        quick_panels::EMPTY_CARD_HEIGHT,
    ));

    let list_id = NodeId(POPUP_LIST_ID);
    used.insert(list_id);
    let mut list_children = Vec::with_capacity(snapshot.rows.len());
    for (pos, row) in snapshot.rows.iter().enumerate() {
        let row_hash = download_identity_hash(&row.identity);
        let row_id = allocate_popup_dynamic_id(1, row_hash, &mut used);
        let raw_row = layout
            .rows
            .iter()
            .find(|(p, _)| *p == pos)
            .map(|(_, r)| *r)
            .unwrap_or(vp);
        let clipped_row = {
            let left = raw_row.x.max(vp.x);
            let top = raw_row.y.max(vp.y);
            let right = raw_row.right().min(vp.right());
            let bottom = raw_row.bottom().min(vp.bottom());
            if right > left && bottom > top {
                sanitize_a11y_rect(
                    f64::from(left),
                    f64::from(top),
                    f64::from(right - left),
                    f64::from(bottom - top),
                )
            } else {
                zero_height_at_viewport(raw_row.y, vp)
            }
        };

        let mut row_children = Vec::new();
        let display_name = redact_a11y_secret_text(&row.display_name);
        if row.can_cancel {
            let cancel_id = allocate_popup_dynamic_id(2, row_hash, &mut used);
            let rect = layout
                .rect_of(QuickPanelTarget::DownloadCancel(pos))
                .map(rect_from_nav)
                .unwrap_or_else(|| zero_height_at_viewport(raw_row.y, vp));
            let btn = make_button(format!("{display_name} — İptal"), rect, true, None);
            actions.insert(cancel_id.0, DownloadsA11yTarget::Cancel(row.identity.clone()));
            if focused == Some(QuickPanelTarget::DownloadCancel(pos)) {
                focus_node = Some(cancel_id);
            }
            row_children.push(cancel_id);
            nodes.push((cancel_id, btn));
        }
        if row.can_reveal {
            let reveal_id = allocate_popup_dynamic_id(3, row_hash, &mut used);
            let rect = layout
                .rect_of(QuickPanelTarget::DownloadReveal(pos))
                .map(rect_from_nav)
                .unwrap_or_else(|| zero_height_at_viewport(raw_row.y, vp));
            let btn = make_button(format!("{display_name} — Klasörde göster"), rect, true, None);
            actions.insert(reveal_id.0, DownloadsA11yTarget::Reveal(row.identity.clone()));
            if focused == Some(QuickPanelTarget::DownloadReveal(pos)) {
                focus_node = Some(reveal_id);
            }
            row_children.push(reveal_id);
            nodes.push((reveal_id, btn));
        }
        if row.can_remove && !row.can_cancel {
            let remove_id = allocate_popup_dynamic_id(4, row_hash, &mut used);
            let rect = layout
                .rect_of(QuickPanelTarget::DownloadRemove(pos))
                .map(rect_from_nav)
                .unwrap_or_else(|| zero_height_at_viewport(raw_row.y, vp));
            let btn = make_button(format!("{display_name} — Listeden kaldır"), rect, true, None);
            actions.insert(remove_id.0, DownloadsA11yTarget::Remove(row.identity.clone()));
            if focused == Some(QuickPanelTarget::DownloadRemove(pos)) {
                focus_node = Some(remove_id);
            }
            row_children.push(remove_id);
            nodes.push((remove_id, btn));
        }

        let mut row_node = Node::new(Role::ListItem);
        row_node.set_label(display_name);
        row_node.set_description(redact_a11y_secret_text(&format!(
            "{} · {}",
            row.subtitle, row.status_label
        )));
        row_node.set_position_in_set(pos);
        row_node.set_size_of_set(snapshot.rows.len());
        row_node.set_bounds(clipped_row);
        row_node.set_children(row_children);
        list_children.push(row_id);
        nodes.push((row_id, row_node));
    }
    let mut list_node = Node::new(Role::List);
    list_node.set_label(if snapshot.rows.is_empty() {
        "Henüz indirme yok".to_string()
    } else {
        format!("İndirmeler ({})", snapshot.rows.len())
    });
    list_node.set_size_of_set(snapshot.rows.len());
    list_node.set_bounds(rect_from_nav(vp));
    if layout.max_scroll > 0.5 {
        list_node.add_action(Action::ScrollUp);
        list_node.add_action(Action::ScrollDown);
    }
    list_node.set_children(list_children);
    root_children.push(list_id);
    nodes.push((list_id, list_node));

    if let Some(clear_rect) = layout.rect_of(QuickPanelTarget::ClearCompleted) {
        let clear_id = NodeId(DL_CLEAR_COMPLETED_ID);
        used.insert(clear_id);
        let btn = make_button(
            "Bitenleri listeden sil".to_string(),
            rect_from_nav(clear_rect),
            snapshot.completed_count > 0,
            None,
        );
        actions.insert(clear_id.0, DownloadsA11yTarget::ClearCompleted);
        if focused == Some(QuickPanelTarget::ClearCompleted) {
            focus_node = Some(clear_id);
        }
        root_children.push(clear_id);
        nodes.push((clear_id, btn));
    }
    if let Some(full_rect) = layout.rect_of(QuickPanelTarget::OpenFullDownloads) {
        let full_id = NodeId(DL_OPEN_FULL_ID);
        used.insert(full_id);
        let btn = make_button(
            "Tüm indirmeler".to_string(),
            rect_from_nav(full_rect),
            true,
            Some("Ctrl+J"),
        );
        actions.insert(full_id.0, DownloadsA11yTarget::OpenFullDownloads);
        if focused == Some(QuickPanelTarget::OpenFullDownloads) {
            focus_node = Some(full_id);
        }
        root_children.push(full_id);
        nodes.push((full_id, btn));
    }

    let mut root = Node::new(Role::Dialog);
    apply_popup_root_transform(&mut root, scale);
    root.set_label("İndirilenler".to_string());
    root.set_bounds(sanitize_a11y_rect(
        0.0,
        0.0,
        f64::from(layout.width),
        f64::from(layout.height),
    ));
    root.set_children(root_children);

    let mut all_nodes = Vec::with_capacity(nodes.len() + 1);
    all_nodes.push((root_id, root));
    all_nodes.extend(nodes);
    let focus = focus_node
        .filter(|fid| all_nodes.iter().any(|(id, n)| *id == *fid && !n.is_disabled()))
        .unwrap_or(close_id);
    (
        TreeUpdate {
            nodes: all_nodes,
            tree: Some(TreeInfo::new(root_id)),
            tree_id: TreeId::ROOT,
            focus,
        },
        actions,
    )
}

// ============================================================================
// Hızlı Ayarlar paneli
// ============================================================================

pub fn build_settings_a11y_tree(
    snapshot: &QuickSettingsSnapshot,
    focused: Option<QuickPanelTarget>,
    scale: f64,
) -> (TreeUpdate, HashMap<u64, QuickPanelTarget>) {
    let layout = quick_panels::settings_layout(snapshot);
    let mut actions = HashMap::new();
    let mut nodes = Vec::new();
    let mut root_children = Vec::new();
    let root_id = NodeId(POPUP_ROOT_ID);
    let close_id = NodeId(POPUP_CLOSE_ID);

    let close_rect = layout
        .rect_of(QuickPanelTarget::Close)
        .map(rect_from_nav)
        .unwrap_or_else(|| sanitize_a11y_rect(0.0, 0.0, 24.0, 24.0));
    let close_node = make_button("Hızlı ayarlar panelini kapat".to_string(), close_rect, true, Some("Esc"));
    actions.insert(close_id.0, QuickPanelTarget::Close);
    root_children.push(close_id);
    nodes.push((close_id, close_node));
    let mut focus_node = (focused == Some(QuickPanelTarget::Close)).then_some(close_id);

    if let Some(ref notice) = snapshot.notice {
        let notice_id = NodeId(POPUP_NOTICE_ID);
        let mut n = Node::new(Role::Status);
        n.set_label("Ayar durumu".to_string());
        n.set_value(redact_a11y_secret_text(notice));
        n.set_live(Live::Polite);
        n.set_bounds(sanitize_a11y_rect(
            f64::from(quick_panels::PANEL_PAD_X),
            f64::from(quick_panels::PANEL_HEADER_HEIGHT + 1.0),
            f64::from(layout.width - quick_panels::PANEL_PAD_X * 2.0),
            f64::from(quick_panels::NOTICE_BAR_HEIGHT),
        ));
        root_children.push(notice_id);
        nodes.push((notice_id, n));
    }

    // Tema radyo grubu
    let group_id = NodeId(SET_THEME_GROUP_ID);
    let mut radio_ids = Vec::with_capacity(3);
    let mut gx0 = f64::INFINITY;
    let mut gy0 = f64::INFINITY;
    let mut gx1 = 0.0_f64;
    let mut gy1 = 0.0_f64;
    for (id_val, target, mode, label) in [
        (SET_THEME_SYSTEM_ID, QuickPanelTarget::ThemeSystem, ThemeMode::System, "Sistem"),
        (SET_THEME_LIGHT_ID, QuickPanelTarget::ThemeLight, ThemeMode::Light, "Açık"),
        (SET_THEME_DARK_ID, QuickPanelTarget::ThemeDark, ThemeMode::Dark, "Koyu"),
    ] {
        if let Some(nav_rect) = layout.rect_of(target) {
            let rect = rect_from_nav(nav_rect);
            gx0 = gx0.min(rect.x0);
            gy0 = gy0.min(rect.y0);
            gx1 = gx1.max(rect.x1);
            gy1 = gy1.max(rect.y1);
            let mut radio = Node::new(Role::RadioButton);
            radio.add_action(Action::Focus);
            radio.add_action(Action::Click);
            radio.set_label(format!("Tema: {label}"));
            // Windows exposes SelectionItem for radio buttons through the toggled state.
            radio.set_toggled(Toggled::from(snapshot.theme_mode == mode));
            radio.set_selected(snapshot.theme_mode == mode);
            radio.set_bounds(rect);
            let nid = NodeId(id_val);
            actions.insert(id_val, target);
            if focused == Some(target) {
                focus_node = Some(nid);
            }
            radio_ids.push(nid);
            nodes.push((nid, radio));
        }
    }
    let mut group = Node::new(Role::RadioGroup);
    group.set_label("Tema".to_string());
    if gx0.is_finite() && gy0.is_finite() {
        group.set_bounds(Rect {
            x0: gx0,
            y0: gy0,
            x1: gx1.max(gx0),
            y1: gy1.max(gy0),
        });
    }
    group.set_children(radio_ids);
    root_children.push(group_id);
    nodes.push((group_id, group));

    // Dikey sekmeler anahtarı
    if let Some(vtab_rect) = layout.rect_of(QuickPanelTarget::ToggleVerticalTabs) {
        let vid = NodeId(SET_VERTICAL_TABS_ID);
        let mut sw = Node::new(Role::Switch);
        sw.add_action(Action::Focus);
        sw.add_action(Action::Click);
        sw.set_label("Dikey sekmeler".to_string());
        sw.set_toggled(Toggled::from(snapshot.vertical_tabs));
        sw.set_description(
            if snapshot.vertical_tabs {
                "Açık · sol kenar şeridi"
            } else {
                "Kapalı · üst sekme çubuğu"
            }
            .to_string(),
        );
        sw.set_bounds(rect_from_nav(vtab_rect));
        actions.insert(vid.0, QuickPanelTarget::ToggleVerticalTabs);
        if focused == Some(QuickPanelTarget::ToggleVerticalTabs) {
            focus_node = Some(vid);
        }
        root_children.push(vid);
        nodes.push((vid, sw));
    }

    // İndirme klasörü düğmeleri
    if let Some(pick_rect) = layout.rect_of(QuickPanelTarget::PickDownloadDir) {
        let pid = NodeId(SET_PICK_DIR_ID);
        let mut btn = make_button(
            "İndirme klasörünü değiştir".to_string(),
            rect_from_nav(pick_rect),
            true,
            None,
        );
        btn.set_description(redact_a11y_secret_text(&snapshot.download_dir));
        actions.insert(pid.0, QuickPanelTarget::PickDownloadDir);
        if focused == Some(QuickPanelTarget::PickDownloadDir) {
            focus_node = Some(pid);
        }
        root_children.push(pid);
        nodes.push((pid, btn));
    }
    if let Some(reset_rect) = layout.rect_of(QuickPanelTarget::ResetDownloadDir) {
        let rid = NodeId(SET_RESET_DIR_ID);
        let btn = make_button(
            "İndirme klasörünü varsayılana sıfırla".to_string(),
            rect_from_nav(reset_rect),
            true,
            None,
        );
        actions.insert(rid.0, QuickPanelTarget::ResetDownloadDir);
        if focused == Some(QuickPanelTarget::ResetDownloadDir) {
            focus_node = Some(rid);
        }
        root_children.push(rid);
        nodes.push((rid, btn));
    }
    if let Some(full_rect) = layout.rect_of(QuickPanelTarget::OpenFullSettings) {
        let fid = NodeId(SET_OPEN_FULL_ID);
        let btn = make_button(
            "Tüm ayarlar".to_string(),
            rect_from_nav(full_rect),
            true,
            Some("Ctrl+,"),
        );
        actions.insert(fid.0, QuickPanelTarget::OpenFullSettings);
        if focused == Some(QuickPanelTarget::OpenFullSettings) {
            focus_node = Some(fid);
        }
        root_children.push(fid);
        nodes.push((fid, btn));
    }

    let mut root = Node::new(Role::Dialog);
    apply_popup_root_transform(&mut root, scale);
    root.set_label("Hızlı Ayarlar".to_string());
    root.set_bounds(sanitize_a11y_rect(
        0.0,
        0.0,
        f64::from(layout.width),
        f64::from(layout.height),
    ));
    root.set_children(root_children);

    let mut all_nodes = Vec::with_capacity(nodes.len() + 1);
    all_nodes.push((root_id, root));
    all_nodes.extend(nodes);
    let focus = focus_node
        .filter(|fid| all_nodes.iter().any(|(id, n)| *id == *fid && !n.is_disabled()))
        .unwrap_or(close_id);
    (
        TreeUpdate {
            nodes: all_nodes,
            tree: Some(TreeInfo::new(root_id)),
            tree_id: TreeId::ROOT,
            focus,
        },
        actions,
    )
}

// ============================================================================
// Medya kontrolleri paneli
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaA11yTarget {
    Close,
    Select(MediaPlayerKey),
    Return(MediaPlayerKey),
    PlayPause(MediaPlayerKey),
    Mute(MediaPlayerKey),
    Pip(MediaPlayerKey),
    SeekBar(MediaPlayerKey),
    SeekBack10(MediaPlayerKey),
    SeekForward10(MediaPlayerKey),
    VolumeBar(MediaPlayerKey),
    SpeedDown(MediaPlayerKey),
    SpeedUp(MediaPlayerKey),
}

fn media_key_hash(key: &MediaPlayerKey) -> u64 {
    let tid = key.tab_id.to_le_bytes();
    stable_a11y_hash(
        HASH_TAG_MEDIA,
        &[&tid, key.doc_id.as_bytes(), key.media_id.as_bytes()],
    )
}

pub fn build_media_a11y_tree(
    snapshot: &MediaPanelSnapshot,
    scroll_offset: f32,
    focused: Option<MediaTarget>,
    scale: f64,
) -> (TreeUpdate, HashMap<u64, MediaA11yTarget>) {
    let layout = media_controls::media_panel_layout(snapshot, scroll_offset);
    let mut used = HashSet::new();
    let mut actions = HashMap::new();
    let mut nodes = Vec::new();
    let mut root_children = Vec::new();

    let root_id = NodeId(POPUP_ROOT_ID);
    let close_id = NodeId(POPUP_CLOSE_ID);
    used.insert(root_id);
    used.insert(close_id);

    let close_rect = layout
        .rect_of(MediaTarget::Close)
        .map(rect_from_nav)
        .unwrap_or_else(|| sanitize_a11y_rect(0.0, 0.0, 24.0, 24.0));
    let close_node = make_button("Medya panelini kapat".to_string(), close_rect, true, Some("Esc"));
    actions.insert(close_id.0, MediaA11yTarget::Close);
    root_children.push(close_id);
    nodes.push((close_id, close_node));
    let mut focus_node = (focused == Some(MediaTarget::Close)).then_some(close_id);

    if let Some(ref notice) = snapshot.notice {
        let notice_id = NodeId(POPUP_NOTICE_ID);
        used.insert(notice_id);
        let mut n = Node::new(Role::Status);
        n.set_label("Medya durumu".to_string());
        let any_incognito = snapshot.rows.iter().any(|r| r.is_incognito);
        n.set_value(sanitize_a11y_announcement(notice, any_incognito, false));
        n.set_live(Live::Polite);
        n.set_bounds(sanitize_a11y_rect(
            0.0,
            f64::from(media_controls::MEDIA_HEADER_HEIGHT + 1.0),
            f64::from(layout.width),
            f64::from(media_controls::MEDIA_NOTICE_HEIGHT),
        ));
        root_children.push(notice_id);
        nodes.push((notice_id, n));
    }

    let vp = layout.viewport.unwrap_or(crate::navbar::NavRect::new(
        media_controls::MEDIA_PANEL_PAD_X,
        media_controls::MEDIA_HEADER_HEIGHT + 9.0,
        layout.width - media_controls::MEDIA_PANEL_PAD_X * 2.0,
        media_controls::MEDIA_EMPTY_HEIGHT,
    ));

    let list_id = NodeId(POPUP_LIST_ID);
    used.insert(list_id);
    let mut list_children = Vec::with_capacity(snapshot.rows.len());

    for (pos, row) in snapshot.rows.iter().enumerate() {
        let key_hash = media_key_hash(&row.key);
        let row_id = allocate_popup_dynamic_id(1, key_hash, &mut used);
        let (content_y, _) = media_controls::media_row_bounds_in_content(snapshot, pos);
        let raw_y = vp.y + content_y - layout.scroll_offset;
        let row_rect = layout
            .rect_of(MediaTarget::Select(pos))
            .map(rect_from_nav)
            .unwrap_or_else(|| zero_height_at_viewport(raw_y, vp));

        // Gizli sekme medyası: başlık, sanatçı ve alan adı genel bildirimlerden/etiketlerden çıkarılır.
        let safe_title = if row.is_incognito {
            "Gizli sekme medyası".to_string()
        } else {
            redact_a11y_secret_text(&row.title)
        };
        let safe_desc = if row.is_incognito {
            let mut parts = vec![row.state_label.clone()];
            if !snapshot.legacy_controls {
                if row.is_live {
                    parts.push("Canlı".to_string());
                } else if let Some(dur) = row.duration_ms.filter(|&d| d > 0) {
                    parts.push(media_controls::format_media_time_ms(dur));
                }
            }
            parts.join(" · ")
        } else {
            redact_a11y_secret_text(&row.subtitle)
        };

        let mut row_children = Vec::new();
        if row.show_enhanced_controls(snapshot.legacy_controls) {
            if row.can_seek_absolute() {
                if let Some(dur_ms) = row.duration_ms {
                    let seek_id = allocate_popup_dynamic_id(6, key_hash, &mut used);
                    let seek_rect = layout
                        .rect_of(MediaTarget::SeekBar(pos))
                        .map(rect_from_nav)
                        .unwrap_or_else(|| zero_height_at_viewport(raw_y, vp));
                    let cur_ms = row.position_ms.unwrap_or(0).min(dur_ms);
                    let mut slider = Node::new(Role::Slider);
                    slider.add_action(Action::Focus);
                    slider.add_action(Action::Increment);
                    slider.add_action(Action::Decrement);
                    slider.add_action(Action::SetValue);
                    slider.set_label(format!("{safe_title} — Zaman çizelgesi"));
                    slider.set_value(format!(
                        "{} / {}",
                        media_controls::format_media_time_ms(cur_ms),
                        media_controls::format_media_time_ms(dur_ms)
                    ));
                    slider.set_min_numeric_value(0.0);
                    slider.set_max_numeric_value(dur_ms as f64);
                    slider.set_numeric_value_step(media_controls::MEDIA_SEEK_STEP_MS as f64);
                    slider.set_numeric_value(cur_ms as f64);
                    slider.set_bounds(seek_rect);
                    actions.insert(seek_id.0, MediaA11yTarget::SeekBar(row.key.clone()));
                    if focused == Some(MediaTarget::SeekBar(pos)) {
                        focus_node = Some(seek_id);
                    }
                    row_children.push(seek_id);
                    nodes.push((seek_id, slider));
                }
            }
            if row.can_seek_relative() {
                let sb_id = allocate_popup_dynamic_id(7, key_hash, &mut used);
                let sb_rect = layout
                    .rect_of(MediaTarget::SeekBack10(pos))
                    .map(rect_from_nav)
                    .unwrap_or_else(|| zero_height_at_viewport(raw_y, vp));
                let sb_btn = make_button(
                    format!("{safe_title} — 10 saniye geri sar"),
                    sb_rect,
                    true,
                    None,
                );
                actions.insert(sb_id.0, MediaA11yTarget::SeekBack10(row.key.clone()));
                if focused == Some(MediaTarget::SeekBack10(pos)) {
                    focus_node = Some(sb_id);
                }
                row_children.push(sb_id);
                nodes.push((sb_id, sb_btn));

                let sf_id = allocate_popup_dynamic_id(8, key_hash, &mut used);
                let sf_rect = layout
                    .rect_of(MediaTarget::SeekForward10(pos))
                    .map(rect_from_nav)
                    .unwrap_or_else(|| zero_height_at_viewport(raw_y, vp));
                let sf_btn = make_button(
                    format!("{safe_title} — 10 saniye ileri sar"),
                    sf_rect,
                    true,
                    None,
                );
                actions.insert(sf_id.0, MediaA11yTarget::SeekForward10(row.key.clone()));
                if focused == Some(MediaTarget::SeekForward10(pos)) {
                    focus_node = Some(sf_id);
                }
                row_children.push(sf_id);
                nodes.push((sf_id, sf_btn));
            }
            let vol_id = allocate_popup_dynamic_id(9, key_hash, &mut used);
            let vol_rect = layout
                .rect_of(MediaTarget::VolumeBar(pos))
                .map(rect_from_nav)
                .unwrap_or_else(|| zero_height_at_viewport(raw_y, vp));
            let displayed_vol = if row.muted { 0 } else { row.volume_pct };
            let mut vol_slider = Node::new(Role::Slider);
            vol_slider.add_action(Action::Focus);
            vol_slider.add_action(Action::Increment);
            vol_slider.add_action(Action::Decrement);
            vol_slider.add_action(Action::SetValue);
            vol_slider.set_label(format!("{safe_title} — Ses düzeyi"));
            vol_slider.set_value(if row.muted {
                format!("%{displayed_vol} (Sessiz)")
            } else {
                format!("%{displayed_vol}")
            });
            vol_slider.set_min_numeric_value(f64::from(media_controls::MEDIA_MIN_VOLUME_PCT));
            vol_slider.set_max_numeric_value(f64::from(media_controls::MEDIA_MAX_VOLUME_PCT));
            vol_slider.set_numeric_value_step(f64::from(media_controls::MEDIA_VOLUME_STEP_PCT));
            vol_slider.set_numeric_value(f64::from(displayed_vol));
            vol_slider.set_bounds(vol_rect);
            actions.insert(vol_id.0, MediaA11yTarget::VolumeBar(row.key.clone()));
            if focused == Some(MediaTarget::VolumeBar(pos)) {
                focus_node = Some(vol_id);
            }
            row_children.push(vol_id);
            nodes.push((vol_id, vol_slider));

            if row.can_change_rate() {
                let rate_lbl = media_controls::format_media_rate_tr(row.playback_rate_bps);
                let sd_id = allocate_popup_dynamic_id(10, key_hash, &mut used);
                let sd_rect = layout
                    .rect_of(MediaTarget::SpeedDown(pos))
                    .map(rect_from_nav)
                    .unwrap_or_else(|| zero_height_at_viewport(raw_y, vp));
                let sd_enabled = row.can_speed_down();
                let sd_btn = make_button(
                    format!("{safe_title} — Hızı azalt ({rate_lbl})"),
                    sd_rect,
                    sd_enabled,
                    None,
                );
                actions.insert(sd_id.0, MediaA11yTarget::SpeedDown(row.key.clone()));
                if focused == Some(MediaTarget::SpeedDown(pos)) && sd_enabled {
                    focus_node = Some(sd_id);
                }
                row_children.push(sd_id);
                nodes.push((sd_id, sd_btn));

                let su_id = allocate_popup_dynamic_id(11, key_hash, &mut used);
                let su_rect = layout
                    .rect_of(MediaTarget::SpeedUp(pos))
                    .map(rect_from_nav)
                    .unwrap_or_else(|| zero_height_at_viewport(raw_y, vp));
                let su_enabled = row.can_speed_up();
                let su_btn = make_button(
                    format!("{safe_title} — Hızı artır ({rate_lbl})"),
                    su_rect,
                    su_enabled,
                    None,
                );
                actions.insert(su_id.0, MediaA11yTarget::SpeedUp(row.key.clone()));
                if focused == Some(MediaTarget::SpeedUp(pos)) && su_enabled {
                    focus_node = Some(su_id);
                }
                row_children.push(su_id);
                nodes.push((su_id, su_btn));
            }
        }
        let ret_id = allocate_popup_dynamic_id(2, key_hash, &mut used);
        let ret_rect = layout
            .rect_of(MediaTarget::Return(pos))
            .map(rect_from_nav)
            .unwrap_or_else(|| zero_height_at_viewport(raw_y, vp));
        let ret_btn = make_button(format!("{safe_title} — Sekmeye dön"), ret_rect, true, None);
        actions.insert(ret_id.0, MediaA11yTarget::Return(row.key.clone()));
        if focused == Some(MediaTarget::Return(pos)) {
            focus_node = Some(ret_id);
        }
        row_children.push(ret_id);
        nodes.push((ret_id, ret_btn));

        let play_id = allocate_popup_dynamic_id(3, key_hash, &mut used);
        let play_rect = layout
            .rect_of(MediaTarget::PlayPause(pos))
            .map(rect_from_nav)
            .unwrap_or_else(|| zero_height_at_viewport(raw_y, vp));
        let mut play_btn = make_button(
            format!(
                "{safe_title} — {}",
                if row.playing { "Duraklat" } else { "Oynat" }
            ),
            play_rect,
            true,
            None,
        );
        play_btn.set_toggled(Toggled::from(row.playing));
        actions.insert(play_id.0, MediaA11yTarget::PlayPause(row.key.clone()));
        if focused == Some(MediaTarget::PlayPause(pos)) {
            focus_node = Some(play_id);
        }
        row_children.push(play_id);
        nodes.push((play_id, play_btn));

        let mute_id = allocate_popup_dynamic_id(4, key_hash, &mut used);
        let mute_rect = layout
            .rect_of(MediaTarget::Mute(pos))
            .map(rect_from_nav)
            .unwrap_or_else(|| zero_height_at_viewport(raw_y, vp));
        let mut mute_btn = make_button(
            format!(
                "{safe_title} — {}",
                if row.muted { "Sesi aç" } else { "Sessize al" }
            ),
            mute_rect,
            true,
            None,
        );
        mute_btn.set_toggled(Toggled::from(row.muted));
        actions.insert(mute_id.0, MediaA11yTarget::Mute(row.key.clone()));
        if focused == Some(MediaTarget::Mute(pos)) {
            focus_node = Some(mute_id);
        }
        row_children.push(mute_id);
        nodes.push((mute_id, mute_btn));

        if row.pip_supported {
            let pip_id = allocate_popup_dynamic_id(5, key_hash, &mut used);
            let pip_rect = layout
                .rect_of(MediaTarget::Pip(pos))
                .map(rect_from_nav)
                .unwrap_or_else(|| zero_height_at_viewport(raw_y, vp));
            let mut pip_btn = make_button(
                format!(
                    "{safe_title} — {}",
                    if row.pip_active { "PiP kapat" } else { "PiP" }
                ),
                pip_rect,
                true,
                None,
            );
            pip_btn.set_toggled(Toggled::from(row.pip_active));
            actions.insert(pip_id.0, MediaA11yTarget::Pip(row.key.clone()));
            if focused == Some(MediaTarget::Pip(pos)) {
                focus_node = Some(pip_id);
            }
            row_children.push(pip_id);
            nodes.push((pip_id, pip_btn));
        }

        let mut row_node = Node::new(Role::ListItem);
        if snapshot.rows.len() > 1 {
            row_node.add_action(Action::Focus);
            row_node.add_action(Action::Click);
            row_node.set_selected(row.is_selected);
            actions.insert(row_id.0, MediaA11yTarget::Select(row.key.clone()));
        }
        row_node.set_label(safe_title);
        row_node.set_description(safe_desc);
        row_node.set_position_in_set(pos);
        row_node.set_size_of_set(snapshot.rows.len());
        row_node.set_bounds(row_rect);
        row_node.set_children(row_children);
        if snapshot.rows.len() > 1 && focused == Some(MediaTarget::Select(pos)) {
            focus_node = Some(row_id);
        }
        list_children.push(row_id);
        nodes.push((row_id, row_node));
    }

    let mut list_node = Node::new(Role::List);
    list_node.set_label(if snapshot.rows.is_empty() {
        "Şu anda oynatılan video veya ses yok".to_string()
    } else {
        format!("Medya oynatıcıları ({})", snapshot.rows.len())
    });
    list_node.set_size_of_set(snapshot.rows.len());
    list_node.set_bounds(rect_from_nav(vp));
    if layout.max_scroll > 0.5 {
        list_node.add_action(Action::ScrollUp);
        list_node.add_action(Action::ScrollDown);
    }
    list_node.set_children(list_children);
    root_children.push(list_id);
    nodes.push((list_id, list_node));

    let mut root = Node::new(Role::Dialog);
    apply_popup_root_transform(&mut root, scale);
    root.set_label("Medya kontrolleri".to_string());
    root.set_bounds(sanitize_a11y_rect(
        0.0,
        0.0,
        f64::from(layout.width),
        f64::from(layout.height),
    ));
    root.set_children(root_children);

    let mut all_nodes = Vec::with_capacity(nodes.len() + 1);
    all_nodes.push((root_id, root));
    all_nodes.extend(nodes);
    let focus = focus_node
        .filter(|fid| all_nodes.iter().any(|(id, n)| *id == *fid && !n.is_disabled()))
        .unwrap_or(close_id);
    (
        TreeUpdate {
            nodes: all_nodes,
            tree: Some(TreeInfo::new(root_id)),
            tree_id: TreeId::ROOT,
            focus,
        },
        actions,
    )
}

// ============================================================================
// Komut Paleti
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteA11yTarget {
    Input,
    Item(CommandAction),
}

fn command_action_hash(action: &CommandAction) -> u64 {
    match action {
        CommandAction::SwitchTab(id) => {
            stable_a11y_hash(HASH_TAG_PALETTE, &[&[1], &id.to_le_bytes()])
        }
        CommandAction::SwitchPreviousTab => stable_a11y_hash(HASH_TAG_PALETTE, &[&[2]]),
        CommandAction::ToggleCtrlTabMru => stable_a11y_hash(HASH_TAG_PALETTE, &[&[3]]),
        CommandAction::Navigate(url) => {
            stable_a11y_hash(HASH_TAG_PALETTE, &[&[4], url.as_bytes()])
        }
        CommandAction::NewTab => stable_a11y_hash(HASH_TAG_PALETTE, &[&[5]]),
        CommandAction::IncognitoTab => stable_a11y_hash(HASH_TAG_PALETTE, &[&[6]]),
        CommandAction::ToggleTheme => stable_a11y_hash(HASH_TAG_PALETTE, &[&[7]]),
        CommandAction::ToggleVerticalTabs => stable_a11y_hash(HASH_TAG_PALETTE, &[&[8]]),
        CommandAction::ToggleSplitView => stable_a11y_hash(HASH_TAG_PALETTE, &[&[9]]),
        CommandAction::SnapLeft => stable_a11y_hash(HASH_TAG_PALETTE, &[&[10]]),
        CommandAction::SnapRight => stable_a11y_hash(HASH_TAG_PALETTE, &[&[11]]),
        CommandAction::ToggleFullscreen => stable_a11y_hash(HASH_TAG_PALETTE, &[&[12]]),
        CommandAction::TogglePinActiveTab => stable_a11y_hash(HASH_TAG_PALETTE, &[&[13]]),
        CommandAction::GroupActiveTab => stable_a11y_hash(HASH_TAG_PALETTE, &[&[14]]),
        CommandAction::AssignGroup(gid) => {
            let bytes = gid.unwrap_or(u32::MAX).to_le_bytes();
            let flag = u8::from(gid.is_some());
            stable_a11y_hash(HASH_TAG_PALETTE, &[&[15, flag], &bytes])
        }
        CommandAction::RenameGroup(name) => {
            stable_a11y_hash(HASH_TAG_PALETTE, &[&[16], name.as_bytes()])
        }
        CommandAction::ColorGroup(color) => {
            stable_a11y_hash(HASH_TAG_PALETTE, &[&[17], color.label_tr().as_bytes()])
        }
        CommandAction::OpenSettings => stable_a11y_hash(HASH_TAG_PALETTE, &[&[18]]),
        CommandAction::OpenHistory => stable_a11y_hash(HASH_TAG_PALETTE, &[&[19]]),
        CommandAction::OpenDownloads => stable_a11y_hash(HASH_TAG_PALETTE, &[&[20]]),
        CommandAction::OpenVault => stable_a11y_hash(HASH_TAG_PALETTE, &[&[21]]),
        CommandAction::OpenBookmarks => stable_a11y_hash(HASH_TAG_PALETTE, &[&[22]]),
        CommandAction::OpenExtensions => stable_a11y_hash(HASH_TAG_PALETTE, &[&[23]]),
        CommandAction::OpenPerformance => stable_a11y_hash(HASH_TAG_PALETTE, &[&[24]]),
    }
}

pub fn build_command_palette_a11y_tree(
    query: &str,
    items: &[CommandItem],
    selected: Option<usize>,
    scroll_offset: usize,
    scale: f64,
) -> (TreeUpdate, HashMap<u64, PaletteA11yTarget>) {
    let total = items.len();
    let safe_scroll = scroll_offset.min(total.saturating_sub(command_palette::PALETTE_MAX_ITEMS));
    let visible = total
        .saturating_sub(safe_scroll)
        .min(command_palette::PALETTE_MAX_ITEMS);
    let panel_h = command_palette::palette_height(visible);

    let mut used = HashSet::new();
    let mut actions = HashMap::new();
    let root_id = NodeId(POPUP_ROOT_ID);
    let input_id = NodeId(PALETTE_INPUT_ID);
    let list_id = NodeId(PALETTE_LIST_ID);
    used.insert(root_id);
    used.insert(input_id);
    used.insert(list_id);

    let (ix, iy, iw, ih) = command_palette::palette_input_rect();
    let mut input = Node::new(Role::TextInput);
    input.add_action(Action::Focus);
    input.add_action(Action::SetValue);
    input.set_label("Komut ara veya @sekme yazın".to_string());
    input.set_value(query.to_string());
    input.set_keyboard_shortcut("Ctrl+K".to_string());
    input.set_has_popup(HasPopup::Listbox);
    input.set_expanded(!items.is_empty());
    input.set_controls(vec![list_id]);
    input.set_bounds(sanitize_a11y_rect(
        f64::from(ix),
        f64::from(iy),
        f64::from(iw),
        f64::from(ih),
    ));
    actions.insert(input_id.0, PaletteA11yTarget::Input);

    let mut nodes = Vec::new();
    let mut option_ids = Vec::with_capacity(total);
    let mut active_descendant: Option<NodeId> = None;

    let list_top = command_palette::palette_row_rect(0).1;
    let list_bottom = list_top + visible as f32 * command_palette::PALETTE_ROW_HEIGHT;

    for (abs_idx, item) in items.iter().enumerate() {
        let id = allocate_popup_dynamic_id(1, command_action_hash(&item.action), &mut used);
        let bounds = if abs_idx >= safe_scroll && abs_idx < safe_scroll + visible {
            let (rx, ry, rw, rh) = command_palette::palette_row_rect(abs_idx - safe_scroll);
            sanitize_a11y_rect(f64::from(rx), f64::from(ry), f64::from(rw), f64::from(rh))
        } else {
            let y = if abs_idx < safe_scroll {
                list_top
            } else {
                list_bottom
            };
            sanitize_a11y_rect(
                8.0,
                f64::from(y),
                f64::from(command_palette::PALETTE_WIDTH - 16.0),
                0.0,
            )
        };
        let is_incognito_tab = item.tab_meta.as_ref().is_some_and(|m| m.incognito);
        let (label, desc) = if is_incognito_tab {
            let m = item.tab_meta.as_ref().unwrap();
            (
                redact_incognito_tab_label(m.pinned, m.audible, m.muted, m.active, m.sleeping),
                String::new(),
            )
        } else {
            let safe_title = redact_a11y_secret_text(&item.title);
            let safe_sub = redact_a11y_secret_text(&item.subtitle);
            (safe_title, safe_sub)
        };
        let mut opt = Node::new(Role::ListBoxOption);
        opt.add_action(Action::Focus);
        opt.add_action(Action::Click);
        opt.set_label(label);
        if !desc.is_empty() {
            opt.set_description(desc);
        }
        if !item.shortcut.is_empty() {
            opt.set_keyboard_shortcut(item.shortcut.clone());
        }
        opt.set_selected(selected == Some(abs_idx));
        opt.set_position_in_set(abs_idx);
        opt.set_size_of_set(total);
        opt.set_bounds(bounds);
        if selected == Some(abs_idx) {
            active_descendant = Some(id);
        }
        actions.insert(id.0, PaletteA11yTarget::Item(item.action.clone()));
        option_ids.push(id);
        nodes.push((id, opt));
    }

    if let Some(ad) = active_descendant {
        input.set_active_descendant(ad);
    }

    let mut list = Node::new(Role::ListBox);
    list.set_label("Komut sonuçları".to_string());
    list.set_size_of_set(total);
    list.set_bounds(sanitize_a11y_rect(
        0.0,
        f64::from(list_top),
        f64::from(command_palette::PALETTE_WIDTH),
        f64::from((list_bottom - list_top).max(0.0)),
    ));
    if let Some(ad) = active_descendant {
        list.set_active_descendant(ad);
    }
    if total > command_palette::PALETTE_MAX_ITEMS {
        list.add_action(Action::ScrollUp);
        list.add_action(Action::ScrollDown);
    }
    list.set_children(option_ids);

    let mut root = Node::new(Role::Dialog);
    apply_popup_root_transform(&mut root, scale);
    root.set_label("Komut Paleti".to_string());
    root.set_bounds(sanitize_a11y_rect(
        0.0,
        0.0,
        f64::from(command_palette::PALETTE_WIDTH),
        f64::from(panel_h),
    ));
    let mut children = vec![input_id, list_id];
    if items.is_empty() {
        let id = NodeId(PALETTE_STATUS_ID);
        let (title, hint) = command_palette::palette_empty_message(query);
        let mut status = Node::new(Role::Status);
        status.set_label(format!("{title}. {hint}"));
        status.set_live(Live::Polite);
        let (x, y, w, h) = command_palette::palette_row_rect(0);
        status.set_bounds(sanitize_a11y_rect(x.into(), y.into(), w.into(), h.into()));
        children.push(id);
        nodes.push((id, status));
    }
    root.set_children(children);

    let mut all_nodes = Vec::with_capacity(nodes.len() + 3);
    all_nodes.push((root_id, root));
    all_nodes.push((input_id, input));
    all_nodes.push((list_id, list));
    all_nodes.extend(nodes);
    (
        TreeUpdate {
            nodes: all_nodes,
            tree: Some(TreeInfo::new(root_id)),
            tree_id: TreeId::ROOT,
            focus: input_id,
        },
        actions,
    )
}

// ============================================================================
// Ana menü (Chrome menu)
// ============================================================================

pub fn build_chrome_menu_a11y_tree(
    state: &MenuPopupState,
    focused: Option<MenuAction>,
    scale: f64,
) -> (TreeUpdate, HashMap<u64, MenuAction>) {
    let rects = chrome_menu::popup_hit_rects();
    let mut actions = HashMap::with_capacity(rects.len());
    let mut child_ids = Vec::with_capacity(rects.len());
    let mut nodes = Vec::with_capacity(rects.len() + 1);
    let root_id = NodeId(POPUP_ROOT_ID);
    let mut focus_node: Option<NodeId> = None;

    for r in rects {
        let id = NodeId(MENU_ITEM_ID_BASE + chrome_menu::menu_action_index(r.action));
        let (label, shortcut, toggle) = chrome_menu::menu_action_meta(r.action, state);
        let role = if toggle.is_some() {
            Role::MenuItemCheckBox
        } else if matches!(
            r.action,
            MenuAction::ZoomOut | MenuAction::ZoomReset | MenuAction::ZoomIn | MenuAction::Fullscreen
        ) {
            Role::Button
        } else {
            Role::MenuItem
        };
        let mut node = Node::new(role);
        node.add_action(Action::Focus);
        node.add_action(Action::Click);
        node.set_label(redact_a11y_secret_text(&label));
        if !shortcut.is_empty() {
            // AccessKit Windows does not currently expose AcceleratorKey.
            #[cfg(target_os = "windows")]
            node.set_label(format!("{} · {shortcut}", redact_a11y_secret_text(&label)));
            node.set_keyboard_shortcut(shortcut);
        }
        if let Some(enabled) = toggle {
            node.set_toggled(Toggled::from(enabled));
        }
        node.set_bounds(sanitize_a11y_rect(
            f64::from(r.x),
            f64::from(r.y),
            f64::from(r.w),
            f64::from(r.h),
        ));
        if focused == Some(r.action) {
            focus_node = Some(id);
        }
        actions.insert(id.0, r.action);
        child_ids.push(id);
        nodes.push((id, node));
    }

    let mut root = Node::new(Role::Menu);
    apply_popup_root_transform(&mut root, scale);
    root.set_label("Ana menü".to_string());
    root.set_bounds(sanitize_a11y_rect(
        0.0,
        0.0,
        f64::from(chrome_menu::POPUP_MENU_WIDTH),
        f64::from(chrome_menu::POPUP_MENU_HEIGHT),
    ));
    let first_actionable = child_ids.first().copied();
    root.set_children(child_ids);

    let mut all_nodes = Vec::with_capacity(nodes.len() + 1);
    all_nodes.push((root_id, root));
    all_nodes.extend(nodes);
    let focus = focus_node.or(first_actionable).unwrap_or(root_id);
    (
        TreeUpdate {
            nodes: all_nodes,
            tree: Some(TreeInfo::new(root_id)),
            tree_id: TreeId::ROOT,
            focus,
        },
        actions,
    )
}

// ============================================================================
// Yer imleri taşma menüsü (Bookmarks Overflow)
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverflowA11yTarget {
    Bookmark { url: String, title: String, id: u64 },
    ManageAll,
}

fn overflow_bookmark_hash(bm: &Bookmark) -> u64 {
    if bm.id != 0 {
        stable_a11y_hash(HASH_TAG_OVERFLOW, &[&[1], &bm.id.to_le_bytes()])
    } else {
        stable_a11y_hash(
            HASH_TAG_OVERFLOW,
            &[&[2], bm.url.as_bytes(), bm.title.as_bytes(), bm.folder.as_bytes()],
        )
    }
}

pub fn build_bookmarks_overflow_a11y_tree(
    items: &[Bookmark],
    scroll: usize,
    selected: Option<usize>,
    max_visible_rows: usize,
    scale: f64,
) -> (TreeUpdate, HashMap<u64, OverflowA11yTarget>) {
    let safe_items: Vec<&Bookmark> = items
        .iter()
        .filter(|b| chrome_menu::is_safe_bookmark_url(&b.url))
        .collect();
    let total = safe_items.len();
    let visible = chrome_menu::overflow_menu_visible_rows(total, max_visible_rows);
    let max_scroll = total.saturating_sub(visible);
    let safe_scroll = scroll.min(max_scroll);
    let menu_h = chrome_menu::overflow_menu_height(total, max_visible_rows);

    let mut used = HashSet::new();
    let mut actions = HashMap::new();
    let mut child_ids = Vec::with_capacity(total + 1);
    let mut nodes = Vec::with_capacity(total + 2);
    let root_id = NodeId(POPUP_ROOT_ID);
    let manage_id = NodeId(OV_MANAGE_ALL_ID);
    used.insert(root_id);
    used.insert(manage_id);

    let mut focus_node: Option<NodeId> = None;
    let list_top = chrome_menu::OVERFLOW_HEADER_H;
    let list_bottom = list_top + visible.max(1) as f32 * chrome_menu::OVERFLOW_ROW_H;

    for (idx, bm) in safe_items.into_iter().enumerate() {
        let id = allocate_popup_dynamic_id(1, overflow_bookmark_hash(bm), &mut used);
        let bounds = match chrome_menu::overflow_item_rect(idx, total, safe_scroll, max_visible_rows)
        {
            Some((rx, ry, rw, rh)) => {
                sanitize_a11y_rect(f64::from(rx), f64::from(ry), f64::from(rw), f64::from(rh))
            }
            None => {
                let y = if idx < safe_scroll {
                    list_top
                } else {
                    list_bottom
                };
                sanitize_a11y_rect(
                    6.0,
                    f64::from(y),
                    f64::from(chrome_menu::OVERFLOW_MENU_WIDTH - 12.0),
                    0.0,
                )
            }
        };
        let label = if bm.title.trim().is_empty() {
            bm.url.trim()
        } else {
            bm.title.trim()
        };
        let mut node = Node::new(Role::MenuItem);
        node.add_action(Action::Focus);
        node.add_action(Action::Click);
        node.set_label(redact_a11y_secret_text(label));
        if !bm.folder.trim().is_empty() {
            node.set_description(format!("Klasör: {}", bm.folder.trim()));
        }
        node.set_position_in_set(idx);
        node.set_size_of_set(total + 1);
        node.set_bounds(bounds);
        if selected == Some(idx) {
            focus_node = Some(id);
        }
        actions.insert(
            id.0,
            OverflowA11yTarget::Bookmark {
                url: bm.url.clone(),
                title: bm.title.clone(),
                id: bm.id,
            },
        );
        child_ids.push(id);
        nodes.push((id, node));
    }

    let (mx, my, mw, mh) = chrome_menu::overflow_manage_all_rect(total, max_visible_rows);
    let mut manage = Node::new(Role::MenuItem);
    manage.add_action(Action::Focus);
    manage.add_action(Action::Click);
    manage.set_label("Tüm yer imlerini yönet...".to_string());
    manage.set_position_in_set(total);
    manage.set_size_of_set(total + 1);
    manage.set_bounds(sanitize_a11y_rect(
        f64::from(mx),
        f64::from(my),
        f64::from(mw),
        f64::from(mh),
    ));
    if selected == Some(total) {
        focus_node = Some(manage_id);
    }
    actions.insert(manage_id.0, OverflowA11yTarget::ManageAll);
    child_ids.push(manage_id);
    nodes.push((manage_id, manage));

    let mut root = Node::new(Role::Menu);
    apply_popup_root_transform(&mut root, scale);
    root.set_label("Diğer yer imleri".to_string());
    root.set_size_of_set(total + 1);
    if max_scroll > 0 {
        root.add_action(Action::ScrollUp);
        root.add_action(Action::ScrollDown);
    }
    root.set_bounds(sanitize_a11y_rect(
        0.0,
        0.0,
        f64::from(chrome_menu::OVERFLOW_MENU_WIDTH),
        f64::from(menu_h),
    ));
    let first_actionable = child_ids.first().copied();
    root.set_children(child_ids);

    let mut all_nodes = Vec::with_capacity(nodes.len() + 1);
    all_nodes.push((root_id, root));
    all_nodes.extend(nodes);
    let focus = focus_node.or(first_actionable).unwrap_or(root_id);
    (
        TreeUpdate {
            nodes: all_nodes,
            tree: Some(TreeInfo::new(root_id)),
            tree_id: TreeId::ROOT,
            focus,
        },
        actions,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::a11y::{A11yTabScrollControls, ChromeA11ySnapshot};
    use crate::browser::DownloadState;
    use crate::media_controls::{MediaKind, MediaRowSnapshot};
    use crate::quick_panels::QuickDownloadRow;
    use crate::tab_groups::TabGroupColor;
    use std::path::PathBuf;

    fn assert_tree_invariants(tree: &TreeUpdate, expected_scale: f64) {
        let mut ids = HashSet::new();
        for (id, node) in &tree.nodes {
            assert!(ids.insert(*id), "Duplicate NodeId: {:?}", id);
            if let Some(rect) = node.bounds() {
                assert!(rect.x0.is_finite() && rect.y0.is_finite());
                assert!(rect.x1.is_finite() && rect.y1.is_finite());
                assert!(rect.x1 >= rect.x0 && rect.y1 >= rect.y0);
            }
        }
        assert!(ids.contains(&tree.focus), "Dangling focus: {:?}", tree.focus);
        let root_id = tree.tree.as_ref().expect("root info").root;
        assert!(ids.contains(&root_id), "Missing root node");
        for (_, node) in &tree.nodes {
            for child in node.children() {
                assert!(ids.contains(child), "Dangling child: {:?}", child);
            }
        }
        let root = &tree.nodes.iter().find(|(id, _)| *id == root_id).unwrap().1;
        if expected_scale != 1.0 {
            assert_eq!(root.transform(), Some(&Affine::scale(expected_scale)));
        }
    }

    fn base_chrome_state() -> ChromeA11yState {
        ChromeA11yState {
            snapshot: ChromeA11ySnapshot {
                scale: 1.0,
                menu_focused: false,
                window_title: "OxiBrowser".to_string(),
                url_value: "https://example.com".to_string(),
                url_focused: false,
                url_bounds: (194.0, 47.0, 600.0, 32.0),
                tabs: Vec::new(),
                back_bounds: (12.0, 48.0, 30.0, 30.0),
                forward_bounds: (48.0, 48.0, 30.0, 30.0),
                reload_bounds: (84.0, 48.0, 30.0, 30.0),
                home_bounds: (120.0, 48.0, 30.0, 30.0),
                new_tab_bounds: (460.0, 8.0, 28.0, 28.0),
                menu_bounds: (1158.0, 48.0, 30.0, 30.0),
                tablist_bounds: (0.0, 0.0, 1062.0, 40.0),
            },
            tab_scroll: A11yTabScrollControls::default(),
            toolbar_controls: Vec::new(),
            focused_node_id: None,
        }
    }

    fn sample_download_row(
        source_idx: usize,
        url: &str,
        name: &str,
        can_cancel: bool,
        can_reveal: bool,
    ) -> QuickDownloadRow {
        QuickDownloadRow {
            source_idx,
            identity: DownloadIdentity {
                url: url.to_string(),
                path: Some(PathBuf::from(format!("C:/Downloads/{name}"))),
                state: if can_cancel {
                    DownloadState::InProgress
                } else {
                    DownloadState::Completed
                },
                started_at: 100 + source_idx as u64,
            },
            display_name: name.to_string(),
            subtitle: "example.com".to_string(),
            status_label: if can_cancel { "%42" } else { "Tamamlandı" }.to_string(),
            file_exists: can_reveal,
            progress: None,
            live_speed_bps: None,
            live_eta_secs: None,
            can_cancel,
            cancel_op_id: can_cancel.then_some(77 + source_idx as u64),
            can_reveal,
            can_remove: !can_cancel,
            is_duplicate_name: false,
        }
    }

    #[test]
    fn downloads_tree_has_order_independent_ids_scroll_and_incognito_notice() {
        let row_a = sample_download_row(1, "https://a.example/dosya.zip", "dosya-çğı.zip", true, false);
        let row_b = sample_download_row(2, "https://b.example/rapor.pdf", "rapor-şöü.pdf", false, true);
        let snap1 = QuickDownloadsSnapshot {
            rows: vec![row_a.clone(), row_b.clone()],
            total_count: 2,
            active_count: 1,
            completed_count: 1,
            failed_count: 0,
            hidden_count: 0,
            incognito: true,
            notice: Some("İndirme başlatıldı: gizli-dosya.pdf".to_string()),
        };
        let snap2 = QuickDownloadsSnapshot {
            rows: vec![row_b.clone(), row_a.clone()],
            ..snap1.clone()
        };

        let (tree1, map1) = build_downloads_a11y_tree(&snap1, 0.0, Some(QuickPanelTarget::DownloadCancel(0)), 1.25);
        let (tree2, map2) = build_downloads_a11y_tree(&snap2, 0.0, Some(QuickPanelTarget::DownloadCancel(1)), 1.25);
        assert_tree_invariants(&tree1, 1.25);
        assert_tree_invariants(&tree2, 1.25);

        let cancel_id_1 = *map1
            .iter()
            .find(|(_, v)| **v == DownloadsA11yTarget::Cancel(row_a.identity.clone()))
            .unwrap()
            .0;
        let cancel_id_2 = *map2
            .iter()
            .find(|(_, v)| **v == DownloadsA11yTarget::Cancel(row_a.identity.clone()))
            .unwrap()
            .0;
        assert_eq!(cancel_id_1, cancel_id_2, "Download Cancel NodeId must not depend on row index");
        assert_eq!(tree1.focus, NodeId(cancel_id_1));
        assert_eq!(tree2.focus, NodeId(cancel_id_2));

        let notice = &tree1.nodes.iter().find(|(id, _)| id.0 == POPUP_NOTICE_ID).unwrap().1;
        assert_eq!(notice.live(), Some(Live::Polite));
        assert!(!notice.value().unwrap_or("").contains("gizli-dosya.pdf"));
    }

    #[test]
    fn settings_tree_exposes_radio_group_switch_and_custom_dir_reset() {
        let snap = QuickSettingsSnapshot {
            theme_mode: ThemeMode::Dark,
            vertical_tabs: true,
            download_dir: "C:/Özel/İndirmeler".to_string(),
            download_dir_is_custom: true,
            notice: Some("Klasör güncellendi".to_string()),
        };
        let (tree, map) = build_settings_a11y_tree(&snap, Some(QuickPanelTarget::ToggleVerticalTabs), 1.5);
        assert_tree_invariants(&tree, 1.5);
        assert_eq!(tree.focus, NodeId(SET_VERTICAL_TABS_ID));
        assert_eq!(map.get(&SET_RESET_DIR_ID), Some(&QuickPanelTarget::ResetDownloadDir));

        let dark = &tree.nodes.iter().find(|(id, _)| id.0 == SET_THEME_DARK_ID).unwrap().1;
        assert_eq!(dark.role(), Role::RadioButton);
        assert_eq!(dark.toggled(), Some(Toggled::True));
        assert_eq!(dark.is_selected(), Some(true));

        let vtab = &tree.nodes.iter().find(|(id, _)| id.0 == SET_VERTICAL_TABS_ID).unwrap().1;
        assert_eq!(vtab.role(), Role::Switch);
        assert_eq!(vtab.toggled(), Some(Toggled::True));

        let full = &tree.nodes.iter().find(|(id, _)| id.0 == SET_OPEN_FULL_ID).unwrap().1;
        assert_eq!(full.keyboard_shortcut(), Some("Ctrl+,"));
    }

    #[test]
    fn media_tree_redacts_incognito_and_keeps_order_independent_ids() {
        let r1 = MediaRowSnapshot {
            key: MediaPlayerKey {
                tab_id: 1,
                doc_id: "doc_1".to_string(),
                media_id: "vid_1".to_string(),
            },
            kind: MediaKind::Video,
            title: "Gizli Video Başlığı".to_string(),
            artist: "Gizli Sanatçı".to_string(),
            subtitle: "secret.example · Gizli Sanatçı · Video oynuyor · 02:00".to_string(),
            tab_title: "Gizli Sekme".to_string(),
            state_label: "Video oynuyor".to_string(),
            playing: true,
            muted: false,
            tab_muted: false,
            pip_active: false,
            pip_supported: true,
            is_active_tab: true,
            is_incognito: true,
            is_selected: true,
            duration_ms: Some(120_000),
            position_ms: Some(30_000),
            is_live: false,
            volume_pct: 80,
            playback_rate_bps: 100,
            seekable_ranges: vec![media_controls::SeekableRangeMs {
                start_ms: 0,
                end_ms: 120_000,
            }],
        };
        let r2 = MediaRowSnapshot {
            key: MediaPlayerKey {
                tab_id: 2,
                doc_id: "doc_2".to_string(),
                media_id: "aud_1".to_string(),
            },
            kind: MediaKind::Audio,
            title: "Türkçe Müzik".to_string(),
            artist: "Anadolu Grup".to_string(),
            subtitle: "music.example · Anadolu Grup · Duraklatıldı · Canlı".to_string(),
            tab_title: "Müzik".to_string(),
            state_label: "Duraklatıldı".to_string(),
            playing: false,
            muted: true,
            tab_muted: false,
            pip_active: false,
            pip_supported: false,
            is_active_tab: false,
            is_incognito: false,
            is_selected: false,
            duration_ms: None,
            position_ms: None,
            is_live: true,
            volume_pct: 60,
            playback_rate_bps: 100,
            seekable_ranges: Vec::new(),
        };
        let s1 = MediaPanelSnapshot {
            rows: vec![r1.clone(), r2.clone()],
            tab_count: 2,
            playing_count: 1,
            pip_count: 0,
            notice: None,
            legacy_controls: false,
        };
        let s2 = MediaPanelSnapshot {
            rows: vec![r2.clone(), r1.clone()],
            ..s1.clone()
        };
        let (t1, m1) = build_media_a11y_tree(&s1, 0.0, Some(MediaTarget::PlayPause(0)), 1.0);
        let (t2, m2) = build_media_a11y_tree(&s2, 0.0, Some(MediaTarget::PlayPause(1)), 1.0);
        assert_tree_invariants(&t1, 1.0);
        assert_tree_invariants(&t2, 1.0);

        for (_, node) in &t1.nodes {
            assert!(!node.label().unwrap_or("").contains("Gizli Video Başlığı"));
            assert!(!node.label().unwrap_or("").contains("Gizli Sanatçı"));
            assert!(!node.description().unwrap_or("").contains("secret.example"));
            assert!(!node.description().unwrap_or("").contains("Gizli Sanatçı"));
        }
        assert!(m1.values().any(|v| *v == MediaA11yTarget::SeekBar(r1.key.clone())));
        assert!(m1.values().any(|v| *v == MediaA11yTarget::VolumeBar(r1.key.clone())));
        assert!(m1.values().any(|v| *v == MediaA11yTarget::SpeedDown(r1.key.clone())));
        assert!(m1.values().any(|v| *v == MediaA11yTarget::SpeedUp(r1.key.clone())));

        let mut legacy = s1.clone();
        legacy.legacy_controls = true;
        let (t_legacy, m_legacy) = build_media_a11y_tree(&legacy, 0.0, Some(MediaTarget::PlayPause(0)), 1.0);
        assert_tree_invariants(&t_legacy, 1.0);
        assert!(!m_legacy.values().any(|v| matches!(
            v,
            MediaA11yTarget::SeekBar(_)
                | MediaA11yTarget::SeekBack10(_)
                | MediaA11yTarget::SeekForward10(_)
                | MediaA11yTarget::VolumeBar(_)
                | MediaA11yTarget::SpeedDown(_)
                | MediaA11yTarget::SpeedUp(_)
        )));

        let mut live_sel = s1.clone();
        live_sel.rows[0].is_selected = false;
        live_sel.rows[1].is_selected = true;
        let (t_live, m_live) = build_media_a11y_tree(&live_sel, 0.0, Some(MediaTarget::VolumeBar(1)), 1.0);
        assert_tree_invariants(&t_live, 1.0);
        assert!(!m_live.values().any(|v| matches!(
            v,
            MediaA11yTarget::SeekBar(_)
                | MediaA11yTarget::SeekBack10(_)
                | MediaA11yTarget::SeekForward10(_)
                | MediaA11yTarget::SpeedDown(_)
                | MediaA11yTarget::SpeedUp(_)
        )));
        assert!(m_live.values().any(|v| *v == MediaA11yTarget::VolumeBar(r2.key.clone())));
        // Finding 5: SeekBack10 / SeekForward10 must not advertise Left/Right shortcuts.
        for (id, target) in &m1 {
            if matches!(
                target,
                MediaA11yTarget::SeekBack10(_) | MediaA11yTarget::SeekForward10(_)
            ) {
                let node = &t1.nodes.iter().find(|(nid, _)| nid.0 == *id).unwrap().1;
                assert_eq!(node.keyboard_shortcut(), None);
            }
        }
        // Finding 4: single-row Select(0) is not focusable; focus falls back to close_id.
        let single = MediaPanelSnapshot {
            rows: vec![r1.clone()],
            tab_count: 1,
            playing_count: 1,
            pip_count: 0,
            notice: None,
            legacy_controls: false,
        };
        let (t_single, _) = build_media_a11y_tree(&single, 0.0, Some(MediaTarget::Select(0)), 1.0);
        assert_tree_invariants(&t_single, 1.0);
        assert_eq!(t_single.focus, NodeId(POPUP_CLOSE_ID));
        let play_1 = *m1
            .iter()
            .find(|(_, v)| **v == MediaA11yTarget::PlayPause(r1.key.clone()))
            .unwrap()
            .0;
        let play_2 = *m2
            .iter()
            .find(|(_, v)| **v == MediaA11yTarget::PlayPause(r1.key.clone()))
            .unwrap()
            .0;
        assert_eq!(play_1, play_2);
        assert_eq!(t1.focus, NodeId(play_1));
    }

    #[test]
    fn palette_accessibility_keeps_the_unabridged_query() {
        let query = format!("@sekme {}son", "İ".repeat(225));
        let (tree, _) = build_command_palette_a11y_tree(&query, &[], None, 0, 1.5);
        let input = &tree.nodes.iter().find(|(key, _)| key.0 == PALETTE_INPUT_ID).unwrap().1;
        assert_eq!(input.value(), Some(query.as_str()));
        assert_eq!(tree.focus, NodeId(PALETTE_INPUT_ID));
    }

    #[test]
    fn command_palette_empty_status_keeps_focus_and_has_no_action() {
        let (tree, actions) = build_command_palette_a11y_tree("@sekme xyz", &[], None, 0, 1.5);
        let id = NodeId(PALETTE_STATUS_ID);
        let status = &tree.nodes.iter().find(|(key, _)| *key == id).unwrap().1;
        assert_eq!(status.role(), Role::Status);
        assert_eq!(status.live(), Some(Live::Polite));
        assert!(status.label().unwrap().starts_with("Eşleşen sekme yok"));
        assert_eq!(tree.focus, NodeId(PALETTE_INPUT_ID));
        assert!(!actions.contains_key(&id.0));
    }

    #[test]
    fn command_palette_tree_tracks_active_descendant_privacy_and_stable_ids() {
        let secret_tab = CommandItem {
            title: "Gizli Banka".to_string(),
            subtitle: "banka.example".to_string(),
            shortcut: String::new(),
            badge: "Etkin".to_string(),
            action: CommandAction::SwitchTab(11),
            score: 100,
            tab_meta: Some(command_palette::TabResultMeta {
                window_id: Some(1),
                domain: "banka.example".to_string(),
                group_title: None,
                group_color: Some(TabGroupColor::Blue),
                pinned: false,
                audible: false,
                muted: false,
                active: true,
                sleeping: false,
                incognito: true,
                mru_rank: Some(0),
            }),
        };
        let settings_cmd = CommandItem {
            title: "Ayarlar".to_string(),
            subtitle: "Tarayıcı ayarlarını aç".to_string(),
            shortcut: "Ctrl+,".to_string(),
            badge: "Sayfa".to_string(),
            action: CommandAction::OpenSettings,
            score: 80,
            tab_meta: None,
        };
        let (t1, m1) = build_command_palette_a11y_tree(
            "ay",
            &[secret_tab.clone(), settings_cmd.clone()],
            Some(1),
            0,
            1.0,
        );
        let (t2, m2) = build_command_palette_a11y_tree(
            "ay",
            &[settings_cmd.clone(), secret_tab.clone()],
            Some(0),
            0,
            1.0,
        );
        assert_tree_invariants(&t1, 1.0);
        assert_tree_invariants(&t2, 1.0);
        assert_eq!(t1.focus, NodeId(PALETTE_INPUT_ID));
        for (_, node) in &t1.nodes {
            assert!(!node.label().unwrap_or("").contains("Gizli Banka"));
            assert!(!node.description().unwrap_or("").contains("banka.example"));
        }
        let s1 = *m1
            .iter()
            .find(|(_, v)| **v == PaletteA11yTarget::Item(CommandAction::OpenSettings))
            .unwrap()
            .0;
        let s2 = *m2
            .iter()
            .find(|(_, v)| **v == PaletteA11yTarget::Item(CommandAction::OpenSettings))
            .unwrap()
            .0;
        assert_eq!(s1, s2);
        let input = &t1.nodes.iter().find(|(id, _)| id.0 == PALETTE_INPUT_ID).unwrap().1;
        assert_eq!(input.active_descendant(), Some(NodeId(s1)));
        assert_eq!(input.has_popup(), Some(HasPopup::Listbox));
    }

    #[test]
    fn chrome_menu_and_bookmarks_overflow_trees_are_unique_and_actionable() {
        let menu_state = MenuPopupState {
            user_display_name: "Kutay".to_string(),
            user_avatar_color: 0x4285F4,
            user_signed_in: true,
            zoom_percent: 125,
            bookmarks_bar_open: true,
            theme_mode: ThemeMode::Light,
            vertical_tabs: false,
            split_view_active: true,
            active_tab_pinned: true,
            active_download_count: 2,
            overflow_quick_actions: Vec::new(),
            hovered: Some(MenuAction::BookmarksBarToggle),
        };
        let (menu_tree, menu_map) =
            build_chrome_menu_a11y_tree(&menu_state, Some(MenuAction::BookmarksBarToggle), 1.0);
        assert_tree_invariants(&menu_tree, 1.0);
        assert_eq!(menu_map.len(), 29);
        assert_eq!(
            menu_tree.focus,
            NodeId(MENU_ITEM_ID_BASE + chrome_menu::menu_action_index(MenuAction::BookmarksBarToggle))
        );
        let bm_toggle = &menu_tree.nodes.iter().find(|(id, _)| *id == menu_tree.focus).unwrap().1;
        assert_eq!(bm_toggle.role(), Role::MenuItemCheckBox);
        assert_eq!(bm_toggle.toggled(), Some(Toggled::True));

        let bms = vec![
            Bookmark {
                id: 10,
                title: "Güvenli".to_string(),
                url: "https://example.com".to_string(),
                folder: "İş".to_string(),
                created_at: 1,
            },
            Bookmark {
                id: 11,
                title: "Tehlikeli".to_string(),
                url: "javascript:alert(1)".to_string(),
                folder: String::new(),
                created_at: 2,
            },
        ];
        let (ov_tree, ov_map) = build_bookmarks_overflow_a11y_tree(&bms, 0, Some(0), 20, 1.25);
        assert_tree_invariants(&ov_tree, 1.25);
        assert_eq!(ov_map.len(), 2); // 1 safe bookmark + ManageAll
        assert!(ov_map.values().any(|v| *v == OverflowA11yTarget::ManageAll));
    }

    #[test]
    fn main_window_extras_expose_find_bookmarks_omnibox_and_redacted_autofill() {
        let extras = ChromeA11yExtras {
            find_bar: FindBarA11yState {
                open: true,
                query: "türkçe".to_string(),
                status_label: "2 / 5".to_string(),
                total_matches: Some(5),
                focused_hit: Some(FindBarHit::Next),
                bar_bounds: (0.0, 81.0, 1200.0, 40.0),
                input_bounds: (12.0, 87.0, 320.0, 28.0),
                prev_bounds: (1080.0, 88.0, 26.0, 26.0),
                next_bounds: (1110.0, 88.0, 26.0, 26.0),
                close_bounds: (1140.0, 88.0, 26.0, 26.0),
            },
            bookmarks_bar: BookmarksBarA11yState {
                open: true,
                bar_bounds: (0.0, 81.0, 1200.0, 30.0),
                chips: vec![
                    BookmarksBarChip {
                        label: "OxiVault".to_string(),
                        url: "about:vault".to_string(),
                        x: 12.0,
                        y: 85.0,
                        w: 78.0,
                        h: 22.0,
                        is_overflow: false,
                    },
                    BookmarksBarChip {
                        label: "Diğer yer imleri ▾".to_string(),
                        url: BOOKMARKS_OVERFLOW_SENTINEL.to_string(),
                        x: 96.0,
                        y: 85.0,
                        w: 132.0,
                        h: 22.0,
                        is_overflow: true,
                    },
                ],
                focused_url: None,
            },
            omnibox: OmniboxA11yState {
                open: true,
                list_bounds: (194.0, 80.0, 600.0, 32.0),
                selected: Some(0),
                incognito: false,
                items: vec![OmniboxA11yItem {
                    kind: SuggestionKind::Bookmark,
                    title: "Rust".to_string(),
                    url: "https://rust-lang.org".to_string(),
                    bounds: (194.0, 82.0, 600.0, 28.0),
                }],
            },
            autofill_banner: Some(AutofillBannerA11yState {
                origin: "https://bank.example".to_string(),
                credential_count: Some(2),
                is_unlock_prompt: false,
                incognito: false,
                focused_btn: None,
                bar_bounds: (0.0, 121.0, 1200.0, 38.0),
                primary_bounds: (1020.0, 127.0, 92.0, 26.0),
                dismiss_bounds: (1120.0, 127.0, 72.0, 26.0),
            }),
        };
        let (tree, map) = build_chrome_a11y_with_map(&base_chrome_state(), &extras);
        assert_tree_invariants(&tree, 1.0);
        assert_eq!(tree.focus, NodeId(FIND_NEXT_ID));
        assert!(map.find_bar_open && map.autofill_open);
        assert_eq!(
            map.bookmark_chips.get(&BOOKMARK_OVERFLOW_ID),
            Some(&MainBookmarkAction::Overflow)
        );
        let url_bar = &tree.nodes.iter().find(|(id, _)| id.0 == URL_BAR_ID).unwrap().1;
        assert_eq!(url_bar.has_popup(), Some(HasPopup::Listbox));
        assert!(url_bar.active_descendant().is_some());
        let ov_btn = &tree.nodes.iter().find(|(id, _)| id.0 == BOOKMARK_OVERFLOW_ID).unwrap().1;
        assert_eq!(ov_btn.has_popup(), Some(HasPopup::Menu));
        let status = &tree.nodes.iter().find(|(id, _)| id.0 == FIND_STATUS_ID).unwrap().1;
        assert_eq!(status.live(), Some(Live::Polite));
        assert_eq!(status.value(), Some("2 / 5"));
    }

    #[test]
    fn surface_policy_stale_action_guard_privacy_and_double_publish_dedup() {
        assert!(!A11ySurfaceKind::OmniboxOverlay.allows_own_adapter());
        assert!(A11ySurfaceKind::DownloadsPanel.allows_own_adapter());
        assert!(A11ySurfaceKind::ChromeMenu.is_focusable_popup());
        assert!(validate_popup_action_request(
            TreeId::ROOT,
            A11ySurfaceKind::DownloadsPanel,
            Some(A11ySurfaceKind::DownloadsPanel),
            5,
            Some(5),
        ));
        assert!(!validate_popup_action_request(
            TreeId::ROOT,
            A11ySurfaceKind::DownloadsPanel,
            Some(A11ySurfaceKind::SettingsPanel),
            5,
            Some(5),
        ));
        assert!(!validate_popup_action_request(
            TreeId::ROOT,
            A11ySurfaceKind::DownloadsPanel,
            None,
            5,
            None,
        ));
        assert!(!validate_popup_action_request(
            TreeId::ROOT,
            A11ySurfaceKind::DownloadsPanel,
            Some(A11ySurfaceKind::DownloadsPanel),
            4,
            Some(5),
        ));

        assert_eq!(sanitize_a11y_announcement("sifre=123456", false, false), "Gizli bilgi korundu");
        assert_eq!(sanitize_a11y_announcement("supersecret", false, true), "Parola alanı");
        assert_eq!(sanitize_a11y_announcement("https://private.example", true, false), "Gizli sekme bildirimi");
        assert_eq!(resolve_restore_focus(true, true), RestoreFocusOutcome::Origin);
        assert_eq!(resolve_restore_focus(false, true), RestoreFocusOutcome::MenuFallback);
        assert_eq!(resolve_restore_focus(false, false), RestoreFocusOutcome::WebViewFallback);

        let tree = build_chrome_a11y_tree_with_extras(&base_chrome_state(), &ChromeA11yExtras::default());
        assert!(should_publish_tree_update(None, &tree));
        assert!(!should_publish_tree_update(Some(&tree), &tree));
    }

    #[test]
    fn regression_secret_userinfo_incognito_autofill_menu_fallback_and_overflow_scroll() {
        // Finding 6: URL userinfo and pwd/api_key/apikey/auth markers redacted.
        assert_eq!(
            redact_a11y_secret_text("https://user:s3cr3t@example.com/path"),
            "https://***@example.com/path"
        );
        for sample in [
            "pwd=abc",
            "api_key=xyz",
            "apikey:123",
            "auth=bearer_val",
        ] {
            assert_eq!(redact_a11y_secret_text(sample), "Gizli bilgi korundu");
        }

        // Finding 5 & 6: incognito autofill hides origin/count and focuses primary/dismiss.
        let extras = ChromeA11yExtras {
            autofill_banner: Some(AutofillBannerA11yState {
                origin: "https://private-bank.example".to_string(),
                credential_count: Some(3),
                is_unlock_prompt: false,
                incognito: true,
                focused_btn: Some(AutofillBannerA11yHit::Dismiss),
                bar_bounds: (0.0, 121.0, 1200.0, 38.0),
                primary_bounds: (1020.0, 127.0, 92.0, 26.0),
                dismiss_bounds: (1120.0, 127.0, 72.0, 26.0),
            }),
            ..ChromeA11yExtras::default()
        };
        let tree = build_chrome_a11y_tree_with_extras(&base_chrome_state(), &extras);
        assert_tree_invariants(&tree, 1.0);
        assert_eq!(tree.focus, NodeId(AUTOFILL_DISMISS_ID));
        let banner = &tree
            .nodes
            .iter()
            .find(|(id, _)| id.0 == AUTOFILL_BANNER_ID)
            .unwrap()
            .1;
        assert!(!banner.label().unwrap_or("").contains("private-bank.example"));
        assert!(!banner.label().unwrap_or("").contains('3'));

        // Finding 7: menu and overflow fall back to first MenuItem, not POPUP_ROOT_ID.
        let menu_state = MenuPopupState {
            user_display_name: "Kutay".to_string(),
            user_avatar_color: 0x4285F4,
            user_signed_in: true,
            zoom_percent: 100,
            bookmarks_bar_open: true,
            theme_mode: ThemeMode::Light,
            vertical_tabs: false,
            split_view_active: false,
            active_tab_pinned: false,
            active_download_count: 0,
            overflow_quick_actions: Vec::new(),
            hovered: None,
        };
        let (menu_tree, _) = build_chrome_menu_a11y_tree(&menu_state, None, 1.0);
        assert_tree_invariants(&menu_tree, 1.0);
        assert_ne!(menu_tree.focus, NodeId(POPUP_ROOT_ID));

        // Finding 9: filtered unsafe URLs leave contiguous position_in_set/size_of_set + ScrollUp/Down.
        let mixed = vec![
            Bookmark {
                id: 1,
                title: "A".to_string(),
                url: "https://a.example".to_string(),
                folder: String::new(),
                created_at: 1,
            },
            Bookmark {
                id: 2,
                title: "Bad".to_string(),
                url: "javascript:alert(1)".to_string(),
                folder: String::new(),
                created_at: 2,
            },
            Bookmark {
                id: 3,
                title: "B".to_string(),
                url: "https://b.example".to_string(),
                folder: String::new(),
                created_at: 3,
            },
            Bookmark {
                id: 4,
                title: "C".to_string(),
                url: "https://c.example".to_string(),
                folder: String::new(),
                created_at: 4,
            },
        ];
        let (ov_tree, _) = build_bookmarks_overflow_a11y_tree(&mixed, 0, None, 2, 1.0);
        assert_tree_invariants(&ov_tree, 1.0);
        assert_ne!(ov_tree.focus, NodeId(POPUP_ROOT_ID));
        let root = &ov_tree.nodes.iter().find(|(id, _)| id.0 == POPUP_ROOT_ID).unwrap().1;
        assert!(root.supports_action(Action::ScrollUp));
        assert!(root.supports_action(Action::ScrollDown));
        assert_eq!(root.size_of_set(), Some(4)); // 3 safe + ManageAll
        let manage = &ov_tree.nodes.iter().find(|(id, _)| id.0 == OV_MANAGE_ALL_ID).unwrap().1;
        assert_eq!(manage.position_in_set(), Some(3));
        assert_eq!(manage.size_of_set(), Some(4));
        let positions: Vec<usize> = ov_tree
            .nodes
            .iter()
            .filter(|(_, n)| n.role() == Role::MenuItem)
            .filter_map(|(_, n)| n.position_in_set())
            .collect();
        assert_eq!(positions, vec![0, 1, 2, 3]);

        // Esc focus sync clears competing FindBar/Bookmark focus and selects opener.
        let mut st = base_chrome_state();
        st.toolbar_controls.push(crate::a11y::A11yToolbarButton {
            id: crate::a11y::BTN_QUICK_DOWNLOADS_ID,
            label: "İndirilenler".to_string(),
            shortcut: "Ctrl+J".to_string(),
            bounds: (700.0, 47.0, 32.0, 32.0),
            enabled: true,
            focused: false,
            selected: false,
        });
        st.snapshot.tabs.push(crate::a11y::A11yTabSnapshot {
            is_group: false,
            id: 7,
            title: "Örnek Sekme".to_string(),
            selected: true,
            bounds: (8.0, 6.0, 120.0, 32.0),
        });
        let mut ex = ChromeA11yExtras {
            find_bar: FindBarA11yState {
                open: true,
                query: "abc".to_string(),
                focused_hit: Some(FindBarHit::Input),
                ..FindBarA11yState::default()
            },
            ..ChromeA11yExtras::default()
        };
        apply_chrome_focus_snapshot(
            &mut st,
            &mut ex,
            Some(crate::a11y::BTN_QUICK_DOWNLOADS_ID),
            false,
            false,
            None,
            None,
            None,
        );
        let synced = build_chrome_a11y_tree_with_extras(&st, &ex);
        assert_eq!(synced.focus, NodeId(crate::a11y::BTN_QUICK_DOWNLOADS_ID));
    }
}
