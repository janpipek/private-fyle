//! What changed between the settings in effect and a newly saved file.
//!
//! Only changed keys are applied, so a save does not reset state the user
//! changed at runtime without saving (sort order, tree mode, hidden files).

use super::Settings;

/// A live-applicable part of the settings that differs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Theme,
    FontSize,
    ShowHidden,
    Bookmarks,
    Openers,
    Keymap,
    Editor,
    Terminal,
    Columns,
    Sort,
    Tree,
    /// The view mode of panel 0 (left) or 1 (right).
    View(usize),
    IconSize,
    Layout,
}

/// The changes to apply now and the changed keys that only apply at the
/// next start.
#[derive(Debug, Default, PartialEq)]
pub struct Reload {
    pub changes: Vec<Change>,
    pub next_start: Vec<&'static str>,
}

impl Reload {
    /// Compares the settings in effect (`old`) with the saved ones (`new`).
    pub fn between(old: &Settings, new: &Settings) -> Self {
        let mut reload = Self::default();
        let mut live = |changed: bool, change| {
            if changed {
                reload.changes.push(change);
            }
        };
        live(old.theme != new.theme, Change::Theme);
        live(old.font_size != new.font_size, Change::FontSize);
        live(old.show_hidden != new.show_hidden, Change::ShowHidden);
        live(old.bookmarks != new.bookmarks, Change::Bookmarks);
        live(old.openers != new.openers, Change::Openers);
        live(old.keymap != new.keymap, Change::Keymap);
        live(old.editor != new.editor, Change::Editor);
        live(old.terminal != new.terminal, Change::Terminal);
        let (old_panels, new_panels) = (&old.panels, &new.panels);
        live(old_panels.columns != new_panels.columns, Change::Columns);
        live(old_panels.sort() != new_panels.sort(), Change::Sort);
        live(old_panels.tree != new_panels.tree, Change::Tree);
        live(
            old_panels.left_view != new_panels.left_view,
            Change::View(0),
        );
        live(
            old_panels.right_view != new_panels.right_view,
            Change::View(1),
        );
        live(
            old_panels.icon_size != new_panels.icon_size,
            Change::IconSize,
        );
        live(old.workspace != new.workspace, Change::Layout);
        let next_start = [
            (old_panels.left != new_panels.left, "panels.left"),
            (old_panels.right != new_panels.right, "panels.right"),
            (old.window.width != new.window.width, "window.width"),
            (old.window.height != new.window.height, "window.height"),
            (
                old.window.custom_titlebar != new.window.custom_titlebar,
                "window.custom_titlebar",
            ),
            (old.extensions != new.extensions, "extensions.enabled"),
        ];
        reload.next_start = next_start
            .into_iter()
            .filter_map(|(changed, key)| changed.then_some(key))
            .collect();
        reload
    }

    /// The status line after applying.
    pub fn summary(&self) -> String {
        match (self.changes.is_empty(), self.next_start.is_empty()) {
            (true, true) => "Settings saved; nothing changed".into(),
            (false, true) => "Settings applied".into(),
            (nothing_applied, false) => format!(
                "{}; {} {} at the next start",
                if nothing_applied {
                    "Settings saved"
                } else {
                    "Settings applied"
                },
                self.next_start.join(", "),
                if self.next_start.len() == 1 {
                    "applies"
                } else {
                    "apply"
                },
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Change, Reload};
    use crate::settings::Settings;

    fn parse(text: &str) -> Settings {
        Settings::parse(text).expect("valid settings")
    }

    #[test]
    fn unchanged_settings_change_nothing() {
        let reload = Reload::between(&Settings::default(), &parse(""));
        assert_eq!(reload, Reload::default());
        assert_eq!(reload.summary(), "Settings saved; nothing changed");
    }

    #[test]
    fn lists_only_changed_live_keys() {
        let new = parse(
            "theme = \"dark\"\nshow_hidden = true\n\
             [panels]\nsort = \"size\"\nright_view = \"icons\"\n",
        );
        let reload = Reload::between(&Settings::default(), &new);
        assert_eq!(
            reload.changes,
            [
                Change::Theme,
                Change::ShowHidden,
                Change::Sort,
                Change::View(1)
            ]
        );
        assert!(reload.next_start.is_empty());
        assert_eq!(reload.summary(), "Settings applied");
    }

    #[test]
    fn sort_direction_alone_is_a_sort_change() {
        let new = parse("[panels]\nsort_descending = true\n");
        let reload = Reload::between(&Settings::default(), &new);
        assert_eq!(reload.changes, [Change::Sort]);
    }

    #[test]
    fn startup_keys_wait_for_the_next_start() {
        let new = parse("[window]\nwidth = 900.0\n[panels]\nleft = \"/tmp\"\n");
        let reload = Reload::between(&Settings::default(), &new);
        assert!(reload.changes.is_empty());
        assert_eq!(reload.next_start, ["panels.left", "window.width"]);
        assert_eq!(
            reload.summary(),
            "Settings saved; panels.left, window.width apply at the next start"
        );
    }

    #[test]
    fn mixed_changes_mention_both() {
        let new = parse("font_size = 18.0\n[window]\ncustom_titlebar = false\n");
        let reload = Reload::between(&Settings::default(), &new);
        assert_eq!(reload.changes, [Change::FontSize]);
        assert_eq!(
            reload.summary(),
            "Settings applied; window.custom_titlebar applies at the next start"
        );
    }
}
