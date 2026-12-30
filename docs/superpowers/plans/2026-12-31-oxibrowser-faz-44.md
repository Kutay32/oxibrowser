# Faz 44 — C sürücüsünde StorPort izleri ve doğrulanmış profil kayıtları

## Bulgular

Windows üzerinde Samsung SSD 980 1TB, firmware 3B4QFXO7 ve Microsoft Standard NVM Express Controller 10.0.26100.9974 ile ölçüldü. Yönetici yetkisiyle xperf disk ve StorPort izleri alındı. Normal kullanıcı C geçici dizininde yeni dosyaya 918.303 bayt yazıp os.fsync çağırdı ve ardından hedef dosyayı atomik değiştirdi. İlk deney 50 adet 25 ms üstü çağrıya ulaşınca durdu. Bu örnekleme günlük kullanım sıklığını göstermez.

3.593 çağrının p99 değeri 34,223 ms idi. DiskFlush olayları iş parçacığı ve zaman kullanılarak eşleştirildi. Port 2 üzerinde 0x35 komutunun StorPort 201 olayları incelendi. İki iz aynı zaman tabanına taşındı. 50 yavaş çağrının tamamında DiskFlush bitişinin ±100 µs çevresinde tek eşleşme vardı. İzlerde kayıp olay bildirilmedi.

- 32 çağrıda alt depolama katmanına ait RequestDuration 28,813–37,571 ms sürdü. Bu grupta BuildIoDuration ve StartIoDuration toplamı en fazla 2,5 µs, StorPort olayı ile DiskFlush bitişi arasındaki fark en fazla 38,7 µs idi.
- Kalan 18 çağrıda aynı iş parçacığına ait DiskWrite olay sürelerinin toplamı 36,67–97,97 ms aralığındaydı. Bu toplam bir duvar saati ölçümü değildir.
- İlk izde 201 olayı alt sürücü katmanlarının birleşik süresini verdi. Aygıtın tek başına süresini veren 200 olayı yakalanmadı. İkinci izde 1.923 işlemle alternatif performans anahtarları ve NvmeDisk sağlayıcısı denendi. Ayrı aygıt süresi elde edilemedi.

Ölçülen istek hazırlığı 34 ms'yi açıklamıyor. NVMe sürücüsünün geri kalanı, denetleyici ve SSD firmware süreleri bu kayıtlardan ayrılamıyor. Tek sürüm çiftiyle nedensel bir firmware karşılaştırması yapılmadı. Sürücü, ürün yazılımı, disk önbelleği ve gerçek profil değiştirilmedi. Ham sistem izleri silindi.

## Uygulamada azaltılan bekleme

Aynı profilin oturum kaydı serileştirilirken sıraya giren tam kayıt veya doğrulama düzeltmesi, henüz diske yazılmamış oturum kaydının yerini bir kez alabilir. Serileştirilmeye başlanmış tam kayıt ise sonraki bir oturum veya başlık güncellemesiyle atlanamaz. Farklı profiller ve ayrı flush sınırları korunur. Yeni kayıt başarısız olursa hazır eski baytların yazılması denenir ve hata bildirilir. Atomik yazma, yeniden deneme ve sync_all korunur.

## Ölçüm yöntemi

```sh
cargo test --locked --release --lib benchmark_verified_profile_writes -- --ignored --nocapture
cargo test --locked --release --lib benchmark_history_rollover -- --ignored --nocapture
```

İlk test yaklaşık 918 KB sentetik JSON için eski kimliksiz tam kayıt ve yeni profil kimliği taşıyan tam kayıt yollarını aynı ikilide ABBA düzeninde karşılaştırır. İkinci kayıt ilk serileştirme bitmeden gelir. Her çiftte son dosya içeriği kontrol edilir. Bu senaryo çakışmanın günlük sıklığını ölçmez. İkinci test 100 sekme ve 10.000 geçmiş kaydıyla ziyaret başına tek zorunlu kayıt yapar.

## Sonuçlar

C üzerinde üçer seri, her satırda 1.800 örnek. Süreler ms, yüzdelikler en yakın üst sıraya göre hesaplandı.

| Yol | Yazım | Sync toplamı p95 | Sync toplamı p99 | Toplam süre p95 | Toplam süre p99 |
|---|---:|---:|---:|---:|---:|
| Eski tam kayıtla çakışma | 2 | 8,728 | 37,586 | 16,006 | 45,259 |
| Yeni tam kayıtla çakışma | 1 | 4,345 | 27,510 | 9,474 | 33,228 |
| Tek ziyaret | 1 | 4,354 | 7,165 | 7,508 | 10,265 |

Çakışan çiftlerde toplam p99 %26,6 düştü. Tek ziyaret testinde eşzamanlama 11 kez 25 ms'yi aştı ve en yüksek süre 48,642 ms oldu. Tek kayıt yolu değişmedi. Bu serideki düşük tekil p99 değeri fiziksel sorunun çözüldüğü anlamına gelmez.

502 birim ve 4 site uyumluluk testi geçti. Normal koşuda 12 test atlandı. Tüm hedeflerde cargo check başarılı.
