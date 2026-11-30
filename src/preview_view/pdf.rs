//! The continuous PDF view of the preview pane: all pages in one scrollable,
//! zoomable strip. Pages are drawn at the positions [`crate::pdf_layout`]
//! computes and rendered lazily through Poppler in the background.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::*;

use super::PreviewPane;
use super::media::ImageZoomCommand;
use crate::image_zoom_view::ImageGeometry;
use crate::pdf_layout::{
    ACTUAL_SCALE, Cached, Document, MAX_PAGE_PIXELS, Plan, Scroll, Situation, Thumb, Zoom, plan,
    render_width,
};
use crate::preview::session::State;
use crate::preview::{Content, render_page_image};

/// How long the zoom or panel width must rest before pages are rendered
/// again at the new resolution.
const SETTLE: Duration = Duration::from_millis(150);
/// Scroll distance of one wheel line.
const LINE: f32 = 40.0;
/// Width of the strip at the right edge that acts as the scrollbar track.
const TRACK: f32 = 12.0;

struct Page {
    image: Arc<RenderImage>,
    /// The pixel width this render was requested at.
    width: u32,
    bytes: usize,
}

struct Running {
    width: u32,
    cancel: Arc<AtomicBool>,
    _task: Task<()>,
}

/// The pane's state for the PDF on display.
pub struct PdfState {
    path: PathBuf,
    doc: Option<Rc<Document>>,
    zoom: Zoom,
    scroll: Scroll,
    pages: HashMap<usize, Page>,
    running: HashMap<usize, Running>,
    /// Pages that failed to render, with the requested width and the error.
    failed: HashMap<usize, (u32, String)>,
    settled: bool,
    _settle: Task<()>,
    /// Bumped when the document changes; older render results are dropped.
    generation: u64,
    drag_last: Option<Point<Pixels>>,
    /// While the scrollbar thumb is dragged: the pointer's offset from its top.
    thumb_grab: Option<f32>,
}

impl Default for PdfState {
    fn default() -> Self {
        Self {
            path: PathBuf::new(),
            doc: None,
            zoom: Zoom::default(),
            scroll: Scroll::default(),
            pages: HashMap::new(),
            running: HashMap::new(),
            failed: HashMap::new(),
            settled: true,
            _settle: Task::ready(()),
            generation: 0,
            drag_last: None,
            thumb_grab: None,
        }
    }
}

impl Drop for PdfState {
    fn drop(&mut self) {
        self.cancel_all();
    }
}

/// What planning needs to know about the state, cheap to copy per frame.
#[derive(Clone)]
struct Snapshot {
    cached: HashMap<usize, Cached>,
    running: HashMap<usize, u32>,
    failed: HashMap<usize, u32>,
    settled: bool,
}

impl PdfState {
    fn cancel_all(&mut self) {
        for (_, running) in self.running.drain() {
            running.cancel.store(true, Ordering::Relaxed);
        }
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            cached: self
                .pages
                .iter()
                .map(|(&page, p)| {
                    (
                        page,
                        Cached {
                            width: p.width,
                            bytes: p.bytes,
                        },
                    )
                })
                .collect(),
            running: self.running.iter().map(|(&p, r)| (p, r.width)).collect(),
            failed: self.failed.iter().map(|(&p, f)| (p, f.0)).collect(),
            settled: self.settled,
        }
    }

    /// Frees every image and forgets the document.
    fn clear(&mut self, window: &mut Window, cx: &mut App) {
        self.cancel_all();
        for (_, page) in self.pages.drain() {
            cx.drop_image(page.image, Some(window));
        }
        self.failed.clear();
        self.doc = None;
        self.zoom = Zoom::default();
        self.scroll = Scroll::default();
        self.settled = true;
        self._settle = Task::ready(());
        self.drag_last = None;
        self.thumb_grab = None;
        self.generation = self.generation.wrapping_add(1);
    }
}

/// The pages to render for a view: pixel width per wanted page.
fn wanted(
    doc: &Document,
    zoom: Zoom,
    scroll: Scroll,
    viewport: (f32, f32),
    scale_factor: f32,
) -> Vec<(usize, u32)> {
    let frame = doc.frame(zoom, viewport.0);
    doc.targets(frame, scroll.y, viewport.1)
        .into_iter()
        .map(|page| {
            let shown = doc.page_size(frame, page).0;
            (
                page,
                render_width(doc.points(page), shown, scale_factor, MAX_PAGE_PIXELS),
            )
        })
        .collect()
}

/// Plans rendering for the current view.
fn plan_for(
    doc: &Document,
    state: &Snapshot,
    zoom: Zoom,
    scroll: Scroll,
    viewport: (f32, f32),
    scale_factor: f32,
) -> Plan {
    let frame = doc.frame(zoom, viewport.0);
    let center = scroll.y + viewport.1 / 2.0;
    let distance = |page: usize| {
        let middle = doc.page_top(frame, page) + doc.page_size(frame, page).1 / 2.0;
        (middle - center).abs()
    };
    plan(&Situation {
        wanted: &wanted(doc, zoom, scroll, viewport, scale_factor),
        cached: &state.cached,
        running: &state.running,
        failed: &state.failed,
        settled: state.settled,
        distance: &distance,
    })
}

impl PreviewPane {
    /// Whether the preview shows a PDF whose pages are laid out.
    pub fn pdf_ready(&self) -> bool {
        self.pdf.doc.is_some()
            && matches!(
                self.session.state(),
                State::Ready(crate::preview::Preview {
                    content: Content::Pdf { .. },
                    ..
                })
            )
    }

    /// Starts showing the PDF of the freshly loaded preview, if it is one.
    pub(super) fn pdf_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pdf.clear(window, cx);
        if let State::Ready(preview) = self.session.state()
            && let Content::Pdf { path, sizes, .. } = &preview.content
        {
            self.pdf.path = path.clone();
            self.pdf.doc = Some(Rc::new(Document::new(sizes)));
        }
    }

    pub(super) fn pdf_clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pdf.clear(window, cx);
    }

    fn viewport(&self) -> (f32, f32) {
        let v = self.image.geometry().viewport.get();
        (v.x, v.y)
    }

    /// Starts the wait for the zoom or width to rest before sharpening pages.
    pub fn pdf_unsettle(&mut self, cx: &mut Context<Self>) {
        self.pdf.settled = false;
        self.pdf._settle = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let _ = this.update(cx, |this, cx| {
                this.pdf.settled = true;
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Zooms to `zoom`, keeping the point under `anchor` in place.
    fn pdf_set_zoom(&mut self, zoom: Zoom, anchor: (f32, f32), cx: &mut Context<Self>) -> bool {
        let Some(doc) = self.pdf.doc.clone() else {
            return false;
        };
        let viewport = self.viewport();
        if zoom == self.pdf.zoom || viewport.0 <= 0.0 {
            return false;
        }
        let old = doc.frame(self.pdf.zoom, viewport.0);
        let new = doc.frame(zoom, viewport.0);
        let scroll = doc.clamp(old, self.pdf.scroll, viewport);
        self.pdf.scroll = doc.rezoom(old, new, scroll, anchor, viewport);
        self.pdf.zoom = zoom;
        self.pdf_unsettle(cx);
        true
    }

    /// Applies a zoom command around the viewport center.
    pub(super) fn pdf_command(&mut self, command: ImageZoomCommand, cx: &mut Context<Self>) {
        let Some(doc) = self.pdf.doc.clone() else {
            return;
        };
        let viewport = self.viewport();
        let zoom = match command {
            ImageZoomCommand::In => self.pdf.zoom.stepped(1),
            ImageZoomCommand::Out => self.pdf.zoom.stepped(-1),
            ImageZoomCommand::Fit => Zoom::default(),
            ImageZoomCommand::ActualSize => {
                Zoom::with_scale(ACTUAL_SCALE, doc.fit_scale(viewport.0))
            }
        };
        self.pdf_set_zoom(zoom, (viewport.0 / 2.0, viewport.1 / 2.0), cx);
    }

    /// Zooms by wheel steps around a viewport point.
    pub(super) fn pdf_zoom_at(&mut self, steps: i32, anchor: (f32, f32), cx: &mut Context<Self>) {
        let zoom = self.pdf.zoom.stepped(steps);
        self.pdf_set_zoom(zoom, anchor, cx);
    }

    /// Moves the content by `delta` pixels (positive scrolls down/right).
    pub fn pdf_scroll_by(&mut self, dx: f32, dy: f32, cx: &mut Context<Self>) {
        let Some(doc) = self.pdf.doc.clone() else {
            return;
        };
        let viewport = self.viewport();
        let frame = doc.frame(self.pdf.zoom, viewport.0);
        let at = doc.clamp(frame, self.pdf.scroll, viewport);
        let next = doc.clamp(
            frame,
            Scroll {
                x: at.x + dx,
                y: at.y + dy,
            },
            viewport,
        );
        if next != self.pdf.scroll {
            self.pdf.scroll = next;
            cx.notify();
        }
    }

    pub(super) fn pdf_begin_drag(&mut self, position: Point<Pixels>) {
        self.pdf.drag_last = Some(position);
    }

    /// The scrollbar thumb of the current view, with the viewport's bounds.
    fn pdf_thumb(&self) -> Option<(Thumb, Bounds<Pixels>)> {
        let doc = self.pdf.doc.as_ref()?;
        let bounds = self.image.geometry().bounds.get()?;
        let viewport = self.viewport();
        let frame = doc.frame(self.pdf.zoom, viewport.0);
        let scroll = doc.clamp(frame, self.pdf.scroll, viewport);
        let thumb = Thumb::new(doc.content_size(frame).1, viewport.1, scroll.y)?;
        Some((thumb, bounds))
    }

    /// Grabs the scrollbar when `position` is on its track, jumping there
    /// when it misses the thumb. Returns whether the press was taken.
    pub(super) fn pdf_press_scrollbar(
        &mut self,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((thumb, bounds)) = self.pdf_thumb() else {
            return false;
        };
        if position.x < bounds.origin.x + bounds.size.width - px(TRACK) {
            return false;
        }
        let y = f32::from(position.y - bounds.origin.y);
        let grab = thumb.grab(y);
        self.pdf.thumb_grab = Some(grab);
        self.pdf_scroll_thumb(thumb, y - grab, cx);
        true
    }

    fn pdf_scroll_thumb(&mut self, thumb: Thumb, top: f32, cx: &mut Context<Self>) {
        let y = thumb.scroll_for(top);
        if y != self.pdf.scroll.y {
            self.pdf.scroll.y = y;
            cx.notify();
        }
    }

    pub(super) fn pdf_drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(grab) = self.pdf.thumb_grab {
            if let Some((thumb, bounds)) = self.pdf_thumb() {
                let y = f32::from(position.y - bounds.origin.y);
                self.pdf_scroll_thumb(thumb, y - grab, cx);
            }
            return;
        }
        if let Some(last) = self.pdf.drag_last.replace(position) {
            self.pdf_scroll_by(
                f32::from(last.x - position.x),
                f32::from(last.y - position.y),
                cx,
            );
        }
    }

    pub(super) fn pdf_end_drag(&mut self) {
        self.pdf.drag_last = None;
        self.pdf.thumb_grab = None;
    }

    /// Starts, cancels and frees page renders to match the current view.
    pub fn pdf_sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.pdf.doc.clone() else {
            return;
        };
        let viewport = self.viewport();
        let frame = doc.frame(self.pdf.zoom, viewport.0);
        let scroll = doc.clamp(frame, self.pdf.scroll, viewport);
        let plan = plan_for(
            &doc,
            &self.pdf.snapshot(),
            self.pdf.zoom,
            scroll,
            viewport,
            window.scale_factor(),
        );
        for page in plan.cancel {
            if let Some(running) = self.pdf.running.remove(&page) {
                running.cancel.store(true, Ordering::Relaxed);
            }
        }
        for page in plan.evict {
            if let Some(old) = self.pdf.pages.remove(&page) {
                cx.drop_image(old.image, Some(window));
            }
        }
        for (page, width) in plan.render {
            self.pdf_render(page, width, window, cx);
        }
    }

    fn pdf_render(&mut self, page: usize, width: u32, window: &mut Window, cx: &mut Context<Self>) {
        let cancel = Arc::new(AtomicBool::new(false));
        let generation = self.pdf.generation;
        let path = self.pdf.path.clone();
        let flag = cancel.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let image = render_page_image(&path, page + 1, width, &flag)
                        .map_err(|error| error.to_string())?;
                    let bytes = image.bgra.len();
                    let buffer = image::RgbaImage::from_raw(image.width, image.height, image.bgra)
                        .ok_or_else(|| "unexpected page size".to_string())?;
                    Ok::<_, String>((
                        Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])),
                        bytes,
                    ))
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.pdf_installed(generation, page, width, result, window, cx)
            });
        });
        self.pdf.running.insert(
            page,
            Running {
                width,
                cancel,
                _task: task,
            },
        );
    }

    fn pdf_installed(
        &mut self,
        generation: u64,
        page: usize,
        width: u32,
        result: Result<(Arc<RenderImage>, usize), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = generation == self.pdf.generation
            && self
                .pdf
                .running
                .get(&page)
                .is_some_and(|r| r.width == width);
        if !current {
            if let Ok((image, _)) = result {
                cx.drop_image(image, Some(window));
            }
            return;
        }
        self.pdf.running.remove(&page);
        match result {
            Ok((image, bytes)) => {
                self.pdf.failed.remove(&page);
                let new = Page {
                    image,
                    width,
                    bytes,
                };
                if let Some(old) = self.pdf.pages.insert(page, new) {
                    cx.drop_image(old.image, Some(window));
                }
            }
            Err(error) => {
                self.pdf.failed.insert(page, (width, error));
            }
        }
        self.pdf_sync(window, cx);
        cx.notify();
    }

    /// The label for the corner chip: page position, zoom and any failure.
    fn pdf_label(&self, doc: &Document) -> String {
        let viewport = self.viewport();
        let frame = doc.frame(self.pdf.zoom, viewport.0);
        let scroll = doc.clamp(frame, self.pdf.scroll, viewport);
        let page = doc.current(frame, scroll.y, viewport.1);
        let zoom = if self.pdf.zoom.is_fit() {
            "Fit width".to_owned()
        } else {
            format!("{}%", (frame.scale / ACTUAL_SCALE * 100.0).round())
        };
        let mut label = format!("Page {} / {} · {zoom}", page + 1, doc.len());
        if let Some((_, error)) = self.pdf.failed.get(&page) {
            label.push_str(&format!(" · cannot render: {error}"));
        }
        label
    }

    /// The scrollable page strip with its position chip.
    pub fn render_pdf(&self, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let Some(doc) = self.pdf.doc.clone() else {
            return div()
                .p_2()
                .text_color(theme.muted_foreground)
                .child("Reading PDF…")
                .into_any_element();
        };
        let mut images: Vec<(usize, Arc<RenderImage>)> = self
            .pdf
            .pages
            .iter()
            .map(|(&page, p)| (page, p.image.clone()))
            .collect();
        images.sort_by_key(|(page, _)| *page);
        let label = self.pdf_label(&doc);
        v_flex()
            .id("pdf-preview")
            .size_full()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(PdfPages {
                        doc,
                        zoom: self.pdf.zoom,
                        scroll: self.pdf.scroll,
                        images,
                        snapshot: self.pdf.snapshot(),
                        pane: cx.entity().downgrade(),
                        geometry: self.image.geometry(),
                        page_color: gpui_kit::rgb(0xffffff).into(),
                        edge_color: theme.border,
                        thumb_color: theme.muted_foreground.opacity(0.5),
                    })
                    .child(
                        div()
                            .absolute()
                            .right_3()
                            .bottom_1()
                            .px_1p5()
                            .rounded(theme.radius)
                            .text_xs()
                            .bg(theme.background.opacity(0.8))
                            .text_color(theme.muted_foreground)
                            .child(label),
                    ),
            )
            .into_any_element()
    }
}

/// The element drawing the visible pages and forwarding input to the pane.
struct PdfPages {
    doc: Rc<Document>,
    zoom: Zoom,
    scroll: Scroll,
    images: Vec<(usize, Arc<RenderImage>)>,
    snapshot: Snapshot,
    pane: WeakEntity<PreviewPane>,
    geometry: Rc<ImageGeometry>,
    page_color: Hsla,
    edge_color: Hsla,
    thumb_color: Hsla,
}

/// A visible page: where it goes and its image, if one is ready.
struct Drawn {
    bounds: Bounds<Pixels>,
    image: Option<AnyElement>,
}

struct Prepaint {
    pages: Vec<Drawn>,
    thumb: Option<Bounds<Pixels>>,
}

impl IntoElement for PdfPages {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for PdfPages {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style {
            position: Position::Absolute,
            inset: Edges::all(px(0.).into()),
            ..Style::default()
        };
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepaint {
        let viewport = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let previous = self
            .geometry
            .viewport
            .replace(crate::view_zoom::Vec2::new(viewport.0, viewport.1));
        self.geometry.bounds.set(Some(bounds));
        let frame = self.doc.frame(self.zoom, viewport.0);
        let scroll = self.doc.clamp(frame, self.scroll, viewport);
        let mut pages = Vec::new();
        for page in self.doc.visible(frame, scroll.y, viewport.1) {
            let (width, height) = self.doc.page_size(frame, page);
            let left = self.doc.page_left(frame, page, scroll.x, viewport.0);
            let top = self.doc.page_top(frame, page) - scroll.y;
            let page_bounds = Bounds::new(
                point(bounds.origin.x + px(left), bounds.origin.y + px(top)),
                size(px(width), px(height)),
            );
            let image = self
                .images
                .iter()
                .find(|(p, _)| *p == page)
                .map(|(_, render)| {
                    let mut element = img(ImageSource::Render(render.clone()))
                        .w(px(width))
                        .h(px(height))
                        .object_fit(ObjectFit::Fill)
                        .into_any_element();
                    element.prepaint_as_root(
                        page_bounds.origin,
                        size(AvailableSpace::MinContent, AvailableSpace::MinContent),
                        window,
                        cx,
                    );
                    element
                });
            pages.push(Drawn {
                bounds: page_bounds,
                image,
            });
        }
        let (_, content_height) = self.doc.content_size(frame);
        let thumb = Thumb::new(content_height, viewport.1, scroll.y).map(|thumb| {
            Bounds::new(
                point(
                    bounds.origin.x + bounds.size.width - px(6.),
                    bounds.origin.y + px(thumb.top),
                ),
                size(px(4.), px(thumb.length)),
            )
        });

        // Ask the pane for renders when the view needs any; it re-plans with
        // its own state, so nothing repeats once they run.
        let width_changed = (previous.x - viewport.0).abs() > 0.5 && previous.x > 0.0;
        let plan = plan_for(
            &self.doc,
            &self.snapshot,
            self.zoom,
            scroll,
            viewport,
            window.scale_factor(),
        );
        if width_changed || !plan.is_empty() {
            let pane = self.pane.clone();
            window.defer(cx, move |window, cx| {
                let _ = pane.update(cx, |pane, cx| {
                    if width_changed {
                        pane.pdf_unsettle(cx);
                    }
                    pane.pdf_sync(window, cx);
                });
            });
        }
        Prepaint { pages, thumb }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        state: &mut Prepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for page in &mut state.pages {
                let edge = page.bounds.dilate(px(1.));
                window.paint_quad(fill(edge, self.edge_color));
                window.paint_quad(fill(page.bounds, self.page_color));
                if let Some(image) = &mut page.image {
                    image.paint(window, cx);
                }
            }
            if let Some(thumb) = state.thumb {
                window.paint_quad(fill(thumb, self.thumb_color).corner_radii(px(2.)));
            }
        });

        let local = move |position: Point<Pixels>| {
            (
                f32::from(position.x - bounds.origin.x),
                f32::from(position.y - bounds.origin.y),
            )
        };

        let pane = self.pane.clone();
        window.on_mouse_event(move |event: &ScrollWheelEvent, phase, _, cx| {
            if !phase.capture() || !bounds.contains(&event.position) {
                return;
            }
            let delta = event.delta.pixel_delta(px(LINE));
            if event.modifiers.control || event.modifiers.platform {
                if let Some(steps) = crate::zoom::wheel_steps(f32::from(delta.y)) {
                    cx.stop_propagation();
                    let anchor = local(event.position);
                    let _ = pane.update(cx, |pane, cx| pane.pdf_zoom_at(steps, anchor, cx));
                }
                return;
            }
            cx.stop_propagation();
            let (dx, dy) = if event.modifiers.shift {
                (-f32::from(delta.x + delta.y), 0.0)
            } else {
                (-f32::from(delta.x), -f32::from(delta.y))
            };
            let _ = pane.update(cx, |pane, cx| pane.pdf_scroll_by(dx, dy, cx));
        });

        let pane = self.pane.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
            if phase.bubble()
                && event.button == MouseButton::Left
                && bounds.contains(&event.position)
            {
                let _ = pane.update(cx, |pane, cx| {
                    if !pane.pdf_press_scrollbar(event.position, cx) {
                        pane.begin_drag(event.position);
                    }
                });
            }
        });

        let pane = self.pane.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if !phase.bubble() {
                return;
            }
            let over = bounds.contains(&event.position);
            let _ = pane.update(cx, |pane, cx| {
                pane.set_image_hover(over, cx);
                if event.pressed_button == Some(MouseButton::Left) {
                    pane.drag_to(event.position, cx);
                }
            });
        });

        let pane = self.pane.clone();
        window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
            if phase.bubble() {
                let _ = pane.update(cx, |pane, cx| pane.set_image_hover(false, cx));
            }
        });

        let pane = self.pane.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase.bubble() && event.button == MouseButton::Left {
                let _ = pane.update(cx, |pane, _| pane.end_drag());
            }
        });
    }
}
