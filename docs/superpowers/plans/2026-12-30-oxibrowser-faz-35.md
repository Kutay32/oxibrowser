# OxiBrowser Faz 35 — Arama ve yer imi aktarımı

## Değişiklikler

- Adres çubuğu ve komut paleti yer imleriyle geçmişi ayrı güncelliyor. Yeni bir ziyaret, yer imi dizinini baştan oluşturmuyor. Yer imleri değiştiğinde palet son 100 geçmiş kaydını tekrar denetliyor. Böylece bir yer iminin eklenmesi veya silinmesi aynı URL'nin geçmiş sonuçlarında görünüp görünmeyeceğini doğru biçimde belirliyor.
- Adres çubuğu yalnızca tek bir ziyaret eklendiğini doğruladığında yeni kaydı dizine ekliyor. 10.000 kayıt sınırında en eski kayıt sıradan çıkıyor. Profil değişikliğinde, birden fazla revizyon atlandığında veya geçmiş silindiğinde ilgili dizin yeniden kuruluyor. Kullanılmayan metin 64 KiB ve toplamın yarısını aştığında geçmiş dizini yeniden oluşturuluyor.
- İlk sorguda ASCII metnin harfleri ve arama maskesi birlikte işleniyor. Tekrarlı sorgularda olası eşleşmeler önce küçük maskelerle seçiliyor. Sonuçlara girmek için asıl metnin eşleşmesi gerekiyor. Unicode dönüşümü, sıralama ve puanlama kuralları korunuyor.
- Chrome JSON ve HTML aktarımında URL'ler tek bir kümede izleniyor. Mevcut yer imi veya gelen ilk kopya korunuyor. URL karşılaştırması birebir yapılıyor. Eklenen kayıt yoksa revizyon ve disk dosyası değişmiyor.

## Ölçüm

Windows üzerinde `8acae1a` ve Faz 35 aynı ölçüm koduyla, geçici profillerde çalıştırıldı. Her derlemede 10.000 geçmiş kaydı, 2.000 yer imi, 100 sekme ve Türkçe ile Yunanca içeren altı sorgu kullanıldı. İlk sorguda her örnek için boş bir dizin oluşturuldu. Bu süre uygulama açılışını içermiyor. Ziyaret sonrası ölçümde 10.000 kayıt sınırında bir ziyaret eklendi. Arama ölçümü çizimi ve profil kaydını dışarıda tutuyor.

Aktarımda 5.000 mevcut yer imine 5.000 Chrome JSON kaydı eklendi. 2.400 yeni kayıt kabul edildi, 2.600 tekrar atlandı. Ölçüm JSON ayrıştırmasını ve eşzamanlı disk kaydını içeriyor. Sıra, başlıklar, URL'ler ve diskteki profil her örnekte doğrulandı.

```sh
cargo test --locked --lib benchmark_search_and_import -- --ignored --nocapture
cargo test --locked --release --lib benchmark_search_and_import -- --ignored --nocapture
```

Ham `timing` satırları nanosaniyedir. Tablolardaki süreler milisaniye olarak p50 / p95 değerlerini gösterir. p50 ortadaki iki değerin ortalaması, p95 sıralı dizide yukarı yuvarlanmış yüzde 95 sırasıdır. 12 örneklik aktarımda p95 en yüksek süredir. Bunlar tek makinedeki gözlemlerdir.

### release

| Ölçüm | Örnek | Önce | Sonra |
| --- | ---: | ---: | ---: |
| İlk adres sorgusu | 24 | 1,3192 / 1,9720 | 1,3086 / 1,5475 |
| İlk palet sorgusu | 24 | 0,5115 / 0,7956 | 0,3746 / 0,4176 |
| Tekrarlı adres sorgusu | 60 | 0,0126 / 0,0249 | 0,0059 / 0,0210 |
| Tekrarlı palet sorgusu | 60 | 0,0134 / 0,0141 | 0,0129 / 0,0138 |
| Ziyaret sonrası adres sorgusu | 24 | 1,8086 / 2,3132 | 0,0426 / 0,1378 |
| Ziyaret sonrası palet sorgusu | 24 | 0,5961 / 0,6861 | 0,0613 / 0,0971 |
| Chrome JSON aktarımı | 12 | 104,5518 / 124,7240 | 11,5007 / 14,5002 |

### dev

| Ölçüm | Örnek | Önce | Sonra |
| --- | ---: | ---: | ---: |
| İlk adres sorgusu | 24 | 19,4640 / 26,7032 | 18,0074 / 18,1983 |
| İlk palet sorgusu | 24 | 8,8581 / 9,3874 | 5,2943 / 5,9240 |
| Tekrarlı adres sorgusu | 60 | 0,0639 / 0,1937 | 0,0437 / 0,1755 |
| Tekrarlı palet sorgusu | 60 | 0,1533 / 0,1850 | 0,1533 / 0,1603 |
| Ziyaret sonrası adres sorgusu | 24 | 19,8173 / 22,0114 | 0,1215 / 0,3058 |
| Ziyaret sonrası palet sorgusu | 24 | 8,9769 / 13,6241 | 0,4561 / 0,6105 |
| Chrome JSON aktarımı | 12 | 379,6342 / 414,0587 | 56,5381 / 70,6203 |

## Yorum ve sınırlar

Release derlemesinde en büyük kazanç tek ziyaretten sonraki ilk adres sorgusunda görüldü. Medyan süre %97,6 azaldı. Palet için aynı ölçümde azalma %89,7, Chrome aktarımında %89,0 oldu. İlk adres sorgusunda p95 %21,5 azaldı. Medyan farkı %0,8 ile sınırlı kaldığı için bu sonuçtan genel bir ilk sorgu hızlanması çıkarmıyoruz. Dev derlemesinde tekrarlı palet sorgusunun medyanı 0,05 mikrosaniye arttı.

Dört koşunun her birindeki 109 sıralı sonuç satırı birebir eşleşti. Ayrıca üç profil, altı veri durumu, 30 sorgu ve altı sonuç sınırında eski ve yeni motorlar için 6.480 karşılaştırma yapıldı. Sonuçlar ve sıralar aynı kaldı. Birim testleri tek ziyaretin yanı sıra revizyon atlama, halka tamponunun başa dönmesi, bellek temizliği, profil değişimi ve yinelenen yer imlerini kapsıyor.

Birden fazla ziyaret arasında arama yapılmazsa sonraki sorgu geçmiş dizinini yeniden kurar. Bu durum tek ziyaret ölçümünden ayrı değerlendirilmelidir. İzleyen Faz 36 için sekme listesi ve grup kenar çubuğunun çizim maliyeti ile site simgesi ve medya denetimlerinin boşta çalışmaya etkisi ölçülecek.
