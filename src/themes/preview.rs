//! Choosing which theme of an edited theme file to preview.

use gpui_kit::component::ThemeConfig;
use serde_json::Value;

/// Index of the theme named `active` (case-insensitive) in a parsed theme
/// file, or 0 (the file's first theme) when the file does not define it.
pub fn pick(themes: &[(ThemeConfig, Value)], active: &str) -> usize {
    themes
        .iter()
        .position(|(config, _)| config.name.to_lowercase() == active.to_lowercase())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::pick;
    use crate::themes::catalog::parse;

    fn file(names: &[&str]) -> String {
        let themes: Vec<_> = names
            .iter()
            .map(|n| serde_json::json!({ "name": n, "mode": "dark" }))
            .collect();
        serde_json::json!({ "name": "Set", "themes": themes }).to_string()
    }

    #[test]
    fn picks_the_active_theme_case_insensitively() {
        let themes = parse(&file(&["One", "Two"])).expect("parses");
        assert_eq!(pick(&themes, "TWO"), 1);
    }

    #[test]
    fn folds_non_ascii_case() {
        let themes = parse(&file(&["One", "Ärger"])).expect("parses");
        assert_eq!(pick(&themes, "äRGER"), 1);
    }

    #[test]
    fn single_theme_file_picks_it() {
        let themes = parse(&file(&["Only"])).expect("parses");
        assert_eq!(pick(&themes, "Only"), 0);
        assert_eq!(pick(&themes, "Else"), 0);
    }

    #[test]
    fn falls_back_to_the_first_theme() {
        let themes = parse(&file(&["One", "Two"])).expect("parses");
        assert_eq!(pick(&themes, "Other"), 0);
        assert_eq!(pick(&themes, "system"), 0);
    }
}
