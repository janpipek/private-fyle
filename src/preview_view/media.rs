//! Visual media in the preview pane: zoomable images and PDF pages.

use std::sync::Arc;

use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::PreviewPane;
use crate::preview::session::{Request, State};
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
    /// Whether the preview shows an image that the zoom commands can act on.
    pub fn image_zoomable(&self) -> bool {
        matches!(
            self.session.state(),
            State::Ready(Preview {
                content: Content::Image { .. },
                ..
            })
        ) && self.image.size().is_some()
    }

    /// Whether the pointer is over a zoomable image, which makes the zoom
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
        if self.image_zoomable() && self.image.command(command) {
            cx.notify();
        }
    }

    /// Zooms by wheel steps around a point of the viewport.
    pub fn zoom_image_at(&mut self, steps: i32, anchor: Vec2, cx: &mut Context<Self>) {
        if self.image_zoomable() && self.image.zoom_at(steps, anchor) {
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
        self.image.begin_drag(position);
    }

    /// Pans the image while the pointer is dragged.
    pub fn drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.image.drag_to(position) {
            cx.notify();
        }
    }

    /// Stops dragging.
    pub fn end_drag(&mut self) {
        self.image.end_drag();
    }

    /// Renders only the selected PDF page in the background.
    pub fn render_pdf_page(
        &mut self,
        request: Request,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = request.path.clone();
        let page = request.index;
        self._pdf_render = cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move { crate::preview::render_page(&path, page) })
                .await
                .map_err(|error| error.to_string());
            let _ = this.update_in(cx, |this, _, cx| {
                if this.session.complete_pdf(&request, result) {
                    cx.notify();
                }
            });
        });
        cx.notify();
    }

    pub fn change_pdf_page(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(request) = self.session.change_pdf_page(delta) {
            self.render_pdf_page(request, window, cx);
        }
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

    /// One PDF page with previous/next controls.
    pub fn render_pdf(&self, pages: usize, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let page = self.session.pdf_page();
        let (image, error) = match self.session.pdf_result() {
            Some(Ok(path)) => (Some(path.clone()), None),
            Some(Err(error)) => (None, Some(error.clone())),
            None => (None, None),
        };
        let controls = h_flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap_3()
            .child(
                Button::new("pdf-previous")
                    .label("Previous")
                    .disabled(page <= 1)
                    .on_click(
                        cx.listener(|this, _, window, cx| this.change_pdf_page(-1, window, cx)),
                    ),
            )
            .child(format!("Page {page} of {pages}"))
            .child(
                Button::new("pdf-next")
                    .label("Next")
                    .disabled(page >= pages)
                    .on_click(
                        cx.listener(|this, _, window, cx| this.change_pdf_page(1, window, cx)),
                    ),
            );
        v_flex()
            .size_full()
            .p_2()
            .gap_2()
            .child(controls)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when_some(image, |view, path| {
                        view.child(
                            img(path)
                                .absolute()
                                .inset_0()
                                .size_full()
                                .object_fit(ObjectFit::Contain)
                                .with_fallback(|| {
                                    div().child("Cannot decode PDF page").into_any_element()
                                }),
                        )
                    })
                    .when_some(error, |view, error| {
                        view.child(div().text_color(theme.muted_foreground).child(error))
                    })
                    .when(self.session.pdf_result().is_none(), |view| {
                        view.child(
                            div()
                                .text_color(theme.muted_foreground)
                                .child("Rendering page…"),
                        )
                    }),
            )
            .into_any_element()
    }
}
