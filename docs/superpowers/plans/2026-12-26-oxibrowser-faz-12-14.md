# OxiBrowser geliştirme planı · Faz 12–14

**26 Aralık 2026** · Uygulama kaydı · `v0.2.0` / `master` / `d0c269a` (Faz 11E)

Amaç, kullanıcının tarayıcıyı yeniden açtığında kaldığı yerden devam edebilmesi, gizli işlemlerin normal profilden ayrı kalması ve temel görevlerin yalnızca klavyeyle tamamlanabilmesi.

| Faz | Kullanıcıya teslim edilecek sonuç | Tamamlandığını gösteren deneme |
| --- | --- | --- |
| **12 · Profil ve gizlilik** | Gizli işlemler normal profile karışmaz. Yedekten seçilen sekmeler geri gelir. | İki sekmeyi içe aktar, uygulamayı kapatıp aç. İki sekme de doğru sırada, gizli kayıt sayısı sıfır. |
| **13 · Çok sekmeli çalışma** | Dikey listede görünen sekme işlem görür. Gruplar ve yan yana çalışma tutarlı kalır. | 30 sekmede kaydır, grupla, panel değiştir ve arka planı uyut. Yanlış sekme kapanmaz, görünür panel uyumaz. |
| **14 · Denetimler ve sürüm** | Site tercihleri uygulanır, ekran okuyucu komutları çalışır, sürüm ölçümleri tekrarlanabilir. | İki test sitesinde izin ve silme sonuçlarını, klavye akışını ve aynı makinedeki performans farkını göster. |

**26 Aralık uygulama sonucu** · Faz 12, 13 ve 14 sırayla uygulandı. Ana test koşularında 346, 352 ve 359 test geçti. Her fazda ayrı çalıştırılan üç test de geçti. Windows canlı denemelerinde motorun 24 izin kararı kaydedildi. Gerçek cihaz erişimi, NVDA ve uzak CI sonuçları açık. Sürüm onayı verilmedi.

**Önerilen sıra**

Önce 12C’deki iki sekmeli örneği regresyon testine dönüştür. 12A ve 12B birbirinden bağımsız yürütülebilir. 12C’nin kayıt yolu 12B’ye, 13B’nin grup geri yüklemesi 12C’ye, 14B’nin erişilebilirlik ağacı 13A ve 13C’ye bağlı. 13A’daki yanlış sekmeyi kapatma riskini erkenden düzelt. Karşılaştırma için başlangıç derlemesini `d0c269a` üzerinden sakla.

## Kararların dayanağı

Plan öncesinde OxiBrowser kasasındaki **83 Markdown notu ve 1 Canvas** okundu. Altı ana not, 16 hafıza kaydı, 56 dosya notu, dört modül özeti ve grafik notu incelendi. `03-Uc-Fazli-Gelistirme-Sistemi` ilk yedi fazı anlatıyor. Faz 8–11 için ana sayfa, Faz 10 ve 11 raporları, Git geçmişi ve güncel kod birlikte değerlendirildi.

| Kanıt | Gözlem | Karar |
| --- | --- | --- |
| Windows, Rust 1.98.1, izole profil | 266 birim + 59 güvenlik + 4 uyumluluk = **329 geçti**, 0 hata. Ağ isteyen 2 test atlandı. `cargo check --locked --offline --all-targets` başarılı. | Başlangıç ölçümü bu sonuçtur. Canlı WebView davranışları ayrıca sınanacak. |
| İki geçici profil, gerçek `about:sync-import` yönlendirmesi | Kaynakta iki sekme vardı. Hedef başarı bildirdi. Bellekte, kayıtta ve yeniden açılışta yalnız `about:sync` kaldı. | 12C’de içe aktarma işlemini yeniden açılışa kadar sına. |
| Dikey liste hesabı, 30 sekme, 102 px liste yüksekliği, 68 px kaydırma | İlk görünür satırın indeksi 2. Çizimin kullandığı eşleme sekme 1’i, kapatma hesabı sekme 3’ü seçti. | 13A’da aynı satır verisini çizim, tıklama ve erişilebilirlik için kullan. |

Son iki deneme proje kütüphanesiyle, pencere açmadan yapıldı. Diğer bulgular kod incelemesine dayanıyor. İşaretli kutular uygulanan işleri gösterir. Açık kutularda canlı doğrulama bekleyen adımlar var.

**Mimari yaklaşım**

Sekme ve profil kararlarını `src/browser.rs` ile ilgili Rust modüllerinde tut. `src/ui.rs` pencere olaylarını, çizimi ve WebView çağrılarını yönetsin. Mevcut `winit`, `wry`, `tiny-skia`, `cosmic-text`, `serde` ve `AccessKit` altyapısını kullan.

## Faz 12 — Gizli gezinme ve oturum kurtarma

### 12A · Alt sekme ve indirmelerde gizli modu koru

`src/ui.rs` içindeki `with_new_window_req_handler` yalnız URL’yi kuyruğa alıyor. `drain_pending_new_tabs` normal sekme açıyor. İndirme başlangıcı ve bitişi doğrudan profil kayıtlarına gidiyor.

- [x] `src/browser.rs` ve `tests/pentest_security.rs` içinde normal ve gizli sekmeden aynı anda alt sekme açan, kaynak kapanınca da sonucu kontrol eden testler ekle.
- [x] `queue_new_tab` ile hedef URL’yi, kaynak sekme kimliğini ve açıldığı andaki gizlilik durumunu birlikte taşı. `new_tab_with_options` çağrısında bu durumu kullan.
- [x] İndirme başlangıcı ve bitişini aynı işleme bağla. Gizli indirme bilgisini yalnız bellekte tut. Aynı URL’den gelen normal indirme kendi durumunu korusun.

**Kabul ölçütü**

Kullanıcının kaydettiği dosya yerinde kalır. Gizli işleme özgü URL ve yol bilgisi geçmişte, kapatılan sekmelerde, `profile.json` ve `profile-sync.json` içinde bulunmaz. Normal sekme ve normal indirme yeniden açılışta görünür.

### 12B · Profil yazma hatalarını görünür kıl

`ProfileStore::save` doğrudan yazıyor, `save_background` ayrı bir kuyruk kullanıyor. Pencere kapanırken `flush` hatası günlüğe yazılıyor. Faz 4C raporundaki okunamayan kasa kayıtlarının sessizce atlanması da `VaultLocker::list_entries` içinde sürüyor.

- [x] `src/hw_accel.rs` ve `src/browser.rs` testlerinde geciktirilmiş bir yazma, araya giren ayar değişikliği, yazma hatası ve yeniden deneme sırasını kur.
- [x] Profil kayıtlarını mevcut `AsyncProfileWriter` üzerinden sıraya al. Kullanıcı kaydettiğinde veya pencereyi kapattığında son yazma işleminin sonucunu bekle. `src/ui.rs` üzerinden “Kaydedilemedi” uyarısını ve “Yeniden dene” düğmesini göster.
- [x] `src/vault_locker.rs` içinde okunamayan kayıtları say. `src/browser.rs` içindeki `vault_html` uyarıda yalnızca bu sayıyı göstersin. Okunamayan kaydı değiştirme veya silme.

**Kabul ölçütü**

100 ardışık sekme ve ayar değişikliğinden sonra son durum diskten geri gelir. Yazma hatasında son sağlam profil korunur. İki sağlam ve bir okunamayan kasa kaydında iki sonuç ile bir uyarı görünür.

### 12C · Seçilen sekmeleri yedekten geri yükle

`src/browser.rs` içinde `merge_profile_data` içe aktarılan sekmeleri profil verisine yazıyor. Ardından `plan_navigation` içindeki `persist_session` açık sekmeleri kaydedince içe aktarılan liste kayboluyor. `sync_html` ekranı parolaların taşınacağını söylüyor. Dışa aktarma kodu parolaları yedekten çıkarıyor.

- [x] `src/browser.rs` testlerinde iki ayrı `TempProfileGuard` kullan. Kaynakta `https://study.example/one` ve `https://study.example/two` açık, ikincisi etkin olsun. Hedefte `about:sync` ve bir normal sekme aç. İçe aktarma yolunu kullanıcı arayüzünün çağırdığı `plan_navigation` üzerinden çalıştır.
- [x] Önizlemede eklenecek ve atlanacak kayıt sayılarını göster. “Sekmeleri de aç” seçilirse mevcut sekmeleri koru, seçilen normal sekmeleri yeni kimliklerle canlı listeye ekle. Aynı yedeği tekrar seçtiğinde zaten eklenen sekmeleri çoğaltma. Parolaların taşınmadığını açıkça yaz.
- [x] `export_sync_snapshot` için mevcut `src/crypto.rs` içindeki `write_file_atomic` yardımcısını kullan. Sürüm ve bütünlük kontrolü geçmeden hedefi değiştirme. Canlı liste ve etkin sekme eşleştikten sonra kaydet ve `src/ui.rs` içindeki `sync_webviews` ile yenile.

**Kabul ölçütü**

İçe aktarma sonunda iki adres doğru sırada eklenir ve ikincisi etkindir. `flush` ve `restore_session_or_welcome(None)` sonrasında sonuç aynıdır. İkinci aktarımda eklenen sekme sayısı sıfırdır. İptal veya bozuk yedek mevcut veriyi değiştirmez.

**Fazı tamamlama koşulu**

Üç senaryoyu hem temiz bir profilde hem de önceki sürümle oluşturulmuş bir test profilinde doğrula. Bir gizli kaydın kalıcılaşması veya normal sekme kaybı sürümü durdurur.

## Faz 13 — Çok sekmeli çalışma

### 13A · Görünen satırla işlem yapılan sekmeyi eşleştir

`src/tab_groups.rs` içindeki `compute_vertical_tab_slots` ekran dışında kalan satırları eliyor ve asıl indeksleri koruyor. `src/ui.rs` içindeki `draw_vertical_sidebar` ise kalan satırları görünür listenin başından eşliyor.

- [x] `src/tab_groups.rs` testlerine yukarıdaki 68 px örneğini ekle. Ayrıca daraltılmış bir grubun ardından listenin sonuna kaydırmayı ve pencereyi büyütmeyi dene.
- [x] Her satır için `slot.index → visible[slot.index] → tab.id` eşlemesini tek yerde üret. Çizim, üzerine gelme, seçme, ses, orta tık ve kapatma aynı satırı kullansın. Kaydırmayı içerik yüksekliği ile görünüm yüksekliği arasındaki farkla sınırla.
- [x] `src/ui.rs` içindeki `sync_a11y_tree` için yatay ve dikey yerleşimden gerçek sekme kimliği ve konumu aktar. Daraltılan grubun yeniden açılabilen bir başlığı olsun.

**Kabul ölçütü**

30 sekmeye farklı başlıklar ver. Listenin başında, ortasında ve sonunda %100 ve %150 ölçekte görünen başlık, ekran okuyucunun okuduğu başlık ve işlem yapılan sekme eşleşir. 68 px örneğinde ilk satırın hem başlığı hem kapatma hedefi 3’tür.

### 13B · Grupları düzenle ve yeniden başlatınca koru

`group_active_tab` atanmamış sekme için yeni grup oluşturuyor. `Tab.group_id` kaydedilebiliyor ancak `TabGroupRegistry` boş başlıyor. Tek başına grup numarası adı, rengi veya daraltma durumunu geri getirmiyor.

- [x] `src/browser.rs` ve `src/tab_groups.rs` içinde üç normal sekme, bir gizli sekme, yalnız eski alanları içeren profil ve karşılığı olmayan grup kimliğiyle geri yükleme testleri yaz.
- [x] `src/command_palette.rs` ve `src/ui.rs` üzerinden gruba ekleme, gruptan çıkarma, adlandırma ve renk seçme işlemlerini sun. Üyelik için sekmenin `group_id` alanını kullan. Grup başlığı ve özelliklerini `ProfileData` içinde geriye uyumlu, varsayılanı boş bir listede sakla.
- [x] Yalnızca en az bir normal sekme içeren grupları kaydet. Gizli üyeleri dışarıda bırak. Açılışta üyelikleri yeniden kur, eksik gruba işaret eden sekmeyi bağımsız aç. 12C’deki içe aktarmada çakışan grup kimliklerini de eşle. Eski yedekleri kendi sürümlerinin veri biçimiyle doğrula.

**Kabul ölçütü**

“Araştırma” grubuna üç sekme ekle, birini çıkar, grubu daralt ve yeniden başlat. İki üye, ad, renk ve daraltma durumu korunur. Çıkarılan sekme bağımsız kalır. Gizli sekme ve yalnız ona ait grup geri gelmez.

### 13C · Bölünmüş görünümde odağı ve belleği birlikte yönet

`pending_webview_focus` yalnızca bir doğru/yanlış değeri taşıyor. `sync_webviews` iki paneli gösterirken `sleep_tabs` tek etkin sekme üzerinden karar veriyor.

- [x] `src/tab_groups.rs` içinde iki görünür sekme ile odaktaki paneli birlikte temsil et. `src/ui.rs` içindeki `drain_pending_webview_focus` çağrısına kaynak sekme kimliğini taşı. Kapanmış veya görünmeyen sekmeden gelen gecikmiş odağı yok say.
- [x] Üçüncü sekme seçildiğinde odaktaki paneli değiştir. `src/hw_accel.rs` içindeki otomatik ve elle uyutma kararlarında iki görünür paneli de koru. Sabitlenmiş veya yüklenen sekmeler için mevcut kuralları sürdür.
- [x] A ve B’yi yan yana aç, B’ye tıkla, C’yi seç, arka planı uyut, `F11` ve `Esc` kullan, C’yi kapat. Aynı akışı HTML5 tam ekran ve dar pencereyle tekrarla.

**Kabul ölçütü**

A ve C görünürken adres çubuğu ve geri komutu C’yi izler. A ile C uyumaz. Tam ekrandan dönünce aynı iki panel geri gelir. C kapatılınca odak görünür bir sekmeye geçer.

**Fazı tamamlama koşulu**

Bu üç akışı açık ve koyu temada tekrarla. Faz 10’daki sabit sekme sınırını, sürükleyerek sıralamayı ve `Ctrl+Shift+PageUp/PageDown` davranışını da doğrula. Yanlış hedefe giden tek bir kapatma işlemi bile yayını durdurur.

## Faz 14 — Site denetimleri, erişilebilirlik ve sürüm doğrulaması

### 14A · Site ayarlarının etkisini tarayıcı motorunda doğrula

`delete_cookies_for_domain` profil listesini değiştiriyor. Çerez ekranı her açılışta listeyi WebView’dan yeniden alıyor. `about:permissions` kararları kaydediyor. Mevcut `tests/site_compat_regression.rs` testi ayar kaydını ve sayfayı denetliyor. Gerçek izin isteğindeki davranış henüz doğrulanmadı.

- [x] `src/cookies.rs`, `src/browser.rs` ve `src/ui.rs` içinde alan adına göre silmeyi hedef WebView’ın çerez deposuna uygula. İzleyici temizliğindeki `delete_cookie` yaklaşımını kullan. Sonucu yeniden oku ve yalnız başarıyla silinenleri say. Kısmi hatayı açıkça göster.
- [x] `src/site_security.rs` kararlarını Windows’ta WebView2’nin izin isteğiyle eşleştir. Desteklenmeyen motor veya izin türünde yönetimin sisteme ait olduğunu göster. Gizli oturumda verilen geçici kararı normal profile yazma.
- [ ] İki kontrollü test sitesinde kamera, mikrofon, bildirim ve konum için “Sor”, “İzin ver” ve “Engelle” kararlarını dene. Sonra sıfırla. Motor kararını ve işletim sistemi kaynaklı engeli ayrı kaydet.

**Kabul ölçütü**

A sitesinin çerezleri silindikten sonra ekranı ve uygulamayı yeniden aç. A’nın çerezleri geri gelmez, B’nin oturumu ve diğer site verileri korunur. Windows’ta 2 site × 4 izin × 3 karar için **24 sonuç** kaydedilir. Sıfırlama ve gizli oturum ayrıca geçer.

### 14B · Ekran okuyucu ve klavyeyle aynı işleri tamamla

`src/a11y.rs` erişilebilirlik ağacını oluşturuyor. `src/ui.rs` içindeki `OxiA11yActionHandler::do_action` boş. Faz 2A raporunda bahsedilen uzun adreslerde `draw_toolbar` imleci hâlâ sağ kenarda sınırlıyor.

- [x] `src/a11y.rs` testlerinde düğmeler için `Click`, sekmeler için `Focus` ve adres çubuğu için `SetValue` desteğini denetle. İstekleri pencere olay döngüsüne ilet. 13A’daki geçerli kimlikleri ve mevcut komut işleyicilerini kullan.
- [x] `src/chrome_menu.rs`, `src/command_palette.rs` ve `src/ui.rs` içinde ok tuşları, Enter ve Esc için görünür odağı koru. Esc menüyü kapatınca odak menüyü açan denetime dönsün.
- [x] `src/url_input.rs` ve `draw_toolbar` içinde odaklı uzun adresi imleçle birlikte yatay kaydır. Metin, seçim ve imleç aynı başlangıç noktasını kullansın. Türkçe karakterleri, AltGr ve Home/End’i dene.

**Kabul ölçütü**

Windows’ta NVDA ile fare kullanmadan yeni sekme aç, uzun adresi düzenle, paletten sekme seç, menüden yakınlaştır ve sayfaya dön. %100, %125, %150 ve %200 ölçekte odak kaybolmasın. Sonuçları `docs/FAZ9_USABILITY_ACCESSIBILITY_CHECKLIST.md` üzerinden kaydet.

### 14C · Sürüm kararını tekrarlanabilir ölçümlere bağla

- [x] `scripts/smoke_sites.ps1` içinde yalnız başlığa bakarak başarı verme. Beklenen siteyi ve sayfaya özgü içerik işaretini doğrula. Zaman aşımını, yanlış sayfayı ve doğrulanamayan içeriği raporla. Bir deneme başarısızsa betik sıfırdan farklı kodla çıksın.
- [x] `scripts/bench_startup_memory.ps1` içinde pencerenin açıldığını ve gerçek sekme sayısını doğrula. Aynı makine, WebView2 sürümü ve temiz profil koşullarında başlangıç ve aday derlemeleri için beşer tur ölç. 1, 3, 5 ve 10 sekmede kabuk ile WebView2 belleğini ayrı kaydet.
- [ ] `.github/workflows/ci.yml` içinde mevcut üç işletim sisteminde kilit dosyasıyla testleri ve hedef kontrolünü çalıştır. Rust 1.89 için ayrı derleme kontrolü ekle. `Cargo.toml` ile `README.md` arasındaki 1.89 / 1.75 ve README içindeki 59 / 54 güvenlik testi farklarını doğrulanmış sonuçlara göre düzelt. `CHANGELOG.md` dosyasına teslim edilen işlevleri, faz raporlarına geçen, başarısız ve atlanan denemeleri yaz.

**Kabul ölçütü**

Hata sayfası ve eksik sekme örnekleri başarı sayılmaz. Önerilen sınır, pencerenin açılış süresi ile 10 sekmedeki toplam belleğin medyanında başlangıca göre en fazla %10 artıştır. Aşılırsa ölçümü tekrarla, nedeni açıklayıp düzeltmeden sürümü onaylama.

**Fazı tamamlama koşulu**

Temiz profilde 12–14 akışlarını sürüm derlemesiyle yeniden çalıştır. Windows, macOS ve Linux CI sonuçlarını, Windows canlı testlerini ve atlanan platform denemelerini ayrı göster. Kritik işlemleri doğrulamadan yayına geçme.

## Uygulama ve doğrulama

12A’dan 14C’ye kadar her iş paketini ayrı bir değişiklik olarak incele. Önce davranışı gösteren testi ekle, mevcut sürümde neden başarısız olduğunu doğrula, düzeltmeyi yap ve aynı testi tekrar çalıştır. İlgili testlerle ortak kontroller geçince değişikliği kaydet. Gerçek kullanıcı profilini kullanma.

### İlk regresyon testi

Bu örneği uygulama sırasında `src/browser.rs` içindeki `tests` modülüne ekle. Örnek, `d0c269a` kütüphanesiyle ayrı olarak derlenip çalıştırıldı. Son karşılaştırmada iki adres beklenirken boş liste döndü. Bu ek test yukarıdaki 329 teste dahil değil. 12C’de önizleme eklendiğinde kayıttan önce kullanıcı onayını da testten gönder. Bu örnek yalnız sekmelerin korunmasını sınar.

```rust
#[test]
fn sync_import_keeps_tabs_after_restart() {
    let src = TempProfileGuard::new("sync_src");
    let dst = TempProfileGuard::new("sync_dst");
    let mut a = src.browser();
    a.profile.data.settings.sync_snapshot_path = Some(src.sync_path());
    let urls = ["https://study.example/one", "https://study.example/two"];
    for url in urls {
        a.new_tab(url);
    }
    a.persist_session();
    a.profile.flush().unwrap();
    a.export_sync_snapshot().unwrap();

    let mut b = dst.browser();
    b.profile.data.settings.sync_snapshot_path = Some(src.sync_path());
    b.new_tab("about:sync");
    let _ = b.plan_navigation("about:sync-import");
    b.profile.flush().unwrap();
    drop(b);

    let mut reopened = dst.browser();
    reopened.restore_session_or_welcome(None);
    let restored: Vec<_> = reopened.tabs.iter()
        .map(|tab| tab.url.as_str())
        .filter(|url| urls.contains(url))
        .collect();
    assert_eq!(restored, urls);
}
```

Testi ekledikten sonra `cargo test --locked --lib sync_import_keeps_tabs_after_restart` çalıştır. Düzeltmeden sonra beklenen sonuç `1 passed, 0 failed`.

### Her fazın sonunda

Proje kökünde, Windows için x64 Visual Studio geliştirici ortamında çalıştır. Yerel bağımlılıklar hazırsa ilk iki komuta `--offline` eklenebilir.

```powershell
cargo test --locked --lib --test pentest_security --test site_compat_regression
cargo check --locked --all-targets
cargo build --release --locked --bin oxibrowser
```

Beklenen sonuç sıfır başarısız test ve başarılı derlemedir. Yeni senaryoları da say. Ağ erişimi olan ayrı koşuda `cargo test --locked --lib -- --ignored` ile TLS ve DoH sonuçlarını raporla. Windows performans ve site kontrollerini 14C’deki betik düzeltmelerinden sonra çalıştır. Bellek betiği `OXIBROWSER_OFFLINE` ayarını değiştirdiği için iki betiği ayrı PowerShell süreçlerinde başlat.

```powershell
$env:OXI_TEST_EXE = (Resolve-Path '.\target\release\oxibrowser.exe').Path
pwsh -NoProfile -Command '& .\scripts\bench_startup_memory.ps1 -ExePath $env:OXI_TEST_EXE -TabCounts 1,3,5,10'
pwsh -NoProfile -File .\scripts\smoke_sites.ps1 -ExePath $env:OXI_TEST_EXE
```

**Karşılaştırma**

Aynı düzeltilmiş betikleri hem `d0c269a` hem aday derlemesinde kullan. Her koşu için yeni bir geçici profil ve ayrı bir rapor dizini oluştur. Test raporuna commit, işletim sistemi, WebView sürümü, geçen ve atlanan senaryolar, ölçüm medyanları ve kişisel veri içermeyen kanıtları ekle.

**Geri dönüş**

Profil biçimi değişmeden önce son sağlam yerel kopyayı koru. Geçiş başarısızsa yeni yazmayı durdur, önceki sürümle eşleşen kopyadan geri yüklemeyi izole profilde doğrula. Taşınabilir JSON dışa aktarımı parola kasasını içermez.

## Önceki notlardan devreden kararlar

Faz 4C’deki okunamayan kayıt uyarısı 12B’ye, Faz 2A’daki uzun adres düzenleme işi 14B’ye alındı. `about:shield` alt bağlantıları güncel `shield_html` içinde zaten aynı liste öğesinde. Dar ekranı görsel kontrolde doğrula. macOS Keychain, Linux Secret Service ve Windows çalıştırılabilir dosya ikonu ayrı platform işleri olarak bekliyor. Bu üç fazda öncelik veri kaybını ve yanlış sekmede işlem yapılmasını önlemek.

[Mevcut mimari ve kısayollar](../../../README.md) · [Sürüm geçmişi](../../../CHANGELOG.md) · [Kullanılabilirlik kontrol listesi](../../FAZ9_USABILITY_ACCESSIBILITY_CHECKLIST.md) · [CI yapılandırması](../../../.github/workflows/ci.yml)
