# Faz 43 — C sürücüsündeki eşzamanlama gecikmesi ve çakışan profil kayıtları

## Yönetici yetkili Windows izi

Windows xperf çekirdek izinde disk G/Ç, bağlam geçişleri ve yürütmeye hazır olma olayları kaydedildi. Normal yetkiyle C üzerinde geçici bir dizinde her defasında 918.303 bayt yeni dosyaya yazılıp `os.fsync` çağrıldı ve hedef atomik değiştirildi. 35 adet 25 ms üstü örneğe erişilince test sona erdi. Bu nedenle bu iz, olağan sıklığı tahmin etmek için kullanılamaz.

13 saniyede 2.282 çağrı test iş parçacığının 2.282 DiskFlush olayıyla zaman ve sıra üzerinden eşleştirildi. İzde kayıp olay yoktu. DiskFlush bitişi ile kullanıcı koduna dönüş arasındaki farkın medyanı 11 µs, en yüksek değeri 113 µs idi. Ham iz ve sistem dosya yolları rapora eklenmedi ve yerel ham kopyalar silindi.

- Çağrı p99 değeri 34,297 ms oldu. 35 yavaş çağrının 29'unda DiskFlush hizmet süresi 30,475–33,424 ms arasındaydı. Kalan altı çağrıda aynı iş parçacığının uzun DiskWrite işlemleri görüldü (en uzun yazımlar 18,363–25,217 ms).
- 35 çağrının her birinde en uzun beklemeden sonra iş parçacığının hazır kuyruk süresi 1–3 µs idi. Gecikme bu örneklerde disk G/Ç hizmeti sırasında oluştu. Fiziksel aygıt, ürün yazılımı ve depolama sürücüsünün payları ayrı ayrı belirlenmedi.

## Uygulama

Aynı profilin tam oturum görüntüsü hazırlanırken daha yeni bir tam görüntü kuyruğa girdiyse yazıcı disk işleminden önce bir kez kontrol eder. Uygun durumda yalnızca yenisini atomik kaydeder. Bu kural başka profile, araya giren boş bir flush isteğine veya ek bekleyen ertelenmiş işe uygulanmaz. Bekleyen onaylar ve kapanış korunur. Yeni verinin serileştirilmesi veya yazımı başarısız olursa önceki hazır baytları kaydetmeyi dener. Başarılı geri dönüş yeni kaydın hatasını gizlemez. İkisi de başarısızsa iki hata birlikte döner.

Sistem ayarları, profil yolu, atomik yazım, yeniden deneme ve `sync_all` korunur. İkinci görüntü işlenirken ilkinin baytları kısa süre daha bellekte tutulur. Tek zorunlu fiziksel eşzamanlama hâlâ gecikebilir.

## Ölçüm

```sh
cargo test --locked --release --lib benchmark_overlapping_profile_writes -- --ignored --nocapture
cargo test --locked --release --lib benchmark_history_rollover -- --ignored --nocapture
```

İlk test yaklaşık 918 KB sentetik JSON verisiyle ikinci görüntüyü birincinin serileştirme adımı sırasında kuyruğa alır. ABBA düzeninde ayrı kimlikler iki yazımlı kontrolü, aynı kimlik tek yazımı sağlar. Her çift sonunda diskteki son baytlar doğrulanır. Bu, aynı ikilide iki yolun kontrollü karşılaştırmasıdır. Normal kullanımda çakışma sıklığını ölçmez. Eşzamanlama süresi her çiftteki tüm sync_all sürelerinin toplamıdır.

C üzerinde üç seri birleştirildi. Her satır 1.800 örnek içerir. Süreler ms cinsindendir.

| Yol | Yazım | Sync toplamı p50 | p95 | p99 | Toplam süre p50 | p95 | p99 |
|---|---:|---:|---:|---:|---:|---:|---:|
| Çift, farklı kimlik | 2 | 5,505 | 18,499 | 67,413 | 11,761 | 24,060 | 73,761 |
| Çift, aynı kimlik | 1 | 2,729 | 5,695 | 34,174 | 6,540 | 9,620 | 37,975 |
| Tek ziyaret, gerçek profil yazıcısı | 1 | 2,779 | 5,454 | 34,191 | 5,952 | 9,043 | 37,591 |

Çakışan çiftlerde son içerik her zaman doğruydu. İki yazımlı kontrole göre çiftin toplam p99 süresi %48,5 daha düşük çıktı. Ayrı testte 100 sekme ve 10.000 geçmiş kaydıyla her ziyaretten sonra zorunlu kayıt alındı. 1.800 ziyaretin 49'unda tek eşzamanlama 25 ms'yi aştı. 34 ms'lik tekil gecikme devam ediyor.

500 birim ve 4 site uyumluluk testi geçti. Normal koşuda 11 test atlandı. Tüm hedeflerde cargo check başarılı.
