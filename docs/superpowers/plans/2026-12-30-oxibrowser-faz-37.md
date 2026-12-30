# Faz 37 — WebView2 süreç kaybı ve kurtarma

## Tekrar ve kök neden

Windows üzerinde 78e7999 sürümünde, çevrimdışı ve ayrı profillerde 50 ve 100 sekme dörder kez geri yüklendi. RTSS açıkken 50 sekmeli ilk koşuda 26. sekmenin WebView2 tarayıcı süreci kapandı. Yaklaşık iki saniye sonra yeniden oluşturuldu. Ön denemede ayrıca UI Automation zaman aşımı görüldü. Bu yarım seri sekiz koşuya dahil edilmedi.

Crashpad dökümünde 0xc0000005 okuma ihlalinin komutu RTSSHooks64.dll+0x142fef içinde, hedefi kaldırılmış dxgi.dll+0x37a20 adresindeydi. Faz 36'nın son dört dökümünde de aynı modüller ve erişim türü görüldü. İki uygulamanın RTSS profilinde EnableHooking=0 yazmasına rağmen bu gerçekleşti. Bellekten kaldırılan DXGI adresine erişen üçüncü taraf kancası OxiBrowser'ın denetimi dışında.

RTSS, GPU kapalı deneme serisi sırasında kapandı. Bu seride 10 koşuda hata görülmedi, ancak iki koşul birlikte değiştiğinden GPU hızlandırması hakkında sonuç çıkarılmadı. RTSS tekrar başlatılmadı. Oyun ayarlarına, RTSS profillerine ve tarayıcının hızlandırma tercihlerine dokunulmadı.

## Düzeltme ve sınırları

- WebView2 tarayıcı süreci kapandığında etkilenen sekmelerin eski favicon istekleri ve yükleme kaynaklı çerez taramaları temizleniyor. Diğer sekmeler ve açıkça istenen gizlilik işlemleri korunuyor.
- OxiBrowser kendi sürecinde RTSS modülü görürse hata kaydına bu bilgiyi ekliyor. Otomatik kurtarma tükenirse olası çakışmaya ilişkin öneri gösteriyor. Modülün varlığı tek başına çökme kanıtı sayılmıyor.
- Yeni kontrol betiği günlükleri ve kapanış sonrası dökümleri denetliyor. Başlangıç serisini otomatik kurtarmaya rağmen reddetti.
- Düzeltme kurtarmayı güçlendiriyor. RTSS açıkken dış modüldeki erişim ihlalini önlediği doğrulanmadı.

## Doğrulama

```powershell
$out = Join-Path $env:TEMP ([guid]::NewGuid().ToString('N'))
cargo build --locked --bin oxibrowser
./scripts/bench_startup_memory.ps1 -RestoreSession -TabCounts 50,100 -Runs 4 -IdleCpuWindowMs 5000 -ExePath (Resolve-Path target/debug/oxibrowser.exe).Path -OutDir $out
./scripts/verify_webview_restore.ps1 -OutDir $out
```

488 kütüphane testi ve 4 site uyumluluk testi geçti. 6 test varsayılan olarak atlandı. Tüm hedefler derleme kontrolünden geçti.

RTSS kapalı, normal GPU ayarlarında sekiz ayrı profilde dört 50 sekme ve dört 100 sekme koşusu tamamlandı. Doğru sekme ve etkin sekme her koşuda doğrulandı. WebView2 süreç kaybı, döküm veya kurtarma sayısı sıfırdı.

| Medyan | 50 sekme | 100 sekme |
|---|---:|---:|
| WebView oluşturma | 754 ms | 862 ms |
| Sayfa hazır | 1.015,5 ms | 1.069 ms |
| Sekme doğrulama | 1.109 ms | 1.159,5 ms |
