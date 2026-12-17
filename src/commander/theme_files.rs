//! Editing theme files from the View menu and applying them when saved.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::{ActiveTheme as _, Theme, ThemeRegistry};
use gpui_kit::*;

use super::Commander;
use super::appearance::set_font_size;
use super::keys::EditTheme;
use crate::editor::Document;
use crate::editor_view::EditorPane;
use crate::themes::catalog::{self, Catalog, ReloadEffect};
use crate::themes::customize::{self, Plan};
use crate::themes::watch::ThemeWatcher;
use crate::themes::{self, ThemeChoice, preview};

/// Pause after the last keystroke before a theme edit is previewed.
const PREVIEW_DELAY: Duration = Duration::from_millis(300);

/// How often the watcher is polled for changed theme files.
const WATCH_INTERVAL: Duration = Duration::from_millis(500);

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
                            this.watch_themes(window, cx);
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
        self.reload_theme_files(false, window, cx);
    }

    /// Starts watching the themes folder for changes made outside fyle, when
    /// it exists and is not watched yet. Changes are polled every 500 ms.
    pub fn watch_themes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.theme_watcher.is_some() {
            return;
        }
        let Some(dir) = themes::user_themes_dir().filter(|d| d.is_dir()) else {
            return;
        };
        match ThemeWatcher::new(&dir) {
            Ok(watcher) => self.theme_watcher = Some(watcher),
            Err(error) => {
                self.status = error.into();
                cx.notify();
                return;
            }
        }
        self._theme_watch_task = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(WATCH_INTERVAL).await;
                let alive = this.update_in(cx, |this, window, cx| {
                    let changed = this.theme_watcher.as_ref().is_some_and(|w| w.changed());
                    if changed {
                        this.reload_theme_files(true, window, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
    }

    /// Reloads the theme files. A `watched` reload (files changed on disk)
    /// leaves an active preview alone: it installs the catalog only.
    fn reload_theme_files(&mut self, watched: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir): Option<PathBuf> = themes::user_themes_dir() else {
            return;
        };
        let previewing = self.theme_preview.is_some() || self.theme_preview_pending;
        if watched && previewing {
            self._theme_reload_task = cx.spawn_in(window, async move |this, cx| {
                let new = cx
                    .background_spawn(async move { Catalog::load(Some(&dir)) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    let mut new = new;
                    // Carry over the last good entry of a file that broke.
                    let old: Arc<Catalog> = themes::catalog(cx);
                    let _ = old.reload_effect(&mut new, &this.theme);
                    let errors = new.errors().join("; ");
                    themes::install(new, cx);
                    if !errors.is_empty() {
                        this.status = errors.into();
                    }
                    cx.notify();
                });
            });
            return;
        }
        // A previewed (unsaved) theme is on screen: put the saved state back
        // even when the active theme's definition did not change.
        // A save that beats the debounce cancels the pending preview.
        // The flag lives on `self` so a reload that replaces this one keeps it.
        self.theme_reload_force |=
            self.theme_preview.take().is_some() || self.theme_preview_pending;
        self.theme_preview_pending = false;
        self._theme_preview_task = Task::ready(());
        self._theme_reload_task = cx.spawn_in(window, async move |this, cx| {
            let new = cx
                .background_spawn(async move { Catalog::load(Some(&dir)) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                let mut new = new;
                let force = std::mem::take(&mut this.theme_reload_force);
                let old: Arc<Catalog> = themes::catalog(cx);
                let effect = old.reload_effect(&mut new, &this.theme);
                let changed = matches!(ThemeChoice::parse(&this.theme), ThemeChoice::Named(_))
                    && effect == ReloadEffect::Reapply;
                let errors = new.errors().join("; ");
                themes::install(new, cx);
                let mut status = Vec::new();
                if changed || force {
                    let name = this.theme.clone();
                    match this.apply_keeping_font_size(&name, window, cx) {
                        Ok(()) if changed => status.push(format!("Theme {name} reloaded")),
                        Ok(()) => {}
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

    /// Previews the theme file being edited: after a pause in typing, parses
    /// the editor text off the UI thread and applies the theme it defines.
    /// A syntax error goes to the status line and the last good preview stays.
    pub fn theme_text_changed(
        &mut self,
        pane: &Entity<EditorPane>,
        path: PathBuf,
        editor_window: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        let pane = pane.clone();
        self.theme_preview_pending = true;
        self._theme_preview_task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PREVIEW_DELAY).await;
            let Ok(text) = this.update(cx, |_, cx| pane.read(cx).text(cx)) else {
                return;
            };
            let parsed = cx
                .background_spawn(async move { catalog::parse(&text) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.theme_preview_pending = false;
                let error_prefix = format!("{}: ", path.display());
                match parsed {
                    Err(error) => this.status = format!("{error_prefix}{error}").into(),
                    Ok(themes) => {
                        if this.status.starts_with(&error_prefix) {
                            this.status = "".into();
                        }
                        let (config, _) = &themes[preview::pick(&themes, &this.theme)];
                        let size = f32::from(cx.theme().font_size);
                        Theme::update(cx, |theme| theme.apply_config(&Rc::new(config.clone())));
                        set_font_size(cx, |_| size);
                        this.theme_preview = Some(editor_window);
                    }
                }
                cx.notify();
            });
        });
    }

    /// Drops the preview when its editor closes (saved or not) and puts the
    /// configured theme back.
    pub fn theme_editor_closed(
        &mut self,
        editor_window: AnyWindowHandle,
        main_window: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        self._theme_preview_task = Task::ready(());
        self.theme_preview_pending = false;
        if self.theme_preview != Some(editor_window) {
            return;
        }
        self.theme_preview = None;
        let commander = cx.entity().downgrade();
        cx.defer(move |cx| {
            let _ = main_window.update(cx, |_, window, cx| {
                let _ = commander.update(cx, |this, cx| {
                    let name = this.theme.clone();
                    if let Err(error) = this.apply_keeping_font_size(&name, window, cx) {
                        this.status = error.into();
                    }
                    cx.notify();
                });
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
