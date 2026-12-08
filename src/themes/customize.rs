//! Plans and writes an editable user copy of a theme.
//!
//! A bundled theme is copied under its own name, so the copy overrides it; the
//! built-in light and dark themes are copied as "Custom Light" and "Custom
//! Dark" and selected.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use gpui_kit::component::ThemeConfig;
use serde_json::{Map, Value, json};

use super::ThemeChoice;
use super::catalog::{Catalog, Source};

/// A new theme file to create.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub name: String,
    /// Pretty JSON of a theme set holding one theme.
    pub contents: String,
    /// File name stem to start from.
    pub slug: String,
}

/// What "Edit Theme…" has to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Plan {
    /// The theme already lives in this user file.
    Open(PathBuf),
    /// Create the file; `select` makes the new theme the active one.
    Create { draft: Draft, select: bool },
}

/// Decides how to make the chosen theme editable. `builtin` is the default
/// light or dark config, used for System, Light and Dark.
pub fn plan(
    choice: &ThemeChoice,
    catalog: &Catalog,
    builtin: &ThemeConfig,
) -> Result<Plan, String> {
    match choice {
        ThemeChoice::Named(name) => {
            let entry = catalog
                .get(name)
                .ok_or_else(|| format!("Unknown theme \"{name}\""))?;
            match &entry.source {
                Source::User(path) => Ok(Plan::Open(path.clone())),
                Source::Bundled(_) => Ok(Plan::Create {
                    draft: draft(entry.config.name.as_ref(), entry.json.clone()),
                    select: false,
                }),
            }
        }
        ThemeChoice::System | ThemeChoice::Light | ThemeChoice::Dark => {
            let mut value = serde_json::to_value(builtin).map_err(|e| e.to_string())?;
            strip_nulls(&mut value);
            if let Value::Object(map) = &mut value {
                map.remove("is_default");
            }
            let base = if builtin.mode.is_dark() {
                "Custom Dark"
            } else {
                "Custom Light"
            };
            Ok(Plan::Create {
                draft: draft(&unique_name(base, catalog), value),
                select: true,
            })
        }
    }
}

fn unique_name(base: &str, catalog: &Catalog) -> String {
    let mut name = base.to_string();
    let mut n = 2;
    while catalog.get(&name).is_some() {
        name = format!("{base} {n}");
        n += 1;
    }
    name
}

fn strip_nulls(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|_, v| !v.is_null());
            map.values_mut().for_each(strip_nulls);
        }
        Value::Array(items) => items.iter_mut().for_each(strip_nulls),
        _ => {}
    }
}

fn draft(name: &str, theme: Value) -> Draft {
    let mut object = match theme {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    object.insert("name".into(), Value::String(name.to_string()));
    let set = json!({ "name": name, "themes": [Value::Object(object)] });
    let mut contents = serde_json::to_string_pretty(&set).unwrap_or_default();
    contents.push('\n');
    Draft {
        name: name.to_string(),
        contents,
        slug: slug(name),
    }
}

/// File name stem for a theme name: lower-case ASCII alphanumerics, other runs
/// become one `-`.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-');
    if out.is_empty() {
        "theme".into()
    } else {
        out.into()
    }
}

/// Writes the draft to `dir` as `<slug>.json` (or `<slug>-2.json`, …), never
/// overwriting an existing file. Creates `dir` if needed.
pub fn write(dir: &Path, draft: &Draft) -> io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    for n in 1u32.. {
        let file = if n == 1 {
            format!("{}.json", draft.slug)
        } else {
            format!("{}-{n}.json", draft.slug)
        };
        let path = dir.join(file);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                file.write_all(draft.contents.as_bytes())?;
                return Ok(path);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!("the counter does not run out")
}

#[cfg(test)]
mod tests {
    use super::{Plan, plan, slug, write};
    use crate::themes::ThemeChoice;
    use crate::themes::catalog::{Catalog, parse};
    use std::path::PathBuf;
    use tempfile::TempDir;

    fn builtin(mode: &str) -> gpui_kit::component::ThemeConfig {
        let text = serde_json::json!({
            "themes": [{ "name": "Default", "mode": mode, "is_default": true,
                         "colors": { "background": "#111111" } }]
        })
        .to_string();
        parse(&text).expect("parse").remove(0).0
    }

    #[test]
    fn slugs_are_file_name_safe() {
        assert_eq!(slug("Tokyo Night"), "tokyo-night");
        assert_eq!(slug("  --Ünï  Co/de!! "), "n-co-de");
        assert_eq!(slug("日本"), "theme");
        assert_eq!(slug(""), "theme");
    }

    #[test]
    fn user_theme_opens_its_file() {
        let path = PathBuf::from("/t/mine.json");
        let text = r##"{"themes":[{"name":"Mine","mode":"dark"}]}"##.to_string();
        let catalog = Catalog::build(vec![(path.clone(), Ok(text))]);
        let got = plan(
            &ThemeChoice::Named("mine".into()),
            &catalog,
            &builtin("dark"),
        );
        assert_eq!(got, Ok(Plan::Open(path)));
    }

    #[test]
    fn bundled_theme_is_copied_under_its_name() {
        let catalog = Catalog::build(Vec::new());
        let got = plan(
            &ThemeChoice::Named("tokyo night".into()),
            &catalog,
            &builtin("dark"),
        )
        .expect("plan");
        let Plan::Create { draft, select } = got else {
            panic!("expected Create");
        };
        assert!(!select);
        assert_eq!(draft.name, "Tokyo Night");
        assert_eq!(draft.slug, "tokyo-night");
        let themes = parse(&draft.contents).expect("valid theme file");
        assert_eq!(themes.len(), 1);
        assert_eq!(themes[0].0.name.as_ref(), "Tokyo Night");
    }

    #[test]
    fn unknown_theme_is_an_error() {
        let catalog = Catalog::build(Vec::new());
        let got = plan(
            &ThemeChoice::Named("Nope".into()),
            &catalog,
            &builtin("dark"),
        );
        assert_eq!(got, Err("Unknown theme \"Nope\"".into()));
    }

    #[test]
    fn builtin_copy_is_clean_unique_and_selected() {
        let catalog = Catalog::build(Vec::new());
        let Ok(Plan::Create { draft, select }) =
            plan(&ThemeChoice::System, &catalog, &builtin("dark"))
        else {
            panic!("expected Create");
        };
        assert!(select);
        assert_eq!(draft.name, "Custom Dark");
        assert!(!draft.contents.contains("null"));
        assert!(!draft.contents.contains("is_default"));
        assert!(parse(&draft.contents).is_ok());

        let taken = Catalog::build(vec![(
            PathBuf::from("/t/a.json"),
            Ok(draft.contents.clone()),
        )]);
        let Ok(Plan::Create { draft, .. }) = plan(&ThemeChoice::Dark, &taken, &builtin("dark"))
        else {
            panic!("expected Create");
        };
        assert_eq!(draft.name, "Custom Dark 2");
        let Ok(Plan::Create { draft, .. }) = plan(&ThemeChoice::Light, &taken, &builtin("light"))
        else {
            panic!("expected Create");
        };
        assert_eq!(draft.name, "Custom Light");
    }

    #[test]
    fn write_never_overwrites() {
        let dir = TempDir::new().expect("tempdir");
        let sub = dir.path().join("themes");
        let catalog = Catalog::build(Vec::new());
        let Ok(Plan::Create { draft, .. }) = plan(&ThemeChoice::Light, &catalog, &builtin("light"))
        else {
            panic!("expected Create");
        };
        let first = write(&sub, &draft).expect("first");
        let second = write(&sub, &draft).expect("second");
        assert_eq!(first, sub.join("custom-light.json"));
        assert_eq!(second, sub.join("custom-light-2.json"));
        assert_eq!(
            std::fs::read_to_string(first).expect("read"),
            draft.contents
        );
    }
}
