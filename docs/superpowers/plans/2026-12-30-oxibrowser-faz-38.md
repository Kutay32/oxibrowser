# Faz 38 — Arayüzde profil kaydı beklemesi

## Öncelik ve değişiklik

Bazı ayar ve içe aktarma işlemleri tarayıcı kilidini tutarken profilin JSON olarak hazırlanmasını ve diske yazılmasını bekliyordu. Bu bekleme, yavaş disk veya büyük profilde kullanıcı etkileşimini de geciktiriyordu.

- Ana sayfa, indirme klasörü ve arama motoru değişiklikleriyle yer imi ve Chrome geçmişi aktarımları arayüzde mevcut arka plan yazıcısını kullanıyor. Arayüz, profilin anlık görüntüsünü hazırlayıp kuyruğa verdikten sonra dönebiliyor.
- Performans ayarları zaten takip eden oturum kaydına dahil. Arayüzdeki ikinci kayıt kaldırıldı.
- Arayüz dışı çağrıların eşzamanlı kayıt davranışı korunuyor. Silme, parola, DNS ve çerez politikası gibi hassas işlemler ile elle yeniden deneme ve kapanış davranışı değiştirilmedi.
- Normal kapanışta yazıcının bitmesi bekleniyor. Arayüz döndükten sonra yazım tamamlanmadan süreç zorla sonlandırılırsa son değişiklik kaybolabilir. Yazım hataları mevcut profil hatası mekanizmasına iletiliyor.

## Ölçüm

```sh
cargo test --locked --release --lib benchmark_interactive_profile_saves -- --ignored --nocapture
```

Windows'ta aynı release derlemesinde iki geçici profil kullanıldı. Kontrol grubu eski eşzamanlı kaydı sürdüren arayüz dışı kod yolunu kullandı. İkinci profil arayüz modunda çalıştı. Her ikisi de 100 sekme, 10.000 geçmiş ve 2.000 yer imiyle başladı. Her turda sıra değişti. Üç ısınma turundan sonra altı grubun her birinde 30 ölçüm alındı. Oturum kaydı arama motoru değişikliği başlamadan hemen önce kuyruğa verildi. Yer imi senaryosunda her turda bir yeni kayıt içeren Chrome JSON verisi aktarıldı.

Süreler milisaniye olarak p50 / p95 değerleridir. Ortadaki iki değerin ortalaması ve 29. sıra kullanıldı. İlk iki sütun işlem çağrısının dönüş süresini ölçer. Son sütun arayüz modunda hemen ardından çağrılan `flush` dahil toplam süredir. Eşzamanlı yol zaten bu beklemeyi içerir. Her örnekte disk dosyası beklenen JSON ile bayt düzeyinde karşılaştırıldı. Çizim, sayfa geçişi ve WebView2 süresi ölçüme dahil edilmedi.

| İşlem | Eşzamanlı | Arayüz | Arayüz + flush |
|---|---:|---:|---:|
| Ana sayfa ayarı | 7,296 / 18,479 | 0,426 / 0,494 | 7,416 / 32,575 |
| Oturum kaydının ardından arama motoru | 13,849 / 30,716 | 0,393 / 0,513 | 13,973 / 32,859 |
| Yer imi aktarımı | 7,790 / 22,659 | 0,732 / 0,815 | 7,644 / 12,485 |

Arayüzün medyan bekleme süresi bu üç işlemde yaklaşık %91–97 düştü. Toplam kayıt medyanı yakın kaldı. Ana sayfa ve arama motoru için toplam süre p95 değerleri yükseldi. Bu tek makinedeki sonuçlar disk yazımının hızlandığını göstermiyor.

## Doğrulama ve kalan işler

- 490 kütüphane testi ve 4 site uyumluluk testi geçti. 7 test olağan çalışmada atlandı. Yukarıdaki release ölçümü ayrıca çalıştırıldı ve 180 örnek verdi. Tüm hedeflerin derleme kontrolü geçti.
- Yeni testler yazıcı bekletilirken arayüzün ilerlediğini, başlık ve oturum değişikliklerinin korunduğunu ve arayüz dışı işlemlerde kaydın hemen okunabildiğini denetliyor.
- İzlenecek iki aday geçmiş sınırında eski kaydı çıkarırken 10.000 öğenin yeniden kopyalanması ve fare hareketinde sekme verileri ile grup yerleşiminin tekrar hazırlanması.
