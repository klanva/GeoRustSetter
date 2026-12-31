<h1 align="center">GeoRustSetter</h1>

<p align="center">
  Быстрый 64-битный георедактор фото и видео на Rust для Windows — без импорта в каталог, пережатия пикселей, подписок и лимитов API.
</p>

<p align="center">
  <strong>Русский</strong> ·
  <a href="docs/en/README.md">English</a>
</p>

<p align="center">
  <a href="https://github.com/klanva/GeoRustSetter/releases/latest"><strong>Скачать для Windows x64</strong></a> ·
  <a href="BENCHMARKS.md">Замеры скорости</a> ·
  <a href="CHANGELOG.md">История изменений</a>
</p>

<p align="center">
  <a href="CHANGELOG.md"><img src="https://img.shields.io/badge/версия-0.1.0-0EA5E9?style=flat-square" alt="Версия 0.1.0"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/лицензия-MIT-10B981?style=flat-square" alt="MIT"></a>
  <a href="https://github.com/klanva/GeoRustSetter/releases/latest"><img src="https://img.shields.io/badge/Windows-x64-0369A1?style=flat-square" alt="Windows x64"></a>
  <a href="BENCHMARKS.md"><img src="https://img.shields.io/badge/ExifTool%2013.72%20Validate-0%20%2F%200%20%2F%200-10B981?style=flat-square" alt="ExifTool Validate 0/0/0"></a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/screenshot-darkroom.png">
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/screenshot-daylight.png">
    <img alt="Интерфейс GeoRustSetter — тёмная и светлая тема" src="docs/assets/screenshot-darkroom.png" width="960">
  </picture>
</p>

## Возможности

* **Чистое нативное приложение на Rust:** мгновенный запуск, низкий расход памяти, без WebView2, браузерных вкладок и фонового Perl. Поддерживает открытие папки перетаскиванием прямо на `.exe`.
* **Интерактивная карта как в классическом GeoSetter:** сразу видны все геоточки съёмки (плюс режим кластеризации для архивов на 50 000+ фото), 4 подложки без ключей API (*Спутник*, *OSM*, *Тёмная OSM*, *Топо*), двусторонняя подсветка при наведении и конус направления объектива по азимуту.
* **Быстрая привязка координат:** перетаскивание серии из сетки на карту, клик по карте, умная вставка из буфера обмена (десятичные координаты, DMS, ссылки Google Maps и OpenStreetMap), сохранённые «Избранные места» (привязка в 1 клик) и полная навигация стрелками с клавиатуры.
* **Все рабочие форматы без пережатия:** JPEG, PNG, MP4/MOV и 10 форматов RAW (`DNG`, `CR2`, `CR3`, `NEF`, `ARW`, `RAF`, `ORF`, `RW2`, `PEF`, `TIFF`). Пиксели JPEG, блоки PNG и видеопоток MP4 остаются идентичными байт в байт; сохраняются `MakerNotes` камеры, проявка Lightroom (`crs:*`) и ключи совместимости GeoSetter (`ForeignKeys`).
* **Треки и офлайн-геокодирование:** синхронизация с треками `GPX`, `KML`, `KMZ`, `FIT` и `NMEA` (50 000+ точек, поправка часов камеры, расчёт азимута), определение городов и стран без интернета по встроенной базе на 70 308 городов (`< 1 мкс` на кадр) и локальные высоты SRTM3 `.hgt`.
* **Полный инспектор EXIF / IPTC / XMP и безопасность:** подсветка координат и несохранённых правок, уборка GPS или всей геолокации в 1 клик, сохранение исходной даты файла, атомарная запись без мусора `_original`, откат `Ctrl+Z` / `Ctrl+Y`, переключение `RU / EN` в верхней панели и темы `Darkroom`, `Daylight`, `OLED` + JSON.

## Скорость на реальном железе

Замерено на Intel Core i5-12450H (8 ядер / 12 потоков), 31,7 ГиБ ОЗУ, NVMe, Windows 11 x64 на наборе из **1 295 файлов (6,26 ГиБ, 6 форматов)**. Полные таблицы B1–B6, условия стенда и команды проверки — в [BENCHMARKS.md](BENCHMARKS.md) и [benchmarks/results.json](benchmarks/results.json).

| Сценарий | Было (GeoSetter 10.96 / 1 поток / сеть) | Стало (GeoRustSetter) | Ускорение |
| :--- | :--- | :--- | :--- |
| Чтение 220 тяжёлых фото (`4,53 ГиБ`) | `1 535,2 мс` | **`9,22 мс`** (`23 854 файл/с`) | **в `166,5×` быстрее** |
| Чтение 1 000 кириллических фото | `4 741,5 мс` | **`37,76 мс`** (повторно **`4,11 мс`**) | **`125,6×`** / **`1 154×`** |
| Построение 220 тяжёлых миниатюр | `45 510,8 мс` (1 поток) | **`1 222,0 мс`** холодн. / **`6,52 мс`** кэш | **`37,2×`** / **`6 980×`** |
| Листание превью 1920px (100 кадров) | `226,3 мс` медиана | **`0,62 мс`** диск (`1 550 к/с`) | **< 1 мс на кадр** |
| Запись тегов в 100 × 24 МП JPEG | `5 286,2 мс` (`1 248 МиБ` на диск) | **`434,9 мс`** (`1,32 МиБ` на месте) | **`12,2×`** · **в `946×` меньше записи** |
| Запись тегов для 100 × 28 МиБ DNG | `7 900,4 мс` (`2 829 МиБ` на диск) | **`62,84 мс`** (`0,123 МиБ` в `.xmp`) | **`125,7×`** · **в `23 049×` меньше записи** |
| Запись GPS в 50 × 4K PNG (`900,6 МиБ`) | `3 145,2 мс` | **`223,21 мс`** (`4 035 МБ/с`) | **в `14,1×` быстрее** |
| Запись GPS в 20 × 10 МиБ MP4 (`200 МиБ`) | `1 051,9 мс` (`200,1 МиБ` на диск) | **`97,36 мс`** (`0,040 МиБ` на диск) | **`10,8×`** · **в `5 017×` меньше записи** |
| Города для 200 координат по всему миру | `116,4 мс/запрос` · лимит 1 000/ч | **`0,30 мкс/запрос`** (70 308 городов) | **в `~382 000×` быстрее** |

Каждый записанный формат (JPEG, DNG, PNG, MP4 и двусторонний обмен с GeoSetter 10.96) прошёл проверку `ExifTool 13.72 -validate` с результатом **`0` ошибок, `0` предупреждений, `0` замечаний**.

## Сравнение с другими инструментами

Составлено по разбору 29 площадок и 93 веток пользователей ([docs/competitive-audit.md](docs/competitive-audit.md)):

| Инструмент | Частые ограничения | Как сделано в GeoRustSetter |
| :--- | :--- | :--- |
| **GeoSetter 3.5.3** | Не обновлялся с 2019, 32-bit OOM, сломанная карта IE, квота GeoNames 1 000/ч, лимит 2 500 точек GPX | 64-битный Rust, 4 карты без API-ключей, офлайн-база 70 308 городов, 50 000+ точек трека, совместимость `ForeignKeys` |
| **ExifTool CLI / GUI** | Долгий запуск Perl и тормоза Windows Defender, мусор `_original`, настройка DLL для карты | Чистый многопоточный Rust в основном пути, атомарная запись без `_original`, встроенная карта + CLI |
| **digiKam** | Импорт и сканирование базы по 30–45 мин, раздутый SQLite, конфликт имён `файл.raw.xmp` | Работа напрямую с папками без импорта, повторное открытие за `4,11 мс`, стандартные `<имя>.xmp` |
| **Lightroom / Bridge** | Подписка и проверки без сети, однопоточное сохранение, сбои карты и слабый GPS в MP4 | Бесплатно (MIT) и локально, многопоточная запись, сохранность `crs:*`, прямая запись GPS в MP4 и PNG |
| **Photo Mechanic** | `$299–$399` (или подписка), нет интерактивной карты и работы с треками | Бесплатно (MIT), быстрые встроенные превью, полноценная карта и синхронизация GPX/KML/FIT/NMEA |
| **HoudahGeo** | Только macOS (`~$39`) | Нативная 64-битная сборка для Windows 10/11 |
| **Exif Pilot / ExifCleaner** | Пакетный режим за `€79,95` или только слепая очистка всех тегов в Electron | Полный редактор + пакетный CLI + выборочная уборка геолокации с откатом `Ctrl+Z` |

## Установка и запуск

### Готовые сборки для Windows x64

Скачайте со страницы **[GitHub Releases](https://github.com/klanva/GeoRustSetter/releases/latest)** (с контрольными суммами `SHA256SUMS.txt`):

* **`GeoRustSetter_0.1.0_x64-setup.exe`** — установщик с мастером RU/EN, ярлыком в меню «Пуск», консолью и офлайн-базой городов.
* **`GeoRustSetter-0.1.0-windows-x64-portable.zip`** — портативная версия без установки.
* **`georustsetter-cli-0.1.0-windows-x64.exe`** — отдельная консольная утилита и набор замеров.

*(ExifTool устанавливать не нужно — он требуется только при переключении RAW с `.xmp` на прямую перезапись внутрь файла.)*

### Примеры CLI

```powershell
# Чтение папки с кэшем SQLite
georustsetter scan "D:\Photos\Алтай_2026" --recursive --db catalog.db

# Пакетная запись координат, азимута, адреса и ключевых слов
georustsetter tag "D:\Photos\Алтай_2026" --recursive `
  --lat 46.5197 --lon 6.6323 --alt 495 --heading 135 `
  --city "Lausanne" --country "Switzerland" --country-code CH --keywords "горы,поездка"

# Привязка к треку GPX/KML/FIT/NMEA и офлайн-города
georustsetter sync-gpx "D:\Photos\Алтай_2026" --tracks hike.gpx --clock-offset -12 --write
georustsetter geocode "D:\Photos\Алтай_2026" --geonames data\geonames --write

# Синхронизация пар RAW <-> JPEG и экспорт маршрута
georustsetter sync-buddy "D:\Photos\Алтай_2026" "D:\Photos\Алтай_2026" --direction both
georustsetter export "D:\Photos\Алтай_2026" --format kml --out trip.kml
```

### Сборка из исходников

Требуется стабильный Rust (`x86_64-pc-windows-msvc`) и Visual Studio Build Tools с C++ и Windows SDK:

```powershell
cargo build --release -p grs-desktop -p grs-cli
.\target\release\grs-desktop.exe
```

## Лицензия

Распространяется под лицензией [MIT](LICENSE) · Copyright © 2026 klanva.
