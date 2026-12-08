//! Appearance: columns, themes, zoom, settings file and the About dialog.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::list::{List, ListState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IndexPath, Theme, ThemeRegistry, WindowExt as _, v_flex,
};
use gpui_kit::*;

use super::Commander;
use super::keys::{
    About, ClearColumnFilter, ClearColumnFilters, FilterColumn, OpenConfig, RemoveColumn,
    SelectColumns, SelectTheme, ToggleCustomTitlebar, ZoomIn, ZoomOut, ZoomReset,
};
use super::location::ListingCommit;
use crate::columns::ColumnId;
use crate::editor::Document;
use crate::grid::ViewMode;
use crate::settings::reload::{Change, Reload};
use crate::settings::{self, Settings};
use crate::theme_picker::{self, ThemePickerDelegate};
use crate::themes::{self, ThemeChoice, ThemePicker};
use crate::zoom;

/// Zooms the UI by changing the theme's font sizes; returns the new size.
pub fn set_font_size(cx: &mut App, f: impl FnOnce(f32) -> f32) -> f32 {
    let size = f(f32::from(cx.theme().font_size));
    Theme::update(cx, |theme| {
        theme.font_size = px(size);
        theme.mono_font_size = px(zoom::mono(size));
    });
    size
}

impl Commander {
    /// Saves the requested title bar mode for the next application start.
    pub fn toggle_custom_titlebar(
        &mut self,
        _: &ToggleCustomTitlebar,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.custom_titlebar_saving || cfg!(target_os = "macos") {
            return;
        }
        let enabled = !self.custom_titlebar;
        self.custom_titlebar_saving = true;
        cx.notify();
        self._custom_titlebar_save_task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { settings::persistence::save_custom_titlebar(enabled) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.custom_titlebar_saving = false;
                match result {
                    Ok(_) => {
                        this.custom_titlebar = enabled;
                        this.status = format!(
                            "Custom title bar {} saved; restart Fyle to apply",
                            if enabled { "enabled" } else { "disabled" }
                        )
                        .into();
                    }
                    Err(error) => this.status = error.into(),
                }
                cx.notify();
            });
        });
    }

    /// Edit columns…: the column catalog, grouped, as checkboxes. Changes apply
    /// to both panels at once and are saved to the settings file.
    pub fn select_columns(
        &mut self,
        _: &SelectColumns,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, cx| {
            let Some(commander) = this.upgrade() else {
                return dialog;
            };
            let shown = commander.read(cx).views[0].read(cx).columns(cx);
            let muted = cx.theme().muted_foreground;
            let selected = shown.clone();
            let catalog = commander.read(cx).columns.clone();
            let groups = catalog
                .dialog_groups(&selected)
                .into_iter()
                .map(|(group, columns)| {
                    v_flex()
                        .gap_1()
                        .child(div().text_xs().text_color(muted).child(group))
                        .children(columns.into_iter().map(|column| {
                            let this = this.clone();
                            let column_id = column.id.clone();
                            let selected_id = column_id.clone();
                            let id = SharedString::from(format!("column-{}", column.id.as_str()));
                            Checkbox::new(id)
                                .label(column.label)
                                .checked(shown.contains(&column_id))
                                .disabled(
                                    column_id.builtin() == Some(crate::columns::ColumnKind::Name),
                                )
                                .on_click(move |checked, _, cx| {
                                    let selected_id = selected_id.clone();
                                    let _ = this.update(cx, |this, cx| {
                                        this.toggle_column(selected_id, *checked, cx);
                                    });
                                })
                        }))
                });
            dialog.title("Columns").w(px(360.)).child(
                div()
                    .id("columns")
                    .max_h(px(480.))
                    .overflow_y_scroll()
                    .child(v_flex().gap_3().children(groups)),
            )
        });
    }

    /// Removes a captured header column using the shared selection policy.
    pub fn remove_column(&mut self, action: &RemoveColumn, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = &action.column
            && let Ok(column) = ColumnId::new(id.clone())
            && column.builtin() != Some(crate::columns::ColumnKind::Name)
        {
            self.toggle_column(column, false, cx);
        }
    }

    /// Opens a filter editor in the panel that owns the captured header.
    pub fn filter_column(
        &mut self,
        action: &FilterColumn,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(raw) = &action.column else {
            return;
        };
        let Ok(column) = ColumnId::new(raw.clone()) else {
            return;
        };
        if let Some(view) = self.views.get(action.panel) {
            view.update(cx, |view, cx| view.open_column_filter(column, window, cx));
        }
    }

    /// Clears one filter in the panel that owns the captured header.
    pub fn clear_column_filter(
        &mut self,
        action: &ClearColumnFilter,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(raw) = &action.column else {
            return;
        };
        let Ok(column) = ColumnId::new(raw.clone()) else {
            return;
        };
        if let Some(folder) = self.folders.get(action.panel) {
            folder.update(cx, |folder, cx| {
                folder.clear_column_filter(&column);
                cx.notify();
            });
        }
    }

    /// Clears all column-value rules from the active panel.
    pub fn clear_column_filters(
        &mut self,
        _: &ClearColumnFilters,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(folder) = self.folders.get(self.active) {
            folder.update(cx, |folder, cx| {
                folder.clear_column_filters();
                cx.notify();
            });
        }
    }

    pub fn toggle_column(&mut self, column: ColumnId, show: bool, cx: &mut Context<Self>) {
        let current = self.views[0].read(cx).columns(cx);
        let columns = crate::columns::toggle(&current, &column, show);
        for view in &self.views {
            view.update(cx, |view, cx| view.set_columns(columns.clone(), cx));
        }
        let previous = std::mem::replace(&mut self._columns_save_task, Task::ready(()));
        self._columns_save_task = cx.spawn(async move |this, cx| {
            previous.await;
            let result = cx
                .background_executor()
                .spawn(async move { settings::persistence::save_columns(&columns) })
                .await;
            if let Err(error) = result {
                let _ = this.update(cx, |this, cx| {
                    this.status = error.into();
                    cx.notify();
                });
            }
        });
        cx.notify();
    }

    pub fn select_theme(&mut self, _: &SelectTheme, window: &mut Window, cx: &mut Context<Self>) {
        let registry = ThemeRegistry::global(cx);
        let defaults = [
            registry.default_light_theme().name.clone(),
            registry.default_dark_theme().name.clone(),
        ];
        let names = registry
            .themes()
            .keys()
            .filter(|name| !defaults.contains(name)) // offered as "Light"/"Dark"
            .map(|name| name.to_string())
            .collect::<Vec<_>>();
        let picker = ThemePicker::new(names, &self.theme);

        let confirmed = Rc::new(Cell::new(false));
        let this = cx.entity().downgrade();
        let delegate =
            ThemePickerDelegate::new(picker, confirmed.clone(), move |name, window, cx| {
                let _ = this.update(cx, |this, cx| this.theme_chosen(name, cx));
                window.close_dialog(cx);
            });
        let original_ix = delegate.original_index();
        let list = cx.new(|cx| ListState::new(delegate, window, cx).searchable(true));
        list.update(cx, |list, cx| {
            if let Some(ix) = original_ix {
                list.set_selected_index(Some(IndexPath::new(ix)), window, cx);
                list.scroll_to_selected_item(window, cx);
            }
        });

        let original = self.theme.clone();
        let dialog_list = list.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            let (original, confirmed) = (original.clone(), confirmed.clone());
            dialog
                .title("Theme")
                .w(px(420.))
                .child(
                    div()
                        .h(px(380.))
                        .child(List::new(&dialog_list).search_placeholder("Filter themes…")),
                )
                .on_close(move |_, window, cx| {
                    if !confirmed.get() {
                        theme_picker::revert(&original, window, cx);
                    }
                })
        });
        list.update(cx, |list, cx| list.focus(window, cx));
    }

    pub fn theme_chosen(&mut self, name: String, cx: &mut Context<Self>) {
        self.status = match settings::persistence::save_theme(&name) {
            Ok(path) => format!("Theme: {name} (saved to {})", path.display()).into(),
            Err(e) => format!("Theme: {name} (not saved: {e})").into(),
        };
        self.theme = name;
        cx.notify();
    }

    pub fn zoom_in(&mut self, _: &ZoomIn, _: &mut Window, cx: &mut Context<Self>) {
        self.zoom(cx, |size| zoom::step(size, 1));
    }

    pub fn zoom_out(&mut self, _: &ZoomOut, _: &mut Window, cx: &mut Context<Self>) {
        self.zoom(cx, |size| zoom::step(size, -1));
    }

    pub fn zoom_reset(&mut self, _: &ZoomReset, _: &mut Window, cx: &mut Context<Self>) {
        self.zoom(cx, |_| zoom::DEFAULT);
    }

    /// Changes the font size and saves it to `config.toml` once zooming
    /// pauses, so a burst of Ctrl-wheel steps writes the file once.
    pub fn zoom(&mut self, cx: &mut Context<Self>, f: impl FnOnce(f32) -> f32) {
        let size = set_font_size(cx, f);
        self._zoom_save = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            if let Err(e) = settings::persistence::save_font_size(size) {
                let _ = this.update(cx, |this, cx| {
                    this.status = e.into();
                    cx.notify();
                });
            }
        });
    }

    /// Help › Configuration: edits `config.toml`, created from the example
    /// first if missing.
    pub fn open_config(&mut self, _: &OpenConfig, window: &mut Window, cx: &mut Context<Self>) {
        match settings::persistence::ensure_file() {
            Ok(path) => {
                self.open_in_editor(path.clone(), Document::open(&path), window, cx);
                if self.editor_command.is_empty() {
                    self.status =
                        format!("Editing {}; settings apply when saved", path.display()).into();
                }
            }
            Err(e) => self.status = e.into(),
        }
        cx.notify();
    }

    /// Re-reads `config.toml` after the built-in editor saved it and applies
    /// the keys that changed. An invalid file changes nothing.
    pub fn reload_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self._settings_reload_task = cx.spawn_in(window, async move |this, cx| {
            let loaded = cx
                .background_spawn(async move {
                    let path = settings::persistence::path()?;
                    Some(settings::persistence::load_from(&path))
                })
                .await;
            let Some((settings, error)) = loaded else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                match error {
                    Some(error) => this.status = format!("Settings not applied: {error}").into(),
                    None => this.apply_settings(settings, window, cx),
                }
                cx.notify();
            });
        });
    }

    fn apply_settings(&mut self, new: Settings, window: &mut Window, cx: &mut Context<Self>) {
        let reload = Reload::between(&self.applied_settings, &new);
        let mut errors = Vec::new();
        let mut relist = false;
        for change in &reload.changes {
            match change {
                Change::Theme => {
                    // Applying a theme config may reset the zoomed font size.
                    let size = f32::from(cx.theme().font_size);
                    match themes::apply(&ThemeChoice::parse(&new.theme), window, cx) {
                        Ok(()) => self.theme = new.theme.clone(),
                        Err(error) => errors.push(error),
                    }
                    set_font_size(cx, |_| size);
                }
                Change::FontSize => {
                    set_font_size(cx, |_| zoom::clamp(new.font_size));
                }
                Change::ShowHidden => {
                    self.show_hidden = new.show_hidden;
                    for folder in &self.folders {
                        folder.update(cx, |folder, _| folder.set_show_hidden(new.show_hidden));
                    }
                    relist = true;
                }
                Change::Bookmarks => self.bookmarks = new.bookmarks.clone(),
                Change::Openers => {
                    self.openers = new.openers.clone();
                    self.push_preview_open(cx);
                }
                Change::Keymap => {
                    errors.extend(super::keys::replace_user_keys(&new.keymap, cx));
                    self.shortcut_entries = new.keymap.clone();
                }
                Change::Editor => self.editor_command = new.editor.command.clone(),
                Change::Terminal => self.terminal_command = new.terminal.command.clone(),
                Change::Columns => {
                    let columns = crate::columns::normalize(&new.panels.columns);
                    for view in &self.views {
                        view.update(cx, |view, cx| view.set_columns(columns.clone(), cx));
                    }
                }
                Change::Sort => {
                    for folder in &self.folders {
                        folder.update(cx, |folder, cx| {
                            folder.set_sort(new.panels.sort());
                            cx.notify();
                        });
                    }
                }
                Change::Tree => {
                    for ix in 0..2 {
                        // Tree mode belongs to local folders in the list.
                        let list = self.views[ix].read(cx).view_mode() == ViewMode::List;
                        self.folders[ix].update(cx, |folder, _| {
                            if list && !folder.is_remote() {
                                folder.set_tree(new.panels.tree);
                            }
                        });
                    }
                    relist = true;
                }
                Change::View(ix) => {
                    let mode = new.panels.view(*ix);
                    if mode == ViewMode::Icons {
                        self.folders[*ix].update(cx, |folder, _| folder.set_tree(false));
                        relist = true;
                    }
                    self.views[*ix].update(cx, |view, cx| view.set_view_mode(mode, cx));
                }
                Change::IconSize => {
                    for view in &self.views {
                        view.update(cx, |view, cx| view.set_icon_size(new.panels.icon_size, cx));
                    }
                }
                Change::Layout => {
                    self.workspace.set_mode(new.workspace.layout);
                    let perspective = self.workspace.perspective();
                    self.inspector.update(cx, |inspector, cx| {
                        inspector.set_perspective(perspective, cx)
                    });
                    self.inspector_target_dirty = true;
                }
            }
        }
        if relist {
            for ix in 0..2 {
                let target = self.folders[ix].read(cx).target();
                self.load_panel_listing(ix, target, ListingCommit::Options, false, window, cx);
            }
        }
        self.status = if errors.is_empty() {
            reload.summary().into()
        } else {
            format!("{}; {}", reload.summary(), errors.join("; ")).into()
        };
        self.applied_settings = new;
        self.menu_state = None;
        cx.notify();
    }

    /// Help › About.
    pub fn about(&mut self, _: &About, window: &mut Window, cx: &mut Context<Self>) {
        window.open_alert_dialog(cx, |dialog, _, cx| {
            let muted = cx.theme().muted_foreground;
            dialog.title(format!("Fyle {}", env!("CARGO_PKG_VERSION"))).description(
                v_flex()
                    .gap_2()
                    .child("A two-panel file manager in the spirit of Krusader and Midnight Commander.")
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("Built with GPUI Kit. Licensed under the GPL, version 3 or later."),
                    ),
            )
        });
    }
}
