//! The right-click menu, shared by the list and the icon grid: a clicked
//! entry becomes the target (keeping marks it belongs to) or empty space
//! gets the folder menu, then the commander's builder adds the commands.

use std::rc::Rc;

use gpui_kit::component::menu::PopupMenu;
use gpui_kit::*;

use crate::model::Folder;

/// What a right-click hit: an entry, or the empty space of the folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Entry(usize),
    Folder,
}

/// Fills a popup menu with the commands for a target (set by the commander).
pub type ContextMenuBuilder = Rc<dyn Fn(Target, PopupMenu, &mut Window, &mut App) -> PopupMenu>;

/// Menu for a right-click on `target`: an entry becomes the target in
/// `folder` (keeping marks it belongs to), empty space changes nothing; then
/// `build` (if set) adds the commands.
pub fn menu_for(
    folder: &Entity<Folder>,
    target: Target,
    build: Option<&ContextMenuBuilder>,
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut App,
) -> PopupMenu {
    if let Target::Entry(row) = target {
        folder.update(cx, |folder, cx| {
            folder.select_context_row(row);
            cx.notify();
        });
    }
    match build {
        Some(build) => build(target, menu, window, cx),
        None => menu,
    }
}
