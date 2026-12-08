//! Editing theme files from the View menu and applying them when saved.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::{ActiveTheme as _, ThemeRegistry};
use gpui_kit::*;

use super::Commander;
use super::appearance::set_font_size;
use super::keys::EditTheme;
use crate::editor::Document;
use crate::themes::catalog::{Catalog, ReloadEffect};
use crate::themes::customize::{self, Plan};
use crate::themes::{self, ThemeChoice};

impl Commander {
    /// Opens the active theme's user file in the built-in editor, copying the
    /// theme to the themes folder first when it has no user file yet.
    pub fn edit_theme(&mut self, _: &EditTheme, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = themes::user_themes_dir() else {
            self.status = "Themes: no configuration directory is available".into();
            cx.notify();
            return;
        };
        let choice = ThemeChoice::parse(&self.theme);
        let registry = ThemeRegistry::global(cx);
        let builtin = if cx.theme().mode.is_dark() {
            registry.default_dark_theme()
        } else {
            registry.default_light_theme()
        };
        let planned = customize::plan(&choice, &themes::catalog(cx), builtin);
        match planned {
            Err(error) => {
                self.status = error.into();
                cx.notify();
            }
            Ok(Plan::Open(path)) => {
                self.open_in_editor(path.clone(), Document::open(&path), window, cx);
            }
            Ok(Plan::Create { draft, select }) => {
                self._theme_edit_task = cx.spawn_in(window, async move |this, cx| {
                    let created = cx
                        .background_spawn(async move {
                            let path = customize::write(&dir, &draft)
                                .map_err(|e| format!("{}: {e}", dir.display()))?;
                            Ok::<_, String>((path, draft.name, Catalog::load(Some(&dir))))
                        })
                        .await;
                    let _ = this.update_in(cx, |this, window, cx| match created {
                        Err(error) => {
                            this.status = error.into();
                            cx.notify();
                        }
                        Ok((path, name, catalog)) => {
                            themes::install(catalog, cx);
                            if select {
                                this.theme_chosen(name.clone(), cx);
                                if let Err(error) = this.apply_keeping_font_size(&name, window, cx)
                                {
                                    this.status = error.into();
                                }
                            }
                            this.open_in_editor(path.clone(), Document::open(&path), window, cx);
                        }
                    });
                });
            }
        }
    }

    /// Re-reads the theme files after one was saved, installs the new catalog
    /// and re-applies the active theme if its definition changed.
    pub fn reload_themes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir): Option<PathBuf> = themes::user_themes_dir() else {
            return;
        };
        self._theme_reload_task = cx.spawn_in(window, async move |this, cx| {
            let new = cx
                .background_spawn(async move { Catalog::load(Some(&dir)) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                let mut new = new;
                let old: Arc<Catalog> = themes::catalog(cx);
                let changed = matches!(ThemeChoice::parse(&this.theme), ThemeChoice::Named(_))
                    && old.reload_effect(&mut new, &this.theme) == ReloadEffect::Reapply;
                let errors = new.errors().join("; ");
                themes::install(new, cx);
                let mut status = Vec::new();
                if changed {
                    let name = this.theme.clone();
                    match this.apply_keeping_font_size(&name, window, cx) {
                        Ok(()) => status.push(format!("Theme {name} reloaded")),
                        Err(error) => status.push(error),
                    }
                }
                if !errors.is_empty() {
                    status.push(errors);
                }
                if !status.is_empty() {
                    this.status = status.join("; ").into();
                }
                cx.notify();
            });
        });
    }

    /// Applies the named theme; applying may reset the zoomed font size.
    fn apply_keeping_font_size(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let size = f32::from(cx.theme().font_size);
        let result = themes::apply(&ThemeChoice::parse(name), window, cx);
        set_font_size(cx, |_| size);
        result
    }
}
