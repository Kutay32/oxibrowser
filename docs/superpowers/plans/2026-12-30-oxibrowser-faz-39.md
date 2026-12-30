# Faz 39 — 10.000 kayıtta geçmiş güncellemesi

## Değişiklik

- Geçmiş doluyken yeni ziyaret en eski kaydın yerini alıyor. Etkin dizinin başlangıcı ilerliyor ve çıkarılan satırın metinleri canlı tampondan bırakılıyor. Kalan satırlar her 512 çıkarma sonrasında bir kez başa taşınıyor.
- Profil yazıcısına verilen geçmiş, değişmeyen 128 kayıtlık blokları paylaşıyor. Tek ziyaretin eklendiği doğrulanırsa son blokta en fazla 127 eski satır tekrar kopyalanıyor. Kuyruktaki önceki görüntüler değişmiyor.
- Profil değişikliği, silme ve arada atlanan revizyonlar tam karşılaştırma yolunu kullanıyor. Tam kayıt veya `flush` doğrulaması sırasında içerik yenilenirse eski revizyon bilgisi siliniyor. Bu, aynı ziyaretin yeniden uygulanıp bir satır daha düşürülmesini önlüyor.
- JSON biçimi, zaman sırası ve 10.000 kayıt sınırı korundu. Rust tarafında `ProfileData.history` artık `HistoryBuffer` türünde. Doğrudan `Vec<HistoryEntry>` atayan kodda `.into()` gerekiyor. Chrome aktarımı her iki türle çalışıyor.

## Ölçüm

```sh
cargo test --locked --release --lib benchmark_history_rollover -- --ignored --nocapture
```

Windows üzerinde `e85a2eb` ve Faz 39 için aynı test kodu kullanıldı. Her geçici profil 100 sekme ve 10.000 kayıtla başladı. İlk 10 ziyaret ısınma için ayrıldı. Sonraki 600 ziyaretin her birinde sınır, ilk ve son URL ve yazılan JSON dosyasının beklenen içerikle bayt düzeyinde eşitliği doğrulandı. 512. çıkarma ölçüme dahil.

Ön plan süresi `finish_tab_load` çağrısını kapsıyor. Toplam süre, hemen ardından gelen `flush` dahil kayıt tamamlanana kadar ölçülüyor. Her ziyarette zorunlu bekleme gerçek kullanımda yazıcının yapabildiği birleştirmeleri sınırlar. WebView2, ağ ve sayfa çizimi kapsam dışı. Süreler milisaniye. p50 ortadaki iki örneğin ortalaması, p95 sıralı 570. örnek.

| Süre | Önce p50 / p95 | Sonra p50 / p95 |
|---|---:|---:|
| Ön plan | 1,319 / 1,608 | 0,082 / 0,121 |
| Toplam | 7,725 / 9,405 | 6,658 / 20,742 |
| Ön plan, ters sırayla tekrar | 1,307 / 1,547 | 0,092 / 0,122 |
| Toplam, ters sırayla tekrar | 7,696 / 8,966 | 7,048 / 19,746 |

Ön plan medyanı ilk seride %93,8, tekrarda %92,9 düştü. İlk seride 512. ziyaretin ön plan süresi 1,397 ms'den 0,144 ms'ye indi. Toplam sürenin medyanı düşerken **toplam p95 iki seride de yükseldi**. Dosya her seferinde tamamen serileştiriliyor ve `flush` paylaşılan geçmişi doğruluyor. Ölçüm bu aşamaları ayrı zamanlamadığı için p95 artışının kaynağı kesinleşmedi.

## Doğrulama

- 494 kütüphane testi ve 4 site uyumluluk testi geçti. 8 test varsayılan çalışmada atlandı. Tüm hedeflerin derleme kontrolü geçti.
- Yeni testler sınırda taşıma, blok paylaşımı, eski görüntülerin değişmemesi, profil değiştirme, revizyon atlama, doğrudan düzenleme ve diske yazmış bir ziyareti yeniden eklememe durumlarını kapsıyor.
- İki sürümde iki turda toplam 2.400 zamanlanmış örnek doğrulandı.
