# Faz 49 · İndirme takibi

Windows WebView2 üzerinde geçici profillerle çalışan yerel HTTP sunucusundan alınan görüntüler.

| Önce | Aynı adres ve dosya adıyla iki aktarım | Toplam boyut bilinmiyor |
|---|---|---|
| ![Önceki panel](once.png) | ![İki bağımsız ilerleme çubuğu ve iptal düğmeleri](canli.png) | ![Alınan bayt ve hız](boyut-bilinmiyor.png) |

## Tekrarlama

1. İki sekmeden aynı 5 MiB dosyayı eşzamanlı indir. Sunucu her 50 ms içinde 32 KiB göndersin.
2. İndirme panelinde ikinci aktarımı iptal et. İlk dosyanın 5 MiB olarak tamamlandığını ve yalnızca iki kayıt olduğunu kontrol et.
3. Ctrl+J ile açılan sayfada dosya adını ara. Aktarım bitince arama ve odak korunmalı, iptal düğmesinin yerini klasörde göster bağlantısı almalı.
4. Content-Length göndermeyen bir yanıtla tekrarla. Yüzde ve süre görünmemeli. Tam sayfada iptal edince sunucu veri göndermeyi bırakmalı.

İlerleme yalnızca bellekte tutulur. İptal ve kesinti nedenleri oturum içinde gösterilir. Kaynak sekme kapanınca izlenen aktarım iptal edilir. Otomatik yeniden deneme yoktur.
