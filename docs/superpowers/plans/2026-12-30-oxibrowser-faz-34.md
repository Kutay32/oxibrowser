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

İki derlemede de oturum kaydının hemen ardından ertelenmiş başlık değişikliği geldiğinde 40 turun tamamında iki tam yazım görüldü. Tek başına oturum veya başlık kaydı bir yazım yaptı. Bu ölçüm, birleştirme fırsatının hangi olay sırasında oluştuğunu gösterir. İlk yazım başlamış olabilir. Gelecekteki birleştirme çalışmasında bariyer sırası, son durumun kalıcılığı ve yazma hatalarının iletimi korunmalı. Bu fazda yazıcı davranışı değiştirilmedi.
