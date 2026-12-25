# Değişiklik Günlüğü (CHANGELOG)

Bu projedeki tüm önemli değişiklikler bu dosyada belgelenir. Biçim [Keep a Changelog](https://keepachangelog.com/tr/1.1.0/) yaklaşımını ve [Semantic Versioning](https://semver.org/lang/tr/) sürümleme düzenini izler.

## [0.2.0] - 2026-12-25

### Eklendi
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
