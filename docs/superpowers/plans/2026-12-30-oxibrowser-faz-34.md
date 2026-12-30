# OxiBrowser Faz 34 — Çerez doğrulaması ve profil kaydı

## Çerezler

Normal profilde ekleme, aynı anahtarı değiştirme, alan adına göre silme, süre aşımı ve toplu temizleme revizyona yansır. Değişmeyen WebView listesi ve gizli sekmeler normal profil revizyonunu ilerletmez. Doğrudan, aynı uzunluktaki bir düzenlemenin diske ulaşması hem `flush` hem kapanış için sınanır.

Elle silme ve otomatik temizleme aynı doğrulama yolunu kullanır. Silme çağrısı başarılı olan bir anahtar, depodan yeniden okunan listede yoksa bir kez sayılır. Ad ve yol birebir, alan adı ASCII harf büyüklüğünden bağımsız eşleştirilir. Alan adı eksikse işlem doğrulanamaz. İkinci okuma başarısızsa sayaçlar ve son bilinen liste korunur. Hata ve eşzamanlı değişiklik senaryoları yapay WebView çerezleri ve denetimli okuma yanıtlarıyla sınandı.

## Profil ölçümü

```sh
cargo test --locked --lib benchmark_profile_flush_stages -- --ignored --nocapture
cargo test --locked --release --lib benchmark_profile_flush_stages -- --ignored --nocapture
```

Windows üzerinde her derlemede geçici bir profil, 100 sekme, 10.000 geçmiş kaydı ve 2.000 yer imi kullanıldı. Üç senaryo dönüşümlü çalıştırıldı. Her biri için üç ısınma turu atıldı ve 40 örnek alındı. Her turda disk içeriği, süre ölçümü bittikten sonra beklenen JSON ile bayt düzeyinde karşılaştırıldı. Test çıktısındaki süreler mikrosaniyedir. Tabloda süreler milisaniye, p50 medyan, p95 ise küçükten büyüğe sıralanan 40 örneğin 38. değeridir.

| Derleme | Senaryo | Yazım/tur | Hazırlık p95 | Flush p50 | Flush p95 | Karşılaştırma p95 | Bariyer p95 | JSON p95 | write_all p95 | sync_all p95 | rename p95 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| dev | Oturum | 1 | 0,097 | 49,268 | 52,890 | 0,758 | 52,257 | 47,055 | 0,654 | 4,073 | 0,685 |
| dev | Başlık | 1 | 0,067 | 49,046 | 50,585 | — | 50,583 | 44,423 | 0,709 | 3,993 | 0,652 |
| dev | Oturum → başlık | 2 | 0,108 | 98,503 | 103,601 | 0,700 | 102,978 | 90,889 | 1,263 | 8,084 | 1,343 |
| release | Oturum | 1 | 0,058 | 6,853 | 11,005 | 0,433 | 10,630 | 2,220 | 0,611 | 7,003 | 0,654 |
| release | Başlık | 1 | 0,024 | 6,996 | 11,881 | — | 11,880 | 2,349 | 0,572 | 8,114 | 0,628 |
| release | Oturum → başlık | 2 | 0,070 | 14,314 | 20,631 | 0,486 | 20,232 | 4,538 | 1,146 | 12,925 | 1,130 |

Hazırlık, çağıran iş parçacığında kayıt isteğini kuyruğa alma süresini kapsar. `flush` karşılaştırmayı ve yazıcı bariyerinin onayını beklemeyi içerir. Yalnızca başlık değiştiğinde hızlı oturum kontrolü yapılmaz. İşçi, karşılaştırma sürerken yazmaya başlayabilir. JSON, yazma, eşzamanlama ve yeniden adlandırma süreleri her turdaki tüm yazımların aşama bazında toplamıdır. Bu süreler bariyerle örtüşür ve p95 değerleri birbirine eklenmez. Dosya açma, kapatma ve zamanlayıcı gecikmeleri ayrı ölçülmedi.

Geliştirme derlemesinde tek oturum kaydının en uzun işçi aşaması JSON serileştirmesiydi (p95 47,055 ms). Release derlemesinde en uzun aşama disk eşzamanlaması oldu (p95 7,003 ms). Farklı derleme ve koşulardaki sonuçlar doğrudan bir hızlanma ölçüsü değildir.

İki derlemede de oturum kaydının hemen ardından ertelenmiş başlık değişikliği geldiğinde 40 turun tamamında iki tam yazım görüldü. Tek başına oturum veya başlık kaydı bir yazım yaptı. Bu ölçüm, birleştirme fırsatının hangi olay sırasında oluştuğunu gösterir. İlk yazım başlamış olabilir. Gelecekteki birleştirme çalışmasında bariyer sırası, son durumun kalıcılığı ve yazma hatalarının iletimi korunmalı. Faz 34B boyunca yazıcı davranışı sabit tutuldu.

## Faz 34C — Oturum ve başlık yazımlarını birleştirme

Arayüzden gelen tam oturum kaydını aynı profilin yeni başlığı izliyorsa yazıcı, bekleyen kaydı güncel tam içerikle değiştirir. Kayıt başlık zamanlayıcısını beklemez. İlk JSON hazırlanırken başlık geldiyse yazıcı diske geçmeden önce kuyruğu bir kez kontrol eder. Farklı bir profil kopyasına, araya giren başka bir acil kayda veya önceki bir `flush` isteğinin ötesine bakmaz. Devam eden fiziksel yazımı iptal etmez.

### Aynı yükte önce ve sonra

Faz 34B'nin test dosyalarıyla (`63aca55`) başlangıç ölçümünü yeniden aldık. Yukarıdaki yöntem ve değişmeyen benchmark ile her satır için önce ve sonra 40'ar örnek ölçtük. Süreler milisaniyedir. Tüm turlarda diskteki JSON beklenen içerikle birebir eşleşti.

| Derleme | Senaryo | Önce p50 | Sonra p50 | Önce p95 | Sonra p95 | Tur başına yazım |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| release | Oturum | 7,763 | 7,765 | 9,052 | 8,795 | 1 → 1 |
| release | Başlık | 7,815 | 7,840 | 9,687 | 8,931 | 1 → 1 |
| release | Oturum → başlık | 15,144 | 7,755 | 17,456 | 9,633 | 2 → 1 |
| dev | Oturum | 59,100 | 58,257 | 67,892 | 64,934 | 1 → 1 |
| dev | Başlık | 59,876 | 58,637 | 75,546 | 64,867 | 1 → 1 |
| dev | Oturum → başlık | 123,466 | 110,477 | 137,831 | 125,897 | 2 → 1 |

Release derlemesinde ardışık oturum ve başlık kaydının `flush` p95'i bu koşuda %44,8 azaldı. Aynı senaryoda `sync_all` p95'i 7,329 ms'den 4,061 ms'ye düştü. Daha önce başlamış JSON serileştirmesi tamamlanır. Bu yüzden geliştirme derlemesinde tek fiziksel yazım olsa da serileştirme p95'i 119,267 ms kaldı. Başlık disk yazımı başladıktan sonra gelirse iki yazım hâlâ mümkündür.

## Sonraki işler

- **Profil boyutu.** İndirme geçmişinin büyümesini ölç. Sınır uygulanacaksa devam eden indirmeleri, bekleyen olayların kimlik eşleşmesini ve son kullanıcı kayıtlarını koru. Saklama kararı verilmeden mevcut kayıtları silme.
- **Faz 35 — Arama ve içe aktarma.** Adres çubuğu ve komut paletinde ilk sorguyu, tekrarlanan sorguyu ve tek ziyaretten sonraki sorguyu ayrı ölç. Geçmiş revizyonu değişince yer imi dizininin gereksiz yere yeniden kurulmasını önle. Chrome yer imi aktarımındaki tekrarlı taramayı URL kümesiyle değiştir. Sıralamayı, Unicode eşleşmelerini, yinelenen kayıt sayılarını ve profiller arası ayrımı karşılaştır.
- **Faz 36 — Arayüz ve boşta çalışma.** Sekme listesi ve grup kenar çubuğunda görünmeyen satırlara harcanan süreyi ölç. Bekleyen site simgesi isteklerinin olay döngüsüne etkisini ve medya ses denetiminin 1,5 saniyelik zamanlayıcısını ayrı incele. Boşta CPU ve uyanma sayısını, sekme değişimini ve ses göstergesinin doğruluğunu yeniden ölç.
