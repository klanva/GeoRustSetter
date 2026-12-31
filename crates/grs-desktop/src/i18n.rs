use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Locale {
    #[default]
    Ru,
    En,
}

impl Locale {
    pub fn from_str_loose(s: &str) -> Self {
        if s.trim().to_ascii_lowercase().starts_with("en") {
            Self::En
        } else {
            Self::Ru
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Ru => "RU",
            Self::En => "EN",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Ru => Self::En,
            Self::En => Self::Ru,
        }
    }

    pub fn pick<'a>(self, ru: &'a str, en: &'a str) -> &'a str {
        match self {
            Self::Ru => ru,
            Self::En => en,
        }
    }
}

/// Concise pure-Russian and pure-English UI text catalog (zero Runglish).
pub struct Texts(pub Locale);

impl Texts {
    #[inline]
    pub fn t<'a>(&self, ru: &'a str, en: &'a str) -> &'a str {
        self.0.pick(ru, en)
    }

    pub fn open_folder(&self) -> &'static str {
        self.t("Папка", "Folder")
    }
    pub fn select_files(&self) -> &'static str {
        self.t("Файлы", "Files")
    }
    pub fn flat_mode(&self) -> &'static str {
        self.t("Подпапки", "Subfolders")
    }
    pub fn filter_all(&self) -> &'static str {
        self.t("Все", "All")
    }
    pub fn filter_tagged(&self) -> &'static str {
        self.t("С GPS", "Tagged")
    }
    pub fn filter_untagged(&self) -> &'static str {
        self.t("Без GPS", "No GPS")
    }
    pub fn view_grid(&self) -> &'static str {
        self.t("Сетка", "Grid")
    }
    pub fn view_table(&self) -> &'static str {
        self.t("Таблица", "Table")
    }
    pub fn gpx_sync(&self) -> &'static str {
        self.t("Трек GPX", "GPX Sync")
    }
    pub fn geocode_offline(&self) -> &'static str {
        self.t("Города", "Geocode")
    }
    pub fn buddy_sync(&self) -> &'static str {
        self.t("Пары RAW+JPG", "Buddy Sync")
    }
    pub fn export(&self) -> &'static str {
        self.t("Экспорт", "Export")
    }
    pub fn undo(&self) -> &'static str {
        self.t("Отмена", "Undo")
    }
    pub fn redo(&self) -> &'static str {
        self.t("Повтор", "Redo")
    }
    pub fn save(&self) -> &'static str {
        self.t("Сохранить", "Save")
    }
    pub fn theme(&self) -> &'static str {
        self.t("Тема", "Theme")
    }
    pub fn keep_mtime(&self) -> &'static str {
        self.t("Сохранять дату файла", "Keep file date")
    }
    pub fn satellite(&self) -> &'static str {
        self.t("Спутник", "Satellite")
    }
    pub fn dark_osm(&self) -> &'static str {
        self.t("Тёмная OSM", "Dark OSM")
    }
    pub fn topo(&self) -> &'static str {
        self.t("Топо", "Topo")
    }
    pub fn all_pins(&self) -> &'static str {
        self.t("Все точки", "All Pins")
    }
    pub fn clustered(&self) -> &'static str {
        self.t("Кластеры", "Clustered")
    }
    pub fn click_to_tag(&self) -> &'static str {
        self.t("Клик = метка", "Click to Tag")
    }
    pub fn fit_pins(&self) -> &'static str {
        self.t("Поместить", "Fit All")
    }
    pub fn legend_saved(&self) -> &'static str {
        self.t("GPS сохранён", "Saved GPS")
    }
    pub fn legend_dirty(&self) -> &'static str {
        self.t("Изменено", "Modified")
    }
    pub fn legend_fov(&self) -> &'static str {
        self.t("Конус камеры", "FOV Cone")
    }
    pub fn copy_gps(&self) -> &'static str {
        self.t("Копировать", "Copy GPS")
    }
    pub fn paste_gps(&self) -> &'static str {
        self.t("Вставить", "Smart Paste")
    }
    pub fn clear_gps(&self) -> &'static str {
        self.t("Стереть GPS", "Clear GPS")
    }
    pub fn scrub_all(&self) -> &'static str {
        self.t("Очистить локацию", "Scrub Location")
    }
    pub fn open_osm(&self) -> &'static str {
        self.t("Открыть в OSM", "Open in OSM")
    }
    pub fn all_tags_header(&self) -> &'static str {
        self.t("Все теги EXIF / IPTC / XMP", "All EXIF / IPTC / XMP Tags")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn i18n_ru_and_en_are_non_empty_and_distinct() {
        let ru = Texts(Locale::Ru);
        let en = Texts(Locale::En);
        assert_ne!(ru.open_folder(), en.open_folder());
        assert_ne!(ru.save(), en.save());
        assert_ne!(ru.all_pins(), en.all_pins());
        assert_ne!(ru.all_tags_header(), en.all_tags_header());
        assert_eq!(Locale::from_str_loose("ru-RU"), Locale::Ru);
        assert_eq!(Locale::from_str_loose("en-US"), Locale::En);
    }
}
