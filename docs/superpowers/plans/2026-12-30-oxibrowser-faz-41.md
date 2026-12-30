# Faz 41 — Profil kaydında disk eşzamanlaması

## Gecikmenin kaynağı

Faz 40'ta bir ziyaret başına tek yazma doğrulanmıştı. Bu kez Windows geçici dizininde (C:, NTFS, NVMe) tarayıcı ve JSON işlemleri olmadan yeni dosyaya yazma, eşzamanlama ve aynı dizinde atomik değiştirme döngüsü kuruldu. 800 işlemde 4 KiB, 64 KiB, 800.000 ve 1.268.279 bayt için eşzamanlama p95 sırasıyla 2,34 / 3,03 / 3,60 / 4,25 ms çıktı.

İkinci deneyde 1.268.279 ve 915.000 baytlık yapay veriler ABBA sırasıyla 1.200'er kez yazıldı. Her tamponlanmamış Python yazımından sonra aynı dosyada iki kez `os.fsync` çağrıldı. Arada yeni veri yazılmadı.

| Bayt | İlk p50 (ms) | İlk p95 | İlk p99 | İlk >10 ms | İkinci >10 ms |
|---:|---:|---:|---:|---:|---:|
| 1.268.279 | 2,808 | 33,864 | 34,938 | 72 | 2 |
| 915.000 | 2,550 | 6,124 | 34,382 | 51 | 3 |

Sıçramalar tarayıcı dışında da yeni yazılmış verinin kalıcı hale getirilmesinde kümelendi. Örneklerin yaklaşık %5'i yavaşladığı için p95 seriden seriye keskin değişebiliyor. Daha az veri yazmak yükü azaltıyor. Sürücü, aygıt veya dosya sistemi filtresinin ayrı ayrı payı bu deneyden belirlenemez.

## Değişiklik

En az 512 geçmiş kaydında profil yazıcısı girintisiz standart JSON üretiyor. Değişmeyen geçmiş bloklarının önbelleği de aynı biçimi kullanıyor. Şema ve değerler korunuyor. Küçük profiller yine girintili. Geçici dosya, izinler, `sync_all`, atomik değiştirme, yeniden deneme ve hata iletimi aynı kaldı.

## Son ölçüm

Faz 40 ve 41 release testleri ABBA BAAB sırasıyla aynı geçici diskte, 100 sekme ve 10.000 kayıtla çalıştırıldı. Her seride 10 ısınma ziyaretinden sonra 600 zorunlu kayıt ölçüldü. Her ziyarette tek yazım, geçmiş sırası ve dosyanın ilgili standart JSON çıktısıyla bayt düzeyinde eşitliği denetlendi.

```sh
cargo test --locked --release --lib benchmark_history_rollover -- --ignored --nocapture
```

Başlangıç dosyası 1.268.279 bayttan 918.303 bayta indi (%27,6). Her sürümde 2.400 örnek birleştirildi. Süreler ms cinsinden.

| Aşama | Önce p50 | Sonra p50 | Önce p95 | Sonra p95 | Önce p99 | Sonra p99 |
|---|---:|---:|---:|---:|---:|---:|
| JSON | 0,906 | 0,646 | 1,253 | 0,891 | 1,450 | 1,018 |
| Yazma | 0,438 | 0,529 | 0,660 | 0,753 | 0,804 | 0,925 |
| sync_all | 2,962 | 2,783 | 11,097 | 5,069 | 34,527 | 33,970 |
| Yazma ve sync_all | 3,429 | 3,342 | 11,494 | 5,624 | 35,000 | 34,523 |
| Toplam | 6,497 | 6,084 | 14,936 | 8,541 | 38,398 | 37,451 |

10 ms üzerinde kalan eşzamanlamalar 122'den 60'a indi. Serilere göre eşzamanlama p95 değerleri Faz 40 için 3,52 / 34,36 / 3,88 / 3,84, Faz 41 için 5,57 / 3,75 / 3,60 / 33,87 ms. Yavaş dönemler iki sürümde de var. Tek başına yazma süresi arttı. Toplam ve eşzamanlama p95 düşüşünün tamamı değişikliğe bağlanamaz. p99 hâlâ yaklaşık 34 ms.

497 birim testi ve 4 site uyumluluk testi geçti. Normal koşuda 9 test atlandı. Tüm hedeflerde cargo check başarılı. 511/512 sınırı, eski girintili profili açıp yeni biçimde kaydetme, tekrar yükleme ve özel karakterler test edildi.
