//! The named themes fyle offers: bundled theme files and the user's own.
//!
//! fyle keeps this catalog itself instead of relying on gpui-component's
//! `ThemeRegistry`, which only adds themes and cannot replace one after a
//! theme file was edited.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

use gpui_kit::component::{ThemeConfig, ThemeSet};
use serde_json::Value;

use super::BUNDLED;

/// Where a theme is defined.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A theme file compiled into fyle (its file name).
    Bundled(&'static str),
    /// A file in the user themes folder.
    User(PathBuf),
}

/// One named theme.
#[derive(Debug, Clone)]
pub struct Entry {
    pub config: ThemeConfig,
    /// The theme's object as written in its file: copied when the theme is
    /// customized, and compared to tell whether a reload changed the theme.
    pub json: Value,
    pub source: Source,
}

impl Entry {
    /// Whether `other` defines the same theme from the same place.
    pub fn same_as(&self, other: &Entry) -> bool {
        self.source == other.source && self.json == other.json
    }
}

/// Bundled and user themes by name. User themes are loaded first, so a user
/// theme replaces a bundled one of the same name; among user files, the first
/// in file name order wins.
#[derive(Debug, Clone, Default)]
pub struct Catalog {
    /// Keyed by lower-case name.
    entries: HashMap<String, Entry>,
    errors: Vec<String>,
    /// User files that could not be read or parsed.
    failed: Vec<PathBuf>,
}

/// What a reload means for the active theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReloadEffect {
    /// The active theme is the same as before.
    Unchanged,
    /// The active theme's definition changed: apply it again.
    Reapply,
    /// The active theme's user file is broken: keep what is applied.
    KeepBroken,
}

impl Catalog {
    /// Reads every `*.json` file in `user_dir` (if any) and the bundled themes.
    /// Blocks on the file system.
    pub fn load(user_dir: Option<&Path>) -> Catalog {
        let mut files = Vec::new();
        let mut errors = Vec::new();
        if let Some(dir) = user_dir {
            match theme_files(dir) {
                Ok(paths) => {
                    for path in paths {
                        let text = std::fs::read_to_string(&path).map_err(|e| e.to_string());
                        files.push((path, text));
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => errors.push(format!("{}: {e}", dir.display())),
            }
        }
        let mut catalog = Catalog::build(files);
        errors.append(&mut catalog.errors);
        catalog.errors = errors;
        catalog
    }

    /// Builds the catalog from user theme files (path and contents, or why
    /// they could not be read) and the bundled themes.
    pub fn build(user_files: Vec<(PathBuf, Result<String, String>)>) -> Catalog {
        let mut catalog = Catalog::default();
        for (path, text) in user_files {
            match text.and_then(|text| parse(&text)) {
                Ok(themes) => catalog.add(themes, Source::User(path)),
                Err(e) => {
                    catalog.errors.push(format!("{}: {e}", path.display()));
                    catalog.failed.push(path);
                }
            }
        }
        for (file, text) in BUNDLED {
            match parse(text) {
                Ok(themes) => catalog.add(themes, Source::Bundled(file)),
                Err(e) => catalog.errors.push(format!("bundled theme {file}: {e}")),
            }
        }
        catalog
    }

    fn add(&mut self, themes: Vec<(ThemeConfig, Value)>, source: Source) {
        for (config, json) in themes {
            let key = config.name.to_lowercase();
            self.entries.entry(key).or_insert_with(|| Entry {
                config,
                json,
                source: source.clone(),
            });
        }
    }

    /// The theme named `name`, case-insensitively.
    pub fn get(&self, name: &str) -> Option<&Entry> {
        self.entries.get(&name.to_lowercase())
    }

    /// All theme names, in no particular order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries
            .values()
            .map(|entry| entry.config.name.as_ref())
    }

    /// Decides what reloading (`self` is the old catalog, `new` the freshly
    /// loaded one) means for the theme named `active`. When the active theme's
    /// user file became invalid, its old entry is carried over into `new` so
    /// it stays listed and the bundled theme underneath is not applied.
    pub fn reload_effect(&self, new: &mut Catalog, active: &str) -> ReloadEffect {
        let Some(old) = self.get(active) else {
            return if new.get(active).is_some() {
                ReloadEffect::Reapply
            } else {
                ReloadEffect::Unchanged
            };
        };
        if let Source::User(path) = &old.source
            && new.failed.contains(path)
        {
            new.entries.insert(active.to_lowercase(), old.clone());
            return ReloadEffect::KeepBroken;
        }
        match new.get(active) {
            Some(entry) if old.same_as(entry) => ReloadEffect::Unchanged,
            Some(_) => ReloadEffect::Reapply,
            None => ReloadEffect::Unchanged,
        }
    }

    /// Files that could not be read or parsed, as `"<path>: <error>"`.
    pub fn errors(&self) -> &[String] {
        &self.errors
    }
}

/// The `*.json` files of `dir`, sorted.
fn theme_files(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for item in std::fs::read_dir(dir)? {
        let path = item?.path();
        if is_theme_file_name(&path) && path.is_file() {
            paths.push(path);
        }
    }
    paths.sort();
    Ok(paths)
}

/// Whether `path` has a theme file's `.json` extension.
pub fn is_theme_file_name(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "json")
}

/// Parses a gpui-component theme file into each theme's config and JSON
/// object. Errors carry serde's line and column.
pub fn parse(text: &str) -> Result<Vec<(ThemeConfig, Value)>, String> {
    let set: ThemeSet = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let value: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let objects = value
        .get("themes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if set.themes.is_empty() {
        return Err("no themes in the \"themes\" list".into());
    }
    if let Some(ix) = set.themes.iter().position(|t| t.name.trim().is_empty()) {
        return Err(format!("theme {} has no name", ix + 1));
    }
    Ok(set.themes.into_iter().zip(objects).collect())
}

#[cfg(test)]
mod tests {
    use super::{Catalog, ReloadEffect, Source, parse};
    use std::path::PathBuf;
    use tempfile::TempDir;

    fn theme_file(names: &[&str], background: &str) -> String {
        let themes: Vec<_> = names
            .iter()
            .map(|name| {
                serde_json::json!({
                    "name": name,
                    "mode": "dark",
                    "colors": { "background": background }
                })
            })
            .collect();
        serde_json::json!({ "name": "Set", "themes": themes }).to_string()
    }

    #[test]
    fn bundled_themes_load_without_errors() {
        let catalog = Catalog::build(Vec::new());
        assert!(catalog.errors().is_empty(), "{:?}", catalog.errors());
        let night = catalog.get("TOKYO NIGHT").expect("bundled");
        assert_eq!(night.source, Source::Bundled("tokyonight.json"));
        assert_eq!(night.json["name"], "Tokyo Night");
    }

    #[test]
    fn user_files_replace_bundled_themes_and_report_errors() {
        let a = PathBuf::from("/t/a.json");
        let b = PathBuf::from("/t/b.json");
        let catalog = Catalog::build(vec![
            (
                a.clone(),
                Ok(theme_file(&["Tokyo Night", "Mine"], "#111111")),
            ),
            (b.clone(), Ok(theme_file(&["mine"], "#222222"))),
            (PathBuf::from("/t/c.json"), Ok("{".into())),
            (PathBuf::from("/t/d.json"), Err("denied".into())),
        ]);
        let night = catalog.get("tokyo night").expect("user");
        assert_eq!(night.source, Source::User(a.clone()));
        assert_eq!(night.json["colors"]["background"], "#111111");
        assert_eq!(catalog.get("MINE").expect("mine").source, Source::User(a));
        assert_eq!(catalog.errors().len(), 2);
        assert!(catalog.errors()[0].starts_with("/t/c.json: "));
        assert_eq!(catalog.errors()[1], "/t/d.json: denied");
        assert_eq!(
            catalog
                .names()
                .filter(|n| n.eq_ignore_ascii_case("mine"))
                .count(),
            1
        );
    }

    #[test]
    fn same_as_compares_contents_and_source() {
        let path = PathBuf::from("/t/a.json");
        let one = Catalog::build(vec![(path.clone(), Ok(theme_file(&["X"], "#111111")))]);
        let same = Catalog::build(vec![(path.clone(), Ok(theme_file(&["X"], "#111111")))]);
        let other = Catalog::build(vec![(path, Ok(theme_file(&["X"], "#222222")))]);
        let x = one.get("x").expect("x");
        assert!(x.same_as(same.get("x").expect("x")));
        assert!(!x.same_as(other.get("x").expect("x")));
    }

    #[test]
    fn broken_user_override_keeps_the_active_theme() {
        let path = PathBuf::from("/t/tn.json");
        let old = Catalog::build(vec![(
            path.clone(),
            Ok(theme_file(&["Tokyo Night"], "#111111")),
        )]);
        let mut broken = Catalog::build(vec![(path.clone(), Ok("{".into()))]);
        assert_eq!(
            old.reload_effect(&mut broken, "Tokyo Night"),
            ReloadEffect::KeepBroken
        );
        let kept = broken.get("tokyo night").expect("carried over");
        assert_eq!(kept.source, Source::User(path.clone()));
        assert_eq!(kept.json["colors"]["background"], "#111111");

        let mut fixed = Catalog::build(vec![(
            path.clone(),
            Ok(theme_file(&["Tokyo Night"], "#222222")),
        )]);
        assert_eq!(
            broken.reload_effect(&mut fixed, "Tokyo Night"),
            ReloadEffect::Reapply
        );
        let mut same = Catalog::build(vec![(path, Ok(theme_file(&["Tokyo Night"], "#222222")))]);
        assert_eq!(
            fixed.reload_effect(&mut same, "Tokyo Night"),
            ReloadEffect::Unchanged
        );
        let mut gone = Catalog::build(Vec::new());
        assert_eq!(
            same.reload_effect(&mut gone, "Tokyo Night"),
            ReloadEffect::Reapply
        );
    }

    #[test]
    fn parse_rejects_empty_and_unnamed_themes() {
        assert!(parse(r#"{"themes": []}"#).is_err());
        assert!(parse(r#"{"themes": [{"mode": "dark"}]}"#).is_err());
        let err = parse("{\n  \"themes\": [\n").expect_err("truncated");
        assert!(err.contains("line"), "{err}");
    }

    #[test]
    fn load_reads_only_json_files_and_tolerates_missing_folder() {
        let dir = TempDir::new().expect("tempdir");
        std::fs::write(dir.path().join("x.json"), theme_file(&["X"], "#111111")).expect("write");
        std::fs::write(dir.path().join("notes.txt"), "not a theme").expect("write");
        let catalog = Catalog::load(Some(dir.path()));
        assert!(catalog.errors().is_empty(), "{:?}", catalog.errors());
        assert!(catalog.get("x").is_some());

        let catalog = Catalog::load(Some(&dir.path().join("missing")));
        assert!(catalog.errors().is_empty());
        assert!(catalog.get("tokyo night").is_some());
    }
}
