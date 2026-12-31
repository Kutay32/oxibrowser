//! Faz 45 gezinme çubuğu (toolbar) tek-kaynaklı duyarlı yerleşim, özelleştirilebilir
//! hızlı erişim düğmeleri ve güvenli iç-sayfa sekme açma planlayıcısı.

use serde::{Deserialize, Serialize};

pub const TOOLBAR_HEIGHT: f32 = 46.0;
pub const BTN_SIZE: f32 = 32.0;
pub const BTN_GAP: f32 = 4.0;
pub const BTN_SLOT: f32 = BTN_SIZE + BTN_GAP;
pub const BTN_Y_OFFSET: f32 = (TOOLBAR_HEIGHT - BTN_SIZE) * 0.5;
pub const PAD_X: f32 = 8.0;
pub const GROUP_GAP: f32 = 8.0;
pub const MAX_TOOLBAR_EXTENSIONS: usize = 8;
pub const EXT_ICON_DRAW_SIZE: f32 = 18.0;

pub const MIN_URL_WIDTH: f32 = 200.0;
pub const MIN_URL_WIDTH_NARROW: f32 = 120.0;
pub const SECONDARY_QUICK_MIN_WINDOW_W: f32 = 860.0;
pub const PRIMARY_QUICK_MIN_WINDOW_W: f32 = 560.0;
pub const FIND_MIN_WINDOW_W: f32 = 500.0;
pub const HOME_MIN_WINDOW_W: f32 = 460.0;
pub const URL_SEARCH_MIN_WIDTH: f32 = 132.0;
pub const URL_BOOKMARK_MIN_WIDTH: f32 = 96.0;

/// Mantıksal piksel cinsinden eksen hizalı dikdörtgen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NavRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl NavRect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    pub fn contains(self, mx: f32, my: f32) -> bool {
        self.w > 0.0
            && self.h > 0.0
            && mx >= self.x
            && mx < self.x + self.w
            && my >= self.y
            && my < self.y + self.h
    }

    pub fn overlaps(self, other: Self) -> bool {
        let eps = 0.01;
        self.w > 0.0
            && self.h > 0.0
            && other.w > 0.0
            && other.h > 0.0
            && self.x < other.x + other.w - eps
            && other.x < self.x + self.w - eps
            && self.y < other.y + other.h - eps
            && other.y < self.y + self.h - eps
    }

    pub fn to_f64_tuple(self) -> (f64, f64, f64, f64) {
        (self.x as f64, self.y as f64, self.w as f64, self.h as f64)
    }
}

/// Adres çubuğunun sağındaki özelleştirilebilir hızlı erişim eylemleri.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuickAction {
    TabSearch,
    Downloads,
    Settings,
    History,
}

impl QuickAction {
    /// Araç çubuğunda soldan sağa görsel sıra.
    pub const ALL: [Self; 4] = [Self::TabSearch, Self::Downloads, Self::Settings, Self::History];

    /// Dar pencerede alana sığdırma önceliği (İndirilenler ve Ayarlar önce korunur).
    pub const FIT_PRIORITY: [Self; 4] = [
        Self::Downloads,
        Self::Settings,
        Self::TabSearch,
        Self::History,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Self::TabSearch => "tab_search",
            Self::Downloads => "downloads",
            Self::Settings => "settings",
            Self::History => "history",
        }
    }

    pub fn from_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "tab_search" | "tab-search" | "tabsearch" => Some(Self::TabSearch),
            "downloads" | "download" => Some(Self::Downloads),
            "settings" | "setting" => Some(Self::Settings),
            "history" => Some(Self::History),
            _ => None,
        }
    }

    pub const fn icon_name(self) -> &'static str {
        match self {
            Self::TabSearch => "tab_search",
            Self::Downloads => "download",
            Self::Settings => "settings",
            Self::History => "history",
        }
    }

    pub const fn label_tr(self) -> &'static str {
        match self {
            Self::TabSearch => "Sekme arama",
            Self::Downloads => "İndirilenler",
            Self::Settings => "Ayarlar",
            Self::History => "Geçmiş",
        }
    }

    pub const fn shortcut(self) -> &'static str {
        match self {
            Self::TabSearch => "Ctrl+Shift+K",
            Self::Downloads => "Ctrl+J",
            Self::Settings => "Ctrl+,",
            Self::History => "Ctrl+Y",
        }
    }

    pub const fn target_url(self) -> Option<&'static str> {
        match self {
            Self::TabSearch => None,
            Self::Downloads => Some("about:downloads"),
            Self::Settings => Some("about:settings"),
            Self::History => Some("about:history"),
        }
    }

    pub const fn is_primary(self) -> bool {
        matches!(self, Self::Downloads | Self::Settings)
    }

    pub fn tooltip_tr(self, active_downloads: usize) -> String {
        match self {
            Self::Downloads if active_downloads > 0 => {
                format!("İndirilenler ({active_downloads} etkin) · Ctrl+J")
            }
            _ => format!("{} · {}", self.label_tr(), self.shortcut()),
        }
    }
}

/// Eski profillerle uyumlu araç çubuğu sabitleme tercihleri.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolbarPins {
    pub tab_search: bool,
    pub downloads: bool,
    pub settings: bool,
    pub history: bool,
}

impl Default for ToolbarPins {
    fn default() -> Self {
        Self {
            tab_search: true,
            downloads: true,
            settings: true,
            history: false,
        }
    }
}

impl ToolbarPins {
    pub const fn is_pinned(self, action: QuickAction) -> bool {
        match action {
            QuickAction::TabSearch => self.tab_search,
            QuickAction::Downloads => self.downloads,
            QuickAction::Settings => self.settings,
            QuickAction::History => self.history,
        }
    }

    pub fn set_pinned(&mut self, action: QuickAction, pinned: bool) {
        match action {
            QuickAction::TabSearch => self.tab_search = pinned,
            QuickAction::Downloads => self.downloads = pinned,
            QuickAction::Settings => self.settings = pinned,
            QuickAction::History => self.history = pinned,
        }
    }

    pub fn toggle(&mut self, action: QuickAction) -> bool {
        let next = !self.is_pinned(action);
        self.set_pinned(action, next);
        next
    }
}

/// Araç çubuğu düğmesinin ortak görsel durum bayrakları.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ToolbarBtnState {
    pub enabled: bool,
    pub hovered: bool,
    pub pressed: bool,
    pub focused: bool,
    pub selected: bool,
}

impl ToolbarBtnState {
    pub const fn new(enabled: bool) -> Self {
        Self {
            enabled,
            hovered: false,
            pressed: false,
            focused: false,
            selected: false,
        }
    }
}

/// Araç çubuğu kontrol kimliği (çizim, hit-test, klavye odağı ve a11y tek kaynak).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NavControl {
    Back,
    Forward,
    Refresh,
    Home,
    FindToggle,
    UrlBar,
    SearchAction,
    Bookmark,
    QuickAccess(QuickAction),
    Media,
    Extension(usize),
    Vault,
    Profile,
    Menu,
}

/// Gezinme çubuğundaki tüm öğelerin çakışmayan, mantıksal piksel yerleşimi.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolbarLayout {
    pub toolbar_y: f32,
    pub logical_width: f32,
    pub back: NavRect,
    pub forward: NavRect,
    pub refresh: NavRect,
    pub home: Option<NavRect>,
    pub find_toggle: Option<NavRect>,
    pub url_bar: NavRect,
    pub search_action: Option<NavRect>,
    pub bookmark: Option<NavRect>,
    pub quick_actions: Vec<(QuickAction, NavRect)>,
    pub media: Option<NavRect>,
    pub overflow_actions: Vec<QuickAction>,
    pub extensions: Vec<NavRect>,
    pub visible_ext_count: usize,
    pub vault: NavRect,
    pub profile: NavRect,
    pub menu: NavRect,
    pub divider_after_url: Option<f32>,
    pub divider_before_right: Option<f32>,
}

impl ToolbarLayout {
    /// Çizim, hit-test, omnibox, uzantı ve erişilebilirlik için tek yerleşim hesabı.
    pub fn compute(
        logical_width: f32,
        toolbar_y: f32,
        ext_count: usize,
        pins: ToolbarPins,
    ) -> Self {
        Self::compute_with_media(logical_width, toolbar_y, ext_count, pins, false)
    }

    /// Etkin medya oynatması/PiP varken 32x32 medya kontrol düğmesini çakışmasız yerleştirir.
    pub fn compute_with_media(
        logical_width: f32,
        toolbar_y: f32,
        ext_count: usize,
        pins: ToolbarPins,
        has_media: bool,
    ) -> Self {
        let w = if logical_width.is_finite() {
            logical_width.max(0.0)
        } else {
            0.0
        };
        let btn_y = toolbar_y + BTN_Y_OFFSET;

        // Sol gezinme grubu (32x32).
        let back = NavRect::new(PAD_X, btn_y, BTN_SIZE, BTN_SIZE);
        let forward = NavRect::new(PAD_X + BTN_SLOT, btn_y, BTN_SIZE, BTN_SIZE);
        let refresh = NavRect::new(PAD_X + BTN_SLOT * 2.0, btn_y, BTN_SIZE, BTN_SIZE);
        let mut left_cursor = refresh.right() + BTN_GAP;

        let home = if w >= HOME_MIN_WINDOW_W {
            let rect = NavRect::new(left_cursor, btn_y, BTN_SIZE, BTN_SIZE);
            left_cursor = rect.right() + BTN_GAP;
            Some(rect)
        } else {
            None
        };
        let find_toggle = if w >= FIND_MIN_WINDOW_W {
            let rect = NavRect::new(left_cursor, btn_y, BTN_SIZE, BTN_SIZE);
            left_cursor = rect.right() + BTN_GAP;
            Some(rect)
        } else {
            None
        };
        let url_x = left_cursor + (GROUP_GAP - BTN_GAP);

        // Sağ sabit çekirdek grup (Kasa, Profil, Diğer menüsü — her biri 32x32).
        let menu_x = (w - PAD_X - BTN_SIZE).max(0.0);
        let profile_x = (menu_x - BTN_SLOT).max(0.0);
        let vault_x = (profile_x - BTN_SLOT).max(0.0);
        let menu = NavRect::new(menu_x, btn_y, BTN_SIZE, BTN_SIZE);
        let profile = NavRect::new(profile_x, btn_y, BTN_SIZE, BTN_SIZE);
        let vault = NavRect::new(vault_x, btn_y, BTN_SIZE, BTN_SIZE);

        let right_anchor = (vault.x - GROUP_GAP).max(url_x);
        let middle_span = (right_anchor - url_x).max(0.0);
        let min_url_w = if w >= 640.0 {
            MIN_URL_WIDTH
        } else {
            MIN_URL_WIDTH_NARROW
        };
        let budget = (middle_span - min_url_w).max(0.0);

        // Önce sabitlenmiş hızlı erişim düğmelerini öncelik sırasıyla sığdır.
        let mut remaining = budget;
        let mut chosen = [false; 4];
        let mut quick_count = 0usize;
        let mut overflow_actions = Vec::new();
        for action in QuickAction::FIT_PRIORITY {
            if !pins.is_pinned(action) {
                continue;
            }
            let min_w = if action.is_primary() {
                PRIMARY_QUICK_MIN_WINDOW_W
            } else {
                SECONDARY_QUICK_MIN_WINDOW_W
            };
            let extra = if quick_count == 0 {
                BTN_SIZE + GROUP_GAP
            } else {
                BTN_SLOT
            };
            if w >= min_w && remaining >= extra {
                remaining -= extra;
                quick_count += 1;
                if let Some(slot_idx) = QuickAction::ALL.iter().position(|&a| a == action) {
                    chosen[slot_idx] = true;
                }
            } else {
                overflow_actions.push(action);
            }
        }
        // Taşan eylemleri görsel sıraya göre düzenle.
        overflow_actions.sort_by_key(|a| {
            QuickAction::ALL
                .iter()
                .position(|candidate| candidate == a)
                .unwrap_or(usize::MAX)
        });

        // Medya etkinse uzantılardan önce ve dar pencerede de yer ayır (klavye yedeği: Ctrl+Shift+M).
        let show_media = if has_media {
            let extra = if quick_count == 0 {
                BTN_SIZE + GROUP_GAP
            } else {
                BTN_SLOT
            };
            if remaining >= extra {
                remaining -= extra;
                true
            } else {
                false
            }
        } else {
            false
        };

        let quick_item_count = quick_count + usize::from(show_media);
        let quick_span = if quick_item_count == 0 {
            0.0
        } else {
            quick_item_count as f32 * BTN_SLOT - BTN_GAP
        };
        let quick_reserved = if quick_item_count == 0 {
            0.0
        } else {
            quick_span + GROUP_GAP
        };

        // Kalan bütçeye göre uzantıları sığdır (sağ çekirdekten sola).
        let capped_exts = ext_count.min(MAX_TOOLBAR_EXTENSIONS);
        let mut visible_ext_count = 0usize;
        if capped_exts > 0 && remaining >= BTN_SIZE + GROUP_GAP {
            let max_fit = ((remaining - GROUP_GAP + BTN_GAP) / BTN_SLOT).floor() as usize;
            visible_ext_count = capped_exts.min(max_fit);
        }
        let ext_span = if visible_ext_count == 0 {
            0.0
        } else {
            visible_ext_count as f32 * BTN_SLOT - BTN_GAP
        };
        let ext_reserved = if visible_ext_count == 0 {
            0.0
        } else {
            ext_span + GROUP_GAP
        };

        let mut extensions = Vec::with_capacity(visible_ext_count);
        for idx in 0..visible_ext_count {
            let x = right_anchor - (visible_ext_count - idx) as f32 * BTN_SLOT + BTN_GAP;
            extensions.push(NavRect::new(x, btn_y, BTN_SIZE, BTN_SIZE));
        }

        // Hızlı erişim grubu + etkin medya düğmesi adres çubuğunun hemen sağında yer alır.
        let quick_right = right_anchor - ext_reserved;
        let quick_left = quick_right - quick_span;
        let mut quick_actions = Vec::with_capacity(quick_count);
        let mut qx = quick_left;
        for (idx, action) in QuickAction::ALL.iter().copied().enumerate() {
            if chosen[idx] {
                quick_actions.push((action, NavRect::new(qx, btn_y, BTN_SIZE, BTN_SIZE)));
                qx += BTN_SLOT;
            }
        }
        let media = show_media.then(|| {
            let rect = NavRect::new(qx, btn_y, BTN_SIZE, BTN_SIZE);
            rect
        });

        let url_right = (right_anchor - ext_reserved - quick_reserved).max(url_x);
        let url_w = (url_right - url_x).max(0.0);
        let url_bar = NavRect::new(url_x, btn_y, url_w, BTN_SIZE);

        let bookmark = if url_w >= URL_BOOKMARK_MIN_WIDTH {
            Some(NavRect::new(url_right - BTN_SIZE, btn_y, BTN_SIZE, BTN_SIZE))
        } else {
            None
        };
        let search_action = if url_w >= URL_SEARCH_MIN_WIDTH {
            Some(NavRect::new(
                url_right - BTN_SIZE * 2.0,
                btn_y,
                BTN_SIZE,
                BTN_SIZE,
            ))
        } else {
            None
        };

        let divider_after_url = (quick_item_count > 0)
            .then_some(url_right + GROUP_GAP * 0.5);
        let divider_before_right = (quick_item_count > 0 || visible_ext_count > 0)
            .then_some(vault.x - GROUP_GAP * 0.5);

        Self {
            toolbar_y,
            logical_width: w,
            back,
            forward,
            refresh,
            home,
            find_toggle,
            url_bar,
            search_action,
            bookmark,
            quick_actions,
            media,
            overflow_actions,
            extensions,
            visible_ext_count,
            vault,
            profile,
            menu,
            divider_after_url,
            divider_before_right,
        }
    }

    /// Tek-kaynaklı hit-test (çizilen tüm düğmelerle birebir aynı dikdörtgenler).
    pub fn hit_test(&self, mx: f32, my: f32) -> Option<NavControl> {
        if self.back.contains(mx, my) {
            return Some(NavControl::Back);
        }
        if self.forward.contains(mx, my) {
            return Some(NavControl::Forward);
        }
        if self.refresh.contains(mx, my) {
            return Some(NavControl::Refresh);
        }
        if self.home.is_some_and(|r| r.contains(mx, my)) {
            return Some(NavControl::Home);
        }
        if self.find_toggle.is_some_and(|r| r.contains(mx, my)) {
            return Some(NavControl::FindToggle);
        }
        if self.search_action.is_some_and(|r| r.contains(mx, my)) {
            return Some(NavControl::SearchAction);
        }
        if self.bookmark.is_some_and(|r| r.contains(mx, my)) {
            return Some(NavControl::Bookmark);
        }
        if self.url_bar.contains(mx, my) {
            return Some(NavControl::UrlBar);
        }
        for &(action, rect) in &self.quick_actions {
            if rect.contains(mx, my) {
                return Some(NavControl::QuickAccess(action));
            }
        }
        if self.media.is_some_and(|r| r.contains(mx, my)) {
            return Some(NavControl::Media);
        }
        for (idx, rect) in self.extensions.iter().enumerate() {
            if rect.contains(mx, my) {
                return Some(NavControl::Extension(idx));
            }
        }
        if self.vault.contains(mx, my) {
            return Some(NavControl::Vault);
        }
        if self.profile.contains(mx, my) {
            return Some(NavControl::Profile);
        }
        if self.menu.contains(mx, my) {
            return Some(NavControl::Menu);
        }
        None
    }

    /// Kontrolün yerleşim dikdörtgenini döndürür.
    pub fn rect_of(&self, control: NavControl) -> Option<NavRect> {
        match control {
            NavControl::Back => Some(self.back),
            NavControl::Forward => Some(self.forward),
            NavControl::Refresh => Some(self.refresh),
            NavControl::Home => self.home,
            NavControl::FindToggle => self.find_toggle,
            NavControl::UrlBar => Some(self.url_bar),
            NavControl::SearchAction => self.search_action,
            NavControl::Bookmark => self.bookmark,
            NavControl::QuickAccess(action) => self
                .quick_actions
                .iter()
                .find(|(a, _)| *a == action)
                .map(|(_, r)| *r),
            NavControl::Media => self.media,
            NavControl::Extension(idx) => self.extensions.get(idx).copied(),
            NavControl::Vault => Some(self.vault),
            NavControl::Profile => Some(self.profile),
            NavControl::Menu => Some(self.menu),
        }
    }

    pub fn can_show_zoom(&self) -> bool {
        self.search_action.is_some() && self.url_bar.w >= 180.0
    }

    /// Adres çubuğu metninin soldan başlangıç x ve maksimum genişlik değerleri (mantıksal px).
    pub fn url_text_bounds(&self, has_zoom_pill: bool) -> (f32, f32) {
        let text_x = self.url_bar.x + 32.0;
        let right_pad = if self.search_action.is_some() {
            if has_zoom_pill && self.can_show_zoom() { 112.0 } else { 68.0 }
        } else if self.bookmark.is_some() {
            36.0
        } else {
            10.0
        };
        let max_w = (self.url_bar.right() - right_pad - text_x).max(0.0);
        (text_x, max_w)
    }

    /// Klavye dolaşımı için soldan sağa odaklanabilir araç çubuğu düğmeleri.
    pub fn focus_order(&self, can_back: bool, can_forward: bool) -> Vec<NavControl> {
        let mut order = Vec::with_capacity(14 + self.visible_ext_count);
        if can_back {
            order.push(NavControl::Back);
        }
        if can_forward {
            order.push(NavControl::Forward);
        }
        order.push(NavControl::Refresh);
        if self.home.is_some() {
            order.push(NavControl::Home);
        }
        if self.find_toggle.is_some() {
            order.push(NavControl::FindToggle);
        }
        if self.search_action.is_some() {
            order.push(NavControl::SearchAction);
        }
        if self.bookmark.is_some() {
            order.push(NavControl::Bookmark);
        }
        for &(action, _) in &self.quick_actions {
            order.push(NavControl::QuickAccess(action));
        }
        if self.media.is_some() {
            order.push(NavControl::Media);
        }
        for idx in 0..self.visible_ext_count {
            order.push(NavControl::Extension(idx));
        }
        order.push(NavControl::Vault);
        order.push(NavControl::Profile);
        order.push(NavControl::Menu);
        order
    }

    /// Mevcut odaktan bir sonraki veya önceki etkin düğmeyi döndürür.
    pub fn step_focus(
        &self,
        current: Option<NavControl>,
        forward: bool,
        can_back: bool,
        can_forward: bool,
    ) -> Option<NavControl> {
        let order = self.focus_order(can_back, can_forward);
        if order.is_empty() {
            return None;
        }
        let len = order.len();
        let next = match order.iter().position(|&c| Some(c) == current) {
            Some(i) if forward => (i + 1) % len,
            Some(i) => (i + len - 1) % len,
            None if forward => 0,
            None => len - 1,
        };
        Some(order[next])
    }

    /// Türkçe ipucu + varsa kısayol + dinamik durum (indirme sayısı / taşma bilgisi).
    pub fn tooltip_for(
        &self,
        control: NavControl,
        active_downloads: usize,
        loading: bool,
    ) -> String {
        match control {
            NavControl::Back => "Geri · Alt+Sol".to_string(),
            NavControl::Forward => "İleri · Alt+Sağ".to_string(),
            NavControl::Refresh => {
                if loading {
                    "Durdur · Esc".to_string()
                } else {
                    "Yenile · Ctrl+R".to_string()
                }
            }
            NavControl::Home => "Ana Sayfa · Alt+Home".to_string(),
            NavControl::FindToggle => "Sayfada bul · Ctrl+F".to_string(),
            NavControl::UrlBar => "Adres çubuğu · Ctrl+L".to_string(),
            NavControl::SearchAction => "Ara veya git · Enter".to_string(),
            NavControl::Bookmark => "Yer imlerine ekle · Ctrl+D".to_string(),
            NavControl::QuickAccess(action) => action.tooltip_tr(active_downloads),
            NavControl::Media => "Medya kontrolleri · Ctrl+Shift+M".to_string(),
            NavControl::Extension(idx) => format!("Uzantı {}", idx + 1),
            NavControl::Vault => "OxiVault Şifre Kasası".to_string(),
            NavControl::Profile => "Hesap ve profil".to_string(),
            NavControl::Menu => {
                if self.overflow_actions.is_empty() {
                    "Diğer ve menü · F10".to_string()
                } else {
                    format!(
                        "Diğer ve menü ({} ek araç) · F10",
                        self.overflow_actions.len()
                    )
                }
            }
        }
    }

    /// Erişilebilirlik düğümüne atanacak kısa klavye kısayolu dizesi.
    pub const fn shortcut_for(control: NavControl, loading: bool) -> &'static str {
        match control {
            NavControl::Back => "Alt+Left",
            NavControl::Forward => "Alt+Right",
            NavControl::Refresh => {
                if loading { "Escape" } else { "Ctrl+R" }
            }
            NavControl::Home => "Alt+Home",
            NavControl::FindToggle => "Ctrl+F",
            NavControl::UrlBar => "Ctrl+L",
            NavControl::SearchAction => "Enter",
            NavControl::Bookmark => "Ctrl+D",
            NavControl::QuickAccess(action) => action.shortcut(),
            NavControl::Media => "Ctrl+Shift+M",
            NavControl::Extension(_) => "",
            NavControl::Vault => "",
            NavControl::Profile => "",
            NavControl::Menu => "F10",
        }
    }
}

/// İndirilenler / Ayarlar / Geçmiş gibi iç sayfaları açarken aktif sekmeyi ezmemek için karar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InternalTabOpenPlan {
    FocusExisting(u32),
    OpenNew { incognito: bool },
}

/// Sekme URL'sinin hedef iç sayfayla (sorgu/parça eki dahil) eşleşip eşleşmediğini kontrol eder.
pub fn internal_page_matches(tab_url: &str, target_url: &str) -> bool {
    let tab = tab_url.trim();
    let target = target_url.trim();
    if tab == target {
        return true;
    }
    matches!(
        tab.strip_prefix(target),
        Some(rest) if rest.starts_with('?') || rest.starts_with('#')
    )
}

/// Aynı pencerede ve aynı gizlilik modunda (`incognito`) açık bir eşleşen iç sayfa varsa
/// ona odaklanmayı, yoksa aynı gizlilik modunda yeni sekme açmayı planlar.
pub fn plan_internal_tab_open(
    tabs: &[(u32, &str, bool)],
    active_tab_index: usize,
    target_url: &str,
) -> InternalTabOpenPlan {
    let active_incognito = tabs.get(active_tab_index).map(|t| t.2).unwrap_or(false);
    if let Some(&(id, url, incog)) = tabs.get(active_tab_index) {
        if incog == active_incognito && internal_page_matches(url, target_url) {
            return InternalTabOpenPlan::FocusExisting(id);
        }
    }
    if let Some(&(id, _, _)) = tabs
        .iter()
        .find(|(_, url, incog)| *incog == active_incognito && internal_page_matches(url, target_url))
    {
        InternalTabOpenPlan::FocusExisting(id)
    } else {
        InternalTabOpenPlan::OpenNew {
            incognito: active_incognito,
        }
    }
}

/// İndirme rozeti metni (`0` için `None`, `1..=9` için rakam, `10+` için `"9+"`).
pub fn format_download_badge(active_count: usize) -> Option<String> {
    if active_count == 0 {
        None
    } else if active_count > 9 {
        Some("9+".to_string())
    } else {
        Some(active_count.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pins_from_bits(bits: u8) -> ToolbarPins {
        ToolbarPins {
            tab_search: (bits & 1) != 0,
            downloads: (bits & 2) != 0,
            settings: (bits & 4) != 0,
            history: (bits & 8) != 0,
        }
    }

    fn all_rects(layout: &ToolbarLayout) -> Vec<(NavControl, NavRect)> {
        let mut rects = vec![
            (NavControl::Back, layout.back),
            (NavControl::Forward, layout.forward),
            (NavControl::Refresh, layout.refresh),
            (NavControl::UrlBar, layout.url_bar),
            (NavControl::Vault, layout.vault),
            (NavControl::Profile, layout.profile),
            (NavControl::Menu, layout.menu),
        ];
        if let Some(r) = layout.home {
            rects.push((NavControl::Home, r));
        }
        if let Some(r) = layout.find_toggle {
            rects.push((NavControl::FindToggle, r));
        }
        for &(action, r) in &layout.quick_actions {
            rects.push((NavControl::QuickAccess(action), r));
        }
        if let Some(r) = layout.media {
            rects.push((NavControl::Media, r));
        }
        for (idx, &r) in layout.extensions.iter().enumerate() {
            rects.push((NavControl::Extension(idx), r));
        }
        rects
    }

    #[test]
    fn toolbar_geometry_has_zero_overlaps_and_32px_targets_across_widths() {
        let toolbar_y = 40.0;
        for width in (320..=2048).step_by(4) {
            let w = width as f32;
            for ext_count in [0, 2, 8] {
                for bits in 0u8..16 {
                    let pins = pins_from_bits(bits);
                    let layout = ToolbarLayout::compute(w, toolbar_y, ext_count, pins);
                    let rects = all_rects(&layout);
                    for &(ctrl, r) in &rects {
                        assert!(
                            r.x >= -0.01 && r.right() <= w + 0.01,
                            "width={w} ext={ext_count} bits={bits} ctrl={ctrl:?} out of x bounds: {r:?}"
                        );
                        assert!(
                            r.y >= toolbar_y && r.bottom() <= toolbar_y + TOOLBAR_HEIGHT,
                            "width={w} ctrl={ctrl:?} out of y bounds: {r:?}"
                        );
                        if ctrl != NavControl::UrlBar {
                            assert!(
                                (r.w - 32.0).abs() < 0.01 && (r.h - 32.0).abs() < 0.01,
                                "width={w} ctrl={ctrl:?} expected 32x32, got {r:?}"
                            );
                        }
                        if ctrl != NavControl::UrlBar {
                            assert_eq!(
                                layout.hit_test(r.x + r.w * 0.5, r.y + r.h * 0.5),
                                Some(ctrl),
                                "center hit mismatch width={w} ctrl={ctrl:?}"
                            );
                            assert_eq!(layout.hit_test(r.x, r.y), Some(ctrl));
                            assert_ne!(layout.hit_test(r.right(), r.y), Some(ctrl));
                            assert_ne!(layout.hit_test(r.x, r.bottom()), Some(ctrl));
                        }
                    }
                    // İkili çakışma kontrolü (URL içi düğmeler ayrıca kontrol edilir).
                    for i in 0..rects.len() {
                        for j in (i + 1)..rects.len() {
                            assert!(
                                !rects[i].1.overlaps(rects[j].1),
                                "overlap w={w} ext={ext_count} bits={bits}: {:?} {:?} vs {:?} {:?}",
                                rects[i].0,
                                rects[i].1,
                                rects[j].0,
                                rects[j].1
                            );
                        }
                    }
                    if let (Some(s), Some(b)) = (layout.search_action, layout.bookmark) {
                        assert!(!s.overlaps(b));
                        assert!((s.w - 32.0).abs() < 0.01 && (s.h - 32.0).abs() < 0.01);
                        assert!((b.w - 32.0).abs() < 0.01 && (b.h - 32.0).abs() < 0.01);
                        assert_eq!(
                            layout.hit_test(s.x + 16.0, s.y + 16.0),
                            Some(NavControl::SearchAction)
                        );
                        assert_eq!(
                            layout.hit_test(b.x + 16.0, b.y + 16.0),
                            Some(NavControl::Bookmark)
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn acceptance_widths_800_1024_1366_with_0_and_8_extensions() {
        let default_pins = ToolbarPins::default();
        for w in [1024.0, 1366.0] {
            for ext in [0, 8] {
                let layout = ToolbarLayout::compute(w, 40.0, ext, default_pins);
                let visible_quick: Vec<QuickAction> =
                    layout.quick_actions.iter().map(|(a, _)| *a).collect();
                assert_eq!(
                    visible_quick,
                    vec![
                        QuickAction::TabSearch,
                        QuickAction::Downloads,
                        QuickAction::Settings
                    ],
                    "w={w} ext={ext}"
                );
                assert!(layout.overflow_actions.is_empty(), "w={w} ext={ext}");
                assert_eq!(layout.visible_ext_count, ext, "w={w} ext={ext}");
                assert!(layout.url_bar.w >= MIN_URL_WIDTH, "w={w} ext={ext} url_w={}", layout.url_bar.w);
            }
        }

        // 800px: birincil hedefler (İndirilenler ve Ayarlar) doğrudan veya menüyle en çok 2 tıkta;
        // ikincil Sekme arama Diğer menüsüne taşınır.
        for ext in [0, 8] {
            let layout = ToolbarLayout::compute(800.0, 40.0, ext, default_pins);
            let visible_quick: Vec<QuickAction> =
                layout.quick_actions.iter().map(|(a, _)| *a).collect();
            assert_eq!(
                visible_quick,
                vec![QuickAction::Downloads, QuickAction::Settings],
                "800px ext={ext}"
            );
            assert_eq!(layout.overflow_actions, vec![QuickAction::TabSearch]);
            assert!(layout.url_bar.w >= MIN_URL_WIDTH, "800px ext={ext} url_w={}", layout.url_bar.w);
        }
    }

    #[test]
    fn toolbar_pins_serde_is_backwards_compatible() {
        let default = ToolbarPins::default();
        assert!(default.tab_search && default.downloads && default.settings && !default.history);

        let empty: ToolbarPins = serde_json::from_str("{}").expect("empty object");
        assert_eq!(empty, default);

        let partial: ToolbarPins =
            serde_json::from_str(r#"{"downloads": false, "history": true}"#).expect("partial");
        assert!(partial.tab_search);
        assert!(!partial.downloads);
        assert!(partial.settings);
        assert!(partial.history);

        let roundtrip: ToolbarPins =
            serde_json::from_str(&serde_json::to_string(&partial).unwrap()).unwrap();
        assert_eq!(roundtrip, partial);
    }

    #[test]
    fn plan_internal_tab_open_focuses_same_privacy_and_never_replaces_active() {
        let tabs = vec![
            (1, "https://example.com/", false),
            (2, "about:downloads", false),
            (3, "about:settings", true),
            (4, "about:history?q=rust", false),
        ];

        // Normal aktif sekme -> aynı penceredeki normal İndirilenler'e geç.
        assert_eq!(
            plan_internal_tab_open(&tabs, 0, "about:downloads"),
            InternalTabOpenPlan::FocusExisting(2)
        );
        // Normal aktif sekme, gizli Ayarlar açık -> gizli sekmeye sıçrama, yeni normal sekme aç.
        assert_eq!(
            plan_internal_tab_open(&tabs, 0, "about:settings"),
            InternalTabOpenPlan::OpenNew { incognito: false }
        );
        // Sorgu ekli Geçmiş sekmesi eşleşir.
        assert_eq!(
            plan_internal_tab_open(&tabs, 0, "about:history"),
            InternalTabOpenPlan::FocusExisting(4)
        );
        // Gizli aktif sekme -> gizli Ayarlar'a odaklan, normal İndirilenler'e sıçrama.
        assert_eq!(
            plan_internal_tab_open(&tabs, 2, "about:settings"),
            InternalTabOpenPlan::FocusExisting(3)
        );
        assert_eq!(
            plan_internal_tab_open(&tabs, 2, "about:downloads"),
            InternalTabOpenPlan::OpenNew { incognito: true }
        );
        // Benzer önek farklı iç sayfa sayılmaz.
        assert!(!internal_page_matches("about:downloads-other", "about:downloads"));
        assert!(internal_page_matches("about:downloads?sort=date", "about:downloads"));
        assert!(internal_page_matches("about:settings#appearance", "about:settings"));
        // Boş sekme listesinde yeni normal sekme açılır.
        assert_eq!(
            plan_internal_tab_open(&[], 0, "about:downloads"),
            InternalTabOpenPlan::OpenNew { incognito: false }
        );
    }

    #[test]
    fn focus_order_skips_disabled_and_wraps_and_tooltips_include_shortcuts() {
        let layout = ToolbarLayout::compute(1024.0, 40.0, 2, ToolbarPins::default());
        let order = layout.focus_order(false, false);
        assert!(!order.contains(&NavControl::Back));
        assert!(!order.contains(&NavControl::Forward));
        assert_eq!(order.first().copied(), Some(NavControl::Refresh));
        assert_eq!(order.last().copied(), Some(NavControl::Menu));
        assert_eq!(
            layout.step_focus(Some(NavControl::Menu), true, false, false),
            Some(NavControl::Refresh)
        );
        assert_eq!(
            layout.step_focus(Some(NavControl::Refresh), false, false, false),
            Some(NavControl::Menu)
        );

        let dl_tip = layout.tooltip_for(NavControl::QuickAccess(QuickAction::Downloads), 3, false);
        assert!(dl_tip.contains("İndirilenler") && dl_tip.contains("3 etkin") && dl_tip.contains("Ctrl+J"));
        let ts_tip = layout.tooltip_for(NavControl::QuickAccess(QuickAction::TabSearch), 0, false);
        assert!(ts_tip.contains("Sekme arama") && ts_tip.contains("Ctrl+Shift+K"));
        assert_eq!(format_download_badge(0), None);
        assert_eq!(format_download_badge(4), Some("4".to_string()));
        assert_eq!(format_download_badge(12), Some("9+".to_string()));

        let narrow = ToolbarLayout::compute(800.0, 40.0, 0, ToolbarPins::default());
        assert!(narrow.tooltip_for(NavControl::Menu, 0, false).contains("1 ek araç"));
    }

    #[test]
    fn media_button_fits_without_overlaps_and_keeps_32px_targets() {
        let pins = ToolbarPins::default();
        for w in [800.0_f32, 1024.0, 1366.0] {
            for ext in [0usize, 8] {
                let layout = ToolbarLayout::compute_with_media(w, 40.0, ext, pins, true);
                let media_rect = layout.media.expect("media button must fit");
                assert!((media_rect.w - 32.0).abs() < 0.01 && (media_rect.h - 32.0).abs() < 0.01);
                assert_eq!(
                    layout.hit_test(media_rect.x + 16.0, media_rect.y + 16.0),
                    Some(NavControl::Media)
                );
                assert!(layout.url_bar.w >= MIN_URL_WIDTH);
                assert!(layout.focus_order(true, true).contains(&NavControl::Media));
                let rects = all_rects(&layout);
                for i in 0..rects.len() {
                    for j in (i + 1)..rects.len() {
                        assert!(!rects[i].1.overlaps(rects[j].1), "overlap w={w} ext={ext}");
                    }
                }
            }
        }
        let hidden = ToolbarLayout::compute_with_media(1024.0, 40.0, 8, pins, false);
        assert!(hidden.media.is_none());
        assert_eq!(hidden, ToolbarLayout::compute(1024.0, 40.0, 8, pins));
        let narrow = ToolbarLayout::compute_with_media(480.0, 40.0, 0, pins, true);
        assert!(narrow.media.is_some(), "media button stays visible on narrow windows when space allows");
    }
}
