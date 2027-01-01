# Değişiklik Günlüğü (CHANGELOG)

Bu projedeki tüm önemli değişiklikler bu dosyada belgelenir. Biçim [Keep a Changelog](https://keepachangelog.com/tr/1.1.0/) yaklaşımını ve [Semantic Versioning](https://semver.org/lang/tr/) sürümleme düzenini izler.

## [0.5.0] - 2027-01-01

- Okunamayan veya bozuk profiller korunuyor. Uygulama kaydetmeyi durdurup dosyayı kontrol etmeniz gerektiğini bildiriyor.
- Kasa anahtarı açılamadığında geçici oturumun parola kayıtları diske yazılmıyor. Şifreli kayıtlar varken eksik anahtarın yerine yenisi oluşturulmuyor.
- CI artık sürüm bilgilerini, JavaScript medya kontrollerini ve yeni eklenen Rust test paketlerini de denetliyor.

## [0.4.0] - 2027-01-01

- Komut ve sekme aramasında uzun sorguların sonu görünür kalıyor. Sonuç yoksa ekran okuyucuların da erişebildiği bir öneri gösteriliyor.
- Palete metin yapıştırabilir, birleşik karakterleri tek adımda silebilir ve Page Up / Page Down ile listede gezinebilirsiniz.
- Yer imlerini, uzantıları ve performans ayarlarını doğrudan komut paletinden açabilirsiniz.

## [0.3.2] - 2027-01-01

- Yeni kurulan uzantılar için Türkçe adlar ve bölgesel dil dosyaları daha iyi destekleniyor.
- Uzantı adı çözülemediğinde varsa kısa adı gösteriliyor.
- Bazı eski uzantılarda araç çubuğu simgesinin eksik kalması ve açılır pencere yerine ayarların açılması düzeltildi.
- WebView2’nin dönüştürülen uzantıları yüklemesini engelleyen yardımcı dosya adları değiştirildi.

## [0.3.1] - 2027-01-01

- Uzantı uyumluluk etiketleri ve hata iletileri bozuk karakterlerden arındırılarak düzgün Türkçe UTF-8 metinle gösteriliyor.
- Uzantı uyumluluk sayfası ve manifest hata iletileri için Türkçe UTF-8 doğrulama testleri güncellendi.

## [0.3.0] - 2027-01-01

- `Ctrl+Shift+M` medya paneli oynatma ve duraklatmaya ek olarak zaman çizelgesi, ±10 sn ileri/geri sarma, oynatma hızı, ses ayarı ve desteklenen videolarda PiP kontrolü sunuyor.
- Araç çubuğu, ana menü, komut paleti, medya ve indirmeler panelleri klavyeyle gezilebiliyor ve ekran okuyuculara AccessKit üzerinden denetim adları, rolleri ve durumlarını iletiyor.
- `about:bookmarks` sayfası arama, tek seviyeli klasör düzenleme, geri alma ve HTML yer imi içe/dışa aktarma önizlemesi sağlıyor.
- Windows WebView2 üzerinde indirmeler paneli ve `Ctrl+J` canlı ilerleme, aktarım hızı, kalan süre ve seçili aktarımı iptal etme desteği veriyor.

### Profil, gizlilik ve platform değişiklikleri

- **Profil ve gizlilik.** Alt pencereler ve indirmeler kaynak sekmenin gizlilik durumunu koruyor. Kayıt hatasında kapanış duruyor ve yeniden deneme sunuluyor. Parola kasası okunamayan girişleri sayıyor.
- **Yedekleme.** Yerel JSON yedeği önizlenebiliyor. İçe aktarma sırasında açık sekmeler korunuyor, normal sekmeler ve gruplar eklenebiliyor. Parolalar yedeğe dahil edilmiyor.
- **Sekmeler.** Dikey görünümde çizim, tıklama ve erişilebilirlik ağacı aynı satırları kullanıyor. Gruplar kalıcı. Komut paletinden ad, renk ve üyelik düzenlenebiliyor. Bölünmüş görünüm odaktaki paneli izliyor ve iki paneli de uyutma dışında tutuyor.
- **Erişilebilirlik.** AccessKit üzerinden düğme, sekme ve adres çubuğu işlemleri eklendi. F10 menüyü açıyor. Uzun adresler imleci izliyor.
- **Site tercihleri.** WebView2 kamera, mikrofon, bildirim ve konum kurallarını uyguluyor. Alan adıyla silme işleminden sonra çerez deposu yeniden okunuyor.
- **Doğrulama.** Windows betikleri gerçek sekme sayısını, belge adresini ve içeriği denetliyor. CI kilitli bağımlılıkları kullanıyor ve Rust 1.89 ile derleme kontrolü içeriyor.

## [0.2.0] - 2026-12-25

### Eklendi (Faz 11)
- **Keskin Tipografi (Faz 11A):** `ab_glyph`/`fontdb` yerine `cosmic-text 0.19` (HarfRust şekillendirme + Swash rasterizasyon) geçişi.
- **Tema Sistemi ve Win11 Snap Layouts (Faz 11B):** Açık / Koyu / Sistem tema token sistemi (`src/theme.rs`), DWM koyu başlık senkronu ve çerçevesiz pencerede `HTMAXBUTTON` Windows 11 Snap Layouts desteği.
- **Komut Paleti, Favicon, Sekme Grupları ve Split View (Faz 11C & 11D):** `WS_EX_NOACTIVATE` floating Omnibox/menü pencereleri, `Ctrl+K` Komut Paleti (`src/command_palette.rs`), SSRF/bomba korumalı favicon önbelleği (`src/favicon_cache.rs`), sekme sesi/sessize alma, dikey sekmeler, renkli/daraltılabilir sekme grupları ve bölünmüş görünüm (Split View, `src/tab_groups.rs`).
- **Erişilebilirlik (Faz 11E):** `accesskit 0.25` + `accesskit_winit 0.34` ile çapraz platform erişilebilirlik ağacı (`src/a11y.rs`, Windows UIA / macOS NSAccessibility / Linux AT-SPI) ve Pentest Süiti 12 (SSRF favicon, `NC_HITTEST`, palet/split fuzz, a11y benzersiz ID ve origin doğrulaması).

### Eklendi (Faz 7–8)
- **Tüketici Giriş Sayfası ve Kategorize Ayarlar (Faz 7B):** Sakin ve odaklı `about:welcome` başlangıç sayfası, URL çubuğunda yer tutucu (placeholder) metni, Omnibox'ta gizli gelişmiş `about:*` sayfaları, `<details class="adv-box">` ile kategorize `about:settings`, araç çubuğunda Ana Sayfa (`Home`) düğmesi + `Alt+Home` kısayolu ve Windows `IFileOpenDialog` yerel indirme klasörü seçicisi.
- **Yerleşik uBlock Origin Lite (MV3) ve Cloudflare DoH (Faz 7A):** Zip-Slip ve zip-bomb korumalı dinamik `uBlock Origin Lite` (MV3) uzantı yöneticisi, kozmetik reklam gizleme, paylaşımlı `WebContext` ve varsayılan **Cloudflare `1.1.1.1` DoH Güvenli DNS** (`1.1.1.2`, `1.1.1.3`, Google, Quad9 ve Sistem seçenekleriyle).
- **Çerez Yönetişimi ve İzleyici Çerez Temizleyici (Faz 8A):** Zorunlu/oturum çerezlerini koruyan, üçüncü taraf ve izleyici çerezleri hedefleyen çerez yönetişimi ile canlı WebView2 izleyici çerez temizleyici.
- **Tracker Guard ve Gelişmiş Gizlilik Korumaları (Faz 8B):** GPC/DNT sinyalleri, izleyici istek ve çerez engelleme, Privacy Sandbox kapatma ve üçüncü taraf çerez engelleme politikaları.
- **Geliştirilmiş `about:version`:** Sürüm (`0.2.0`), `MIT` lisansı, motor/güvenlik yığını özeti ve `about:settings`, `about:cookies`, `about:shield`, `about:security`, `about:welcome` hızlı geçiş bağlantıları.

### Doğrulandı
- **Canlı Çoklu Site Uyumluluğu:** Wikipedia, Cloudflare `1.1.1.1/help` (`Using DoH: Yes`), Google ve YouTube video oynatma senaryoları canlı ortamda doğrulandı.
- **Güvenlik Testleri:** Suite 10 penetrasyon testleri (`is_authorized_start_page_ipc` / `is_authorized_settings_ipc` yetki kontrolleri) dahil tüm birim ve penetrasyon testleri sıfır uyarı ile geçti.

## [0.1.0] - 2026-12-25

### Eklendi
- **Çekirdek Tarayıcı Mimarisi (Faz 1):** `winit` + `softbuffer` + `tiny-skia` tabanlı Rust browser chrome kabuğu, `wry` native WebView içerik motoru (Windows WebView2, macOS WKWebView, Linux WebKitGTK), `rustls + ring` TLS 1.2/1.3 ağ katmanı, `AES-256-GCM` + DPAPI/`0600` şifreleme (`vault.key`), `SHA-256` bütünlüklü Sync zarfı ve `MIT` lisans hijyeni.
- **Arayüz, Odak ve Temel Gizlilik (Faz 2):** Win32 odak ve pano yardımcıları, UTF-8 güvenli URL çubuğu düzenlemesi, özel uygulama ikonu, onaylı varsayılan-red (default-deny) autofill, çerez temizleme ve tek tek parola silme.
- **OxiVault, Find Bar ve CI/CD (Faz 3):** `PBKDF2-HMAC-SHA256` (120k iterasyon) ve `AES-256-GCM` ile korunan **OxiVault** (`about:vault`), görsel Find Bar (`tr-TR` uyumlu), Türkçe-Q `AltGr` klavye güvenilirliği, görsel autofill/kasa açma şeridi ve çoklu platform GitHub Actions CI hattı.
- **Chrome Paritesi, OxiShield ve Penetrasyon Testleri (Faz 4):** `Ctrl+Shift+T` kapalı sekme geri açma, sekme sabitleme, Bookmarks Bar, Omnibox otomatik tamamlama, 3-Dot Quick-Action Drawer, atomik disk yazımı, **OxiShield** ve 8 saldırı yüzeyli penetrasyon test suiti (`tests/pentest_security.rs`).
- **Donanım Hızlandırma, Çerçevesiz UI ve Vektör İkonlar (Faz 5):** `HwAccelProfile`, `Memory Saver`, lazy WebView, asenkron profil yazıcısı, Windows 11 çerçevesiz Chrome Refresh arayüzü ve Google Material Design (`Apache-2.0`) SVG-path vektör ikon ayrıştırıcı.
- **Geçmiş, İndirilenler, Hesap ve İçe Aktarma (Faz 6):** Salt-okunur Chrome/Edge SQLite `History` ve yer imi içe aktarıcı (`about:import`), arama ve gün gruplamalı `about:history`, `about:downloads`, isteğe bağlı yerel hesap (`about:account` / `about:profile`) ve Suite 9 iç yönlendirme sertleştirmesi.
