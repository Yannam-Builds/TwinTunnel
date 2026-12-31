//! Primary desktop navigation and language preference labels.
use crate::ui::Page;
use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Language {
    English,
    Spanish,
}

impl Language {
    pub(crate) fn from_state(state: &Value) -> Self {
        match state["settings"]["uiLanguage"].as_str() {
            Some("es") => Self::Spanish,
            _ => Self::English,
        }
    }

    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Spanish => "es",
        }
    }

    pub(crate) fn native_name(self) -> &'static str {
        self.text("English", "Español")
    }

    pub(crate) fn text(self, english: &'static str, spanish: &'static str) -> &'static str {
        match self {
            Self::English => english,
            Self::Spanish => spanish,
        }
    }

    pub(crate) fn page(self, page: Page) -> &'static str {
        match page {
            Page::Overview => self.text("Overview", "Resumen"),
            Page::Networks => self.text("Networks", "Redes"),
            // @personal-begin
            Page::Search => self.text("Search", "Buscar"),
            // @personal-end
            Page::Downloads => self.text("Downloads", "Descargas"),
            Page::WholePc => self.text("Whole PC", "Todo el equipo"),
            Page::OtherApps => self.text("Other apps", "Otras aplicaciones"),
            Page::Settings => self.text("Settings", "Configuración"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn desktop_language_defaults_to_english_and_translates_page_labels() {
        assert_eq!(Language::from_state(&json!({})).page(Page::Networks), "Networks");
        assert_eq!(Language::from_state(&json!({"settings":{"uiLanguage":"es"}})).page(Page::Networks), "Redes");
        assert_eq!(Language::from_state(&json!({"settings":{"uiLanguage":"fr"}})).page(Page::Networks), "Networks");
    }
}
