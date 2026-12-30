# OxiBrowser performans planı · Faz 27–30

Başlangıç sürümü `c31adec` (Faz 26). Önce Windows'ta boşta çalışma maliyetini ölç ve düzelt. Ardından dolu profille karşılaştırılabilir ölçümler kur. Arama ve kayıt değişikliklerini aynı veri dağılımında doğrula.

## Görev paylaşımı

Codex kapsamı, sırayı ve teslimi koordine eder. Gemini Neon High uygulamayı denetler ve kod görevlerini Antigravity'de `neon_subagent` olarak görevlendirilen Gemini Helium'a verir. Bu fazlarda Helium XHigh kullanıldı. `astra_subagent` rolündeki GPT-6.2 Sol High, başlangıç ve son ölçümleri geçici derlemelerle karşılaştırır. Yazma kapsamı iş başında belirlenir. Sonraki iş, önceki değişikliğin test ve ölçüm durumuna göre açılır.

## Faz 27 · Boşta posta kutusu

- Aynı makinede, izole profille ve aynı derleme türüyle 60 saniye boyunca posta kutusu tarama sayısını, olay döngüsündeki `about_to_wait` çağrılarını ve ana sürecin CPU süresini kaydet. Başlangıç ve pencerenin yerleşme süresini dışarıda bırak.
- Windows'ta `instance-mailbox` dizinindeki değişikliklerin olay döngüsünü uyandırmasını sağla. İzleyiciyi başlatırken biriken mesajları ve bir turda 16'dan fazla gelen mesajları işle. İzleyici kurulamazsa veya çalışma sırasında durursa yönlendirmeyi sürdürecek bir yedek yol bırak.
- Aynı deneyi tekrarla. Sağlıklı izleyiciyle boşta periyodik tarama sayısı sıfır olmalı. İkinci süreçten gelen etkinleştirme ve URL isteklerini, profil ayrımını ve bekleyen izleyiciyle kapanışı sına. Diğer pencere olayları da `about_to_wait` çağırabildiğinden bu sayıyı ayrı raporla.

## Faz 28 · Gerçek oturum geri yükleme ve ölçüm

- Mevcut boş profil ve yeni sekme denemelerini koru. Her tekrarda benzersiz geçici bir profile sentetik yer imleri, 10.000 geçmiş kaydı ve N sekme yaz. 50 ve 100 sekmeli oturumların doğrudan açılmasını, doğru sayının geri gelmesini ve etkin sekmeyi denetle.
- Pencerenin görünmesini, sekme seçimini, WebView oluşumunu ve sayfanın hazır olmasını ayrı gözlemler olarak ele al. Ölçülemeyen olayları boş bırak. Ana süreç ve WebView2 bellek değerlerini, boşta CPU süresini, ham örnekleri, p50 ve p95 değerlerini örnek sayısıyla birlikte raporla.
- Tek koşu, tekrarlı koşu ve varsayılan çağrı biçimini dene. Küçük örnek kümelerini yalnızca betiğin işleyişini doğrulamak için kullan. Dikey sekme, bölünmüş görünüm, çerez deposu ve uzantı yüklerinde kare süresi ve WebView beklemeleri ayrı profil çalışması gerektirir.

## Faz 29 · Adres çubuğu ve komut paleti

- Her tuşta tekrar normalleştirilen metinleri ve paletin yeniden hesapladığı tam koleksiyon imzasını azalt. Değişiklik bilgisini yer imi ekleme, silme, geçmiş budama, içe aktarma ve yedekten dönüş yollarında güncel tut.
- Eski ve yeni sorgu sonuçlarını Türkçe ve Unicode, sıralama eşitlikleri, yinelenen URL, boş sorgu, sekme kipi, eşleşmesiz sorgu ve uzun girdilerle karşılaştır. Koleksiyon boyutu aynı kalan düzenlemeleri de sına.
- İlk indeks kurulumunu sıcak sorgudan ayrı ölç. Geniş profilde adres çubuğunun ilk beş sonucunu ve paletin ilk sekiz sonucunu koru. Gerçek UI çağrısındaki indeks geçerlilik kontrolünü ölçüme kat.

## Faz 30 · Profil kaydı ve yedek birleştirme

- Normal gezinmede değişmeyen büyük koleksiyonları tekrar karşılaştırma ve kopyalama maliyetini azalt. Yavaş yazımda bekleyen anlık görüntüleri birleştir. Açık kaydetme, hata, yeniden deneme ve kapanış sıralamasını koru.
- Mevcut JSON okuma ve yazma biçimini, gizli sekme ayrımını ve başlık kaydının gecikme sınırını doğrula. Aynı uzunluktaki değişiklikler dahil son durum diskten geri gelmeli.
- Yedek önizleme ve içe aktarmada çift döngüleri anahtar kümeleriyle değiştir. Geçmişte URL ve ziyaret zamanını birlikte kullan. En yeni 10.000 kaydı tut ve önizleme ile gerçek içe aktarma sayılarını karşılaştır.
- Büyük profilde hazırlık süresini, bekleyen yazma sayısını ve son kayıt doğruluğunu ölç. İndirme geçmişinin büyümesi, çerez silme doğrulaması, dikey panel tekrarları ve medya ile favicon işçilerinin maliyetini ayrı ölçümlerle önceliklendir.

## Doğrulama günlüğü

### Faz 27

Windows'ta iki geçici `dev` derlemesine tarama ve `about_to_wait` sayaçları eklendi. Çevrimdışı `about:blank` penceresi ve WebView hazır olduktan sonra 5 saniye beklendi. Ana sürecin CPU süresi WebView2 alt süreçlerini kapsamıyor.

| 60 saniyelik gözlem | Faz 26 | Faz 27 |
| --- | ---: | ---: |
| Boşta posta kutusu taraması | 150 | 0 |
| `about_to_wait` çağrısı | 170 | 2 |
| Ölçülen ana süreç CPU farkı (ms) | 109,375 | 0 |

İlk açılışta bir tarama yapıldı. Süreç CPU sayacındaki sıfır fark ölçüm çözünürlüğüne bağlıdır. İkinci süreçten `about:settings` açma ve küçültülmüş pencereyi sekme eklemeden etkinleştirme ayrı ayrı birer tarama gerektirdi. Kapanışta posta kutusu boştu. Windows izleyicisi hata verirse veya desteklenmiyorsa 400 ms yoklama sürer.

### Faz 28

PowerShell'de aynı makinede derlenmiş sürümlere ayrı ayrı uygulanacak komut

```powershell
.\scripts\bench_startup_memory.ps1 -ExePath .\target\release\oxibrowser.exe -RestoreSession -TabCounts 50,100 -Runs 3 -HistoryCount 10000 -BookmarkCount 2000 -IdleCpuWindowMs 1500
```

Her deneme ayrı bir profil ve WebView2 veri dizini kullanır. `bench.json` içindeki `window_ready_ms` ana pencereyi, `uia_tabs_ready_ms` erişilebilirlik ağacından sekme sayısı ve seçimin doğrulandığı anı ölçer. Yaşam döngüsü kaydı WebView sayısını verir. Oluşturma ve sayfanın hazır olma zamanları doğrudan ölçülemediği için `webview_created_ms` ve `page_ready_ms` boş kalır.

Son Windows release koşusunda her sekme sayısı için üç tekrar yapıldı. Pencere ve UIA süreleri başlatma anından itibaren p50 / p95 değerleridir. Bellek, süreç ağacının özel bellek toplamıdır. Üç tekrarda ölçülen p95 en yavaş koşuya yakındır.

| Geri yüklenen sekme | Pencere (ms) | UIA sekme doğrulaması (ms) | Özel bellek p50 (MB) | Geçerli bellek örneği |
| ---: | ---: | ---: | ---: | ---: |
| 50 | 320 / 321,8 | 769 / 769 | 431,06 | 2 / 3 |
| 100 | 493 / 509,2 | 900 / 952,2 | 430,67 | 3 / 3 |

Altı koşuda da beklenen sekme seçildi ve birer WebView oluşturma olayı kaydedildi. Bir 50 sekmeli koşuda WebView2 süreçleri bulunamadı ve izole dizinde bir çökme dökümü oluştu. Betik süreç örneklemesini sınırlı sayıda tekrarladı. WebView2 ve toplam bellek alanlarını boş bırakıp zamanlamayı ve ana süreç ölçümünü raporladı. Çökme nedeni bu fazda belirlenmedi. 1,5 saniyelik boşta ana süreç CPU örneklerinin tamamında ölçülen fark 0 ms oldu.

### Faz 29

Geçici `dev` ölçümünde 10.000 geçmiş kaydı, 2.000 yer imi ve 100 sekme kullanıldı. Altı sorgu için 240 sıcak ve 24 soğuk örnek alındı. Süreler sorgu başına p50 / p95 değerleridir ve ekran çizimini kapsamaz.

| Yol | Faz 26 (ms) | Faz 29 (ms) |
| --- | ---: | ---: |
| Adres önerileri, tekrarlı | 35,325 / 67,112 | 0,113 / 0,694 |
| Adres önerileri, ilk indeks dahil | Ayrı indeks yok | 27,290 / 30,271 |
| Komut paleti, tekrarlı | 1,416 / 1,989 | 0,148 / 0,158 |
| Komut paleti, ilk indeks dahil | 10,389 / 15,645 | 11,034 / 12,276 |

360 karşılaştırmada sonuçlar ve sıraları aynı kaldı. İlk sorgunun maliyeti hâlâ belirgin. Yeni arayüz kodunda yer imi ve geçmiş değişiklikleri revizyonu güncelleyen `Browser` yöntemlerinden geçmeli. Doğrudan alan düzenlemeleri revizyonu değiştirmediği için hızlı önbelleklerin erişimi uygulama içine sınırlandı. Dış çağrılar mevcut `suggest` ve `PaletteIndex` yollarını kullanabilir.

### Faz 30

Oturum kaydı 100 sekme, 10.000 geçmiş kaydı ve 2.000 yer imiyle ölçüldü. Yedek denemesinde hedef ve kaynakta ayrı ayrı 10.000 geçmiş kaydı ve 10.000 yer imi kullanıldı. Her koleksiyonda 5.000 kayıt çakıştı. Süreler `dev` derlemesinde elde edilen p50 / p95 değerleridir. Oturum kaydı ve `flush` için 40, yedek için 11 örnek alındı. Yedek ölçümünde p95 en yüksek örneğe karşılık geliyor.

| İşlem | Faz 26 (ms) | Faz 30 (ms) |
| --- | ---: | ---: |
| Arayüzde oturum kaydını hazırlama | 1,829 / 2,616 | 0,176 / 0,356 |
| Ayrı `flush` çağrısı | 64,733 / 70,239 | 62,936 / 75,776 |
| Yedek önizleme | 1.696,241 / 1.768,133 | 369,839 / 462,889 |
| Yedeği uygulama ve diske yazma | 1.692,749 / 1.842,024 | 327,017 / 386,542 |

Arayüz yolu değişmeyen koleksiyonları yeniden kullanıyor. Genel `persist_session()` çağrısından sonra aynı uzunlukta iki doğrudan değişiklik, `flush` çağrısı olmadan 152 ms içinde diskten okundu. 100 hızlı güncellemeden sonra son durum kaydedildi ve gizli sekme dışarıda kaldı. Bir yazım sürerken bariyerler arasındaki bekleyen işler bir normal ve bir ertelenmiş kayda birleştiriliyor.

Yedek önizleme ve uygulama sayıları eşleşti. Geçmişte en yeni 10.000 kayıt tutuldu ve 15.000 yer imi diskten doğrulandı. Tam JSON serileştirme ve atomik disk yazımı sürüyor. Bu koşuda `flush` p95 değeri 5,54 ms yükseldi.
