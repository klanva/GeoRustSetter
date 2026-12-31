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

    pub fn as_key(self) -> &'static str {
        match self {
            Self::Ru => "ru",
            Self::En => "en",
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

    pub fn filter_all(&self) -> &'static str {
        self.t("Все", "All")
    }
    pub fn filter_tagged(&self) -> &'static str {
        self.t("С GPS", "Tagged")
    }
    pub fn filter_untagged(&self) -> &'static str {
        self.t("Без GPS", "No GPS")
    }
    pub fn filter_dirty(&self) -> &'static str {
        self.t("Изменённые", "Modified")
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
        self.t("Пары", "Buddy Sync")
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
    pub fn keep_dates(&self) -> &'static str {
        self.t(
            "Сохранять даты создания и изменения файла",
            "Keep file creation & modified dates",
        )
    }
    pub fn satellite(&self) -> &'static str {
        self.t("Спутник", "Satellite")
    }
    pub fn topo(&self) -> &'static str {
        self.t("Топо", "Topo")
    }
    pub fn map_ru(&self) -> &'static str {
        self.t("Карта RU", "Clean RU")
    }
    pub fn all_pins(&self) -> &'static str {
        self.t("Все точки", "All Pins")
    }
    pub fn clustered(&self) -> &'static str {
        self.t("Кластеры", "Clusters")
    }
    pub fn click_to_tag(&self) -> &'static str {
        self.t("Клик = метка", "Click to Tag")
    }
    pub fn fit_pins(&self) -> &'static str {
        self.t("Поместить", "Fit")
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
        self.t("Копир.", "Copy")
    }
    pub fn paste_gps(&self) -> &'static str {
        self.t("Вставить", "Paste")
    }
    pub fn clear_gps(&self) -> &'static str {
        self.t("Стереть GPS", "Clear GPS")
    }
    pub fn tab_preview(&self) -> &'static str {
        self.t("Предпросмотр", "Preview")
    }
    pub fn tab_all_tags(&self) -> &'static str {
        self.t("Все теги", "All Tags")
    }
    pub fn tab_edit_fields(&self) -> &'static str {
        self.t("Локация и запись", "Location & Edit")
    }
    pub fn open_menu(&self) -> &'static str {
        self.t("Открыть", "Open")
    }
    pub fn layout_studio(&self) -> &'static str {
        self.t("Студия", "Studio")
    }
    pub fn layout_map_strip(&self) -> &'static str {
        self.t("Карта + Лента", "Map + Strip")
    }
    pub fn layout_grid_split(&self) -> &'static str {
        self.t("Сетка + Карта", "Grid + Map")
    }
    pub fn settings(&self) -> &'static str {
        self.t("Настройки", "Settings")
    }
    pub fn log_viewer(&self) -> &'static str {
        self.t("Журнал работы", "Activity Log")
    }
    pub fn tools(&self) -> &'static str {
        self.t("Инструменты", "Tools")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn i18n_ru_and_en_are_non_empty_and_distinct() {
        let ru = Texts(Locale::Ru);
        let en = Texts(Locale::En);
        assert_ne!(ru.open_menu(), en.open_menu());
        assert_ne!(ru.save(), en.save());
        assert_ne!(ru.all_pins(), en.all_pins());
        assert_ne!(ru.layout_studio(), en.layout_studio());
        assert_ne!(ru.layout_map_strip(), en.layout_map_strip());
        assert_ne!(ru.tab_preview(), en.tab_preview());
        assert_ne!(ru.tab_all_tags(), en.tab_all_tags());
        assert_ne!(ru.tab_edit_fields(), en.tab_edit_fields());
        assert_ne!(ru.settings(), en.settings());
        assert_eq!(Locale::from_str_loose("ru-RU"), Locale::Ru);
        assert_eq!(Locale::from_str_loose("en-US"), Locale::En);
    }
}
