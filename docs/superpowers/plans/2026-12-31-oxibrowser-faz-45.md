# Faz 45 — Gezinme çubuğu ve hızlı erişim

**Ayarlar → Görünüm → Araç çubuğu kısayolları** bölümünde istediğiniz düğmeleri gösterin veya gizleyin. Sekme arama, İndirilenler ve Ayarlar başlangıçta açık. Geçmiş isteğe bağlı. Seçimler profille kaydedilir. Düğmelerin sırası sabittir.

![Önce](faz-45/navbar-before.png)

![Faz 45](faz-45/navbar-after.png)

Dar pencerede İndirilenler ve Ayarlar önceliklidir. Sığmayan kısayollara menüden ulaşabilirsiniz. İndirilenler üzerindeki sayı etkin indirmeleri gösterir. İndirilenler, Ayarlar ve Geçmiş açık bir sekmeyi yeniden kullanır, gerekirse yeni sekme açar. Hızlı paneller Faz 46 kapsamındadır.

![800 piksel genişlikte sekiz uzantıyla yerleşim](faz-45/navbar-compact.png)

| Tuş | İşlev |
| --- | --- |
| F6, ardından yön tuşları ve Enter | Araç çubuğunda gezinme ve seçme |
| Ctrl+Shift+K | Açık sekmelerde arama |
| Ctrl+J | İndirilenler |
| Ctrl+, | Ayarlar |
| Ctrl+Y | Geçmiş (web sayfasında metin düzenlerken yineleme korunur) |
| Esc | Çubuk odağından çıkma veya yüklemeyi durdurma |

![Açık sekmelerde arama](faz-45/tabs.png)

## Doğrulama

- Windows'ta izole profilde Geçmiş düğmesini açtık, yeniden başlatınca görünür kaldığını doğruladık ve kaldırdık. İndirilenler ve Ayarlar sekmelerine tekrar geçişi ve sekme aramayı denedik.
- 516 birim, 60 güvenlik ve 4 site uyumluluk testi geçti. 13 test varsayılan koşumda atlandı. Tüm hedeflerin derleme kontrolü geçti.
- Düğmelerin çizimi, fare hedefleri ve erişilebilirlik ağacı aynı yerleşimi kullanır. Gizlenen düğme odağı korumaz. Sabitleme yalnızca Ayarlar sayfasından kabul edilir. Yükleme erken iptal edildiğinde sekme ve çubuk birlikte güncellenir.

## Çizim ölçümü

Windows release derlemesinde aynı test düzeneğiyle `bfda4a5` ve Faz 45 karşılaştırıldı. ABBABAAB dizisi üç kez tekrarlandı. Her sürüm ve genişlik için 12 süreçten 360 ısınma sonrası örnek alındı. Değerler mikrosaniye cinsindendir. Yalnızca `draw_toolbar` süresi ölçüldü. WebView2, olay işleme ve ekrana sunum dahil değildir.

| Genişlik / ölçek / uzantı | Önce p50 | Sonra p50 | Önce p95 | Sonra p95 |
| --- | ---: | ---: | ---: | ---: |
| 800 / %100 / 8 | 308,1 | 331,8 | 332,5 | 369,5 |
| 1024 / %125 / 8 | 388,4 | 547,7 | 443,1 | 591,0 |
| 1200 / %100 / 0 | 202,6 | 331,2 | 237,2 | 537,5 |
| 1366 / %150 / 0 | 335,0 | 565,2 | 360,0 | 618,5 |

Yeni çubuğun çizimi dört senaryoda da daha uzun sürdü. p95 artışı 0,037–0,3003 ms, en yüksek p95 ise 0,6185 ms oldu. Senaryo, imleç Geri üzerindeyken üç etkin indirmeyi simüle eder. Ek maliyetin hangi simge, rozet veya ipucundan geldiği ayrı ölçülmedi.

Tekrar çalıştırmak için `cargo test --locked --release --lib benchmark_navbar -- --ignored --nocapture` komutunu kullanın. Görsel kayıt için `OXI_NAVBAR_CAPTURE_DIR` değişkenine mevcut bir klasör verin.
