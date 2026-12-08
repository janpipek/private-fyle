//! Feeds the Preview header's "Open in <app>" split button: reads what the
//! shown file needs in the background and pushes the finished choices into the
//! pane, so rendering never touches the disk.

use std::path::PathBuf;

use gpui_kit::*;

use super::Commander;
use crate::apps;
use crate::preview_open::{self, MainAction};
use crate::preview_view::OpenWithButton;

/// Facts about the previewed local entry, read off the UI thread.
pub struct PreviewOpen {
    path: PathBuf,
    /// Preview load generation the facts were requested for: a reload of the
    /// same file (it changed in place) reads them again.
    generation: u64,
    info: Option<PreviewInfo>,
}

struct PreviewInfo {
    is_dir: bool,
    editor: bool,
    head: Option<Vec<u8>>,
}

impl Commander {
    /// Starts reading the previewed local file's facts when the Preview
    /// target changed or was read again; hides the button for archive, remote
    /// and no target.
    pub fn warm_preview_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (path, generation) = {
            let preview = self.preview.read(cx);
            let identity = preview.target_identity();
            (
                preview_open::local_target(identity.as_ref()).map(PathBuf::from),
                preview.target_generation(),
            )
        };
        let current = self.preview_open.as_ref();
        if path.as_ref() == current.map(|open| &open.path)
            && (path.is_none() || current.map(|open| open.generation) == Some(generation))
        {
            return;
        }
        self._preview_open_task = Task::ready(());
        // The same file read again keeps its old facts until the new ones
        // arrive, so the button does not flicker back to "Open".
        let info = self
            .preview_open
            .take()
            .filter(|open| Some(&open.path) == path.as_ref())
            .and_then(|open| open.info);
        self.preview_open = path.clone().map(|path| PreviewOpen {
            path,
            generation,
            info,
        });
        self.push_preview_open(cx);
        let Some(path) = path else {
            return;
        };
        self._preview_open_task = cx.spawn_in(window, async move |this, cx| {
            let key = path.clone();
            let info = cx
                .background_spawn(async move {
                    let is_dir = std::fs::metadata(&path).is_ok_and(|m| m.is_dir());
                    let (editor, head) = if is_dir {
                        (false, None)
                    } else {
                        (
                            crate::editor::can_open(&path).unwrap_or(false),
                            crate::recognition::read_head(&path).ok(),
                        )
                    };
                    PreviewInfo {
                        is_dir,
                        editor,
                        head,
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(open) = &mut this.preview_open
                    && open.path == key
                    && open.generation == generation
                {
                    open.info = Some(info);
                    this.push_preview_open(cx);
                }
            });
        });
    }

    /// Forgets the read facts (F5) so they are read again.
    pub fn reset_preview_open(&mut self, cx: &mut Context<Self>) {
        self.preview_open = None;
        self._preview_open_task = Task::ready(());
        self.push_preview_open(cx);
    }

    /// Gives the pane the button data from what is cached so far.
    pub fn push_preview_open(&mut self, cx: &mut Context<Self>) {
        let button = self.preview_open.as_ref().map(|open| {
            let ready = open.info.as_ref().zip(self.catalog_cache.as_ref());
            let (main, choices) = match ready {
                None => (MainAction::pending(), Vec::new()),
                Some((info, cache)) => {
                    let name = open
                        .path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let openers =
                        crate::openers::matching_entry(&self.openers, &open.path, info.is_dir)
                            .into_iter()
                            .cloned()
                            .collect();
                    let apps = cache.application_list(&name, info.is_dir, info.head.as_deref());
                    let choices = apps::merge(openers, apps, info.editor);
                    (preview_open::main_action(&choices), choices)
                }
            };
            OpenWithButton {
                path: open.path.clone(),
                main,
                choices,
                commander: cx.weak_entity(),
            }
        });
        self.preview
            .update(cx, |preview, cx| preview.set_open_with(button, cx));
    }
}
