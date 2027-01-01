<div align="center">

<img src="assets/AppIcon.iconset/icon_128x128@2x.png" alt="OxiBrowser Logo" width="88" height="88" />

# OxiBrowser

**Rust shell ve native WebView motoru ile geliştirilmiş; güvenlik odaklı, hafif ve modern web tarayıcısı.**

[![CI](https://github.com/Kutay32/oxibrowser/actions/workflows/ci.yml/badge.svg)](https://github.com/Kutay32/oxibrowser/actions/workflows/ci.yml)
[![Version](https://img.shields.io/badge/Version-0.5.0-teal)](CHANGELOG.md)
[![Rust](https://img.shields.io/badge/Rust-1.89%2B-orange?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Edition](https://img.shields.io/badge/Edition-2021-informational)](Cargo.toml)
[![License: MIT](https://img.shields.io/badge/License-MIT-green.svg)](LICENSE)
[![Platforms](https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux-blue)](#kurulum-ve-derleme)
[![Tests](https://img.shields.io/badge/Tests-Unit%20%2B%2060%20Pentest%20%2B%204%20Compat-brightgreen)](#test-ve-ci-doğrulama)

[Özellikler](#-özellikler) • [Mühendislik İlkeleri](#-mühendislik-i̇lkeleri-ne--nasıl--neden) • [Kurulum](#-kurulum-ve-derleme) • [Mimari](#-mimari) • [Kısayollar](#-klavye-kısayolları) • [İç Sayfalar](#-i̇ç-sayfalar-about)

</div>

---

OxiBrowser; `winit`, `softbuffer` ve `tiny-skia` ile çizilen yüksek çözünürlüklü (HiDPI) özel tarayıcı kabuğunu, platformun kendi WebView motoru (**WebView2 / WKWebView / WebKitGTK**) ile birleştiren açık kaynaklı bir masaüstü tarayıcısıdır. Güncel sürüm `v0.5.0`.

---

## Windows’ta indirme

[GitHub Releases](https://github.com/Kutay32/oxibrowser/releases/latest) sayfasında **Assets** bölümünden **OxiBrowser.exe** dosyasını indirip çift tıklayın. Windows x64 için ayrı bir OxiBrowser kurulumu gerekmez. Eski sürümlerde yalnızca ZIP varsa önce arşivi çıkarın.

- Microsoft Edge WebView2 Runtime gerekir. Eksikse uygulama [Microsoft’un indirme sayfasını](https://developer.microsoft.com/microsoft-edge/webview2/#download-section) açmayı önerir. Evergreen Runtime kurulduktan sonra OxiBrowser’ı yeniden açın.
- Ayarlar ve profil varsayılan olarak `%LOCALAPPDATA%\OxiBrowser` altında tutulur. Güncellemek için tarayıcıyı kapatıp EXE dosyasını yeni sürümle değiştirin.
- Lisanslar `about:version` sayfasında bulunur. İndirme bütünlüğünü kontrol etmek için `Get-FileHash .\OxiBrowser.exe -Algorithm SHA256` sonucunu `OxiBrowser.exe.sha256` ile karşılaştırın.

## ✨ Özellikler

### 🧭 Gezinme & Arayüz (Chrome Refresh UI)
- **Tüketici Giriş Sayfası & Kategorize Ayarlar:** `about:welcome` başlangıç ekranı, sadeleştirilmiş ayarlar, `Alt + Home` ana sayfa düğmesi ve yerel indirme klasörü seçici.
- **Çerçevesiz Modern Kabuk & Tema Sistemi:** Windows 11 uyumlu frameless pencere, `HTMAXBUTTON` Snap Layouts desteği, **Açık / Koyu / Sistem** tema token sistemi + DWM başlık uyumu, Material Design vektör ikonları (SVG-path ayrıştırıcı) ve `cosmic-text 0.19` ile keskin HarfRust/Swash tipografi.
- **Floating Omnibox & Komut Paleti (`Ctrl+K`):** Odak çalmayan `WS_EX_NOACTIVATE` açılır Omnibox/menü pencereleri, Türkçe uyumlu `Ctrl+K` komut paleti ve `@sekme` / yer imi / geçmiş araması.
- **Dikey Sekmeler, Sekme Grupları & Split View:** Açılır/kapanır dikey sekme kenar çubuğu, renkli ve daraltılabilir sekme grupları, yan yana bölünmüş görünüm (Split View) ve SSRF korumalı favicon + sekme sesi/sessize alma kontrolleri.
- **Erişilebilirlik (AccessKit UIA):** `accesskit 0.25` + `accesskit_winit 0.34` ile Windows UIA, macOS NSAccessibility ve Linux AT-SPI için sıfır ek yüklü erişilebilirlik ağacı (`src/a11y.rs`).
- **Sekme Ergonomisi & Bookmarks Bar:** Çoklu sekme yönetimi, oturum geri yükleme (Session Restore), hızlı yer imi çubuğu ve **3-Nokta Quick-Action Drawer**.
- **Akıllı Omnibox:** UTF-8 güvenli adres/arama çubuğu, `O(n)` öneri motoru, fare/klavye ile metin seçimi ve AltGr/IME güvenli Türkçe-Q klavye desteği.
- **Sayfa İçi Bulma (Find Bar):** `Ctrl/Cmd + F` ile hızlı arama, eşleşme vurgulama ve geçiş.
- **Zoom & Gezinme:** Chrome uyumlu yakınlaştırma seviyeleri (%25 – %500) ve tam Geri / İleri / Yenile desteği.

### Video ve medya kontrolleri

Bir sayfada video veya ses oynatırken araç çubuğundaki medya simgesini seçin ya da `Ctrl+Shift+M` tuşlarına basın. Her oynatıcı ayrı bir satırda görünür. İlgili satırdan oynatmayı duraklatıp sürdürebilir, sesi açıp kapatabilir veya **Sekmeye dön** ile kaynağa gidebilirsiniz. Ok tuşlarıyla bir düğme seçin, Enter ile çalıştırın ve Esc ile paneli kapatın.

Desteklenen videolarda **PiP** videoyu ayrı bir pencerede gösterir. **PiP kapat** ile sayfaya dönebilirsiniz. Site veya WebView kullanıcı etkileşimi istiyorsa videonun kendi PiP düğmesini kullanın. Panel HTTP ve HTTPS sayfalarının ana belgesindeki HTML video ve ses öğelerini izler. Başka bir çerçeveye gömülü oynatıcılar ve yalnızca Web Audio kullanan uygulamalar listelenmeyebilir.

### 🔐 Güvenlik & Gizlilik
- **OxiVault (Yerel Şifre Kasası):** `PBKDF2-HMAC-SHA256` (120.000 iterasyon, 128-bit rastgele tuz) ile türetilen Master Unlock Key (MUK), `AES-256-GCM` ile sarılmış 256-bit Vault Key (VK) ve `about:vault` yönetim arayüzü.
- **Çift Katmanlı Parola Koruması:** `AES-256-GCM` (96-bit rastgele nonce + `origin:username` AAD), Windows'ta `DPAPI` (`dpapi:v1:`), Unix sistemlerde `0600` izinli yerel anahtar koruması ve `zeroize` ile bellek temizliği.
- **Onaylı Autofill & Görsel Banner:** Kullanıcı onayı olmadan şifre doldurmayan görsel autofill bildirimi ve tek tıkla parola silme.
- **OxiShield:** İzleyici, reklam ve phishing/malware alan adlarını engelleyen `O(labels)` koruma kalkanı ve HTTPS yükseltme desteği (`about:shield`).
- **uBlock Origin Lite (MV3) & Cloudflare `1.1.1.1` DoH:** Açılışta profil dizinine dinamik indirilen yerleşik reklam engelleyici ve şifreli DNS-over-HTTPS desteği (`src/adblock.rs`, `src/dns.rs`).
- **Çerez Yönetişimi & Tracker Guard:** Zorunlu/oturum çerezlerini koruyan, izleyici çerezleri canlı temizleyen WebView2 çerez yöneticisi (`about:cookies`), GPC/DNT, 3P çerez engelleme ve Privacy Sandbox kapatma (`src/cookies.rs`, `src/tracker_guard.rs`). uBOL kapatılsa bile JS çerez koruması bağımsız olarak çalışmaya devam eder.
- **Gizli Mod (InPrivate):** `wry .with_incognito(true)` ile geçmiş, parola ve sekme oturumunu diske yazmayan izole sekmeler (`Ctrl/Cmd + Shift + N`).
- **Sertleştirilmiş İç Yönlendirme & IPC:** Sıkılaştırılmış `about:*` yönlendirmesi, percent-encoding uyumlu cookie yönetimi, güvenli Win32 pano erişimi ve `SHA-256` bütünlük doğrulamalı taşınabilir JSON sync snapshot'ı (parolalar düz metin dışa aktarılmaz).
- **TLS & Öz-Test:** `rustls + ring` tabanlı minimum TLS 1.2 / 1.3 ağ katmanı ve `about:security` üzerinde canlı kripto öz-testi.

### ⚡ Performans & Profil Yönetimi
- **Donanım Hızlandırma Profilleri:** `Auto`, `GPU`, `Low-End` ve `Software` modları (`about:performance`).
- **Memory Saver & Lazy WebView:** Arka plan sekmelerini uyutma, gerektiğinde WebView örneği oluşturma ve bellek kullanımını düşürme.
- **Atomik & Asenkron Disk Yazımı:** Veri bozulmasını önleyen atomik yazım ve UI iş parçacığını bloklamayan birleştirilmiş `AsyncProfileWriter`.
- **Chrome / Edge Salt-Okunur İçe Aktarma:** `rusqlite` (bundled) ile yerel Chrome/Edge profillerinden salt-okunur geçmiş ve yer imi aktarımı (`about:import`).
- **Gelişmiş Geçmiş, İndirilenler & İsteğe Bağlı Hesap:** Zaman aralığına göre geçmiş temizleme, indirme takibi/yönetimi ve yerel isteğe bağlı kullanıcı profili (`about:account`, `about:profile`).

---

## 🧭 Mühendislik İlkeleri (Ne · Nasıl · Neden)

Projedeki her ana bileşen, ölçülebilir bir güvenlik, performans veya bakım kolaylığı gerekçesiyle tasarlanmıştır:

| Alan | Ne Yapıldı? | Nasıl Yapıldı? | Neden Yapıldı? |
| :--- | :--- | :--- | :--- |
| **Kabuk & Motor** | Native WebView + özel Rust kabuğu | `winit` + `softbuffer` + `tiny-skia` UI, içerik için `wry` | Chromium paket boyutundan kaçınmak, düşük RAM kullanmak ve modern web uyumluluğunu korumak. |
| **Kriptografi & Kasa** | OxiVault + platform anahtar koruması | `ring` (`AES-256-GCM`, `PBKDF2-HMAC-SHA256`, `SHA-256`), Win32 `DPAPI`, Unix `0600`, `zeroize` | Düz metin parola saklamayı ortadan kaldırmak, kurcalama/replay saldırılarına karşı AAD ve rastgele nonce kullanmak. |
| **Veri Güvenliği** | Atomik ve asenkron profil kaydı | Geçici dosyaya yazıp yeniden adlandırma + birleştirilmiş `AsyncProfileWriter` | Ani kapanmalarda JSON profilinin bozulmasını engellemek ve UI gecikmelerini (jank) sıfırlamak. |
| **Ağ & Kalkan** | OxiShield + TLS 1.2/1.3 zorunluluğu | `O(labels)` alan adı eşleştirme (`shield.rs`) ve `reqwest` (`rustls-tls`) | İzleyici/reklam/phishing riskini tarayıcı katmanında düşük maliyetle kesmek ve eski TLS sürümlerini engellemek. |
| **Klavye & IME** | Güvenli metin girişi & odak köprüsü | `url_input.rs`, `input.rs` ve Win32 `SetFocus` (`win_focus.rs`) | Türkçe-Q `AltGr` tuş kombinasyonlarını, IME girişlerini ve WebView2 kısayol çakışmalarını hatasız yönetmek. |
| **İçe Aktarma** | Chrome / Edge salt-okunur aktarım | `rusqlite` (bundled) ile salt-okunur SQLite erişimi (`chrome_import.rs`) | Kaynak tarayıcının veritabanını kilitlemeden veya değiştirmeden güvenli geçiş sağlamak. |
| **Performans** | Lazy WebView + Memory Saver | İhtiyaç anında WebView oluşturma ve arka plan sekme uyutma (`hw_accel.rs`) | Çoklu sekme açıkken bellek ve GPU/CPU tüketimini kontrol altında tutmak. |
| **Görsel Kalite** | Keskin vektör ikonlar & frameless UI | `tiny-skia` tabanlı SVG-path ikon ayrıştırıcı (`icons.rs`) | Farklı DPI/ölçekleme oranlarında bulanıklık olmadan tutarlı ve modern görünüm sunmak. |
| **Kalite Kapısı** | Penetrasyon testleri & 3 platform CI | `tests/pentest_security.rs` + GitHub Actions (Windows/macOS/Linux + hygiene) | Yeni özelliklerin güvenlik açığı, lisans ihlali veya platform derleme hatası oluşturmasını engellemek. |

### Katkı ve Kod Yönergeleri
- **Çekirdek Mantık / UI Ayrımı:** İş mantığı `src/browser.rs` ve yardımcı modüllerde tutulur; `src/ui.rs` yalnızca pencere döngüsü, çizim ve IPC köprüsünü yönetir.
- **Güvenlik Varsayılanı:** Yeni `about:*` aksiyonları, cookie işlemleri ve IPC mesajları doğrulamadan geçirilir; her güvenlik düzeltmesi `tests/pentest_security.rs` içine regresyon testi olarak eklenir.
- **Sıfır Düz Metin Sır:** Parolalar, anahtarlar veya hassas oturum verileri loglara, sync snapshot'larına veya gizli mod disk kayıtlarına yazılmaz.
- **Lisans & Hijyen:** `LICENSE`, `THIRD_PARTY_NOTICES.md` ve `Cargo.lock` CI tarafından her push/PR'da doğrulanır.

---

## 🏗️ Mimari

```text
┌──────────────────────────────────────────────────────────────────┐
│                           OxiBrowser                             │
├──────────────────────────────────────────────────────────────────┤
│  Chrome Refresh Shell (winit + softbuffer + tiny-skia + icons)   │
│  ┌────────────────────────────────────────────────────────────┐  │
│  │ Tab Strip │ Toolbar & Omnibox │ Bookmarks Bar │ 3-Dot Menu │  │
│  │ Find Bar  │ Autofill Banner   │ OxiShield     │ Controls   │  │
│  └────────────────────────────────────────────────────────────┘  │
│                                                                  │
│  ┌────────────────────────────────────────────────────────────┐  │
│  │                 Native WebView (wry 0.55)                  │  │
│  │     WebView2 (Windows) · WKWebView (macOS) · WebKitGTK     │  │
│  └────────────────────────────────────────────────────────────┘  │
│                                                                  │
│  ┌────────────────────────────────────────────────────────────┐  │
│  │     Çekirdek Servisler: OxiVault · OxiShield · Cookies     │  │
│  │     Chrome/Edge Import · Memory Saver · about:* Engine     │  │
│  └────────────────────────────────────────────────────────────┘  │
├──────────────────────────────────────────────────────────────────┤
│  Kalıcılık: Atomik JSON (AsyncProfileWriter) · DPAPI / 0600      │
└──────────────────────────────────────────────────────────────────┘
```

### Teknoloji Yığını

| Katman | Teknoloji |
| :--- | :--- |
| Dil & Sürüm | Rust 1.89+ (Edition 2021) |
| Pencere & Olay Döngüsü | `winit 0.30` |
| 2D Çizim & Piksel Tamponu | `tiny-skia 0.11`, `softbuffer 0.4` |
| Web Motoru | `wry 0.55` (`devtools` özelliği aktif) |
| Ağ & TLS | `reqwest 0.12` (`rustls-tls`), `tokio 1`, `url 2.5` |
| Kriptografi | `ring 0.17`, `base64 0.22`, `zeroize 1`, Win32 `DPAPI` |
| Veri & İçe Aktarma | `serde`, `serde_json`, `dirs 6`, `rusqlite 0.44` (`bundled`), `zip 2` |
| Tipografi & Erişilebilirlik | `cosmic-text 0.19`, `accesskit 0.25`, `accesskit_winit 0.34` |
| Platform Bağlamaları | `windows 0.61`, `objc2 0.6`, `objc2-app-kit 0.3` |

---

## 📦 Kurulum ve Derleme

### Gereksinimler
- **Rust** 1.89+ (Edition 2021)
- **Windows:** Windows 10/11, WebView2 Runtime ve MSVC (`VS 2022` Build Tools)
- **macOS:** macOS 11.0+ ve Xcode Command Line Tools
- **Linux:** `libwebkit2gtk-4.1-dev`, `libgtk-3-dev`, `libsoup-3.0-dev`, `pkg-config`

### Derleme ve Çalıştırma

```bash
# Debug derleme
cargo build

# Release derleme (opt-level = 2, LTO aktif)
cargo build --release

# Çalıştırma
cargo run --release

# Başlangıçta belirli bir URL açma
cargo run -- https://example.com
```

---

## Faz 12–14 kullanım notları

- `about:sync` üzerinden yerel yedeği önizleyip yalnızca yer imleri ve geçmişi ya da sekmeleri de içe aktarabilirsiniz. Parolalar yedeklenmez.
- `Ctrl+K` ile “Yer imleri”, “Uzantılar” veya “Performans” arayın. Palete `Ctrl+V` ile metin yapıştırabilir, `Ctrl+Backspace` ile son sözcüğü silebilirsiniz. Sorgu en fazla 256 Unicode karakteri kabul eder. `Page Up` ve `Page Down` sonuçlarda sekizer satır ilerler.
- `Ctrl+K` paletinde “Aktif sekmeyi grupla” ile başlayın. `grup ad Araştırma`, `grup ekle Araştırma`, `grup renk mor` ve `grup çıkar` komutları etkin sekmeyi veya grubunu düzenler.
- `Ctrl+Shift+K` veya araç çubuğundaki sekme arama düğmesiyle açık sekmeleri başlığa, alan adına ya da grup adına göre bulun. Oklarla seçip `Enter` ile geçin. `Esc` seçimi iptal eder. Seçtiğiniz sekme daraltılmış bir gruptaysa grup açılır.
- Önceki etkin sekmeye dönmek için `Ctrl+Shift+K` ardından `Enter` kullanın. Aynı eylemi `Ctrl+K` paletinde “önceki etkin” yazarak da bulabilirsiniz.
- `Ctrl+Tab` ve `Ctrl+Shift+Tab` normalde sekme sırasını izler. Son kullanım sırasını açmak veya kapatmak için `Ctrl+K` paletinde “Ctrl+Tab” arayın. Bu modda Ctrl basılıyken Tab ile ilerleyin, Ctrl’ü bırakarak seçimi tamamlayın.
- `F10` menüyü açar. Ok tuşlarıyla seçip Enter ile çalıştırın. Esc menü düğmesine döner.
- Windows'ta `about:permissions` ile kamera, mikrofon, bildirim ve konumu siteye göre ayarlayabilirsiniz. Gizli tercihler son gizli sekmeyle kapanır.

- Windows WebView2 üzerinde indirme paneli ve **Ctrl+J** alınan veri miktarını, hızı ve toplam boyut biliniyorsa yüzdeyi gösterir. Hız kararlı hale gelince kalan süre görünür. **İptal et** yalnızca seçilen aktarımı durdurur. Kaynak sekmeyi kapatmak da indirmeyi keser. Yerel destek yoksa ilerleme belirsiz gösterilir ve iptal düğmesi gizlenir.

## Yer imleri

`about:bookmarks` sayfasında **/** ile başlık, adres veya klasör ara. **Düzenle** ile klasör adını yazabilir veya mevcut bir klasörü seçebilirsin. **Geri al** son ekleme, düzenleme veya silme işlemini geri çevirir. Çubuğa sığmayan kayıtlar **Diğer yer imleri** menüsünde görünür.

**HTML dışa aktar** ile HTTP ve HTTPS bağlantılarını Netscape HTML biçiminde kaydet. **HTML içe aktar** önizlemesinde yinelenen adresleri ve iç içe klasörlerin tek seviyeye nasıl dönüştürüleceğini kontrol edip onayla. Eski sürümler klasör bilgilerini kaybedebilir. Sürüm düşürmeden önce HTML yedeği al.

## Panel ve çubuklarda klavye kullanımı

**F6** ile araç çubuğuna geçin. F6’ya tekrar bastığınızda odak sırayla görünür yer imlerine, varsa otomatik doldurma bildirimine ve sayfaya geçer. **Ctrl+F** ile açtığınız Bul çubuğunda **Tab** ve **Shift+Tab** ile denetimler arasında ilerleyin.

İndirilenler, Hızlı Ayarlar, Medya, Komut Paleti ve ana menüde ok tuşlarıyla gezinin. **Enter** seçimi çalıştırır. **Esc** paneli kapatır ve odağı açan düğmeye geri taşır. Bu paneller denetim adlarını, rollerini ve durumlarını AccessKit üzerinden ekran okuyuculara sunar.

## Platform desteği ve sınırlamalar

| Özellik | Windows | macOS | Linux | iOS |
| :--- | :--- | :--- | :--- | :--- |
| Pano (kopyala/yapıştır) | Win32 `CF_UNICODETEXT` | `/usr/bin/pbcopy`, `/usr/bin/pbpaste` | `wl-copy`/`wl-paste` (Wayland), `xclip` veya `xsel` (X11) | Desteklenmiyor |
| İndirilen dosyayı klasörde göster | `explorer.exe /select` | `/usr/bin/open -R` | `org.freedesktop.FileManager1.ShowItems`, yoksa üst klasör `xdg-open` | Desteklenmiyor |
| İndirme klasörü seçici | `IFileOpenDialog` (`FOS_PICKFOLDERS`) | `/usr/bin/osascript` (`choose folder`) | `zenity` veya `kdialog` | Desteklenmiyor |
| Çerçevesiz DWM / Snap Layouts / `rcWork` yaslama | Destekleniyor | Desteklenmiyor (yalnızca `winit` ekran sınırıyla yaslama) | Desteklenmiyor (yalnızca `winit` ekran sınırıyla yaslama) | Desteklenmiyor |
| WebView2 uzantı açılır penceresi & `about:permissions` | Destekleniyor | Desteklenmiyor | Desteklenmiyor | Desteklenmiyor |

Not: Linux'ta pano ve klasör seçici için ilgili sistem aracının (`wl-clipboard` veya `xclip`/`xsel`; `zenity` veya `kdialog`) kurulu olması gerekir. `dbus-send` servisi yoksa `xdg-open` yalnızca üst klasörü açar, indirilen dosyayı çalıştırmaz.

### Sekme ve profil ayarları

- `about:settings` üzerinden dikey sekmeleri değiştirmek menü, `Ctrl+Shift+V` ve `Ctrl+K` ile aynı pencere düzenini/animasyonunu günceller.
- Aktif sekme sabitleme/kaldırma (`pin`/`unpin`) üç nokta menüsünden ve `Ctrl+K` komut paletinden çalışır.
- Yatay sekme şeridi taştığında `<` / `>` düğmeleri ve tekerlek kaydırmasıyla tüm sekmelere erişilir; aktif sekme otomatik görünür tutulur ve A11y ağacı tüm sekmeleri içerir.
- OxiShield `enabled` ve `HTTPS-Only` ayarları profilde saklanır; eski profillerde `shield_enabled` eksikse `adblock_ubol_enabled` değeri korunur.

## 🧪 Test ve CI Doğrulama

Rust testleri birim testlerini, güvenlik senaryolarını ve site uyumluluğunu kapsar. Yerel ölçüm için ayrılan testler varsayılan koşuda atlanır.

```bash
# Birim, entegrasyon, güvenlik, uyumluluk ve dokümantasyon testleri
cargo test --locked
cargo check --locked --all-targets

# Sürüm tutarlılığı (Python 3.11+) ve medya denetimleri (Node.js)
python scripts/check_release.py
python -m unittest discover -s scripts -p test_release.py
node scripts/test_media_controls.mjs
```

GitHub Actions, master dalına yapılan gönderilerde ve bu dalı hedefleyen PR'larda Windows, macOS ve Linux testlerini çalıştırır. Ayrı işler Rust 1.89 desteğini, lisansları, sürüm tutarlılığını ve medya denetimlerini sınar.

### Windows x64 yayın dosyası

Windows SDK ve MSVC kurulu x64 geliştirici ortamında `python scripts/package_windows.py` çalıştırın. Betik kilitli bağımlılıklarla derler, Visual C++ çalışma zamanı kitaplıklarını statik bağlar ve simge ile sürüm bilgisini ekler. Çıktılar `target/windows-release/OxiBrowser.exe` ve `OxiBrowser.exe.sha256` dosyalarıdır. Betiği sınamak için `python -m unittest discover -s scripts -p test_package_windows.py` çalıştırın.

**Windows EXE** iş akışı GitHub Release yayımlandığında etiketin Cargo sürümüyle eşleşmesini kontrol eder. Derleme bitince EXE ve özeti ilgili sürüme ekler. Mevcut dosyaların üzerine yazmaz. PR ve elle başlatılan çalıştırmalar yalnızca Actions çıktısı üretir. Yayını GitHub arayüzünden veya `gh release create` ile oluşturun. Paketleme işi bittiğinde iki dosyanın da sürüme eklendiğini doğrulayın.

### Yerel satır kapsamı

Rust araç zinciriniz için bir kez `rustup component add llvm-tools-preview` çalıştırın. Ardından `python scripts/rust_coverage.py` ile kütüphane testlerini ölçün. Sonuçlar `target/coverage/html/index.html` ve `target/coverage/lines.json` dosyalarına yazılır. Özet, `src/` içindeki test kodunu içerir. Entegrasyon testleri, JavaScript ve canlı arayüz senaryoları bu ölçüme dahil değildir.

### Profil korunuyor uyarısı

Tarayıcı başlangıçta `profile.json` dosyasını okuyamazsa veya dosya bozuksa o oturumda bu dosyaya yazmaz. Kasa anahtarı okunamadığında ya da şifreli kayıtların anahtarı eksik olduğunda aynı koruma devreye girer. Bu uyarı açıkken oturum değişiklikleri kalıcı olmaz.

Kaydetmeden çıkışı onaylayın. Profil klasörünün bir kopyasını alın, dosya izinlerini ve başka uygulamaların dosyayı kilitleyip kilitlemediğini kontrol edin. Yedekten dönmeniz gerekiyorsa aynı profile ait `profile.json` ve `vault.key` dosyalarını birlikte geri yükleyin. Dosyalar düzeldikten sonra tarayıcıyı yeniden açın. Normal bir oturumda sonradan oluşan geçici yazma hatalarında **Yeniden dene** kullanılabilir.

---

## ⌨️ Klavye Kısayolları

| Kısayol | Açıklama |
| :--- | :--- |
| `Ctrl/Cmd + T` | Yeni sekme |
| `Ctrl/Cmd + W` | Sekmeyi kapat |
| `Ctrl/Cmd + Tab` | Sonraki sekmeye geç |
| `Ctrl/Cmd + R` / `F5` | Sayfayı yenile |
| `Ctrl/Cmd + L` | Adres çubuğuna (Omnibox) odaklan |
| `Ctrl/Cmd + F` | Sayfada bul (Find Bar) |
| `Ctrl/Cmd + D` | Yer imi ekle / kaldır |
| `Ctrl/Cmd + B` | Yer imleri sayfası |
| `Ctrl/Cmd + Y` | Geçmiş sayfası |
| `Ctrl/Cmd + J` | İndirilenler sayfası |
| `Ctrl/Cmd + Shift + M` | Medya kontrollerini aç veya kapat |
| `Ctrl/Cmd + ,` | Ayarlar sayfası |
| `Ctrl/Cmd + Shift + P` | Şifreler sayfası |
| `Ctrl/Cmd + Shift + S` | Sync sayfası |
| `Ctrl/Cmd + Shift + N` | Gizli sekme (InPrivate) |
| `Ctrl/Cmd + Shift + E` | Uzantılar sayfası |
| `Ctrl/Cmd + Alt + I` | WebView DevTools aç |
| `Ctrl/Cmd + Alt + Delete` | Tüm tarama verilerini temizle |
| `Ctrl/Cmd + +` / `-` / `0` | Yakınlaştır / Uzaklaştır / Sıfırla |
| `Ctrl/Cmd/Alt + ←` / `→` | Geri / İleri |
| `Alt + Home` | Ana sayfaya git |
| `Page Up/Down`, `Home/End`, `↑/↓` | Sayfa kaydırma |
| `Escape` | URL veya arama çubuğundan çık |

---

## 🔗 İç Sayfalar (`about:*`)

| URL | Açıklama |
| :--- | :--- |
| `about:welcome` | Kompakt karşılama sayfası |
| `about:blank` | Boş sayfa |
| `about:version` | Sürüm ve yapı bilgisi |
| `about:history` | Gelişmiş tarama geçmişi (zaman aralığı temizleme destekli) |
| `about:downloads` | İndirilenler ve dosya yönetimi |
| `about:bookmarks` | Arama, tek seviyeli klasörler, düzenleme, geri alma ve HTML aktarımı |
| `about:import` | Chrome / Edge salt-okunur geçmiş ve yer imi içe aktarma |
| `about:import-bookmarks` | Chrome `Bookmarks` JSON içe aktarma |
| `about:settings` | Tarayıcı ayarları |
| `about:search-engines` | Varsayılan arama motoru seçimi |
| `about:passwords` | Kayıtlı şifreler |
| `about:vault` | OxiVault ana parolalı yerel şifre kasası |
| `about:cookies` | Cookie görüntüleme ve alan adı bazlı temizleme |
| `about:shield` | OxiShield izleyici/reklam/phishing kalkanı ayarları |
| `about:security` | TLS 1.2/1.3, AES-256-GCM, DPAPI, SHA-256 öz-testi ve lisans |
| `about:performance` | Donanım hızlandırma profili ve Memory Saver ayarları |
| `about:sync` | SHA-256 doğrulamalı yerel JSON snapshot dışa/içe aktarma |
| `about:account` / `about:profile` | İsteğe bağlı yerel hesap, profil adı ve avatar rengi |
| `about:extensions` | Uzantılar görünümü |
| `about:devtools` | Geliştirici araçları bilgisi |

---

## 🗂️ Proje Yapısı

```text
.github/workflows/ci.yml    # Windows / macOS / Linux CI ve lisans/hijyen kapısı
LICENSE                     # MIT lisansı
CHANGELOG.md                # Sürüm değişiklik günlüğü (v0.1.0 → v0.5.0)
THIRD_PARTY_NOTICES.md      # Üçüncü parti bağımlılık lisans dökümü
assets/                     # AppIcon.ico/.icns/.iconset, plist ve entitlements
scripts/                    # macOS bundle, iOS build ve ikon üretim betikleri
tests/pentest_security.rs   # Güvenlik regresyon testleri
src/
├── main.rs                 # Binary giriş noktası
├── lib.rs                  # Kütüphane kökü ve modül dışa aktarımları
├── browser.rs              # Tarayıcı durumu, sekmeler, profil, sync, about:* sayfaları
├── ui.rs                   # winit döngüsü, frameless HiDPI kabuk, wry WebView ve IPC
├── chrome_menu.rs          # 3-Nokta Quick-Action Drawer ve Bookmarks Bar
├── omnibox.rs              # O(n) Omnibox öneri motoru ve çizimi
├── find_bar.rs             # Find Bar (Ctrl/Cmd+F) durumu ve JS arama betiği
├── icons.rs                # Material Design vektör ikonlar (SVG-path ayrıştırıcı)
├── page_styles.rs          # Dahili about:* ve hata sayfası stilleri
├── crypto.rs               # SHA-256, PBKDF2-HMAC-SHA256, AES-256-GCM, DPAPI
├── vault_locker.rs         # OxiVault (MUK/VK sarmalama ve vault.json)
├── shield.rs               # OxiShield izleyici, reklam ve phishing/malware engelleme
├── adblock.rs              # Dinamik uBlock Origin Lite (MV3) yükleyici ve güvenli zip açıcı
├── dns.rs                  # Cloudflare 1.1.1.1 DoH ve WebView2 Local State yazıcısı
├── tracker_guard.rs        # Tracker Guard (GPC/DNT, istek/çerez engelleme, Privacy Sandbox)
├── autofill.rs             # Onaylı şifre doldurma mantığı
├── autofill_banner.rs      # Görsel autofill onay bandı
├── cookies.rs              # Cookie senkronizasyonu ve percent-encoding yönetimi
├── chrome_import.rs        # Chrome/Edge salt-okunur SQLite geçmiş ve yer imi aktarımı
├── hw_accel.rs             # Donanım hızlandırma profilleri, Memory Saver, AsyncProfileWriter
├── input.rs                # Klavye odağı, AltGr/IME güvenliği ve hız sınırlayıcı
├── url_input.rs            # UTF-8 güvenli imleç/seçim destekli adres çubuğu durumu
├── win_focus.rs            # Win32 SetFocus ve CF_UNICODETEXT pano yardımcıları
├── net.rs                  # reqwest + rustls (min TLS 1.2) ağ katmanı
├── platform/               # macOS ve iOS platform katmanı
└── html/css/dom/style/layout/render/types/url_bar/js.rs
                            # Dahili parse/render altyapısı ve test/fallback modülleri
```

---

## 📈 Geliştirme Geçmişi (Özet)

- **Faz 1:** `AES-256-GCM` / `DPAPI` parola kasası, `SHA-256`, MIT lisansı ve izole birim test temeli.
- **Faz 2 (A–C):** Win32 `SetFocus`, WebView2 kısayol köprüsü, `AppIcon.ico`, kompakt sayfa stilleri, onaylı autofill ve cookie alan adı yönetimi.
- **Faz 3 (A–C):** OxiVault (`about:vault`), Find Bar, AltGr/IME güvenliği, görsel autofill banner'ı ve GitHub Actions CI.
- **Faz 4 (A–C):** Atomik disk yazımı, OxiShield, sekme ergonomisi, Bookmarks Bar, Omnibox, 3-Dot Quick-Action Drawer ve penetrasyon test suiti.
- **Faz 5 (A–B):** Donanım hızlandırma profilleri, Memory Saver, lazy WebView, `AsyncProfileWriter`, Windows 11 frameless Chrome Refresh UI ve Material Design vektör ikonları.
- **Faz 6 (A–B):** Chrome/Edge salt-okunur içe aktarma (`about:import`), gelişmiş geçmiş/indirilenler, isteğe bağlı yerel hesap ve iç yönlendirme sertleştirmesi.
- **Faz 7 (A–B):** Yerleşik uBlock Origin Lite (MV3), Cloudflare `1.1.1.1` DoH, tüketici giriş sayfası (`about:welcome`), kategorize ayarlar, `Alt + Home` ana sayfa düğmesi ve yerel indirme klasörü seçici.
- **Faz 8 (A–D, `v0.2.0`):** Çerez yönetişimi ve canlı WebView2 izleyici çerez temizleyici, Tracker Guard (GPC/DNT, Privacy Sandbox kapatma, 3P çerez engelleme), gizli sekme izolasyonu, Suite 11 pentestler ve canlı Wikipedia / `1.1.1.1/help` / Google / YouTube uyumluluk doğrulaması.
- **Faz 11 (A–E):** `cosmic-text 0.19` keskin tipografi, Açık/Koyu/Sistem tema + DWM uyumu, Windows 11 Snap Layouts (`HTMAXBUTTON`), `WS_EX_NOACTIVATE` floating Omnibox/menü, `Ctrl+K` Komut Paleti, SSRF korumalı favicon & sekme ses kontrolü, Dikey Sekmeler, Sekme Grupları, Split View, `accesskit 0.25` UIA erişilebilirlik ağacı (`src/a11y.rs`) ve Pentest Süiti 12.

---

## 🤝 Katkıda Bulunma

1. Depoyu fork edin ve yeni bir dal oluşturun (`git checkout -b feat/yeni-ozellik`).
2. Değişikliklerinizi yapın; güvenlik veya yönlendirme dokunulduysa `tests/pentest_security.rs` testlerini ekleyin.
3. Yerel doğrulamayı çalıştırın (`cargo test --locked --lib && cargo test --locked --test pentest_security`).
4. Değişikliklerinizi açıklayıcı bir mesajla commit edip Pull Request açın.

---

## 📄 Lisans

[MIT](LICENSE) — doğrudan ve geçişli bağımlılık lisansları için [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) dosyasına bakın.
