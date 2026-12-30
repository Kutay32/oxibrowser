# Faz 42 — sync_all p99 sıçramalarının ayrıştırılması

**Durum açık.** Uygulamanın kalıcı yazma yolunu değiştirmeden tek başına dosya eşzamanlamasında benzer sıçramalar üretildi. Veri kaybı riski yaratmadan bunları ortadan kaldırdığı gösterilen bir yöntem bulunamadı. Bu PR yalnızca isteğe bağlı bir test ve ölçüm raporu ekler.

## Tekrar üretim

```sh
cargo test --locked --release --lib benchmark_sync_tail_controls -- --ignored --nocapture
cargo test --locked --release --lib benchmark_history_rollover -- --ignored --nocapture
```

İlk komut sistemin geçici dizininde her çalıştırmada yaklaşık 1,47 GB yazar. 400 kez ABCCBA dizisini çalıştırır. A yeni 918.303 baytlık dosya, B yeni 4.096 baytlık dosya, C aynı boyuttaki mevcut 918.303 baytlık dosyanın üzerine yazım. A ve B kardeş geçici dosyayı kapatıp hedefe taşır. C yalnızca tanı amaçlıdır, çökme sırasında atomiklik sağlamaz. Her yazımdan sonra aynı dosyada araya yazma girmeden ikinci kez eşzamanlama yapılır. CSV süreleri nanosaniyedir. İkinci çağrı toplamdan çıkarılsa da kapanış ve yeniden adlandırmayı etkileyebilir. İkinci komut gerçek profil kodunu izole bir profille çalıştırır.

## Ön deneyler

Windows sistem diski üzerinde üç hata ayıklama koşusu birleştirildi. Her grupta 2.400 örnek var. Süreler ms cinsinden.

| Grup | Yazma p99 | İlk sync_all p99 | İkinci sync_all p99 | İlk sync_all >20 ms |
|---|---:|---:|---:|---:|
| A | 0,805 | 33,930 | 2,199 | 94 |
| B | 0,220 | 21,349 | 2,071 | 30 |
| C | 0,349 | 33,879 | 2,085 | 95 |

Ayrı Windows deneylerinde 918.303 baytlık sentetik dosyalar ABBA sırasıyla karşılaştırıldı. Her iki yöntemde de açık eşzamanlama ve atomik değiştirme korundu. Süreler p99 ve ms cinsinden.

| Seçenek | Yöntem başına örnek | Eşzamanlama önce → sonra | Toplam önce → sonra |
|---|---:|---:|---:|
| NO_BUFFERING | 2.000 | 34,39 → 33,34 | 36,61 → 36,23 |
| WRITE_THROUGH | 1.600 | 34,15 → 33,17 | 36,34 → 36,74 |

İlk seçenekte 20 ms üstü toplam süreler 172'den 179'a çıktı. İkinci seçenekte yazma p99'u 1,12'den 4,10 ms'ye yükseldi. İki seçenek de elendi.

## Son ölçüm

Aynı release test ikilisiyle geçici dizin yalnızca test sürecinde değiştirilerek C / E / E / C sırası izlendi. Sistem diski C (NVMe), harici disk E (USB). Her satırda 1.600 örnek var. p99 en yakın üst sıra yöntemiyle, ms cinsinden verildi.

| Disk | Grup | İlk sync_all p99 | İkinci sync_all p99 | İlk sync_all >20 ms |
|---|---|---:|---:|---:|
| C | A | 34,046 | 2,146 | 51 |
| C | B | 25,063 | 1,992 | 23 |
| C | C | 33,966 | 1,965 | 50 |
| E | A | 5,102 | 0,356 | 0 |
| E | B | 1,829 | 0,338 | 0 |
| E | C | 4,754 | 0,336 | 0 |

Profil testi her diskte iki seri, toplam 1.200 ziyaret, 100 sekme ve 10.000 geçmiş kaydıyla çalıştırıldı. Ziyaret başına tek yazım ve dosya içeriği doğrulandı.

| Disk | sync_all p99 | Toplam p99 | sync_all >20 ms |
|---|---:|---:|---:|
| C | 33,660 | 36,692 | 16 |
| E | 4,222 | 6,879 | 1 |

C üzerindeki iki profil serisinde ayrı ayrı p99 33,831 ve 7,572 ms idi. Dalgalanma aynı sürümde ve aynı diskte de görüldü. Diskler arasındaki fark kod değişikliğine atfedilemez. Gecikme JSON, kuyruk ve yeniden adlandırma olmadan da yeni yazılan verinin eşzamanlanmasında ortaya çıktı. Aygıt, sürücü, filtre ve eşzamanlı sistem yükünün paylarını ayırmak için sıçramayla eşzamanlı işletim sistemi disk izleri gerekir. Harici diske otomatik geçiş yapılmadı. Gerçek profil, sistem ayarları ve dayanıklılık garantileri korunuyor.

497 birim ve 4 site uyumluluk testi geçti. Normal koşuda 10 test atlandı. Tüm hedeflerde cargo check başarılı.
