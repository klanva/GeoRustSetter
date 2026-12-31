> **Русский** ниже · **English** follows right below

---

## GeoRustSetter v0.1.0 — Первый публичный релиз (Windows x64)

**Быстрый 64-битный наследник GeoSetter на Rust: открой папку с 10 000 RAW, JPEG, PNG и MP4 и расставь их на карте — без пережатия пикселей, без импорта в каталог, без подписок и без лимитов на API.**

### 📦 Что скачать (3 варианта + контрольные суммы `SHA256SUMS.txt`)

| Файл релиза | Назначение |
| :--- | :--- |
| **`GeoRustSetter_0.1.0_x64-setup.exe`** | **Установщик для Windows** — стандартный мастер установки с ярлыком в меню «Пуск» и аккуратным удалением через систему. |
| **`GeoRustSetter-0.1.0-windows-x64-portable.zip`** | **Портативная версия без установки** — распакуй куда угодно и запускай; можно перетащить любую папку с фото прямо на `.exe`! |
| **`georustsetter-cli-0.1.0-windows-x64.exe`** | **Консольная утилита и набор замеров** — автоматизация (`scan`, `tag`, `sync-gpx`, `geocode`, `sync-buddy`, `export`) и повтор всех тестов B1–B6. |
| **`SHA256SUMS.txt`** | Контрольные суммы SHA-256 для проверки целостности всех файлов релиза. |

*(Требуется Windows 10 / 11 x64. Интерфейс на Rust (`eframe`, `egui`, `walkers`). Установка Rust или ExifTool не нужна — ExifTool опционален только для прямой записи внутрь RAW вместо `.xmp`. Переключатель языка **`RU / EN`** встроен прямо в верхнюю панель.)*

### ⚡ Главные результаты (Было → Стало)

*Снято на Intel Core i5-12450H (8C/12T), 31,7 ГиБ ОЗУ, NVMe, Windows 11 x64 на тяжёлом наборе из 1 295 файлов (6,26 ГиБ, 6 форматов) — подробнее в [BENCHMARKS.md](https://github.com/klanva/GeoRustSetter/blob/main/BENCHMARKS.md):*

| Сценарий | Было (GeoSetter 10.96 / 1 поток / сеть) | Стало (**GeoRustSetter 0.1.0**) | Выигрыш |
| :--- | :--- | :--- | :--- |
| Чтение 220 тяжёлых фото (`4,53 ГиБ`) | `1 535,2 мс` | **`9,22 мс`** | **в `166,5×` быстрее** |
| Чтение 1 000 кириллических фото | `4 741,5 мс` | **`37,76 мс`** (повторно **`4,11 мс`**) | **`125,6×`** / **`1 154×`** |
| Запись тегов в 100 × 24 МП JPEG | `5 286,2 мс` (`1 248 МиБ` записи) | **`434,9 мс`** (`1,32 МиБ` на месте) | **`12,2×`** · **в `946×` меньше записи** |
| Запись тегов для 100 × 28 МиБ DNG RAW | `7 900,4 мс` (`2 829 МиБ` записи) | **`62,84 мс`** (`0,123 МиБ` в `.xmp`) | **`125,7×`** · **в `23 049×` меньше записи** |
| Запись GPS в 50 × 4K PNG | `3 145,2 мс` | **`223,21 мс`** (`IDAT` 1-в-1) | **в `14,1×` быстрее** |
| Запись GPS в 20 × 10 МиБ MP4 | `1 051,9 мс` (`200,1 МиБ` записи) | **`97,36 мс`** (`0,040 МиБ`, `mdat` 1-в-1) | **`10,8×`** · **в `5 017×` меньше записи** |
| Определение городов для 200 координат | `116,4 мс/запрос` · лимит 1 000/ч | **`0,30 мкс/запрос`** (70 308 городов офлайн) | **в `~382 000×` быстрее** |

### ✨ Ключевые возможности
* **Встроенный переключатель `RU / EN`** прямо в верхней панели + открытие папки перетаскиванием на `.exe`.
* **Карта с 4 подложками без ключей API** (*Спутник*, *OSM*, *Тёмный OSM*, *Рельеф*), все метки одновременно + группировка для 50 000+ кадров, конусы направления объектива, треки GPX/KML/FIT/NMEA на 50 000+ точек.
* **JPEG + PNG + MP4/MOV + 10 форматов RAW** с воспроизведением MP4 в системном плеере, перетаскиванием кадров из сетки прямо на карту, умной вставкой ссылок Google Maps / DMS и очисткой всей геолокации в 1 клик.
* **100% проверка сохранности:** ноль пережатия пикселей, сохранность `MakerNotes` и правок Lightroom `crs:*`, полная совместимость с `ForeignKeys` GeoSetter, **`ExifTool 13.72 -validate = 0 0 0`** на всех 6 форматах, переключатель сохранения даты файла и откат `Ctrl+Z` / `Ctrl+Y`.

📚 **Документация (RU):** [README.md](https://github.com/klanva/GeoRustSetter/blob/main/README.md) · [BENCHMARKS.md](https://github.com/klanva/GeoRustSetter/blob/main/BENCHMARKS.md) · [CHANGELOG.md](https://github.com/klanva/GeoRustSetter/blob/main/CHANGELOG.md)

---

## GeoRustSetter v0.1.0 — First Public Release (Windows x64)

**The modern 64-bit Rust successor to classic GeoSetter: open 10,000 RAWs, JPEGs, PNGs, and MP4s on an interactive map — without re-encoding a pixel, importing a catalog, paying a subscription, or hitting API caps.**

### 📦 Downloads (3 Packages + `SHA256SUMS.txt`)

| Release Asset | Description |
| :--- | :--- |
| **`GeoRustSetter_0.1.0_x64-setup.exe`** | **Windows Installer** — standard setup wizard with Start Menu shortcut and clean system uninstaller. |
| **`GeoRustSetter-0.1.0-windows-x64-portable.zip`** | **Portable Desktop Edition** — unzip and run anywhere with zero install; drag any photo folder straight onto the `.exe`! |
| **`georustsetter-cli-0.1.0-windows-x64.exe`** | **CLI + Benchmark Binary** — automation (`scan`, `tag`, `sync-gpx`, `geocode`, `sync-buddy`, `export`) and full B1–B6 benchmark runner. |
| **`SHA256SUMS.txt`** | SHA-256 verification checksums for all release artifacts. |

*(Requires Windows 10 / 11 x64. Native Rust UI (`eframe`, `egui`, `walkers`). Zero Rust or ExifTool setup needed — ExifTool is optional only if you want embedded RAW writes instead of `.xmp` sidecars. Instant **`RU / EN`** language switcher built right into the toolbar.)*

### ⚡ Headline Measured Wins (Before → After)

*Measured on Intel Core i5-12450H (8C/12T), 31.7 GiB RAM, NVMe, Windows 11 x64 across a 1,295-file / 6.26 GiB 6-format corpus — full methodology in [BENCHMARKS.en.md](https://github.com/klanva/GeoRustSetter/blob/main/BENCHMARKS.en.md):*

| Scenario | Before (GeoSetter 10.96 / 1T / Online) | After (**GeoRustSetter 0.1.0**) | Gain |
| :--- | :--- | :--- | :--- |
| Scan 220 heavy photos (`4.53 GiB`) | `1,535.2 ms` | **`9.22 ms`** | **`166.5×` faster** |
| Scan 1,000 recursive Cyrillic photos | `4,741.5 ms` | **`37.76 ms`** (reopen **`4.11 ms`**) | **`125.6×`** / **`1,154×`** |
| Batch tag 100 × 24 MP JPEGs | `5,286.2 ms` (`1,248 MiB` written) | **`434.9 ms`** (`1.32 MiB` in-place) | **`12.2×`** · **`946×` less SSD wear** |
| Batch tag 100 × 28 MB DNG RAWs | `7,900.4 ms` (`2,829 MiB` written) | **`62.84 ms`** (`0.123 MiB` `.xmp`) | **`125.7×`** · **`23,049×` less SSD wear** |
| Batch tag 50 × 4K PNGs | `3,145.2 ms` | **`223.21 ms`** (`IDAT` identical) | **`14.1×` faster** |
| Batch tag 20 × 10 MiB MP4 clips | `1,051.9 ms` (`200.1 MiB` written) | **`97.36 ms`** (`0.040 MiB`, `mdat` identical) | **`10.8×`** · **`5,017×` less SSD wear** |
| Reverse-geocode 200 world coords | `116.4 ms/q` · 1,000/hr cap | **`0.30 µs/q`** (70,308 cities offline) | **`~382,000×` per query** |

### ✨ Highlights
* **Built-in `RU / EN` language toggle** right in the top toolbar + drag-folder-onto-`.exe` launch support.
* **walkers with 4 zero-API-key basemaps** (*Satellite*, *OSM*, *Dark OSM*, *Topo*), All Pins default + Clustered toggle for 50k+ archives, camera FOV azimuth cones, and 50,000+ point GPX/KML/FIT/NMEA track sync.
* **Unified JPEG + PNG + MP4/MOV + 10 RAW formats** with MP4 playback in the system player, drag-photos-onto-map, Smart Coordinate Paste (Google Maps URLs / DMS / decimal), and one-click Privacy Scrub All Location.
* **Verified Safety:** Zero pixel re-encoding, `MakerNotes` & Lightroom `crs:*` preserved, GeoSetter `ForeignKeys` round-trip, **`ExifTool 13.72 -validate = 0 0 0`** across all 6 formats, Keep Date (`preserve_mtime`) toggle, and persistent `Ctrl+Z` / `Ctrl+Y` Undo/Redo.

📚 **Documentation (EN):** [README.en.md](https://github.com/klanva/GeoRustSetter/blob/main/README.en.md) · [BENCHMARKS.en.md](https://github.com/klanva/GeoRustSetter/blob/main/BENCHMARKS.en.md) · [CHANGELOG.en.md](https://github.com/klanva/GeoRustSetter/blob/main/CHANGELOG.en.md)
