//! Colour themes in gpui-component's format.
//!
//! Bundled themes come from `themes/` (see `themes/README.md` for their
//! origin and licences). Users can add more by placing `*.json` files in
//! `<config dir>/fyle/themes/`. `catalog` holds all named themes (installed
//! as a global) so edited files can be reloaded; `customize` plans copying a
//! theme into an editable user file. `config.toml`'s `theme` key selects one by
//! name, or follows the system / forces the built-in light or dark theme.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use gpui_kit::component::{Theme, ThemeConfig, ThemeMode, ThemeRegistry};
use gpui_kit::*;

pub mod catalog;
pub mod customize;
pub mod preview;
pub mod watch;

use catalog::Catalog;

/// Chooses a font with distinct bold and italic faces for rendered Markdown.
/// GPUI's Linux text renderer can flatten those faces for variable UI fonts.
pub fn rich_text_font(family: &SharedString, installed: &[String]) -> SharedString {
    if cfg!(target_os = "linux")
        && matches!(family.as_ref(), "Cantarell" | "Noto Sans" | ".SystemUIFont")
    {
        for candidate in ["DejaVu Sans", "Liberation Sans", "Nimbus Sans"] {
            if installed.iter().any(|name| name == candidate) {
                return candidate.into();
            }
        }
    }
    family.clone()
}

/// Resolves the rich-text family without scanning system fonts on every frame.
pub fn rich_text_font_for_app(family: &SharedString, cx: &App) -> SharedString {
    if !cfg!(target_os = "linux")
        || !matches!(family.as_ref(), "Cantarell" | "Noto Sans" | ".SystemUIFont")
    {
        return family.clone();
    }
    static INSTALLED: OnceLock<Vec<String>> = OnceLock::new();
    rich_text_font(
        family,
        INSTALLED.get_or_init(|| cx.text_system().all_font_names()),
    )
}

/// `(file name, contents)` of the bundled theme files.
pub const BUNDLED: &[(&str, &str)] = &[
    ("ayu.json", include_str!("../themes/ayu.json")),
    ("catppuccin.json", include_str!("../themes/catppuccin.json")),
    ("everforest.json", include_str!("../themes/everforest.json")),
    ("flexoki.json", include_str!("../themes/flexoki.json")),
    ("gruvbox.json", include_str!("../themes/gruvbox.json")),
    (
        "midnight-commander.json",
        include_str!("../themes/midnight-commander.json"),
    ),
    ("solarized.json", include_str!("../themes/solarized.json")),
    ("tokyonight.json", include_str!("../themes/tokyonight.json")),
];

/// What the `theme` setting asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemeChoice {
    /// Built-in light or dark theme, following the OS appearance.
    System,
    Light,
    Dark,
    /// A catalog theme, matched by name case-insensitively.
    Named(String),
}

impl ThemeChoice {
    pub fn parse(value: &str) -> Self {
        match value.trim().to_lowercase().as_str() {
            "" | "system" => Self::System,
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::Named(value.trim().to_string()),
        }
    }
}

/// UI-independent state of the theme picker: the choices, the filter and the
/// theme that was active when the picker opened (restored on cancel).
pub struct ThemePicker {
    choices: Vec<String>,
    /// Indices into `choices` matching the current filter.
    matches: Vec<usize>,
    original: String,
}

impl ThemePicker {
    /// `names` are the registered themes; "System", "Light" and "Dark" come
    /// first, then the names sorted case-insensitively.
    pub fn new(names: impl IntoIterator<Item = String>, current: &str) -> Self {
        let mut names: Vec<String> = names.into_iter().collect();
        names.sort_by_key(|n| n.to_lowercase());
        names.dedup_by_key(|n| n.to_lowercase());
        let choices: Vec<String> = ["System", "Light", "Dark"]
            .into_iter()
            .map(String::from)
            .chain(names)
            .collect();
        Self {
            matches: (0..choices.len()).collect(),
            choices,
            original: current.to_string(),
        }
    }

    /// Keeps choices containing every whitespace-separated word of `query`
    /// (case-insensitive).
    pub fn filter(&mut self, query: &str) {
        self.matches = (0..self.choices.len())
            .filter(|&i| crate::palette::words_match(&self.choices[i], query))
            .collect();
    }

    pub fn len(&self) -> usize {
        self.matches.len()
    }

    /// Name of the `ix`-th visible choice.
    pub fn get(&self, ix: usize) -> Option<&str> {
        self.matches.get(ix).map(|&i| self.choices[i].as_str())
    }

    /// Position of the original theme among the visible choices.
    pub fn original_index(&self) -> Option<usize> {
        let target = match ThemeChoice::parse(&self.original) {
            ThemeChoice::System => "system".to_string(),
            ThemeChoice::Light => "light".to_string(),
            ThemeChoice::Dark => "dark".to_string(),
            ThemeChoice::Named(name) => name,
        };
        (0..self.len()).find(|&ix| {
            self.get(ix)
                .is_some_and(|name| name.eq_ignore_ascii_case(&target))
        })
    }

    pub fn original(&self) -> &str {
        &self.original
    }
}

/// `<config dir>/fyle/themes`.
pub fn user_themes_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("fyle").join("themes"))
}

struct CatalogGlobal(Arc<Catalog>);

impl Global for CatalogGlobal {}

/// The installed theme catalog (empty until `install` ran).
pub fn catalog(cx: &App) -> Arc<Catalog> {
    cx.try_global::<CatalogGlobal>()
        .map(|global| global.0.clone())
        .unwrap_or_default()
}

/// Replaces the installed theme catalog.
pub fn install(catalog: Catalog, cx: &mut App) {
    cx.set_global(CatalogGlobal(Arc::new(catalog)));
}

/// Loads bundled and user themes, installs them and returns the errors for
/// files that could not be loaded. Blocks on the file system; used at startup.
pub fn load_catalog(cx: &mut App) -> Vec<String> {
    let catalog = Catalog::load(user_themes_dir().as_deref());
    let errors = catalog.errors().to_vec();
    install(catalog, cx);
    errors
}

/// Whether `path` is a `*.json` file directly inside the user themes folder.
pub fn is_user_theme_file(path: &Path) -> bool {
    user_themes_dir().is_some_and(|dir| is_theme_file_in(path, &dir))
}

fn is_theme_file_in(path: &Path, dir: &Path) -> bool {
    catalog::is_theme_file_name(path) && path.parent() == Some(dir)
}

/// Applies the chosen theme to the app.
pub fn apply(choice: &ThemeChoice, window: &mut Window, cx: &mut App) -> Result<(), String> {
    match choice {
        ThemeChoice::System => Theme::sync_system_appearance(Some(window), cx),
        ThemeChoice::Light => Theme::change(ThemeMode::Light, Some(window), cx),
        ThemeChoice::Dark => Theme::change(ThemeMode::Dark, Some(window), cx),
        ThemeChoice::Named(name) => {
            let config = find(name, cx).ok_or_else(|| format!("Unknown theme \"{name}\""))?;
            Theme::update(cx, |theme| theme.apply_config(&config));
        }
    }
    Ok(())
}

fn find(name: &str, cx: &App) -> Option<Rc<ThemeConfig>> {
    if let Some(entry) = catalog(cx).get(name) {
        return Some(Rc::new(entry.config.clone()));
    }
    // The built-in default themes are not part of the catalog.
    ThemeRegistry::global(cx)
        .themes()
        .values()
        .find(|t| t.name.eq_ignore_ascii_case(name))
        .cloned()
}

#[cfg(test)]
mod tests {
    // Not `super::*`: gpui's glob export would shadow `#[test]`.
    #[cfg(target_os = "linux")]
    use super::rich_text_font;
    use super::{BUNDLED, ThemeChoice, ThemePicker, is_theme_file_in};
    #[cfg(target_os = "linux")]
    use gpui_kit::SharedString;
    use gpui_kit::component::ThemeSet;
    use std::collections::HashSet;

    #[cfg(target_os = "linux")]
    #[test]
    fn rich_text_uses_static_faces_when_noto_is_selected() {
        let noto = SharedString::from("Noto Sans");
        assert_eq!(
            rich_text_font(&noto, &["Noto Sans".into(), "DejaVu Sans".into()]),
            "DejaVu Sans"
        );
        assert_eq!(rich_text_font(&noto, &["Noto Sans".into()]), noto);
        let custom = SharedString::from("My Font");
        assert_eq!(rich_text_font(&custom, &["DejaVu Sans".into()]), custom);
    }

    fn theme_names(json: &str) -> Result<Vec<String>, String> {
        let set: ThemeSet = serde_json::from_str(json).map_err(|e| e.to_string())?;
        Ok(set.themes.iter().map(|t| t.name.to_string()).collect())
    }

    #[test]
    fn bundled_themes_parse_with_unique_names() {
        let mut names = HashSet::new();
        for (file, json) in BUNDLED {
            let themes = theme_names(json).unwrap_or_else(|e| panic!("{file}: {e}"));
            assert!(!themes.is_empty(), "{file}");
            for name in themes {
                assert!(names.insert(name.to_lowercase()), "duplicate {name}");
            }
        }
        assert!(names.contains("tokyo night"));
        assert_eq!(BUNDLED.len(), 8);
        assert_eq!(names.len(), 18);
    }

    #[test]
    fn recognizes_theme_files_directly_in_the_folder() {
        let dir = std::path::Path::new("/c/fyle/themes");
        assert!(is_theme_file_in(&dir.join("a.json"), dir));
        assert!(!is_theme_file_in(&dir.join("a.txt"), dir));
        assert!(!is_theme_file_in(&dir.join("sub/a.json"), dir));
        assert!(!is_theme_file_in(std::path::Path::new("/c/a.json"), dir));
    }

    #[test]
    fn parses_choice() {
        assert_eq!(ThemeChoice::parse("System"), ThemeChoice::System);
        assert_eq!(ThemeChoice::parse("dark"), ThemeChoice::Dark);
        assert_eq!(
            ThemeChoice::parse(" Tokyo Night "),
            ThemeChoice::Named("Tokyo Night".into())
        );
    }

    #[test]
    fn picker_filters_and_finds_original() {
        let names = ["Tokyo Night", "Ayu Dark", "tokyo storm", "Ayu Dark"].map(String::from);
        let picker = ThemePicker::new(names, "tokyo night");
        let all: Vec<_> = (0..picker.len()).map(|i| picker.get(i).unwrap()).collect();
        assert_eq!(
            all,
            [
                "System",
                "Light",
                "Dark",
                "Ayu Dark",
                "Tokyo Night",
                "tokyo storm"
            ]
        );
        assert_eq!(picker.original_index(), Some(4)); // case-insensitive
        let mut picker = ThemePicker::new(["Tokyo Night".to_string()], "Tokyo Night");
        assert_eq!(picker.original_index(), Some(3));

        picker.filter("TOK  ni");
        assert_eq!(picker.len(), 1);
        assert_eq!(picker.get(0), Some("Tokyo Night"));
        assert_eq!(picker.original_index(), Some(0));

        picker.filter("dar");
        assert_eq!(picker.get(0), Some("Dark"));
        assert_eq!(picker.original_index(), None);

        let picker = ThemePicker::new(Vec::new(), "system");
        assert_eq!(picker.original_index(), Some(0));
    }
}
