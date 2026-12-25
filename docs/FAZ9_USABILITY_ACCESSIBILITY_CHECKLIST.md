# Faz 9 — Sekme Yönetimi, Klavye Kısayolları ve Erişilebilirlik Kullanıcı Test Listesi

Bu liste, OxiBrowser `v0.2.0+` üzerinde gerçek kullanıcılarla yapılacak kısa kullanılabilirlik ve erişilebilirlik oturumları için hazırlanmıştır. Her maddeyi **Geçti / Sorunlu / Atlandı** olarak işaretleyip gözlemleri not edin.

## 1. Sekme Yönetimi
- [ ] `+` veya `Ctrl/Cmd + T` ile yeni sekme açma ve `about:welcome` odaklanması
- [ ] Çoklu sekmede (`1`, `3`, `5`, `10` sekme) aktif sekme başlığı, kapat (`×`) ve kaydırma/kırpma ergonomisi
- [ ] Sekme sabitleme (pin) ve sabitlenmiş sekmenin kazara kapanmaması
- [ ] Kapatılan normal sekmeyi **Geri aç** (`Ctrl/Cmd + Shift + T` veya açılır menü) ile geri yükleme
- [ ] Gizli sekme (`Ctrl/Cmd + Shift + N` veya açılır menü → *Gizli mod*) açma; geçmişe ve kapatılan sekmelere düşmediğini doğrulama
- [ ] **Memory Saver** (`about:performance`) ile arka plan sekmesi uyutma ve sekmeye dönüldüğünde sorunsuz yeniden yüklenme

## 2. Chrome Tarzı Açılır Menü & Klavye Kısayolları
- [ ] Sağ üst üç nokta (`⋮`) düğmesine tıklayınca menünün web sayfasını **aşağı kaydırmadan** sağa hizalı açılması
- [ ] Açılır menüde `Yakınlaştır` (`−` / `%100` / `+`) düğmelerine art arda basarken menünün açık kalması
- [ ] `Escape` veya menü dışı tıklama ile menünün anında kapanması
- [ ] `Ctrl/Cmd + L` (Omnibox), `Ctrl/Cmd + F` (Sayfada Bul), `Ctrl/Cmd + Y` (Geçmiş), `Ctrl/Cmd + J` (İndirilenler), `Ctrl/Cmd + ,` (Ayarlar), `Alt + Home` (Ana Sayfa), `Ctrl/Cmd + Shift + L` (OxiVault kilitle)
- [ ] Türkçe-Q klavyede `AltGr` karakterleri (`@`, `{`, `[`, `]`, `}`, `\`, `|`, `€`) ve `ğ ü ş ı ö ç İ` girişinin Omnibox / Find Bar / Web formlarında hatasız çalışması

## 3. Site İzinleri ve İndirme Uyarıları
- [ ] `about:permissions` üzerinde origin bazlı Kamera / Mikrofon / Bildirimler / Konum ayarlarını `Sor / İzin Ver / Engelle` olarak değiştirme ve sıfırlama
- [ ] `about:downloads` ekranında `.pdf`, `.exe`, `.pdf.exe` ve `http://` dosyalar için doğru risk rozetlerinin (`Güvenli` / `Dikkat` / `Yüksek Risk` / `HTTP Uyarısı`) görünmesi
- [ ] `about:security` ekranında kurulu WebView2 Evergreen Runtime sürümünün ve güncellik notunun görünmesi

## 4. Erişilebilirlik & Görsel Okunabilirlik
- [ ] `%100`, `%125`, `%150` ve `%200` pencere/sayfa yakınlaştırmada metin kırpılması veya taşma olmaması
- [ ] Yalnızca klavye ile (`Tab`, `Enter`, `Space`, `Escape`, ok tuşları) `about:welcome`, `about:settings`, `about:cookies`, `about:permissions` üzerinde dolaşabilme
- [ ] Renk kontrastı: aktif sekme, kalkan/çerez rozetleri, devre dışı geri/ileri düğmeleri ve açılır menü kısayol etiketleri net okunuyor mu?
- [ ] Yüksek DPI (`%125` / `%150` Windows ölçekleme) altında ikon ve yazı keskinliği

## Geri Bildirim Kaydı
| Test Eden | Tarih | Senaryo / Madde | Sonuç | Not / İyileştirme Önerisi |
| :--- | :--- | :--- | :--- | :--- |
| Otomatik test | 26.12.2026 | Faz 14B, uzun Türkçe adres ve imleç | Geçti | %100, %125, %150, %200 için metin dilimi, seçim ve konum hesapları. AltGr ve Home/End birim testleri ayrıca çalıştı. |
| Windows UI Automation | 26.12.2026 | Adres odağı, değer değiştirme, yeni sekme | Geçti | İki yerel test sitesi ve geçici profil kullanıldı. |
| Windows UI Automation | 26.12.2026 | Menü ve Esc | Geçti | Menü düğmesinden açıldı. Ok tuşları ve Enter ile %110 yakınlaştırma, Esc ile menü düğmesine dönüş doğrulandı. |
| Windows sürüm derlemesi | 26.12.2026 | Dikey liste ve paneller | Geçti | Açık ve koyu temada kaydırılan 30 sekmede üçüncü satır kapatıldı. Bölünmüş görünümde uyutma, F11 ve dar pencerede HTML5 tam ekran dönüşü denendi. |
| WebView2 | 26.12.2026 | İzinler | 24/24 | İki site ve dört izin için üç karar motor olayında okundu. Test derlemesi donanım erişiminden önce isteği reddetti. Sıfırlama ve gizli kararlar ayrıca birim testleriyle doğrulandı. |
| NVDA | 26.12.2026 | Dört ölçekte ekran okuyucu, palet, menü ve sayfaya dönüş | Bekliyor | NVDA kurulu olmadığından sesli geri bildirim ve gerçek ekran ölçeği matrisi doğrulanmadı. |
