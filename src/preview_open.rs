//! Model of the Preview header's "Open in <app>" split button: where it
//! shows, which Shift-Enter choice its main part runs, and why it is disabled.

use std::path::Path;

use crate::apps::Choice;
use crate::location::Location;

/// The local path the button acts on, from the Preview target's identity.
/// Archive entries and remote locations (even when a downloaded copy is
/// shown) give `None`, like Shift-Enter refusing them.
pub fn local_target(identity: Option<&Location>) -> Option<&Path> {
    identity?.as_local_path()
}

/// What the main (left) part of the split button shows and does.
#[derive(Debug, Clone, PartialEq)]
pub struct MainAction {
    /// Button text, e.g. "Open in Okular".
    pub label: String,
    /// Full text for the tooltip.
    pub tooltip: String,
    /// The choice it runs; `None` disables the button.
    pub choice: Option<Choice>,
}

impl MainAction {
    /// Shown while the applications or the file's head are still being read.
    pub fn pending() -> Self {
        Self {
            label: "Open".into(),
            tooltip: "Looking up applications…".into(),
            choice: None,
        }
    }

    /// Whether the main part can be clicked.
    pub fn enabled(&self) -> bool {
        self.choice.is_some()
    }
}

/// Picks the first Shift-Enter choice: a configured opener if any, else the
/// system default application (or the system opener when none is known).
/// With no launchable default the main part is disabled and says why.
pub fn main_action(choices: &[Choice]) -> MainAction {
    let default = choices.iter().find(|choice| match choice {
        Choice::Opener { .. } | Choice::SystemDefault => true,
        Choice::App(app) => app.is_default,
        Choice::BuiltInEditor => false,
    });
    match default {
        None => MainAction {
            label: "Open".into(),
            tooltip: "No default application".into(),
            choice: None,
        },
        Some(choice) => {
            let name = match choice {
                Choice::Opener { opener, .. } => Some(opener.label.clone()),
                Choice::App(app) => Some(app.name.clone()),
                Choice::SystemDefault | Choice::BuiltInEditor => None,
            };
            let (label, tooltip) = match &name {
                Some(name) => (format!("Open in {name}"), format!("Open in {name}")),
                None => (
                    "Open".to_string(),
                    "Open with the system default application".to_string(),
                ),
            };
            match choice.unavailable() {
                Some(reason) => MainAction {
                    label,
                    tooltip: format!("No default application: {reason}"),
                    choice: None,
                },
                None => MainAction {
                    label,
                    tooltip,
                    choice: Some(choice.clone()),
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{local_target, main_action};
    use crate::apps::{Application, Choice};
    use crate::location::{ArchiveMember, LocalPath, Location, RemoteLocation};
    use crate::openers::Opener;

    fn app(name: &str, is_default: bool, unavailable: Option<&str>) -> Application {
        Application {
            id: format!("{name}.desktop"),
            name: name.into(),
            exec: name.into(),
            terminal: false,
            is_default,
            unavailable: unavailable.map(str::to_string),
        }
    }

    fn opener(label: &str) -> Choice {
        Choice::Opener {
            opener: Opener {
                label: label.into(),
                command: vec![label.into(), "{path}".into()],
                exts: vec![],
                kinds: vec![],
                names: vec![],
            },
            is_default: false,
        }
    }

    #[test]
    fn opener_wins_over_system_default() {
        let choices = vec![opener("Viewer"), Choice::App(app("Okular", true, None))];
        let main = main_action(&choices);
        assert_eq!(main.label, "Open in Viewer");
        assert_eq!(main.choice, Some(choices[0].clone()));
    }

    #[test]
    fn default_application_is_used_without_opener() {
        let choices = vec![
            Choice::App(app("Okular", true, None)),
            Choice::App(app("Evince", false, None)),
            Choice::BuiltInEditor,
        ];
        let main = main_action(&choices);
        assert_eq!(main.label, "Open in Okular");
        assert_eq!(main.tooltip, "Open in Okular");
        assert!(main.enabled());
    }

    #[test]
    fn system_default_choice_is_launchable() {
        let main = main_action(&[Choice::SystemDefault, Choice::BuiltInEditor]);
        assert_eq!(main.choice, Some(Choice::SystemDefault));
    }

    #[test]
    fn no_default_disables_with_reason() {
        let main = main_action(&[Choice::App(app("Evince", false, None))]);
        assert!(!main.enabled());
        assert_eq!(main.tooltip, "No default application");
        let main = main_action(&[Choice::BuiltInEditor]);
        assert!(!main.enabled());
        assert!(!main_action(&[]).enabled());
    }

    #[test]
    fn missing_default_program_is_disabled() {
        let main = main_action(&[Choice::App(app("Okular", true, Some("okular not found")))]);
        assert!(!main.enabled());
        assert_eq!(main.label, "Open in Okular");
        assert!(main.tooltip.contains("okular not found"));
    }

    #[test]
    fn only_local_identities_have_a_target() {
        let local = Location::Local(LocalPath::new(PathBuf::from("/tmp/a.txt")).unwrap());
        assert_eq!(local_target(Some(&local)), Some(Path::new("/tmp/a.txt")));
        assert_eq!(local_target(None), None);
        let archive = Location::Archive {
            source: Box::new(local),
            member: ArchiveMember::new("x/y").unwrap(),
        };
        assert_eq!(local_target(Some(&archive)), None);
        let remote = RemoteLocation::root("gdrive").unwrap();
        assert_eq!(local_target(Some(&Location::Remote(remote))), None);
    }
}
