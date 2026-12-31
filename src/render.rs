/// Render engine - tiny-skia ile sayfa çizimi
use crate::layout::{BoxType, LayoutBox};
use crate::types::*;
use cosmic_text::{
    Align, Attrs, Buffer, Family, FontSystem, LayoutGlyph, Metrics, Shaping, SwashCache,
    SwashContent, SwashImage, Wrap,
};
use std::collections::HashMap;
#[cfg(test)]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
#[cfg(test)]
use std::time::Instant;

/// Render listesi öğesi
#[derive(Debug, Clone)]
pub enum DisplayCommand {
    /// Dikdörtgen dolgu (arkaplan rengi)
    SolidRect(Color, Rect),
    /// Metin
    Text {
        text: String,
        color: Color,
        x: f32,
        y: f32,
        font_size: f32,
        line_height: f32,
        max_width: f32,
        text_align: TextAlign,
    },
    /// Border
    Border {
        rect: Rect,
        top_width: f32,
        right_width: f32,
        bottom_width: f32,
        left_width: f32,
        top_color: Color,
        right_color: Color,
        bottom_color: Color,
        left_color: Color,
    },
    /// Resim
    Image { rect: Rect },
}

/// Sayfayı render et ve display command listesi oluştur
pub fn build_display_list(layout_root: &LayoutBox, commands: &mut Vec<DisplayCommand>) {
    render_box(layout_root, commands);
}

fn render_box(box_node: &LayoutBox, commands: &mut Vec<DisplayCommand>) {
    let dim = &box_node.dimensions;

    if box_node.style.visibility != "visible" || box_node.style.opacity <= 0.0 {
        return;
    }

    if dim.content.width <= 0.0 || dim.content.height <= 0.0 {
        for child in &box_node.children {
            render_box(child, commands);
        }
        return;
    }

    let border_rect = dim.border_box();

    // Arkaplan rengi
    let bg = box_node.style.background_color;
    if bg.a > 0.0 {
        commands.push(DisplayCommand::SolidRect(bg, border_rect));
    }

    // Border
    let has_border = dim.border.top > 0.0
        || dim.border.right > 0.0
        || dim.border.bottom > 0.0
        || dim.border.left > 0.0;

    if has_border {
        commands.push(DisplayCommand::Border {
            rect: border_rect,
            top_width: dim.border.top,
            right_width: dim.border.right,
            bottom_width: dim.border.bottom,
            left_width: dim.border.left,
            top_color: box_node.style.border_top_color,
            right_color: box_node.style.border_right_color,
            bottom_color: box_node.style.border_bottom_color,
            left_color: box_node.style.border_left_color,
        });
    }

    match box_node.box_type {
        BoxType::Text => {
            let font_size = crate::layout::resolve_css_value(&box_node.style.font_size, 16.0);
            let line_height =
                crate::layout::resolve_line_height(&box_node.style.line_height, font_size);
            let color = box_node.style.color;

            commands.push(DisplayCommand::Text {
                text: box_node.text.clone().unwrap_or_default(),
                color,
                x: dim.content.x,
                y: dim.content.y,
                font_size,
                line_height,
                max_width: dim.content.width,
                text_align: box_node.style.text_align,
            });
        }
        _ => {
            for child in &box_node.children {
                render_box(child, commands);
            }
        }
    }
}

/// Display command'ları tiny-skia pixmap'e çiz
pub fn render_to_pixmap(commands: &[DisplayCommand], width: u32, height: u32) -> tiny_skia::Pixmap {
    render_to_pixmap_with_background(commands, width, height, Color::WHITE)
}

pub fn render_to_pixmap_with_background(
    commands: &[DisplayCommand],
    width: u32,
    height: u32,
    background: Color,
) -> tiny_skia::Pixmap {
    let mut pixmap = tiny_skia::Pixmap::new(width, height).expect("Pixmap oluşturulamadı");
    pixmap.fill(background.to_tiny_skia());

    for cmd in commands {
        render_command(cmd, &mut pixmap);
    }

    pixmap
}

fn render_command(cmd: &DisplayCommand, pixmap: &mut tiny_skia::Pixmap) {
    match cmd {
        DisplayCommand::SolidRect(color, rect) => {
            let mut pb = tiny_skia::Paint::default();
            pb.set_color_rgba8(
                (color.r * 255.0) as u8,
                (color.g * 255.0) as u8,
                (color.b * 255.0) as u8,
                (color.a * 255.0) as u8,
            );

            fill_rect_safe(pixmap, rect.x, rect.y, rect.width, rect.height, &pb);
        }
        DisplayCommand::Text {
            text,
            color,
            x,
            y,
            font_size,
            line_height,
            max_width,
            text_align,
        } => {
            draw_text(
                pixmap,
                text,
                *x,
                *y,
                *max_width,
                *font_size,
                *line_height,
                *color,
                *text_align,
            );
        }
        DisplayCommand::Border {
            rect,
            top_width,
            right_width,
            bottom_width,
            left_width,
            top_color,
            right_color,
            bottom_color,
            left_color,
        } => {
            let x = rect.x;
            let y = rect.y;
            let w = rect.width;
            let h = rect.height;

            if *top_width > 0.0 && top_color.a > 0.0 {
                fill_colored_rect(pixmap, x, y, w, *top_width, *top_color);
            }
            if *right_width > 0.0 && right_color.a > 0.0 {
                fill_colored_rect(
                    pixmap,
                    x + w - *right_width,
                    y,
                    *right_width,
                    h,
                    *right_color,
                );
            }
            if *bottom_width > 0.0 && bottom_color.a > 0.0 {
                fill_colored_rect(
                    pixmap,
                    x,
                    y + h - *bottom_width,
                    w,
                    *bottom_width,
                    *bottom_color,
                );
            }
            if *left_width > 0.0 && left_color.a > 0.0 {
                fill_colored_rect(pixmap, x, y, *left_width, h, *left_color);
            }
        }
        DisplayCommand::Image { rect } => {
            // Resim placeholder - mavi dikdörtgen
            let mut pb = tiny_skia::Paint::default();
            pb.set_color_rgba8(100, 150, 255, 200);
            fill_rect_safe(pixmap, rect.x, rect.y, rect.width, rect.height, &pb);
        }
    }
}

const FIT_TEXT_CACHE_MAX_ENTRIES: usize = 512;
const FIT_TEXT_CACHE_MAX_TEXT_LEN: usize = 4096;

struct FitTextCacheEntry {
    fitted: String,
    last_used: u64,
}

struct FitTextCache {
    buckets: HashMap<(u32, u32), HashMap<String, FitTextCacheEntry>>,
    len: usize,
    clock: u64,
    max_entries: usize,
    #[cfg(test)]
    hits: u64,
    #[cfg(test)]
    misses: u64,
}

impl FitTextCache {
    fn new(max_entries: usize) -> Self {
        Self {
            buckets: HashMap::new(),
            len: 0,
            clock: 0,
            max_entries,
            #[cfg(test)]
            hits: 0,
            #[cfg(test)]
            misses: 0,
        }
    }

    #[inline]
    fn canonical_f32_bits(value: f32) -> u32 {
        if value == 0.0 {
            0.0_f32.to_bits()
        } else {
            value.to_bits()
        }
    }

    #[inline]
    fn bucket_key(font_size: f32, max_width: f32) -> (u32, u32) {
        (
            Self::canonical_f32_bits(font_size.max(1.0)),
            Self::canonical_f32_bits(max_width),
        )
    }

    fn get(&mut self, text: &str, font_size: f32, max_width: f32) -> Option<String> {
        let key = Self::bucket_key(font_size, max_width);
        if let Some(bucket) = self.buckets.get_mut(&key) {
            if let Some(entry) = bucket.get_mut(text) {
                self.clock = self.clock.wrapping_add(1);
                entry.last_used = self.clock;
                #[cfg(test)]
                {
                    self.hits = self.hits.saturating_add(1);
                }
                return Some(entry.fitted.clone());
            }
        }
        #[cfg(test)]
        {
            self.misses = self.misses.saturating_add(1);
        }
        None
    }

    fn insert(&mut self, text: &str, font_size: f32, max_width: f32, fitted: String) {
        if self.max_entries == 0 || text.len() > FIT_TEXT_CACHE_MAX_TEXT_LEN {
            return;
        }
        let key = Self::bucket_key(font_size, max_width);
        self.clock = self.clock.wrapping_add(1);
        let stamp = self.clock;

        if let Some(bucket) = self.buckets.get_mut(&key) {
            if let Some(existing) = bucket.get_mut(text) {
                existing.fitted = fitted;
                existing.last_used = stamp;
                return;
            }
        }

        if self.len >= self.max_entries {
            self.evict_oldest();
        }

        let bucket = self.buckets.entry(key).or_default();
        if bucket
            .insert(
                text.to_string(),
                FitTextCacheEntry {
                    fitted,
                    last_used: stamp,
                },
            )
            .is_none()
        {
            self.len += 1;
        }
    }

    fn evict_oldest(&mut self) {
        let victim = {
            let mut oldest: Option<((u32, u32), &str, u64)> = None;
            for (&outer, bucket) in &self.buckets {
                for (inner, entry) in bucket {
                    if oldest.is_none_or(|(_, _, ts)| entry.last_used < ts) {
                        oldest = Some((outer, inner.as_str(), entry.last_used));
                    }
                }
            }
            oldest.map(|(outer, inner, _)| (outer, inner.to_string()))
        };

        if let Some((outer, inner)) = victim {
            let remove_bucket = if let Some(bucket) = self.buckets.get_mut(&outer) {
                if bucket.remove(&inner).is_some() {
                    self.len = self.len.saturating_sub(1);
                }
                bucket.is_empty()
            } else {
                false
            };
            if remove_bucket {
                self.buckets.remove(&outer);
            }
        }
    }
}

const STATIC_LABEL_CACHE_DEFAULT_ENABLED: bool = true;
const STATIC_LABEL_CACHE_MAX_ENTRIES: usize = 512;
const STATIC_LABEL_CACHE_MAX_BYTES: usize = 4 * 1024 * 1024;
const STATIC_LABEL_CACHE_MAP_OVERHEAD: usize = 64;

/// Yalnızca sabit kabuk etiketleri önbelleğe alınabilir; kullanıcı verisi (URL, sekme başlığı,
/// dosya adı, parola, arama sorgusu vb.) hiçbir koşulda bu önbelleğe girmez.
/// Dizi UTF-8 kod noktası sırasına göre artandır (`binary_search`).
const STATIC_SHELL_LABELS: &[&str] = &[
    "Araçlar ve işlemler",
    "Ayarlar",
    "Açık",
    "Açık · sol kenar şeridi",
    "Başarısız · tamamlanamadı",
    "Bitenleri listeden sil",
    "Bu medya oynatılamıyor",
    "Bu video resim içinde resimi desteklemiyor",
    "Ctrl+,",
    "Ctrl+Alt+Del",
    "Ctrl+F",
    "Ctrl+J",
    "Ctrl+Y",
    "Değiştir…",
    "Dikey sekmeler",
    "Doldur",
    "Dosya diskte bulunamadı",
    "Dosya yolu kayıtlı değil",
    "Duraklatıldı",
    "Geçmiş",
    "Gizli sekme indirmeleri listeye eklenmez",
    "Görünüm ve indirme klasörü",
    "Güvenlik ve TLS",
    "Hakkında",
    "Henüz indirme kaydı yok",
    "Henüz indirme yok",
    "Hızlı Ayarlar",
    "Kapalı · üst sekme çubuğu",
    "Kapat",
    "Kasayı Aç",
    "Kesildi",
    "Klasörde göster",
    "Koyu",
    "Medya kontrolleri",
    "OxiShield Kalkanı",
    "OxiVault Şifre Kasası",
    "Oynatma başladığında kontroller burada görünür",
    "Oynatma durumu değiştirilemedi",
    "Oynatmayı başlatmak için kaynak sekmede tıklama gerekiyor",
    "Oynatıcı kapandı veya değişti; medya listesi güncellendi",
    "Performans",
    "Profiliniz",
    "Reddet",
    "Sayfada bul",
    "Sayfada bul...",
    "Sekme sessizde",
    "Sekmeyi sabitle",
    "Ses",
    "Ses durumu değiştirilemedi",
    "Ses oynuyor",
    "Sessiz",
    "Sistem",
    "Sonuç yok",
    "Tamamlandı",
    "Tarama verilerini sil",
    "Tema",
    "Tüm ayarlar",
    "Tüm indirmeler · Ctrl+J",
    "Tüm yer imlerini yönet...",
    "Uzantılar",
    "Varsayılan",
    "Video",
    "Video henüz PiP için hazır değil",
    "Video oynuyor",
    "WebView2 PiP için kullanıcı tıklaması gerektiriyor; sekmeye dönüp videodan açın",
    "Yakınlaştır",
    "Yeni sekme",
    "Yer imleri çubuğu",
    "Çerez yönetimi",
    "Çıkış",
    "Özel",
    "İndirdiğiniz dosyalar burada canlı görünür",
    "İndirilenler",
    "İndiriliyor · ilerleme bilinmiyor",
    "İndirme klasörü",
    "İptal",
    "İptal edildi",
    "Şu anda oynatılan video veya ses yok",
];

#[inline]
fn lookup_static_shell_label(text: &str) -> Option<&'static str> {
    STATIC_SHELL_LABELS
        .binary_search(&text)
        .ok()
        .map(|idx| STATIC_SHELL_LABELS[idx])
}

#[inline]
fn canonical_f32_bits(value: f32) -> u32 {
    if value == 0.0 {
        0.0_f32.to_bits()
    } else {
        value.to_bits()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ShapedTextKey {
    text: &'static str,
    family: Option<&'static str>,
    font_size_bits: u32,
    line_height_bits: u32,
    max_width_bits: u32,
    scale_bits: u32,
    text_align: u8,
}

struct CachedLayoutRun {
    line_y: f32,
    glyphs: Vec<LayoutGlyph>,
}

struct CachedLayoutEntry {
    runs: Vec<CachedLayoutRun>,
    approx_bytes: usize,
    last_used: u64,
}

struct StaticLabelLayoutCache {
    entries: HashMap<ShapedTextKey, CachedLayoutEntry>,
    total_bytes: usize,
    clock: u64,
    max_entries: usize,
    max_bytes: usize,
    enabled: bool,
    #[cfg(test)]
    hits: u64,
    #[cfg(test)]
    misses: u64,
    #[cfg(test)]
    bypasses: u64,
    #[cfg(test)]
    evictions: u64,
}

impl StaticLabelLayoutCache {
    fn new(max_entries: usize, max_bytes: usize, enabled: bool) -> Self {
        Self {
            entries: HashMap::new(),
            total_bytes: 0,
            clock: 0,
            max_entries,
            max_bytes,
            enabled,
            #[cfg(test)]
            hits: 0,
            #[cfg(test)]
            misses: 0,
            #[cfg(test)]
            bypasses: 0,
            #[cfg(test)]
            evictions: 0,
        }
    }

    fn estimate_entry_bytes(runs: &[CachedLayoutRun]) -> usize {
        let runs_bytes = runs.len().saturating_mul(std::mem::size_of::<CachedLayoutRun>());
        let glyph_bytes = runs.iter().fold(0_usize, |acc, run| {
            acc.saturating_add(run.glyphs.len().saturating_mul(std::mem::size_of::<LayoutGlyph>()))
        });
        std::mem::size_of::<ShapedTextKey>()
            .saturating_add(std::mem::size_of::<CachedLayoutEntry>())
            .saturating_add(STATIC_LABEL_CACHE_MAP_OVERHEAD)
            .saturating_add(runs_bytes)
            .saturating_add(glyph_bytes)
    }

    fn get(&mut self, key: &ShapedTextKey) -> Option<&[CachedLayoutRun]> {
        if !self.enabled {
            return None;
        }
        if let Some(entry) = self.entries.get_mut(key) {
            self.clock = self.clock.wrapping_add(1);
            entry.last_used = self.clock;
            #[cfg(test)]
            {
                self.hits = self.hits.saturating_add(1);
            }
            return Some(&entry.runs);
        }
        #[cfg(test)]
        {
            self.misses = self.misses.saturating_add(1);
        }
        None
    }

    fn insert(&mut self, key: ShapedTextKey, mut runs: Vec<CachedLayoutRun>) {
        if !self.enabled || self.max_entries == 0 || self.max_bytes == 0 {
            return;
        }
        for run in &mut runs {
            run.glyphs.shrink_to_fit();
        }
        runs.shrink_to_fit();
        let approx_bytes = Self::estimate_entry_bytes(&runs);
        if approx_bytes > self.max_bytes {
            return;
        }

        if let Some(existing) = self.entries.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(existing.approx_bytes);
        }

        while self.entries.len() >= self.max_entries
            || self.total_bytes.saturating_add(approx_bytes) > self.max_bytes
        {
            if !self.evict_oldest() {
                return;
            }
        }

        self.clock = self.clock.wrapping_add(1);
        self.total_bytes = self.total_bytes.saturating_add(approx_bytes);
        self.entries.insert(
            key,
            CachedLayoutEntry {
                runs,
                approx_bytes,
                last_used: self.clock,
            },
        );
    }

    fn evict_oldest(&mut self) -> bool {
        let victim = self
            .entries
            .iter()
            .min_by_key(|(_, entry)| entry.last_used)
            .map(|(key, _)| *key);
        if let Some(key) = victim {
            if let Some(removed) = self.entries.remove(&key) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.approx_bytes);
                #[cfg(test)]
                {
                    self.evictions = self.evictions.saturating_add(1);
                }
                return true;
            }
        }
        false
    }

    #[cfg(test)]
    fn clear(&mut self) {
        self.entries.clear();
        self.total_bytes = 0;
        self.clock = 0;
    }
}

#[cfg(test)]
static TEXT_ENGINE_INIT_NS: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct DrawTextProfile {
    pub buffer_new_ns: u128,
    pub shape_ns: u128,
    pub raster_blit_ns: u128,
    pub total_ns: u128,
    pub glyph_count: usize,
    pub cache_hit: bool,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct StaticLabelCacheStats {
    pub enabled: bool,
    pub entries: usize,
    pub bytes: usize,
    pub layout_glyph_size: usize,
    pub hits: u64,
    pub misses: u64,
    pub bypasses: u64,
    pub evictions: u64,
}

struct TextEngine {
    font_system: FontSystem,
    swash_cache: SwashCache,
    preferred_family: Option<&'static str>,
    fit_text_cache: FitTextCache,
    static_label_cache: StaticLabelLayoutCache,
}

impl TextEngine {
    fn new() -> Self {
        let font_system = FontSystem::new();
        let swash_cache = SwashCache::new();

        #[cfg(target_os = "windows")]
        const PREFERRED_FAMILIES: &[&str] = &["Segoe UI Variable Text", "Segoe UI"];
        #[cfg(not(target_os = "windows"))]
        const PREFERRED_FAMILIES: &[&str] = &["Helvetica Neue"];

        let preferred_family = PREFERRED_FAMILIES.iter().copied().find(|target| {
            font_system.db().faces().any(|face| {
                face.families
                    .iter()
                    .any(|(name, _)| name.eq_ignore_ascii_case(target))
            })
        });

        Self {
            font_system,
            swash_cache,
            preferred_family,
            fit_text_cache: FitTextCache::new(FIT_TEXT_CACHE_MAX_ENTRIES),
            static_label_cache: StaticLabelLayoutCache::new(
                STATIC_LABEL_CACHE_MAX_ENTRIES,
                STATIC_LABEL_CACHE_MAX_BYTES,
                STATIC_LABEL_CACHE_DEFAULT_ENABLED,
            ),
        }
    }

    fn preferred_attrs(&self) -> Attrs<'static> {
        let family = self
            .preferred_family
            .map(Family::Name)
            .unwrap_or(Family::SansSerif);
        Attrs::new().family(family)
    }
}

fn text_engine() -> &'static Mutex<TextEngine> {
    static ENGINE: OnceLock<Mutex<TextEngine>> = OnceLock::new();
    ENGINE.get_or_init(|| {
        #[cfg(test)]
        let start = Instant::now();
        let engine = TextEngine::new();
        #[cfg(test)]
        {
            let elapsed = start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
            TEXT_ENGINE_INIT_NS.store(elapsed.max(1), Ordering::Relaxed);
        }
        Mutex::new(engine)
    })
}

#[inline]
fn text_align_key(text_align: TextAlign) -> u8 {
    match text_align {
        TextAlign::Left => 0,
        TextAlign::Center => 1,
        TextAlign::Right => 2,
        TextAlign::Justify => 3,
    }
}

fn to_cosmic_align(text_align: TextAlign) -> Option<Align> {
    Some(match text_align {
        TextAlign::Left => Align::Left,
        TextAlign::Center => Align::Center,
        TextAlign::Right => Align::Right,
        TextAlign::Justify => Align::Justified,
    })
}

fn draw_cached_runs(
    pixmap: &mut tiny_skia::Pixmap,
    font_system: &mut FontSystem,
    swash_cache: &mut SwashCache,
    runs: &[CachedLayoutRun],
    x: f32,
    y: f32,
    scale: f32,
    color: Color,
) -> usize {
    let mut glyph_count = 0_usize;
    for run in runs {
        for glyph in &run.glyphs {
            let physical = glyph.physical((x, y + run.line_y), scale);
            let glyph_color = glyph
                .color_opt
                .map_or(color, |c| Color::new(c.r(), c.g(), c.b(), c.a()));
            let Some(image) = swash_cache
                .get_image(font_system, physical.cache_key)
                .as_ref()
            else {
                continue;
            };
            blit_swash_image(pixmap, image, physical.x, physical.y, glyph_color);
            glyph_count += 1;
        }
    }
    glyph_count
}

fn draw_text_with_scale(
    engine: &Mutex<TextEngine>,
    pixmap: &mut tiny_skia::Pixmap,
    text: &str,
    x: f32,
    y: f32,
    max_width: f32,
    font_size: f32,
    line_height: f32,
    scale: f32,
    color: Color,
    text_align: TextAlign,
) {
    if text.is_empty()
        || !x.is_finite()
        || !y.is_finite()
        || !max_width.is_finite()
        || max_width <= 0.0
        || !font_size.is_finite()
        || !scale.is_finite()
        || scale <= 0.0
    {
        return;
    }

    let font_size = font_size.max(1.0);
    let line_height = if line_height.is_finite() {
        line_height.max(font_size * 1.05)
    } else {
        font_size * 1.25
    };
    let metrics = Metrics::new(font_size, line_height);
    let cosmic_align = to_cosmic_align(text_align);

    let mut engine = engine.lock().unwrap_or_else(|e| e.into_inner());
    let attrs = engine.preferred_attrs();
    let family = engine.preferred_family;
    let TextEngine {
        ref mut font_system,
        ref mut swash_cache,
        ref mut static_label_cache,
        ..
    } = *engine;

    let cache_key = if static_label_cache.enabled {
        lookup_static_shell_label(text).map(|static_text| ShapedTextKey {
            text: static_text,
            family,
            font_size_bits: canonical_f32_bits(font_size),
            line_height_bits: canonical_f32_bits(line_height),
            max_width_bits: canonical_f32_bits(max_width),
            scale_bits: canonical_f32_bits(scale),
            text_align: text_align_key(text_align),
        })
    } else {
        None
    };

    if let Some(key) = cache_key {
        if let Some(runs) = static_label_cache.get(&key) {
            draw_cached_runs(pixmap, font_system, swash_cache, runs, x, y, scale, color);
            return;
        }
    } else {
        #[cfg(test)]
        if static_label_cache.enabled {
            static_label_cache.bypasses = static_label_cache.bypasses.saturating_add(1);
        }
    }

    let mut buffer = Buffer::new(font_system, metrics);
    {
        let mut borrowed = buffer.borrow_with(font_system);
        borrowed.set_wrap(Wrap::Word);
        borrowed.set_size(Some(max_width), None);
        borrowed.set_text(text, &attrs, Shaping::Advanced, cosmic_align);
        borrowed.shape_until_scroll(true);
    }

    if let Some(key) = cache_key {
        let runs: Vec<CachedLayoutRun> = buffer
            .layout_runs()
            .map(|run| CachedLayoutRun {
                line_y: run.line_y,
                glyphs: run.glyphs.to_vec(),
            })
            .collect();
        draw_cached_runs(pixmap, font_system, swash_cache, &runs, x, y, scale, color);
        static_label_cache.insert(key, runs);
        return;
    }

    for run in buffer.layout_runs() {
        for glyph in run.glyphs.iter() {
            let physical = glyph.physical((x, y + run.line_y), scale);
            let glyph_color = glyph
                .color_opt
                .map_or(color, |c| Color::new(c.r(), c.g(), c.b(), c.a()));
            let Some(image) = swash_cache
                .get_image(font_system, physical.cache_key)
                .as_ref()
            else {
                continue;
            };
            blit_swash_image(pixmap, image, physical.x, physical.y, glyph_color);
        }
    }
}

fn draw_text(
    pixmap: &mut tiny_skia::Pixmap,
    text: &str,
    x: f32,
    y: f32,
    max_width: f32,
    font_size: f32,
    line_height: f32,
    color: Color,
    text_align: TextAlign,
) {
    draw_text_with_scale(
        text_engine(),
        pixmap,
        text,
        x,
        y,
        max_width,
        font_size,
        line_height,
        1.0,
        color,
        text_align,
    );
}

#[cfg(test)]
pub(crate) fn text_engine_init_ns() -> u64 {
    TEXT_ENGINE_INIT_NS.load(Ordering::Relaxed)
}

#[cfg(test)]
pub(crate) fn set_static_label_cache_enabled(enabled: bool) {
    let mut engine = text_engine().lock().unwrap_or_else(|e| e.into_inner());
    engine.static_label_cache.enabled = enabled;
}

#[cfg(test)]
pub(crate) fn clear_static_label_cache() {
    let mut engine = text_engine().lock().unwrap_or_else(|e| e.into_inner());
    engine.static_label_cache.clear();
}

#[cfg(test)]
pub(crate) fn reset_static_label_cache_stats() {
    let mut engine = text_engine().lock().unwrap_or_else(|e| e.into_inner());
    engine.static_label_cache.hits = 0;
    engine.static_label_cache.misses = 0;
    engine.static_label_cache.bypasses = 0;
    engine.static_label_cache.evictions = 0;
}

#[cfg(test)]
pub(crate) fn static_label_cache_stats() -> StaticLabelCacheStats {
    let engine = text_engine().lock().unwrap_or_else(|e| e.into_inner());
    cache_stats_for(&engine.static_label_cache)
}

#[cfg(test)]
fn cache_stats_for(c: &StaticLabelLayoutCache) -> StaticLabelCacheStats {
    StaticLabelCacheStats {
        enabled: c.enabled,
        entries: c.entries.len(),
        bytes: c.total_bytes,
        layout_glyph_size: std::mem::size_of::<LayoutGlyph>(),
        hits: c.hits,
        misses: c.misses,
        bypasses: c.bypasses,
        evictions: c.evictions,
    }
}

#[cfg(test)]
pub(crate) fn draw_ui_text_profiled(
    pixmap: &mut tiny_skia::Pixmap,
    text: &str,
    x: f32,
    y: f32,
    max_width: f32,
    font_size: f32,
    scale: f32,
    color: Color,
    text_align: TextAlign,
) -> DrawTextProfile {
    let total_start = Instant::now();
    if text.is_empty()
        || !x.is_finite()
        || !y.is_finite()
        || !max_width.is_finite()
        || max_width <= 0.0
        || !font_size.is_finite()
        || !scale.is_finite()
        || scale <= 0.0
    {
        return DrawTextProfile::default();
    }

    let font_size = font_size.max(1.0);
    let line_height = font_size * 1.25;
    let metrics = Metrics::new(font_size, line_height);
    let cosmic_align = to_cosmic_align(text_align);

    let mut engine = text_engine().lock().unwrap_or_else(|e| e.into_inner());
    let attrs = engine.preferred_attrs();
    let family = engine.preferred_family;
    let TextEngine {
        ref mut font_system,
        ref mut swash_cache,
        ref mut static_label_cache,
        ..
    } = *engine;

    let cache_key = if static_label_cache.enabled {
        lookup_static_shell_label(text).map(|static_text| ShapedTextKey {
            text: static_text,
            family,
            font_size_bits: canonical_f32_bits(font_size),
            line_height_bits: canonical_f32_bits(line_height),
            max_width_bits: canonical_f32_bits(max_width),
            scale_bits: canonical_f32_bits(scale),
            text_align: text_align_key(text_align),
        })
    } else {
        None
    };

    if let Some(key) = cache_key {
        if let Some(runs) = static_label_cache.get(&key) {
            let raster_start = Instant::now();
            let glyph_count =
                draw_cached_runs(pixmap, font_system, swash_cache, runs, x, y, scale, color);
            let raster_blit_ns = raster_start.elapsed().as_nanos();
            return DrawTextProfile {
                buffer_new_ns: 0,
                shape_ns: 0,
                raster_blit_ns,
                total_ns: total_start.elapsed().as_nanos(),
                glyph_count,
                cache_hit: true,
            };
        }
    } else if static_label_cache.enabled {
        static_label_cache.bypasses = static_label_cache.bypasses.saturating_add(1);
    }

    let buf_start = Instant::now();
    let mut buffer = Buffer::new(font_system, metrics);
    let buffer_new_ns = buf_start.elapsed().as_nanos();

    let shape_start = Instant::now();
    {
        let mut borrowed = buffer.borrow_with(font_system);
        borrowed.set_wrap(Wrap::Word);
        borrowed.set_size(Some(max_width), None);
        borrowed.set_text(text, &attrs, Shaping::Advanced, cosmic_align);
        borrowed.shape_until_scroll(true);
    }
    let shape_ns = shape_start.elapsed().as_nanos();

    let raster_start = Instant::now();
    let glyph_count = if let Some(key) = cache_key {
        let runs: Vec<CachedLayoutRun> = buffer
            .layout_runs()
            .map(|run| CachedLayoutRun {
                line_y: run.line_y,
                glyphs: run.glyphs.to_vec(),
            })
            .collect();
        let count = draw_cached_runs(pixmap, font_system, swash_cache, &runs, x, y, scale, color);
        static_label_cache.insert(key, runs);
        count
    } else {
        let mut count = 0_usize;
        for run in buffer.layout_runs() {
            for glyph in run.glyphs.iter() {
                let physical = glyph.physical((x, y + run.line_y), scale);
                let glyph_color = glyph
                    .color_opt
                    .map_or(color, |c| Color::new(c.r(), c.g(), c.b(), c.a()));
                let Some(image) = swash_cache
                    .get_image(font_system, physical.cache_key)
                    .as_ref()
                else {
                    continue;
                };
                blit_swash_image(pixmap, image, physical.x, physical.y, glyph_color);
                count += 1;
            }
        }
        count
    };
    let raster_blit_ns = raster_start.elapsed().as_nanos();

    DrawTextProfile {
        buffer_new_ns,
        shape_ns,
        raster_blit_ns,
        total_ns: total_start.elapsed().as_nanos(),
        glyph_count,
        cache_hit: false,
    }
}

pub fn draw_ui_text(
    pixmap: &mut tiny_skia::Pixmap,
    text: &str,
    x: f32,
    y: f32,
    max_width: f32,
    font_size: f32,
    color: Color,
    text_align: TextAlign,
) {
    draw_text(
        pixmap,
        text,
        x,
        y,
        max_width,
        font_size,
        font_size * 1.25,
        color,
        text_align,
    );
}

fn measure_buffer_width(
    font_system: &mut FontSystem,
    attrs: &Attrs<'_>,
    text: &str,
    font_size: f32,
) -> f32 {
    if text.is_empty() || !font_size.is_finite() {
        return 0.0;
    }
    let font_size = font_size.max(1.0);
    let metrics = Metrics::new(font_size, font_size * 1.25);
    let mut buffer = Buffer::new(font_system, metrics);
    {
        let mut borrowed = buffer.borrow_with(font_system);
        borrowed.set_wrap(Wrap::None);
        borrowed.set_size(None, None);
        borrowed.set_text(text, attrs, Shaping::Advanced, None);
        borrowed.shape_until_scroll(true);
    }

    buffer
        .layout_runs()
        .map(|run| {
            let glyph_end = run
                .glyphs
                .iter()
                .map(|g| g.x + g.w)
                .fold(0.0_f32, f32::max);
            run.line_w.max(glyph_end)
        })
        .fold(0.0_f32, f32::max)
}

pub fn measure_ui_text_width(text: &str, font_size: f32) -> f32 {
    if text.is_empty() || !font_size.is_finite() {
        return 0.0;
    }
    let mut engine = text_engine().lock().unwrap_or_else(|e| e.into_inner());
    let attrs = engine.preferred_attrs();
    measure_buffer_width(&mut engine.font_system, &attrs, text, font_size)
}

/// Metni verilen genişliğe `cosmic-text` şekillendirmesiyle sığdırır, taşarsa sonuna `…` ekler.
/// Sonuçlar metin, genişlik ve yazı tipi boyutu/ölçeğine göre sınırlı bir önbellekte tutulur.
pub fn fit_text_exact(text: &str, font_size: f32, max_width: f32) -> String {
    if text.is_empty() || !max_width.is_finite() || max_width <= 0.0 || !font_size.is_finite() {
        return String::new();
    }

    let cacheable = text.len() <= FIT_TEXT_CACHE_MAX_TEXT_LEN;
    let mut engine = text_engine().lock().unwrap_or_else(|e| e.into_inner());
    if cacheable {
        if let Some(cached) = engine.fit_text_cache.get(text, font_size, max_width) {
            return cached;
        }
    }
    let attrs = engine.preferred_attrs();
    let TextEngine {
        ref mut font_system,
        ref mut fit_text_cache,
        ..
    } = *engine;

    let out = if measure_buffer_width(font_system, &attrs, text, font_size) <= max_width {
        text.to_string()
    } else {
        let ellipsis = '…';
        if measure_buffer_width(font_system, &attrs, "…", font_size) > max_width {
            String::new()
        } else {
            let mut boundaries: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
            boundaries.push(text.len());
            let mut lo = 0_usize;
            let mut hi = boundaries.len() - 1;
            let mut best_end = 0_usize;
            let mut candidate = String::with_capacity(text.len() + ellipsis.len_utf8());

            while lo <= hi {
                let mid = lo + (hi - lo) / 2;
                let byte_end = boundaries[mid];
                candidate.clear();
                candidate.push_str(&text[..byte_end]);
                candidate.push(ellipsis);
                let width = measure_buffer_width(font_system, &attrs, &candidate, font_size);
                if width <= max_width {
                    best_end = byte_end;
                    lo = mid + 1;
                } else if mid == 0 {
                    break;
                } else {
                    hi = mid - 1;
                }
            }

            let mut fitted = String::with_capacity(best_end + ellipsis.len_utf8());
            fitted.push_str(&text[..best_end]);
            fitted.push(ellipsis);
            fitted
        }
    };

    if cacheable {
        fit_text_cache.insert(text, font_size, max_width, out.clone());
    }
    out
}

fn blit_swash_image(
    pixmap: &mut tiny_skia::Pixmap,
    image: &SwashImage,
    physical_x: i32,
    physical_y: i32,
    color: Color,
) {
    let width = image.placement.width as usize;
    let height = image.placement.height as usize;
    if width == 0 || height == 0 {
        return;
    }

    let base_x = physical_x + image.placement.left;
    let base_y = physical_y - image.placement.top;

    match image.content {
        SwashContent::Mask => {
            let needed = width.saturating_mul(height);
            if image.data.len() < needed {
                return;
            }
            for oy in 0..height {
                let row_offset = oy * width;
                for ox in 0..width {
                    let coverage = image.data[row_offset + ox] as f32 / 255.0;
                    if coverage > 0.0 {
                        blend_pixel(
                            pixmap,
                            base_x + ox as i32,
                            base_y + oy as i32,
                            color,
                            coverage,
                        );
                    }
                }
            }
        }
        SwashContent::SubpixelMask => {
            let needed = width.saturating_mul(height).saturating_mul(4);
            if image.data.len() < needed {
                return;
            }
            for oy in 0..height {
                let row_offset = oy * width * 4;
                for ox in 0..width {
                    let i = row_offset + ox * 4;
                    let cov_r = image.data[i] as f32 / 255.0;
                    let cov_g = image.data[i + 1] as f32 / 255.0;
                    let cov_b = image.data[i + 2] as f32 / 255.0;
                    if cov_r > 0.0 || cov_g > 0.0 || cov_b > 0.0 {
                        blend_subpixel_pixel(
                            pixmap,
                            base_x + ox as i32,
                            base_y + oy as i32,
                            color,
                            cov_r,
                            cov_g,
                            cov_b,
                        );
                    }
                }
            }
        }
        SwashContent::Color => {
            let needed = width.saturating_mul(height).saturating_mul(4);
            if image.data.len() < needed {
                return;
            }
            for oy in 0..height {
                let row_offset = oy * width * 4;
                for ox in 0..width {
                    let i = row_offset + ox * 4;
                    let a = image.data[i + 3];
                    if a > 0 {
                        blend_rgba_pixel(
                            pixmap,
                            base_x + ox as i32,
                            base_y + oy as i32,
                            image.data[i],
                            image.data[i + 1],
                            image.data[i + 2],
                            a,
                        );
                    }
                }
            }
        }
    }
}

fn adjust_coverage(color: Color, coverage: f32) -> f32 {
    let is_dark_ink = (color.r + color.g + color.b) < 1.5;
    let clamped = coverage.clamp(0.0, 1.0);
    if is_dark_ink {
        clamped.powf(0.76)
    } else {
        clamped
    }
}

fn blend_pixel(pixmap: &mut tiny_skia::Pixmap, x: i32, y: i32, color: Color, coverage: f32) {
    if x < 0 || y < 0 {
        return;
    }

    let width = pixmap.width();
    let height = pixmap.height();
    let x = x as u32;
    let y = y as u32;
    if x >= width || y >= height {
        return;
    }

    let alpha = (color.a * adjust_coverage(color, coverage)).clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return;
    }

    let idx = ((y * width + x) as usize) * 4;
    let data = pixmap.data_mut();
    let dst_r = data[idx] as f32 / 255.0;
    let dst_g = data[idx + 1] as f32 / 255.0;
    let dst_b = data[idx + 2] as f32 / 255.0;
    let inv_alpha = 1.0 - alpha;

    data[idx] = ((color.r * alpha + dst_r * inv_alpha) * 255.0).round() as u8;
    data[idx + 1] = ((color.g * alpha + dst_g * inv_alpha) * 255.0).round() as u8;
    data[idx + 2] = ((color.b * alpha + dst_b * inv_alpha) * 255.0).round() as u8;
    data[idx + 3] = 255;
}

fn blend_subpixel_pixel(
    pixmap: &mut tiny_skia::Pixmap,
    x: i32,
    y: i32,
    color: Color,
    cov_r: f32,
    cov_g: f32,
    cov_b: f32,
) {
    if x < 0 || y < 0 {
        return;
    }

    let width = pixmap.width();
    let height = pixmap.height();
    let x = x as u32;
    let y = y as u32;
    if x >= width || y >= height {
        return;
    }

    let ar = (color.a * adjust_coverage(color, cov_r)).clamp(0.0, 1.0);
    let ag = (color.a * adjust_coverage(color, cov_g)).clamp(0.0, 1.0);
    let ab = (color.a * adjust_coverage(color, cov_b)).clamp(0.0, 1.0);
    if ar <= 0.0 && ag <= 0.0 && ab <= 0.0 {
        return;
    }

    let idx = ((y * width + x) as usize) * 4;
    let data = pixmap.data_mut();
    let dst_r = data[idx] as f32 / 255.0;
    let dst_g = data[idx + 1] as f32 / 255.0;
    let dst_b = data[idx + 2] as f32 / 255.0;

    data[idx] = ((color.r * ar + dst_r * (1.0 - ar)) * 255.0).round() as u8;
    data[idx + 1] = ((color.g * ag + dst_g * (1.0 - ag)) * 255.0).round() as u8;
    data[idx + 2] = ((color.b * ab + dst_b * (1.0 - ab)) * 255.0).round() as u8;
    data[idx + 3] = 255;
}

fn blend_rgba_pixel(pixmap: &mut tiny_skia::Pixmap, x: i32, y: i32, r: u8, g: u8, b: u8, a: u8) {
    if x < 0 || y < 0 || a == 0 {
        return;
    }

    let width = pixmap.width();
    let height = pixmap.height();
    let x = x as u32;
    let y = y as u32;
    if x >= width || y >= height {
        return;
    }

    let alpha = a as f32 / 255.0;
    let inv_alpha = 1.0 - alpha;
    let idx = ((y * width + x) as usize) * 4;
    let data = pixmap.data_mut();
    let dst_r = data[idx] as f32 / 255.0;
    let dst_g = data[idx + 1] as f32 / 255.0;
    let dst_b = data[idx + 2] as f32 / 255.0;

    data[idx] = (((r as f32 / 255.0) * alpha + dst_r * inv_alpha) * 255.0).round() as u8;
    data[idx + 1] = (((g as f32 / 255.0) * alpha + dst_g * inv_alpha) * 255.0).round() as u8;
    data[idx + 2] = (((b as f32 / 255.0) * alpha + dst_b * inv_alpha) * 255.0).round() as u8;
    data[idx + 3] = 255;
}

fn fill_colored_rect(
    pixmap: &mut tiny_skia::Pixmap,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    color: Color,
) {
    let mut pb = tiny_skia::Paint::default();
    pb.set_color_rgba8(
        (color.r * 255.0) as u8,
        (color.g * 255.0) as u8,
        (color.b * 255.0) as u8,
        (color.a * 255.0) as u8,
    );
    fill_rect_safe(pixmap, x, y, width, height, &pb);
}

pub fn fill_solid_rect(
    pixmap: &mut tiny_skia::Pixmap,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    color: Color,
) {
    fill_colored_rect(pixmap, x, y, width, height, color);
}

fn build_rounded_rect_path(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radius: f32,
    round_bottom: bool,
) -> Option<tiny_skia::Path> {
    let r = if round_bottom {
        radius.min(width * 0.5).min(height * 0.5).max(0.0)
    } else {
        radius.min(width * 0.5).min(height).max(0.0)
    };
    let mut pb = tiny_skia::PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + width - r, y);
    pb.quad_to(x + width, y, x + width, y + r);
    if round_bottom {
        pb.line_to(x + width, y + height - r);
        pb.quad_to(x + width, y + height, x + width - r, y + height);
        pb.line_to(x + r, y + height);
        pb.quad_to(x, y + height, x, y + height - r);
    } else {
        pb.line_to(x + width, y + height);
        pb.line_to(x, y + height);
    }
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

fn color_paint(color: Color, anti_alias: bool) -> tiny_skia::Paint<'static> {
    let mut paint = tiny_skia::Paint::default();
    paint.anti_alias = anti_alias;
    paint.set_color_rgba8(
        (color.r.clamp(0.0, 1.0) * 255.0) as u8,
        (color.g.clamp(0.0, 1.0) * 255.0) as u8,
        (color.b.clamp(0.0, 1.0) * 255.0) as u8,
        (color.a.clamp(0.0, 1.0) * 255.0) as u8,
    );
    paint
}

pub fn fill_rounded_rect(
    pixmap: &mut tiny_skia::Pixmap,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radius: f32,
    color: Color,
) {
    if width <= 0.0 || height <= 0.0 {
        return;
    }
    if radius <= 0.0 {
        fill_solid_rect(pixmap, x, y, width, height, color);
        return;
    }
    if let Some(path) = build_rounded_rect_path(x, y, width, height, radius, true) {
        let paint = color_paint(color, true);
        pixmap.fill_path(
            &path,
            &paint,
            tiny_skia::FillRule::Winding,
            tiny_skia::Transform::identity(),
            None,
        );
    }
}

pub fn fill_rounded_rect_top(
    pixmap: &mut tiny_skia::Pixmap,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radius: f32,
    color: Color,
) {
    if width <= 0.0 || height <= 0.0 {
        return;
    }
    if radius <= 0.0 {
        fill_solid_rect(pixmap, x, y, width, height, color);
        return;
    }
    if let Some(path) = build_rounded_rect_path(x, y, width, height, radius, false) {
        let paint = color_paint(color, true);
        pixmap.fill_path(
            &path,
            &paint,
            tiny_skia::FillRule::Winding,
            tiny_skia::Transform::identity(),
            None,
        );
    }
}

pub fn stroke_rounded_rect(
    pixmap: &mut tiny_skia::Pixmap,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radius: f32,
    stroke_width: f32,
    color: Color,
) {
    if width <= 0.0 || height <= 0.0 || stroke_width <= 0.0 {
        return;
    }
    if let Some(path) = build_rounded_rect_path(x, y, width, height, radius, true) {
        let paint = color_paint(color, true);
        let stroke = tiny_skia::Stroke {
            width: stroke_width,
            ..tiny_skia::Stroke::default()
        };
        pixmap.stroke_path(
            &path,
            &paint,
            &stroke,
            tiny_skia::Transform::identity(),
            None,
        );
    }
}

fn fill_rect_safe(
    pixmap: &mut tiny_skia::Pixmap,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    paint: &tiny_skia::Paint,
) {
    if !x.is_finite() || !y.is_finite() || !width.is_finite() || !height.is_finite() {
        return;
    }

    let x0 = x.max(0.0).floor();
    let y0 = y.max(0.0).floor();
    let x1 = (x + width).min(pixmap.width() as f32).ceil();
    let y1 = (y + height).min(pixmap.height() as f32).ceil();
    let width = x1 - x0;
    let height = y1 - y0;

    if width <= 0.0 || height <= 0.0 {
        return;
    }

    if let Some(rect) = tiny_skia::Rect::from_xywh(x0, y0, width, height) {
        pixmap.fill_rect(rect, paint, tiny_skia::Transform::identity(), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_to_pixmap_with_background_fills_full_surface() {
        let bg = Color::new(248, 250, 252, 255);
        let pixmap = render_to_pixmap_with_background(&[], 12, 8, bg);

        let top_left = pixmap.pixel(0, 0).unwrap();
        let bottom_right = pixmap.pixel(11, 7).unwrap();

        assert_eq!(
            (
                top_left.red(),
                top_left.green(),
                top_left.blue(),
                top_left.alpha()
            ),
            (248, 250, 252, 255)
        );
        assert_eq!(
            (
                bottom_right.red(),
                bottom_right.green(),
                bottom_right.blue(),
                bottom_right.alpha()
            ),
            (248, 250, 252, 255)
        );
    }

    #[test]
    fn measure_ui_text_width_is_zero_for_empty_and_monotonic() {
        assert_eq!(measure_ui_text_width("", 13.0), 0.0);
        let short = measure_ui_text_width("ab", 13.0);
        let medium = measure_ui_text_width("abcdef", 13.0);
        let long = measure_ui_text_width("abcdefghijklmnop", 13.0);
        assert!(short > 0.0);
        assert!(medium > short);
        assert!(long > medium);
    }

    #[test]
    fn fit_text_exact_keeps_short_and_truncates_long_with_utf8_safety() {
        let short = "OxiBrowser";
        assert_eq!(fit_text_exact(short, 12.5, 400.0), short);
        assert_eq!(fit_text_exact(short, 12.5, 0.0), "");

        let long = "Çok uzun bir Türkçe başlık: çağışöü — https://example.com/sayfa";
        let fitted = fit_text_exact(long, 12.5, 140.0);
        assert!(fitted.ends_with('…'));
        assert!(measure_ui_text_width(&fitted, 12.5) <= 140.0 + 0.5);
    }

    #[test]
    fn fit_text_cache_keys_by_text_width_size_and_enforces_bound() {
        let mut cache = FitTextCache::new(3);
        cache.insert("abc", 12.0, 100.0, "abc".to_string());
        cache.insert("abc", 12.0, 50.0, "ab…".to_string());
        cache.insert("abc", 18.0, 150.0, "a…".to_string());
        assert_eq!(cache.len, 3);
        assert_eq!(cache.get("abc", 12.0, 100.0).as_deref(), Some("abc"));
        assert_eq!(cache.get("abc", 12.0, 50.0).as_deref(), Some("ab…"));
        assert_eq!(cache.get("abc", 18.0, 150.0).as_deref(), Some("a…"));
        assert_eq!(cache.hits, 3);
        assert!(cache.get("xyz", 12.0, 100.0).is_none());
        assert_eq!(cache.misses, 1);

        // Yeni kayıt eklendiğinde en eski kullanılan (12.0, 100.0) düşmeli; (12.0, 50.0) ve (18.0, 150.0) kalmalı.
        cache.insert("def", 12.0, 100.0, "def".to_string());
        assert_eq!(cache.len, 3);
        assert!(cache.get("abc", 12.0, 100.0).is_none());
        assert_eq!(cache.get("abc", 12.0, 50.0).as_deref(), Some("ab…"));
        assert_eq!(cache.get("abc", 18.0, 150.0).as_deref(), Some("a…"));
        assert_eq!(cache.get("def", 12.0, 100.0).as_deref(), Some("def"));

        // Aşırı uzun metin önbellek sınırını veya içeriğini şişirmemeli.
        let huge = "a".repeat(FIT_TEXT_CACHE_MAX_TEXT_LEN + 10);
        cache.insert(&huge, 12.0, 100.0, "a…".to_string());
        assert_eq!(cache.len, 3);
        assert!(cache.get(&huge, 12.0, 100.0).is_none());

        // Gerçek fit_text_exact tekrar çağrısı önbellekten aynı sonucu dönmeli ve üst sınır korunmalı.
        let sample = "Önbellek doğrulama başlığı — Türkçe";
        let first = fit_text_exact(sample, 12.0, 120.0);
        let second = fit_text_exact(sample, 12.0, 120.0);
        assert_eq!(first, second);
        let scaled = fit_text_exact(sample, 24.0, 240.0);
        assert!(!scaled.is_empty());
        let engine = text_engine().lock().unwrap_or_else(|e| e.into_inner());
        assert!(engine.fit_text_cache.len <= FIT_TEXT_CACHE_MAX_ENTRIES);
    }

    #[test]
    fn rounded_rect_helpers_render_pixels() {
        let mut pixmap = tiny_skia::Pixmap::new(64, 48).unwrap();
        fill_rounded_rect(&mut pixmap, 4.0, 4.0, 24.0, 20.0, 6.0, Color::new(15, 118, 110, 255));
        fill_rounded_rect_top(&mut pixmap, 32.0, 4.0, 24.0, 20.0, 6.0, Color::new(66, 133, 244, 255));
        stroke_rounded_rect(&mut pixmap, 4.0, 28.0, 24.0, 16.0, 4.0, 1.5, Color::new(32, 33, 36, 255));
        assert!(pixmap.pixel(16, 14).unwrap().alpha() > 0);
        assert!(pixmap.pixel(44, 22).unwrap().alpha() > 0);
        assert!(pixmap.pixel(4, 36).unwrap().alpha() > 0);
    }

    #[test]
    fn blend_pixel_dark_ink_contrast_curve_darkens_mid_coverage_without_overflow() {
        let mut pixmap = tiny_skia::Pixmap::new(4, 1).unwrap();
        pixmap.fill(tiny_skia::Color::WHITE);

        let dark_ink = Color::new(32, 33, 36, 255);
        blend_pixel(&mut pixmap, 0, 0, dark_ink, 0.5);
        let px_mid = pixmap.pixel(0, 0).unwrap();
        // Linear 0.5 blend of 32 onto 255 would be ~144; powf(0.76) ~0.59 gives ~123 (darker)
        let linear_mid = ((dark_ink.r * 0.5 + 1.0 * 0.5) * 255.0).round() as u8;
        assert!(
            px_mid.red() < linear_mid,
            "expected dark ink contrast curve to darken mid-coverage ({} < {})",
            px_mid.red(),
            linear_mid
        );

        // Extreme coverage values must clamp cleanly to [0, 255]
        blend_pixel(&mut pixmap, 1, 0, dark_ink, 0.0);
        assert_eq!(pixmap.pixel(1, 0).unwrap().red(), 255);
        blend_pixel(&mut pixmap, 2, 0, dark_ink, 2.5);
        assert_eq!(pixmap.pixel(2, 0).unwrap().red(), 32);
        blend_pixel(&mut pixmap, 3, 0, Color::new(255, 255, 255, 255), 0.5);
        assert_eq!(pixmap.pixel(3, 0).unwrap().red(), 255);
    }

    #[test]
    fn cosmic_text_renders_turkish_and_dark_theme_text_crisply() {
        let sample = "ÇĞİŞÖÜ çğışöü OxiBrowser";

        // Light background with dark ink
        let light_bg = Color::new(255, 255, 255, 255);
        let dark_ink = Color::new(32, 33, 36, 255);
        let mut light_pm = render_to_pixmap_with_background(&[], 320, 48, light_bg);
        draw_ui_text(
            &mut light_pm,
            sample,
            8.0,
            10.0,
            304.0,
            16.0,
            dark_ink,
            TextAlign::Left,
        );

        let mut light_aa = 0_usize;
        let mut light_ink_hits = 0_usize;
        for px in light_pm.pixels() {
            let r = px.red();
            if r < 245 {
                light_ink_hits += 1;
            }
            if r > 40 && r < 245 {
                light_aa += 1;
            }
        }
        assert!(
            light_ink_hits > 40,
            "expected visible Turkish text pixels on light bg, got {light_ink_hits}"
        );
        assert!(
            light_aa > 15,
            "expected antialiased edge pixels on light bg, got {light_aa}"
        );

        // Dark background with light ink (must NOT be darkened by dark-ink curve)
        let dark_bg = Color::new(24, 24, 28, 255);
        let light_ink = Color::new(240, 242, 245, 255);
        let mut dark_pm = render_to_pixmap_with_background(&[], 320, 48, dark_bg);
        draw_ui_text(
            &mut dark_pm,
            sample,
            8.0,
            10.0,
            304.0,
            16.0,
            light_ink,
            TextAlign::Left,
        );

        let mut dark_aa = 0_usize;
        let mut max_red = 0_u8;
        for px in dark_pm.pixels() {
            let r = px.red();
            if r > max_red {
                max_red = r;
            }
            if r > 35 && r < 230 {
                dark_aa += 1;
            }
        }
        assert!(
            max_red >= 220,
            "expected bright light-ink pixels on dark bg (not darkened), max_red={max_red}"
        );
        assert!(
            dark_aa > 15,
            "expected antialiased edge pixels on dark bg, got {dark_aa}"
        );

        // Edge-case safety for fit_text_exact and measure_ui_text_width
        assert_eq!(fit_text_exact("", 13.0, 100.0), "");
        assert_eq!(fit_text_exact(sample, 13.0, -5.0), "");
        assert_eq!(fit_text_exact(sample, 13.0, f32::NAN), "");
        assert_eq!(fit_text_exact(sample, 13.0, 1.0), "");
        assert_eq!(measure_ui_text_width(sample, f32::NAN), 0.0);

        // Light ink on dark bg must use linear coverage (not powf(0.76))
        let mut linear_pm = render_to_pixmap_with_background(&[], 2, 1, dark_bg);
        blend_pixel(&mut linear_pm, 0, 0, light_ink, 0.5);
        let expected_r = ((light_ink.r * 0.5 + dark_bg.r * 0.5) * 255.0).round() as u8;
        assert_eq!(linear_pm.pixel(0, 0).unwrap().red(), expected_r);
    }

    #[test]
    fn static_shell_label_allowlist_is_sorted_unique_and_non_empty() {
        assert!(!STATIC_SHELL_LABELS.is_empty());
        for label in STATIC_SHELL_LABELS {
            assert!(!label.is_empty(), "empty label in STATIC_SHELL_LABELS");
        }
        for pair in STATIC_SHELL_LABELS.windows(2) {
            assert!(
                pair[0] < pair[1],
                "STATIC_SHELL_LABELS not strictly sorted: {:?} >= {:?}",
                pair[0],
                pair[1]
            );
        }
    }

    #[test]
    fn static_label_cache_enforces_entry_and_byte_bounds_with_lru() {
        let mut cache = StaticLabelLayoutCache::new(2, 10_000, true);
        let mk = |text: &'static str, align: u8| ShapedTextKey {
            text,
            family: Some("Segoe UI"),
            font_size_bits: 12.0_f32.to_bits(),
            line_height_bits: 15.0_f32.to_bits(),
            max_width_bits: 200.0_f32.to_bits(),
            scale_bits: 1.0_f32.to_bits(),
            text_align: align,
        };
        let k1 = mk("Tema", 0);
        let k2 = mk("Ayarlar", 0);
        let k3 = mk("İndirilenler", 0);
        cache.insert(k1, Vec::new());
        cache.insert(k2, Vec::new());
        assert_eq!(cache.entries.len(), 2);
        // Touch k1 so k2 becomes LRU victim.
        assert!(cache.get(&k1).is_some());
        cache.insert(k3, Vec::new());
        assert_eq!(cache.entries.len(), 2);
        assert!(cache.get(&k1).is_some());
        assert!(cache.get(&k2).is_none());
        assert!(cache.get(&k3).is_some());
        assert_eq!(cache.evictions, 1);

        // Byte-bound enforcement: a key smaller than max_bytes fits, oversized entry is rejected.
        let tiny_limit = StaticLabelLayoutCache::estimate_entry_bytes(&[]);
        let mut byte_cache = StaticLabelLayoutCache::new(512, tiny_limit, true);
        byte_cache.insert(k1, Vec::new());
        assert_eq!(byte_cache.entries.len(), 1);
        assert!(byte_cache.total_bytes <= tiny_limit);
        byte_cache.insert(k2, Vec::new());
        assert_eq!(byte_cache.entries.len(), 1);
        assert!(byte_cache.total_bytes <= tiny_limit);

        let oversized_run = vec![CachedLayoutRun {
            line_y: 0.0,
            glyphs: Vec::new(),
        }];
        let mut too_small =
            StaticLabelLayoutCache::new(512, tiny_limit.saturating_sub(1), true);
        too_small.insert(k1, oversized_run);
        assert_eq!(too_small.entries.len(), 0);
        assert_eq!(too_small.total_bytes, 0);
    }

    #[test]
    fn static_label_cache_matches_uncached_pixels_and_skips_user_text() {
        let labels = [
            "İndirilenler",
            "Bitenleri listeden sil",
            "Tüm indirmeler · Ctrl+J",
            "İndirdiğiniz dosyalar burada canlı görünür",
            "Klasörde göster",
            "Değiştir…",
            "Açık · sol kenar şeridi",
            "Kapalı · üst sekme çubuğu",
            "OxiVault Şifre Kasası",
            "Güvenlik ve TLS",
            "Şu anda oynatılan video veya ses yok",
        ];

        // Keep cache counters and on/off state independent of concurrent UI tests.
        let engine = Mutex::new(TextEngine::new());
        let enable = |on| engine.lock().unwrap().static_label_cache.enabled = on;
        let stats = || cache_stats_for(&engine.lock().unwrap().static_label_cache);

        for (bg, fg1, fg2) in [
            (
                Color::new(255, 255, 255, 255),
                Color::new(32, 33, 36, 255),
                Color::new(15, 118, 110, 255),
            ),
            (
                Color::new(24, 24, 28, 255),
                Color::new(240, 242, 245, 255),
                Color::new(96, 165, 250, 255),
            ),
        ] {
            for scale in [1.0_f32, 1.25, 1.5] {
                for align in [TextAlign::Left, TextAlign::Center, TextAlign::Right] {
                    let w = (280.0 * scale).ceil() as u32;
                    let h = (56.0 * scale).ceil() as u32;
                    for label in labels {
                        let x = 7.35 * scale;
                        let y = 9.6 * scale;
                        let max_w = 240.0 * scale;
                        let font_size = 12.0 * scale;
                        let line_h = font_size * 1.25;

                        enable(false);
                        let mut off_pm = render_to_pixmap_with_background(&[], w, h, bg);
                        draw_text_with_scale(
                            &engine,
                            &mut off_pm, label, x, y, max_w, font_size, line_h, scale, fg1, align,
                        );
                        let mut off_alt = render_to_pixmap_with_background(&[], w, h, bg);
                        draw_text_with_scale(
                            &engine,
                            &mut off_alt,
                            label,
                            x + 0.4,
                            y + 0.25,
                            max_w,
                            font_size,
                            line_h,
                            scale,
                            fg2,
                            align,
                        );

                        enable(true);
                        // Cache miss populates entry; second draw hits cache with different color and fractional offset.
                        let mut on_miss = render_to_pixmap_with_background(&[], w, h, bg);
                        draw_text_with_scale(
                            &engine,
                            &mut on_miss, label, x, y, max_w, font_size, line_h, scale, fg1, align,
                        );
                        let mut on_hit = render_to_pixmap_with_background(&[], w, h, bg);
                        draw_text_with_scale(
                            &engine,
                            &mut on_hit, label, x, y, max_w, font_size, line_h, scale, fg1, align,
                        );
                        let mut on_alt = render_to_pixmap_with_background(&[], w, h, bg);
                        draw_text_with_scale(
                            &engine,
                            &mut on_alt,
                            label,
                            x + 0.4,
                            y + 0.25,
                            max_w,
                            font_size,
                            line_h,
                            scale,
                            fg2,
                            align,
                        );

                        assert_eq!(on_miss.data(), off_pm.data(), "miss mismatch: {label} scale={scale}");
                        assert_eq!(on_hit.data(), off_pm.data(), "hit mismatch: {label} scale={scale}");
                        assert_eq!(on_alt.data(), off_alt.data(), "recolor/offset mismatch: {label} scale={scale}");
                    }
                }
            }
        }

        // Different line_height and max_width must not alias the same cache entry.
        enable(true);
        let mut off_wrap = render_to_pixmap_with_background(&[], 120, 96, Color::WHITE);
        let mut on_wrap = render_to_pixmap_with_background(&[], 120, 96, Color::WHITE);
        let mut on_wrap_hit = render_to_pixmap_with_background(&[], 120, 96, Color::WHITE);
        enable(false);
        draw_text_with_scale(
            &engine,
            &mut off_wrap,
            "İndirdiğiniz dosyalar burada canlı görünür",
            4.0,
            4.0,
            90.0,
            12.0,
            18.0,
            1.0,
            Color::new(32, 33, 36, 255),
            TextAlign::Left,
        );
        enable(true);
        draw_text_with_scale(
            &engine,
            &mut on_wrap,
            "İndirdiğiniz dosyalar burada canlı görünür",
            4.0,
            4.0,
            90.0,
            12.0,
            18.0,
            1.0,
            Color::new(32, 33, 36, 255),
            TextAlign::Left,
        );
        draw_text_with_scale(
            &engine,
            &mut on_wrap_hit,
            "İndirdiğiniz dosyalar burada canlı görünür",
            4.0,
            4.0,
            90.0,
            12.0,
            18.0,
            1.0,
            Color::new(32, 33, 36, 255),
            TextAlign::Left,
        );
        assert_eq!(on_wrap.data(), off_wrap.data());
        assert_eq!(on_wrap_hit.data(), off_wrap.data());

        // User data must NEVER be retained in the static label cache.
        let before = stats();
        let mut user_pm = render_to_pixmap_with_background(&[], 320, 48, Color::WHITE);
        for user_text in [
            "https://gizli.example/token=SUPER_SECRET_12345",
            "Kullanıcı Parolası 98765!",
            "Gizli Sekme Başlığı — Özel Belge.pdf",
        ] {
            draw_text_with_scale(
                &engine,
                &mut user_pm,
                user_text,
                6.0,
                6.0,
                300.0,
                12.0,
                18.0,
                1.0,
                Color::new(32, 33, 36, 255),
                TextAlign::Left,
            );
        }
        let after = stats();
        assert_eq!(after.entries, before.entries);
        assert_eq!(after.bytes, before.bytes);
        assert!(after.bypasses >= before.bypasses + 3);
        assert!(after.entries <= STATIC_LABEL_CACHE_MAX_ENTRIES);
        assert!(after.bytes <= STATIC_LABEL_CACHE_MAX_BYTES);
    }
}
