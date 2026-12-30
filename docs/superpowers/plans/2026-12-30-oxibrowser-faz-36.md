# OxiBrowser Faz 36 — Sekmeler, gruplar ve favicon

## Değişiklikler

- Çizim için başlık ve alan adı yalnızca görünür sekmelerde hazırlanıyor. Kenar çubuğu kapanırken iki görünümün de satırları korunuyor. Erişilebilirlik ağacı görünüm dışındaki başlıkları doğrudan sekme verisinden alıyor.
- Grup kimliği konuma eşleniyor. Dikey görünüm, simgeler ve çizim için aynı panel yerleşimini kullanıyor. Etkin sekmeyi takip ederken grupları iki kez gezen ara sürüm elendi. Gruplu görünümde erişilebilirlik için hâlâ tam satır listesi üretiliyor.
- 128 öğelik favicon önbelleğinde `get` eşleşmeyi bağlı listedeki son konuma taşıyor. `peek` çizim sırasında sıralamayı değiştirmiyor. Özel sekmeler önbellekten simge almıyor.
- Favicon beklerken 100 ms arayla yoklama kaldırıldı. İşçi sonuç kuyruğunun kilidini ve iş iznini bıraktıktan sonra olay döngüsünü uyandırıyor. Hata ve iptal de bekleme kaydını temizliyor. Dolu kuyruk sahte başarısızlık üretmiyor. Eklenti kurulumlarının yoklama aralığı korundu.

## Çizim ölçümü

Windows üzerinde `1fcb381` ile Faz 36 karşılaştırıldı. Aynı veri ve çizim yükü için ölçüm kodu iki sürümün işlev imzalarına uyarlandı. Geçici profilde sabitlenmiş, özel, sesli ve sessiz sekmeler ile açık ve daraltılmış gruplar kullanıldı. Görünür kimlikler, simge isabetleri, satırlar ve piksel sağlama toplamlarını içeren yedi kayıt eşleşti.

```sh
cargo test --locked --release --lib benchmark_tab_ui -- --ignored --nocapture
```

Her seride beş ısınma ve 30 ölçüm var. Tablodaki değerler mikrosaniye cinsinden p50 / p95. p50 sıralı 15. ve 16. sürelerin ortalaması, p95 ise 29. süre. Çizim satırları sekme verisi hazırlama, yerleşim, önbellek okuma ve piksel tamponuna çizimi içeriyor. Erişilebilirlik ağacı, WebView2, ekran sunumu ve ağ gecikmesi kapsam dışında. Ayrı ölçülen alt işlemler toplam süreye eklenmemeli.

| İşlem | Sekme | Önce | Sonra |
|---|---:|---:|---:|
| Yatay çizim | 50 | 377,70 / 455,10 | 309,55 / 344,10 |
| Yatay çizim | 100 | 340,75 / 443,20 | 296,85 / 324,10 |
| Yatay çizim | 1000 | 590,85 / 738,80 | 310,30 / 345,60 |
| Gruplu panel çizimi | 50 | 825,55 / 1249,30 | 747,25 / 827,40 |
| Gruplu panel çizimi | 100 | 826,35 / 1006,70 | 726,20 / 776,00 |
| Gruplu panel çizimi | 1000 | 1086,20 / 1445,00 | 764,40 / 790,20 |
| Gruplu panel yerleşimi | 50 | 1,70 / 3,40 | 1,20 / 1,30 |
| Gruplu panel yerleşimi | 100 | 3,10 / 5,70 | 2,30 / 2,30 |
| Gruplu panel yerleşimi | 1000 | 35,05 / 53,70 | 19,30 / 29,90 |
| Yatay görünür simgeler | 50 | 0,50 / 0,60 | 0,50 / 0,60 |
| Yatay görünür simgeler | 100 | 0,60 / 0,60 | 0,50 / 0,70 |
| Yatay görünür simgeler | 1000 | 0,70 / 0,70 | 0,70 / 0,70 |
| 128 LRU isabeti | — | 11,10 / 11,20 | 4,40 / 4,40 |

1.000 sekmede yatay çizim medyanı %47, gruplu dikey çizim %30, panel yerleşimi %45 azaldı. 128 LRU isabetinin süresi %60 azaldı. Görünür simgelerin çizim için okunmasında belirgin bir kazanç görülmedi. 100 sekmede bu alt işlemin p95 değeri 0,1 µs arttı.

Aynı son derleme üç kez daha çalıştırıldı. Yedi doğrulama kaydı her defasında başlangıçla eşleşti. 1.000 sekmede p50 aralığı yatay çizimde 311,05–315,55 µs, dikey çizimde 757,70–767,60 µs, panel yerleşiminde 19,60–20,20 µs oldu. Tek makinedeki bu süreler doğrudan kullanıcı gecikmesini göstermiyor.

## Boşta çalışma

RTSS açık kaldı. Çevrimdışı, yalıtılmış profillerde 50 ve 100 sekme geri yüklendi. Yalnızca etkin sekme için WebView2 açıldı. Normal bekleme ve tek bir favicon isteğinin askıda kalması ayrı ayrı denendi. İkinci senaryoda geçici ölçüm kopyası ilk `about_to_wait` çağrısında `pending_favicon_hosts` kümesine `pending.example` ekledi. Ağ isteği yapılmadı. Sayaç ve yapay bekleme ürüne eklenmedi.

```powershell
./scripts/bench_startup_memory.ps1 -ExePath $exe -RestoreSession -TabCounts 50,100 -Runs 2 -IdleCpuWindowMs 12000 -OutDir $out
```

CPU sütunu ana sürecin 12 saniyedeki CPU süresi medyanını ms cinsinden gösteriyor. Çağrı sütunu ilk olaydan sonraki 4–12 saniye arasında `about_to_wait` çağrılarının medyanı. Windows CPU sayacının bu ölçümdeki adımı 15,625 ms. Sıfır okuması tüketimin ölçüm eşiğinin altında kaldığı anlamına gelebilir. Bir WebView2 hata olayı veya çökme dökümü kaydedilen koşular medyanlara katılmadı.

| Senaryo | Sekme | Temiz / toplam önce → sonra | CPU önce → sonra | Çağrı önce → sonra |
|---|---:|---:|---:|---:|
| Normal | 50 | 4/4 → 4/4 | 0 → 0 | 13 → 13 |
| Normal | 100 | 2/4 → 2/4 | 70,31 → 0 | 80,5 → 13 |
| Favicon askıda | 50 | 4/4 → 4/4 | 15,63 → 0 | 92 → 13 |
| Favicon askıda | 100 | 4/4 → 3/4 | 39,06 → 0 | 92 → 13 |

Karşılaştırma her senaryoda iki defa ikişer koşuyla, ölçüm eklenmiş debug kopyalarında yapıldı. Son kopyadan sonra gruplu panelin yerleşimi ve favicon işçisinin dolu kanal ve panik durumları değişti. Bu üç yol çevrimdışı, grupsuz boşta testinde çalışmıyor. Çizim tablosu son kaynak kodundan alındı.

Askıda favicon varken çağrı medyanı yaklaşık %86 düştü. Normal 100 sekme başlangıcındaki iki temiz örnek 13 ve 148 çağrı verdi. Bu oynaklık ve küçük örnek sayısı genel CPU kazancı çıkarmaya izin vermiyor.

WebView2 süreci başlangıçta 16 koşunun ikisinde, sonraki seride 16 koşunun üçünde hata verdi. Sonraki serideki bir koşuda iki hata oluştu. Toplam altı hatanın ardından sekmeler toparlandı. Tabloya alınmayan ayrı bir ara derlemede de 16 koşunun dördünde hata görüldü. Çökme sorunu sürüyor. Bu testler nedenini belirlemiyor.

## Doğrulama

- 486 kütüphane testi ve 4 site uyumluluğu testi geçti. Olağan çalışmada 6 test atlandı. Çizim ölçümü ayrıca release derlemesinde çalıştırıldı.
- `cargo check --locked --offline --all-targets` ve `git diff --check` geçti.
- Regresyon testleri görünüm değişimini, ekran dışındaki erişilebilirlik başlıklarını, grup kimliği değişikliklerini, panel kaydırmayı, LRU sırasını ve favicon işi başarısız olduğunda temizliği kapsıyor.
