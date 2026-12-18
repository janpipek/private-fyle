//! Enter on an executable file: asks, then runs it directly or in the terminal.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{WindowExt as _, h_flex};
use gpui_kit::*;

actions!(fyle_run_executable, [RunInTerminal]);

/// The open "Run executable" dialog's target, for the global key handler.
struct Pending(Option<(WeakEntity<Commander>, PathBuf)>);

impl Global for Pending {}

/// Binds Shift-Enter in dialogs to "Run in Terminal" and installs its
/// handler; it acts only while the Run executable dialog is open.
pub fn bind(cx: &mut App) {
    cx.set_global(Pending(None));
    cx.bind_keys([KeyBinding::new(
        "shift-enter",
        RunInTerminal,
        Some("Dialog"),
    )]);
    cx.on_action(|_: &RunInTerminal, cx| {
        let Some((this, path)) = cx.global_mut::<Pending>().0.take() else {
            return;
        };
        let Some(window) = cx.active_window() else {
            return;
        };
        // The action runs inside an update of this window, which cannot be
        // entered again; do the work once that update has finished.
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                window.close_dialog(cx);
                let _ = this.update(cx, |this, cx| {
                    this.run_executable(&path, true);
                    this.focus_active(window, cx);
                    cx.notify();
                });
            });
        });
    });
}

use super::Commander;
use crate::tools;

impl Commander {
    /// Asks whether to run the executable `path`, in the background or in
    /// the configured terminal. No program can tell whether another needs a
    /// terminal, so the user chooses.
    pub fn confirm_run_executable(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity().downgrade();
        let path = path.to_path_buf();
        cx.set_global(Pending(Some((this.clone(), path.clone()))));
        let description = format!("Run {}?", path.display());
        // Enter is bound to the dialog's confirm action, which wins over the
        // focused button; these handles let it follow the focused button.
        let (cancel_focus, terminal_focus) = (cx.focus_handle(), cx.focus_handle());
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let button = |id: &'static str, label: &'static str, terminal: Option<bool>| {
                let (this, path) = (this.clone(), path.clone());
                Button::new(id).label(label).on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    if let Some(terminal) = terminal {
                        let _ = this.update(cx, |this, cx| {
                            this.run_executable(&path, terminal);
                            this.focus_active(window, cx);
                            cx.notify();
                        });
                    }
                })
            };
            dialog
                .title("Run executable")
                .description(description.clone())
                .on_close(|_, _, cx| cx.set_global(Pending(None)))
                .on_ok({
                    let (this, path) = (this.clone(), path.clone());
                    let (cancel_focus, terminal_focus) =
                        (cancel_focus.clone(), terminal_focus.clone());
                    move |_, window, cx| {
                        if cancel_focus.contains_focused(window, cx) {
                            return true;
                        }
                        let terminal = terminal_focus.contains_focused(window, cx);
                        let _ = this.update(cx, |this, cx| {
                            this.run_executable(&path, terminal);
                            this.focus_active(window, cx);
                            cx.notify();
                        });
                        true
                    }
                })
                .footer(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .child(div().flex_1())
                        .child(div().track_focus(&cancel_focus).child(button(
                            "cancel",
                            "Cancel  ⎋",
                            None,
                        )))
                        .child(div().track_focus(&terminal_focus).child(button(
                            "terminal",
                            "Run in Terminal  ⇧⏎",
                            Some(true),
                        )))
                        .child(button("run", "Run  ⏎", Some(false)).primary()),
                )
        });
    }

    /// Starts `path` detached in its folder; with `terminal`, inside the
    /// configured terminal. The status line reports the result.
    pub fn run_executable(&mut self, path: &Path, terminal: bool) {
        let dir: PathBuf = path.parent().unwrap_or(Path::new("/")).to_path_buf();
        let argv = vec![path.display().to_string()];
        let argv = if terminal {
            let env = std::env::var("TERMINAL").ok();
            let wrapped = crate::terminal::run_command(
                &self.terminal_command,
                env.as_deref(),
                &dir,
                |name| self.programs.find(name).is_some(),
                &argv,
            );
            match wrapped {
                Some(argv) => argv,
                None => {
                    self.status = "No terminal found: set [terminal] command in config.toml".into();
                    return;
                }
            }
        } else {
            argv
        };
        let Some((program, args)) = argv.split_first() else {
            return;
        };
        let started = std::process::Command::new(program)
            .args(args)
            .current_dir(&dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        self.status = match started {
            Ok(_) => format!("Started {}", tools::file_name(path)).into(),
            Err(e) => format!("{}: {e}", path.display()).into(),
        };
    }
}
