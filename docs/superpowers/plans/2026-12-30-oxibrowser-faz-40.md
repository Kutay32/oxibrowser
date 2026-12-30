# Faz 40 — Geçmiş kaydı p95 ölçümü

## Gecikmenin kaynağı

Faz 39 sürümüne aşama sayaçları eklenip Windows'ta 100 sekme ve 10.000 kayıtla dört ayrı 600 ziyaretlik seri çalıştırıldı. Toplam p95 aynı kodda 9,60 / 10,55 / 25,57 / 12,24 ms arasında değişti. En yavaş serideki p95 süreleri aşağıda. Aşamalar eşzamanlı çalışabildiği için sütunlar toplanamaz.

| Arayüz | Doğrulama | Yazıcıyı bekleme | JSON | Yazma | sync_all | Ad değiştirme | Toplam |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 0,147 | 1,129 | 25,119 | 3,603 | 0,762 | 19,073 | 1,623 | 25,568 |

Bu serinin en yavaş 31 ziyaretinin 30'unda en uzun yazıcı aşaması `sync_all` oldu. Dört seride her ziyaret için tek fiziksel dosya değişimi doğrulandı. Sıçrama disk eşzamanlamasında görüldü. Bunun altında hangi aygıt veya sistem yükünün bulunduğu ve Faz 39 değişikliğinin bu yükü tetikleyip tetiklemediği belirlenmedi.

## Denenen ve elenen değişiklik

1 MiB üzerindeki Windows profillerinde `FILE_FLAG_WRITE_THROUGH` denendi. Sekiz seri ABBA BAAB sırasıyla, her yöntem için 2.400 örnekle ölçüldü. Toplam p95 13,41 ms'den 18,36 ms'ye, aynı örnekteki yazma ve eşzamanlama toplamının p95'i 8,47 ms'den 13,80 ms'ye yükseldi. Bu deneme geri alındı. Geçici dosya, izinler, `sync_all`, yeniden adlandırma ve yeniden deneme davranışı korundu.

## Uygulanan değişiklik

Yazıcı, değişmeyen 128 kayıtlık tam geçmiş bloklarını tekrar kullanırken JSON biçimini de saklıyor. İlk kullanım normal serileştirme yapıyor. İkinci kullanımda oluşturulan önbellek blokla birlikte paylaşılıyor. 512'den az kayıtta, kısmi bloklarda, başlık ve URL toplamı 2 KiB'ı geçen bir kayıt varsa ilgili blokta ya da içerik 128 KiB'ı aşarsa o blokta normal serileştirme sürüyor. 10.000 kayıtta ek JSON metni için üst sınır yaklaşık 10 MiB, ayrıca veri yapılarının maliyeti var. Eski bloklara başvuran son görüntü bırakıldığında bu bellek serbest kalıyor.

## Son karşılaştırma

```sh
cargo test --locked --release --lib benchmark_history_rollover -- --ignored --nocapture
cargo test --locked --release --lib benchmark_paired_history_saves -- --ignored --nocapture
```

Aynı yazıcı ve aynı 1.268.279 baytlık başlangıç profiliyle her seride 10 ısınma ziyaretinden sonra 1.200 ziyaret ölçüldü. Dörtlü sıra önbelleksiz, önbellekli, önbellekli, önbelleksiz. Üç seride her yöntem için 1.800 örnek var. Süreler ms cinsinden. Her ziyarette tek yazma, geçmiş sırası ve dosyanın standart JSON çıktısıyla bayt düzeyinde eşitliği doğrulandı.

| Aşama | Önce p50 | Sonra p50 | Önce p95 | Sonra p95 |
|---|---:|---:|---:|---:|
| Arayüz | 0,090 | 0,091 | 0,142 | 0,143 |
| Toplam | 7,814 | 6,790 | 9,866 | 8,645 |
| Karşılaştırma | 0,559 | 0,613 | 0,993 | 1,090 |
| Yazıcıyı bekleme | 7,118 | 6,056 | 9,117 | 7,844 |
| JSON | 1,980 | 0,992 | 2,899 | 1,392 |
| Yazma | 0,485 | 0,489 | 0,726 | 0,746 |
| sync_all | 2,989 | 3,003 | 4,353 | 4,463 |
| Ad değiştirme | 1,214 | 1,205 | 1,466 | 1,503 |

Serilere göre toplam p95 (ms) 8,970 → 7,691 / 10,351 → 10,235 / 10,321 → 9,287.
Toplam p95 %12,4, JSON p95 %52,0 düştü.

Bu sonuç ısınmış önbellek içindir. İlk kayıt maliyetini ölçmez. Disk eşzamanlamasındaki sıçramalar devam edebilir. Faz 39'daki ayrı koşularla doğrudan hız karşılaştırması yapılamaz.

496 birim testi ve 4 site uyumluluk testi geçti. Normal test çalışmasında 9 test atlandı. Tüm hedeflerde cargo check başarılı.
