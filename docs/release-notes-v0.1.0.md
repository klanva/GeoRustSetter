**Русский** ниже · **English** follows below

---

## GeoRustSetter v0.1.0 (Windows x64)

Первый публичный релиз чистого нативного 64-битного георедактора фото и видео на Rust (`JPEG`, `PNG`, `MP4/MOV`, `RAW`) без WebView2, пережатия пикселей, подписок и лимитов API.

### Файлы релиза

| Файл | Назначение |
| :--- | :--- |
| **`GeoRustSetter_0.1.0_x64-setup.exe`** | Установщик Windows (мастер RU/EN, ярлык в «Пуск», CLI и офлайн-база на 70 308 городов). |
| **`GeoRustSetter-0.1.0-windows-x64-portable.zip`** | Портативная версия без установки — распакуй и запускай; папку с фото можно перетащить прямо на `.exe`. |
| **`georustsetter-cli-0.1.0-windows-x64.exe`** | Консольная утилита (`scan`, `tag`, `sync-gpx`, `geocode`, `sync-buddy`, `export`) и набор замеров B1–B6. |
| **`SHA256SUMS.txt`** | Контрольные суммы SHA-256 для проверки всех файлов. |

*(Windows 10/11 x64. Переключатель `RU / EN` встроен в верхнюю панель. ExifTool нужен только при выборе прямой записи внутрь RAW вместо `.xmp`.)*

### Главные замеры (Было → Стало)

*(Intel Core i5-12450H, 31,7 ГиБ ОЗУ, NVMe, Windows 11 x64, набор 6,26 ГиБ / 1 295 файлов — подробнее в [BENCHMARKS.md](https://github.com/klanva/GeoRustSetter/blob/main/BENCHMARKS.md).)*

| Сценарий | Было (GeoSetter 10.96 / сеть) | Стало (`v0.1.0`) | Выигрыш |
| :--- | :--- | :--- | :--- |
| Чтение 220 тяжёлых фото (`4,53 ГиБ`) | `1 535,2 мс` | **`9,22 мс`** | **в `166,5×` быстрее** |
| Чтение 1 000 кириллических фото | `4 741,5 мс` | **`37,76 мс`** (повторно **`4,11 мс`**) | **`125,6×`** / **`1 154×`** |
| Запись тегов в 100 × 24 МП JPEG | `5 286,2 мс` (`1 248 МиБ`) | **`434,9 мс`** (`1,32 МиБ` на месте) | **`12,2×`** · **в `946×` меньше записи** |
| Запись тегов для 100 × 28 МиБ DNG | `7 900,4 мс` (`2 829 МиБ`) | **`62,84 мс`** (`0,123 МиБ` `.xmp`) | **`125,7×`** · **в `23 049×` меньше записи** |
| Запись GPS в 50 × 4K PNG | `3 145,2 мс` | **`223,21 мс`** (`IDAT` 1-в-1) | **в `14,1×` быстрее** |
| Запись GPS в 20 × 10 МиБ MP4 | `1 051,9 мс` (`200,1 МиБ`) | **`97,36 мс`** (`0,040 МиБ`, `mdat` 1-в-1) | **`10,8×`** · **в `5 017×` меньше записи** |
| Города для 200 координат мира | `116,4 мс/запрос` · лимит 1 000/ч | **`0,30 мкс/запрос`** (70 308 городов) | **в `~382 000×` быстрее** |

Документация: [README.md](https://github.com/klanva/GeoRustSetter/blob/main/README.md) · [BENCHMARKS.md](https://github.com/klanva/GeoRustSetter/blob/main/BENCHMARKS.md) · [CHANGELOG.md](https://github.com/klanva/GeoRustSetter/blob/main/CHANGELOG.md)

---

## GeoRustSetter v0.1.0 (Windows x64)

First public release of the pure-native 64-bit Rust photo & video geotagger (`JPEG`, `PNG`, `MP4/MOV`, `RAW`) — zero WebView2, zero pixel re-encoding, zero subscriptions or API caps.

### Release Assets

| Asset | Description |
| :--- | :--- |
| **`GeoRustSetter_0.1.0_x64-setup.exe`** | Windows installer (RU/EN wizard, Start Menu shortcut, CLI, and 70,308-city offline GeoNames database). |
| **`GeoRustSetter-0.1.0-windows-x64-portable.zip`** | Portable edition — unzip and run anywhere; drag any photo folder straight onto the `.exe`. |
| **`georustsetter-cli-0.1.0-windows-x64.exe`** | Standalone CLI (`scan`, `tag`, `sync-gpx`, `geocode`, `sync-buddy`, `export`) and B1–B6 benchmark runner. |
| **`SHA256SUMS.txt`** | SHA-256 verification checksums for all release artifacts. |

*(Windows 10/11 x64. Built-in `RU / EN` switch in the top toolbar. ExifTool is optional only if you embed writes inside RAW files instead of `.xmp` sidecars.)*

### Headline Measured Wins (Before → After)

*(Intel Core i5-12450H, 31.7 GiB RAM, NVMe, Windows 11 x64, 6.26 GiB / 1,295-file corpus — full details in [BENCHMARKS.md](https://github.com/klanva/GeoRustSetter/blob/main/docs/en/BENCHMARKS.md).)*

| Scenario | Before (GeoSetter 10.96 / Online) | After (`v0.1.0`) | Gain |
| :--- | :--- | :--- | :--- |
| Scan 220 heavy photos (`4.53 GiB`) | `1,535.2 ms` | **`9.22 ms`** | **`166.5×` faster** |
| Scan 1,000 recursive Cyrillic photos | `4,741.5 ms` | **`37.76 ms`** (reopen **`4.11 ms`**) | **`125.6×`** / **`1,154×`** |
| Batch tag 100 × 24 MP JPEGs | `5,286.2 ms` (`1,248 MiB`) | **`434.9 ms`** (`1.32 MiB` in-place) | **`12.2×`** · **`946×` less SSD wear** |
| Batch tag 100 × 28 MiB DNG RAWs | `7,900.4 ms` (`2,829 MiB`) | **`62.84 ms`** (`0.123 MiB` `.xmp`) | **`125.7×`** · **`23,049×` less SSD wear** |
| Batch tag 50 × 4K PNGs | `3,145.2 ms` | **`223.21 ms`** (`IDAT` identical) | **`14.1×` faster** |
| Batch tag 20 × 10 MiB MP4 clips | `1,051.9 ms` (`200.1 MiB`) | **`97.36 ms`** (`0.040 MiB`, `mdat` identical) | **`10.8×`** · **`5,017×` less SSD wear** |
| Reverse-geocode 200 world coords | `116.4 ms/q` · 1,000/hr cap | **`0.30 µs/q`** (70,308 cities offline) | **`~382,000×` faster** |

Documentation: [README.md](https://github.com/klanva/GeoRustSetter/blob/main/docs/en/README.md) · [BENCHMARKS.md](https://github.com/klanva/GeoRustSetter/blob/main/docs/en/BENCHMARKS.md) · [CHANGELOG.md](https://github.com/klanva/GeoRustSetter/blob/main/docs/en/CHANGELOG.md)
