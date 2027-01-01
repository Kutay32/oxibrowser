# Windows video ölçümü

Windows 11, WebView2, PowerShell, Python 3.13, websockets 17.4 ve ffprobe ile sınandı. İki release derlemesini aynı araç zinciriyle hazırlayın. Faz 52 tabanı `7b66faf`. Aynı H.264/AAC klipleri kullanın. Koşucu klipleri indirmez. Faz 48 kliplerinin SHA-256 değerleri aşağıda.

- 1920×1080, 60 fps, 90 s · `0a259b9a47674db23d2fa6dd855ffb6338274263eedfb4e2ec8f489870199eac`
- 3840×2160, 60 fps, 75 s · `17fb289e79d2f81d2187b5b5f3520c697453db3277232169335200d833bdfc6c`

```powershell
node scripts/test_media_controls.mjs
python scripts/bench_video_windows.py --baseline-exe target/phase52/base.exe --candidate-exe target/phase52/candidate.exe --fixtures target/phase52/fixtures/fixture1080.mp4 target/phase52/fixtures/fixture2160.mp4 --background 0 50 100 --repeats 3 --duration 60 --idle-seconds 10 --switches 20 --cleanup-profile --out-dir target/phase52/compare
```

Önce `--dry-run` ile dosyaları ve sırayı doğrulayabilirsiniz. Her ölçüm için yeni çıktı dizini seçin. Koşucu geçici Windows masaüstünde sentetik profiller açar. 50 ve 100 değerleri oturumdaki arka plan sekmelerini belirtir. Tüm sekmelerin ayrı birer çalışan WebView olduğu varsayılmaz.

Her koşulda taban ve aday üç kez AB, BA, AB sırasıyla çalışır. `manifest.json` koşul ve dosya kimliklerini, `samples.jsonl` oynatma olaylarını, `resources.jsonl` işlem ağacı örneklerini saklar. `matrix-summary.md` ve `matrix-summary.json` medyanları, çeyrekler arası aralıkları ve eşleşmiş farkları verir. Görünür kayıp normal, tam ekran ve PiP kareleri üzerinden hesaplanır. Gizli sekme ve geçişler ayrıdır. İlk kare ölçümü oynatma isteğinden video kare geri çağrısına kadardır. Sıcak ölçümde aynı oynatıcı başa sarılıp yeniden başlatılır. Sistem ses çıkışı ölçülmez.

Sorun ayırmak için `OXI_MEDIA_DISABLE_POSITION_IPC=1` konum bildirimlerini kapatır. `OXI_MEDIA_LEGACY_CONTROLS=1` temel paneli kullanır ve konum bildirimlerini de kapatır. Her iki bayrağı da normal karşılaştırma öncesinde kaldırın.
