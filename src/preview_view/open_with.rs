//! The Preview header's "Open in <app>" split button: a thin view over
//! [`crate::preview_open`] data pushed in by the commander.

use std::path::PathBuf;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, h_flex};
use gpui_kit::*;

use super::PreviewPane;
use crate::apps::Choice;
use crate::commander::Commander;
use crate::preview::session::State;
use crate::preview_open::{self, MainAction};

/// Everything the split button needs to draw and act, computed off render.
pub struct OpenWithButton {
    /// The local file or folder the Preview shows.
    pub path: PathBuf,
    /// Main part: label, tooltip and the choice it runs.
    pub main: MainAction,
    /// The Shift-Enter list for the chevron; empty while still loading.
    pub choices: Vec<Choice>,
    /// Receives the chosen action.
    pub commander: WeakEntity<Commander>,
}

impl PreviewPane {
    /// Sets the button data for the shown file (`None` hides the button).
    pub fn set_open_with(&mut self, button: Option<OpenWithButton>, cx: &mut Context<Self>) {
        self.open_with = button;
        cx.notify();
    }

    /// The split button, unless there is no local target or the data is for
    /// another file than the one the Preview shows.
    pub(super) fn open_with_button(&self) -> Option<impl IntoElement + use<>> {
        let data = self.open_with.as_ref()?;
        if matches!(self.session.state(), State::Empty) {
            return None;
        }
        let shown = preview_open::local_target(self.session.identity())?;
        if shown != data.path {
            return None;
        }
        let choice = data.main.choice.clone();
        let path = data.path.clone();
        let commander = data.commander.clone();
        let tooltip = data.main.tooltip.clone();
        let main = Button::new("preview-open-main")
            .small()
            .label(data.main.label.clone())
            .tooltip(tooltip)
            .disabled(!data.main.enabled())
            .on_click({
                let path = path.clone();
                let commander = commander.clone();
                move |_, window, cx| {
                    if let Some(choice) = choice.clone() {
                        let _ = commander.update(cx, |this, cx| {
                            this.run_open_with_choice(choice, &path, window, cx)
                        });
                    }
                }
            });
        let choices = data.choices.clone();
        let chevron = Button::new("preview-open-more")
            .small()
            .icon(Icon::new(Lucide::ChevronDown))
            .tooltip("Open with…")
            .disabled(choices.is_empty())
            .dropdown_menu(move |menu, _, _| {
                crate::commander::open_with::choice_menu(
                    menu,
                    choices.clone(),
                    path.clone(),
                    commander.clone(),
                )
            });
        Some(
            h_flex()
                .flex_none()
                .max_w(px(260.))
                .gap_px()
                .child(div().min_w_0().overflow_hidden().child(main))
                .child(chevron),
        )
    }
}
