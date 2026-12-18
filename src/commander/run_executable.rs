//! Enter on an executable file: asks, then runs it directly or in the terminal.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{WindowExt as _, h_flex};
use gpui_kit::*;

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
        let description = format!("Run {}?", path.display());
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
                .footer(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .child(div().flex_1())
                        .child(button("cancel", "Cancel", None))
                        .child(button("terminal", "Run in Terminal", Some(true)))
                        .child(button("run", "Run", Some(false)).primary()),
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
