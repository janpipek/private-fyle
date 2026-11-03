//! Visual media in the preview pane: zoomable images and the shared zoom,
//! hover and drag entry points that also serve the PDF view.

use std::sync::Arc;

use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::*;

use super::PreviewPane;
use crate::preview::session::State;
use crate::preview::{Content, Preview};
use crate::view_zoom::Vec2;

/// An image zoom command from the keyboard, menu or palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageZoomCommand {
    In,
    Out,
    Fit,
    ActualSize,
}

impl PreviewPane {
    /// Whether the preview shows an image or PDF that the zoom commands can act on.
    pub fn image_zoomable(&self) -> bool {
        self.pdf_ready()
            || matches!(
                self.session.state(),
                State::Ready(Preview {
                    content: Content::Image { .. },
                    ..
                })
            ) && self.image.size().is_some()
    }

    /// Whether the pointer is over a zoomable image or PDF, which makes the zoom
    /// keys apply (see [`crate::commander::keys::PREVIEW_CONTEXT`]).
    pub fn image_hovered(&self) -> bool {
        self.image.hover().active(self.image_zoomable())
    }

    /// Records the pointer entering or leaving the image.
    pub fn set_image_hover(&mut self, over: bool, cx: &mut Context<Self>) {
        if self.image.set_hover(over) {
            cx.emit(super::ImageHover);
        }
    }

    /// Applies an image zoom command around the viewport center.
    pub fn zoom_image(&mut self, command: ImageZoomCommand, cx: &mut Context<Self>) {
        if self.pdf_ready() {
            self.pdf_command(command, cx);
        } else if self.image_zoomable() && self.image.command(command) {
            cx.notify();
        }
    }

    /// Zooms by wheel steps around a point of the viewport.
    pub fn zoom_image_at(&mut self, steps: i32, anchor: Vec2, cx: &mut Context<Self>) {
        if self.pdf_ready() {
            self.pdf_zoom_at(steps, (anchor.x, anchor.y), cx);
        } else if self.image_zoomable() && self.image.zoom_at(steps, anchor) {
            cx.notify();
        }
    }

    /// Asks for a sharp tile of the zoomed SVG (see [`crate::svg_raster`]).
    pub fn request_svg_tile(
        &mut self,
        plan: crate::svg_raster::Plan,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.image
            .request_tile(plan, cx.entity().downgrade(), window, cx);
    }

    /// Stores a rendered SVG tile.
    pub fn install_svg_tile(
        &mut self,
        generation: u64,
        tile: crate::svg_raster::Tile,
        rendered: Option<Arc<RenderImage>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.image
            .install_tile(generation, tile, rendered, window, cx);
        cx.notify();
    }

    /// Drops the SVG tile once the zoom no longer needs one.
    pub fn clear_svg_tile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.image.clear_tile(window, cx);
    }

    /// Starts dragging the image from a window position.
    pub fn begin_drag(&mut self, position: Point<Pixels>) {
        self.pdf_begin_drag(position);
        self.image.begin_drag(position);
    }

    /// Pans the image while the pointer is dragged.
    pub fn drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.pdf_ready() {
            self.pdf_drag_to(position, cx);
        } else if self.image.drag_to(position) {
            cx.notify();
        }
    }

    /// Stops dragging.
    pub fn end_drag(&mut self) {
        self.pdf_end_drag();
        self.image.end_drag();
    }

    pub fn render_image(&self, path: &std::path::Path, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let stage = match self.image.size() {
            Some(size) => {
                self.image
                    .element(path.to_path_buf(), size, cx.entity().downgrade(), theme)
            }
            // Dimensions unknown: let gpui decode it and fit it unscaled-up.
            None => div()
                .size_full()
                .relative()
                .child(
                    img(path.to_path_buf())
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(ObjectFit::ScaleDown)
                        .with_fallback(|| div().child("Cannot decode image").into_any_element()),
                )
                .into_any_element(),
        };
        v_flex()
            .id("image-preview")
            .size_full()
            .p_2()
            .gap_2()
            .child(div().flex_1().min_h_0().relative().child(stage))
            .into_any_element()
    }
}
