# Faz 31 · WebView2 tarayıcı sürecinin kapanması

## Tekrar ve teşhis

Faz 30 release sürümüyle 10 kez 50 sekme, 4 kez 100 sekme açıldı. Bu 14 çalıştırmada çökme olmadı. Neon'un izole karşılaştırmasında `SoftwareSafe` ile de aynı çökme tekrarlandı. Her çalıştırma kendi sentetik profili ve WebView2 veri diziniyle çevrimdışı yürütüldü.

Faz 26, Faz 30 ve tekrar deneyinden beş Crashpad dökümünde WebView2 159.0.4402.78 tarayıcı sürecinin hata adresi `RTSSHooks64.dll` içindeydi. `0xc0000005` okuma ihlalinin hedefi beşinde de kaldırılmış `dxgi.dll` modülünün adres aralığındaydı. Bu bilgisayarda RivaTuner Statistics Server 7.3.5.28010 kurulu. Sürece özel `EnableHooking,0` denemesinde de modül yüklendi. Sistem genelindeki RivaTuner profili değiştirilmedi.

## Kabul ölçütleri

- Önce izole 50 sekmeli oturumda ana pencere ve etkin sekmeyi doğrula. Yalnız bu oturumun WebView2 tarayıcı sürecini kimliği, başlangıç zamanı, üst süreç, tür ve veri dizini eşleştikten sonra durdur. Eski sürümde 6,1 saniye içinde yeni süreç başlamadı.
- Yeni sürümde aynı deneyi uygula. Geçersiz WebView'ların bırakıldığını, görünür sekmenin yeniden açıldığını, sekme sayısı ve seçimin korunduğunu ve tekrar denemelerinin sınırlı olduğunu doğrula.
- 50 ve 100 sekmeli release ölçümlerini tekrarla. Kapanış sonrası dökümleri de say. Oluşturma olayını sayfanın hazır olmasıyla karıştırma.

## Düzeltme ve sonuç

İlk kurtarma denemesinde 50 sekme korunmasına rağmen etkin sekmenin adresi boşalmıştı. Geçmişteki geçerli konum duruyordu. Üç yeniden oluşturma girişimi de `0x80070057` ile sonuçlandı. Kapanış sırasında gelen boş yükleme bildirimlerinin adresi silmesi önlendi. Önceden boş kaydedilmiş adres, varsa sekmenin geçerli geçmiş konumundan geri alınıyor. Bu çalışmalar sırasında 50 sekmeli başka bir izole denemede de aynı RTSS ve DXGI hata imzası kendiliğinden tekrarlandı.

Windows'ta tarayıcı süreci kapandığında `ProcessFailed` olayı arayüz döngüsüne gönderiliyor. Eski bildirimler ayıklanıyor. Etkilenen WebView'lar bırakılıp görünür sekmeler yeniden oluşturuluyor. Otomatik deneme sınırı 30 saniyede üç, bekleme aralıkları 250, 600 ve 1.200 ms. Sonrasında kullanıcı yeniden deneyebiliyor. Bu yöntem dış modülün çökmesinden sonra sekmeleri kurtarır. Sayfanın bellekteki geçici durumu kaybolabilir.

Son release kontrolünde yeni tarayıcı süreci 319 ms sonra görüldü. UIA, 26. sekmenin belgesini 1.082 ms sonra yeniden doğruladı. Aynı süreç ve belge 15 saniyelik gözlem sonuna kadar açık kaldı. Hem arayüzde hem diskte 50 sekme ve etkin sekme 26 korundu. Ana süreç 0 ile kapandı.

## Son release benchmark’ı

Sol, 10.000 geçmiş kaydı ve 2.000 yer imiyle her sekme sayısı için dört izole tekrar yaptı. Süreler başlatmadan itibaren p50 / p95 değerleridir. UIA sütunu sekme sayısının ve seçiminin doğrulandığı anı gösterir.

| Sekme | Pencere (ms) | UIA (ms) | Doğru seçim | Çökme dökümü |
| ---: | ---: | ---: | ---: | ---: |
| 50 | 300 / 320,6 | 739,5 / 772,95 | 4/4 | 0 |
| 100 | 473 / 567,1 | 874 / 1.110,05 | 4/4 | 0 |

Sekiz koşuda da başlangıçta tek WebView oluştu. Süreç hatası veya otomatik kurtarma olayı kaydedilmedi. Kapanış sonrası sekiz profil de döküm açısından kontrol edildi. Dört tekrar, seyrek hataların sıklığını kestirmek için yetersizdir. Kontrollü kurtarma deneyi bu sekiz koşudan ayrı yürütüldü.

### RTSS uygulama profilleriyle tekrar

Aynı release ile RTSS çalışırken `oxibrowser.exe` ve `msedgewebview2.exe` profillerine `EnableHooking=0` yazıldı. Bu değerler dosyadan doğrulandı. RTSS arayüzündeki seçimi ayrıca doğrulamak mümkün olmadı. 50 ve 100 sekmede dörder koşu tamamlandı. Sekme doğrulama medyanı sırasıyla 767 ve 962,5 ms oldu.

100 sekmeli son koşuda aynı `RTSSHooks64.dll` ve kaldırılmış `dxgi.dll` hata mekanizması tekrar görüldü. Uygulama etkin 51. sekmeyi aynı saniyede kurtardı. Ölçüm doğru sekme seçili ve WebView2 çalışır durumda tamamlandı. Ayrı iki süreç ağacı örneğinde RTSS modülü hem ana süreçte hem altı WebView2 sürecinden üçünde yüklüydü. Bu ayarla çökmenin ortadan kalktığı doğrulanmadı.
