//! Layout of a PDF shown as one continuous vertical strip of pages.
//!
//! UI-independent: page sizes are in points, everything else in logical
//! pixels with the origin at the viewport's top-left corner. The module
//! decides where pages sit, which are visible, which to render at what
//! resolution, which cached pages to drop, and how zooming keeps the point
//! under the cursor in place. The view only draws and forwards input.

use std::collections::HashMap;
use std::ops::Range;

/// Space around the pages and between them.
pub const PAD: f32 = 8.0;
pub const GAP: f32 = 12.0;
/// Zoom range relative to "fit width", and the factor of one zoom step.
pub const MIN_ZOOM: f32 = 0.25;
pub const MAX_ZOOM: f32 = 8.0;
const STEP: f32 = 1.25;
/// Actual size: 96 dpi (CSS pixels), i.e. 4/3 logical pixel per point.
pub const ACTUAL_SCALE: f32 = 96.0 / 72.0;

/// Most rendered pages kept in memory (including those on screen).
pub const MAX_CACHED: usize = 8;
/// Pixel budget of the pages kept for scrolling back; pages on screen or
/// next to it are exempt, each limited by [`MAX_PAGE_PIXELS`].
pub const MAX_CACHE_BYTES: usize = 192 * 1024 * 1024;
/// Largest rendered page, in pixels.
pub const MAX_PAGE_PIXELS: u64 = 16_000_000;
/// Most pages wanted at once (visible plus neighbours), so a tiny zoom
/// level cannot ask for dozens of renders.
pub const MAX_TARGETS: usize = 6;
/// Most concurrent `pdftoppm` processes.
pub const MAX_RENDERS: usize = 2;

/// A zoom state, as a factor of "fit width" (1.0 is fit width).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Zoom(f32);

impl Default for Zoom {
    fn default() -> Self {
        Self(1.0)
    }
}

impl Zoom {
    pub fn is_fit(self) -> bool {
        self.0 == 1.0
    }

    /// Zooms by `steps` (negative zooms out); snaps to fit width nearby.
    pub fn stepped(self, steps: i32) -> Self {
        let zoom = (self.0 * STEP.powi(steps)).clamp(MIN_ZOOM, MAX_ZOOM);
        Self(if (zoom - 1.0).abs() < 0.02 { 1.0 } else { zoom })
    }

    /// Zoom whose scale is exactly `scale` points-to-pixels, given the fit scale.
    pub fn with_scale(scale: f32, fit: f32) -> Self {
        if !(scale.is_finite() && fit > 0.0) {
            return Self::default();
        }
        Self((scale / fit).clamp(MIN_ZOOM, MAX_ZOOM))
    }
}

/// A scroll offset (how far the content is moved up and left).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Scroll {
    pub x: f32,
    pub y: f32,
}

/// Page sizes with their cumulative heights for quick lookups.
#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    sizes: Vec<(f32, f32)>,
    /// Height in points above each page.
    above: Vec<f32>,
    max_width: f32,
    total_height: f32,
}

/// The document at one zoom level and viewport width.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    /// Logical pixels per point.
    pub scale: f32,
}

impl Document {
    /// Pages of the given sizes in points; invalid sizes become A4.
    pub fn new(sizes: &[(f32, f32)]) -> Self {
        let sizes: Vec<(f32, f32)> = sizes
            .iter()
            .map(|&(w, h)| {
                if w > 0.0 && h > 0.0 && w.is_finite() && h.is_finite() {
                    (w, h)
                } else {
                    (595.0, 842.0)
                }
            })
            .collect();
        let mut above = Vec::with_capacity(sizes.len());
        let mut sum = 0.0;
        for &(_, h) in &sizes {
            above.push(sum);
            sum += h;
        }
        let max_width = sizes.iter().map(|s| s.0).fold(1.0, f32::max);
        Self {
            sizes,
            above,
            max_width,
            total_height: sum,
        }
    }

    pub fn len(&self) -> usize {
        self.sizes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sizes.is_empty()
    }

    /// The scale at which the widest page fills the viewport width.
    pub fn fit_scale(&self, viewport_width: f32) -> f32 {
        (viewport_width - 2.0 * PAD).max(1.0) / self.max_width
    }

    /// The frame for a zoom level in a viewport of this width.
    pub fn frame(&self, zoom: Zoom, viewport_width: f32) -> Frame {
        Frame {
            scale: self.fit_scale(viewport_width) * zoom.0,
        }
    }

    /// Size of a page in points.
    pub fn points(&self, page: usize) -> (f32, f32) {
        self.sizes[page]
    }

    /// Displayed size of a page.
    pub fn page_size(&self, frame: Frame, page: usize) -> (f32, f32) {
        let (w, h) = self.sizes[page];
        (w * frame.scale, h * frame.scale)
    }

    /// Distance from the top of the content to the top of a page.
    pub fn page_top(&self, frame: Frame, page: usize) -> f32 {
        PAD + self.above[page] * frame.scale + page as f32 * GAP
    }

    /// Size of the whole content strip.
    pub fn content_size(&self, frame: Frame) -> (f32, f32) {
        let gaps = self.len().saturating_sub(1) as f32 * GAP;
        (
            self.max_width * frame.scale + 2.0 * PAD,
            self.total_height * frame.scale + gaps + 2.0 * PAD,
        )
    }

    /// Left edge of a page in the viewport: pages are centered on each other
    /// and the strip is centered when narrower than the viewport.
    pub fn page_left(&self, frame: Frame, page: usize, scroll_x: f32, viewport_width: f32) -> f32 {
        let (content_width, _) = self.content_size(frame);
        let base = if content_width <= viewport_width {
            (viewport_width - content_width) / 2.0
        } else {
            -scroll_x
        };
        base + PAD + (self.max_width * frame.scale - self.page_size(frame, page).0) / 2.0
    }

    /// Keeps the scroll offset inside the content.
    pub fn clamp(&self, frame: Frame, scroll: Scroll, viewport: (f32, f32)) -> Scroll {
        let (width, height) = self.content_size(frame);
        Scroll {
            x: scroll.x.clamp(0.0, (width - viewport.0).max(0.0)),
            y: scroll.y.clamp(0.0, (height - viewport.1).max(0.0)),
        }
    }

    /// First page whose bottom edge is below `y` (content coordinates).
    fn first_ending_after(&self, frame: Frame, y: f32) -> usize {
        let (mut low, mut high) = (0, self.len());
        while low < high {
            let mid = (low + high) / 2;
            if self.page_top(frame, mid) + self.page_size(frame, mid).1 <= y {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        low
    }

    /// Pages that intersect the viewport.
    pub fn visible(&self, frame: Frame, scroll_y: f32, viewport_height: f32) -> Range<usize> {
        let first = self.first_ending_after(frame, scroll_y);
        let mut end = first;
        while end < self.len() && self.page_top(frame, end) < scroll_y + viewport_height {
            end += 1;
        }
        first..end
    }

    /// The page to report as current: the one with most of the viewport.
    pub fn current(&self, frame: Frame, scroll_y: f32, viewport_height: f32) -> usize {
        let visible = self.visible(frame, scroll_y, viewport_height);
        let overlap = |page: usize| {
            let top = self.page_top(frame, page);
            let bottom = top + self.page_size(frame, page).1;
            (bottom.min(scroll_y + viewport_height) - top.max(scroll_y)).max(0.0)
        };
        visible
            .clone()
            .fold(
                (visible.start.min(self.len().saturating_sub(1)), -1.0),
                |best, page| {
                    let o = overlap(page);
                    if o > best.1 { (page, o) } else { best }
                },
            )
            .0
    }

    /// Pages worth having rendered, most important first: those on screen,
    /// then one after and one before them, nearest to the viewport center
    /// first, at most [`MAX_TARGETS`].
    pub fn targets(&self, frame: Frame, scroll_y: f32, viewport_height: f32) -> Vec<usize> {
        if self.is_empty() {
            return Vec::new();
        }
        let visible = self.visible(frame, scroll_y, viewport_height);
        let center = scroll_y + viewport_height / 2.0;
        let distance = |page: usize| {
            let middle = self.page_top(frame, page) + self.page_size(frame, page).1 / 2.0;
            (middle - center).abs()
        };
        let mut shown: Vec<usize> = visible.clone().collect();
        shown.sort_by(|a, b| distance(*a).total_cmp(&distance(*b)));
        let mut around = Vec::new();
        if visible.end < self.len() {
            around.push(visible.end);
        }
        if visible.start > 0 {
            around.push(visible.start - 1);
        }
        shown.extend(around);
        shown.truncate(MAX_TARGETS);
        shown
    }

    /// New scroll offset after changing the frame, keeping the document
    /// point under `anchor` (viewport coordinates) where it was.
    pub fn rezoom(
        &self,
        old: Frame,
        new: Frame,
        scroll: Scroll,
        anchor: (f32, f32),
        viewport: (f32, f32),
    ) -> Scroll {
        let doc_y = scroll.y + anchor.1;
        let page = self
            .first_ending_after(old, doc_y)
            .min(self.len().saturating_sub(1));
        let (top, height) = (self.page_top(old, page), self.page_size(old, page).1);
        // Inside a page the fraction is kept; in the padding or gap around it
        // the pixel distance to the page edge is (those do not scale).
        let new_height = self.page_size(new, page).1;
        let new_top = self.page_top(new, page);
        let new_y = if doc_y < top {
            new_top + (doc_y - top)
        } else if doc_y > top + height {
            new_top + new_height + (doc_y - top - height)
        } else {
            new_top + (doc_y - top) / height * new_height
        };
        let (old_width, _) = self.content_size(old);
        let (new_width, _) = self.content_size(new);
        // A narrower strip is centered, so its point is relative to its left edge.
        let old_left = if old_width <= viewport.0 {
            (viewport.0 - old_width) / 2.0
        } else {
            -scroll.x
        };
        let along = (anchor.0 - old_left) / old_width;
        let x = along * new_width - anchor.0;
        self.clamp(
            new,
            Scroll {
                x,
                y: new_y - anchor.1,
            },
            viewport,
        )
    }
}

/// Shortest scrollbar thumb, so it stays grabbable on long documents.
pub const MIN_THUMB: f32 = 24.0;

/// The vertical scrollbar thumb, in viewport pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Thumb {
    pub top: f32,
    pub length: f32,
    /// How far the thumb top can move.
    travel: f32,
    /// How far the content can scroll.
    range: f32,
}

impl Thumb {
    /// The thumb for a content height, or `None` when everything fits.
    pub fn new(content_height: f32, viewport_height: f32, scroll_y: f32) -> Option<Self> {
        if content_height <= viewport_height || viewport_height <= 0.0 {
            return None;
        }
        let length = (viewport_height * viewport_height / content_height)
            .max(MIN_THUMB)
            .min(viewport_height);
        let travel = viewport_height - length;
        let range = content_height - viewport_height;
        let top = if travel > 0.0 {
            scroll_y.clamp(0.0, range) / range * travel
        } else {
            0.0
        };
        Some(Self {
            top,
            length,
            travel,
            range,
        })
    }

    pub fn contains(&self, y: f32) -> bool {
        (self.top..=self.top + self.length).contains(&y)
    }

    /// Where a press at `y` grabs the thumb: the offset from its top. A press
    /// on the track outside the thumb grabs its middle, so the thumb jumps
    /// under the pointer.
    pub fn grab(&self, y: f32) -> f32 {
        if self.contains(y) {
            y - self.top
        } else {
            self.length / 2.0
        }
    }

    /// The scroll offset that puts the thumb's top at `top`.
    pub fn scroll_for(&self, top: f32) -> f32 {
        if self.travel <= 0.0 {
            return 0.0;
        }
        top.clamp(0.0, self.travel) / self.travel * self.range
    }
}

/// Pixel width to render a page at: its on-screen width times the display
/// scale factor, reduced so the page stays below `max_pixels`.
pub fn render_width(page: (f32, f32), shown_width: f32, scale_factor: f32, max_pixels: u64) -> u32 {
    let mut width = (shown_width * scale_factor).ceil().max(1.0) as f64;
    let height = width * f64::from(page.1) / f64::from(page.0);
    if width * height > max_pixels as f64 {
        width = (max_pixels as f64 * f64::from(page.0) / f64::from(page.1)).sqrt();
    }
    (width.floor() as u32).max(1)
}

/// Whether an image of `have` pixels width is good enough where `want` is
/// wanted: not noticeably blurry and not wastefully large.
pub fn satisfies(have: u32, want: u32) -> bool {
    f64::from(have) >= f64::from(want) * 0.9 && f64::from(have) <= f64::from(want) * 2.0
}

/// A cached rendered page as far as planning is concerned.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cached {
    pub width: u32,
    pub bytes: usize,
}

/// What the view should do about rendering after a layout change.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    /// Pages to render now, with the pixel width, most important first.
    pub render: Vec<(usize, u32)>,
    /// Running renders that are no longer wanted.
    pub cancel: Vec<usize>,
    /// Cached pages to free.
    pub evict: Vec<usize>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.render.is_empty() && self.cancel.is_empty() && self.evict.is_empty()
    }
}

/// The state a [`plan`] depends on.
pub struct Situation<'a> {
    /// Wanted pages with the pixel width each needs.
    pub wanted: &'a [(usize, u32)],
    pub cached: &'a HashMap<usize, Cached>,
    /// Running renders and their widths.
    pub running: &'a HashMap<usize, u32>,
    /// Pages whose render failed, with the width tried.
    pub failed: &'a HashMap<usize, u32>,
    /// Whether the zoom has rested; until then cached pages are not re-rendered
    /// (they are stretched), but missing pages are rendered at once.
    pub settled: bool,
    /// Distance of each cached page from the viewport, for eviction order.
    pub distance: &'a dyn Fn(usize) -> f32,
}

/// Decides which renders to start or cancel and which cached pages to free.
pub fn plan(situation: &Situation) -> Plan {
    let wanted = situation.wanted;
    let is_wanted = |page: usize| wanted.iter().any(|(p, _)| *p == page);
    let mut plan = Plan::default();
    for (&page, &width) in situation.running {
        let current = wanted.iter().find(|(p, _)| *p == page);
        if !current.is_some_and(|(_, want)| satisfies(width, *want)) {
            plan.cancel.push(page);
        }
    }
    plan.cancel.sort_unstable();
    let mut free = MAX_RENDERS.saturating_sub(situation.running.len() - plan.cancel.len());
    for &(page, want) in wanted {
        if free == 0 {
            break;
        }
        if situation
            .running
            .get(&page)
            .is_some_and(|&w| satisfies(w, want) && !plan.cancel.contains(&page))
            || situation.failed.get(&page) == Some(&want)
        {
            continue;
        }
        match situation.cached.get(&page) {
            Some(cached) if satisfies(cached.width, want) => continue,
            Some(_) if !situation.settled => continue,
            _ => {}
        }
        plan.render.push((page, want));
        free -= 1;
    }
    // Free pages outside the wanted set while over the count or byte budget.
    let mut spare: Vec<usize> = situation
        .cached
        .keys()
        .copied()
        .filter(|page| !is_wanted(*page))
        .collect();
    spare.sort_by(|a, b| (situation.distance)(*b).total_cmp(&(situation.distance)(*a)));
    let mut count = situation.cached.len();
    let mut bytes: usize = situation.cached.values().map(|c| c.bytes).sum();
    for page in spare {
        if count <= MAX_CACHED && bytes <= MAX_CACHE_BYTES {
            break;
        }
        count -= 1;
        bytes -= situation.cached[&page].bytes;
        plan.evict.push(page);
    }
    plan
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{
        Cached, Document, GAP, MAX_CACHED, MAX_ZOOM, MIN_THUMB, PAD, Scroll, Situation, Thumb,
        Zoom, plan, render_width, satisfies,
    };

    fn doc(count: usize) -> Document {
        Document::new(&vec![(100.0, 200.0); count])
    }

    #[test]
    fn fit_width_fills_the_viewport_minus_padding() {
        let doc = doc(3);
        let frame = doc.frame(Zoom::default(), 216.0);
        assert_eq!(frame.scale, 2.0);
        assert_eq!(doc.page_size(frame, 0), (200.0, 400.0));
        assert_eq!(doc.page_top(frame, 0), PAD);
        assert_eq!(doc.page_top(frame, 2), PAD + 800.0 + 2.0 * GAP);
        assert_eq!(doc.content_size(frame).1, 1200.0 + 2.0 * GAP + 2.0 * PAD);
    }

    #[test]
    fn mixed_sizes_share_one_scale_and_are_centered() {
        let doc = Document::new(&[(100.0, 100.0), (50.0, 100.0)]);
        let frame = doc.frame(Zoom::default(), 116.0);
        assert_eq!(frame.scale, 1.0);
        assert_eq!(doc.page_left(frame, 0, 0.0, 116.0), PAD);
        assert_eq!(doc.page_left(frame, 1, 0.0, 116.0), PAD + 25.0);
    }

    #[test]
    fn invalid_sizes_fall_back_to_a_page_shape() {
        let doc = Document::new(&[(0.0, 5.0), (f32::NAN, 1.0)]);
        assert_eq!(doc.len(), 2);
        assert!(doc.fit_scale(300.0) > 0.0);
    }

    #[test]
    fn visible_pages_follow_the_scroll_offset() {
        let doc = doc(10);
        let frame = doc.frame(Zoom::default(), 116.0); // 200 px pages
        assert_eq!(doc.visible(frame, 0.0, 100.0), 0..1);
        // Page 0 ends at 208; page 1 starts at 220.
        assert_eq!(doc.visible(frame, 200.0, 40.0), 0..2);
        assert_eq!(doc.visible(frame, 212.0, 5.0), 1..1); // only the gap
        assert_eq!(doc.visible(frame, 230.0, 1000.0), 1..6);
        let (_, height) = doc.content_size(frame);
        assert_eq!(doc.visible(frame, height - 50.0, 50.0), 9..10);
    }

    #[test]
    fn current_page_is_the_one_covering_most_of_the_viewport() {
        let doc = doc(4);
        let frame = doc.frame(Zoom::default(), 116.0);
        assert_eq!(doc.current(frame, 0.0, 300.0), 0);
        assert_eq!(doc.current(frame, 150.0, 300.0), 1);
        assert_eq!(doc.current(frame, 10_000.0, 300.0), 3);
    }

    #[test]
    fn targets_are_visible_pages_then_neighbours_and_bounded() {
        let doc = doc(20);
        let frame = doc.frame(Zoom::default(), 116.0);
        // Page 5 spans 1068..1268.
        assert_eq!(doc.targets(frame, 1150.0, 100.0), [5, 6, 4]);
        assert_eq!(doc.targets(frame, 0.0, 100.0), [0, 1]);
        let tiny = doc.frame(Zoom::default().stepped(-5), 116.0);
        assert!(doc.targets(tiny, 0.0, 5000.0).len() <= super::MAX_TARGETS);
        assert!(Document::new(&[]).targets(frame, 0.0, 10.0).is_empty());
    }

    #[test]
    fn clamp_keeps_scroll_inside_the_content() {
        let doc = doc(2);
        let frame = doc.frame(Zoom::default().stepped(3), 116.0);
        let (width, height) = doc.content_size(frame);
        let clamped = doc.clamp(frame, Scroll { x: -5.0, y: 1e9 }, (116.0, 100.0));
        assert_eq!(clamped.x, 0.0);
        assert_eq!(clamped.y, height - 100.0);
        let far = doc.clamp(frame, Scroll { x: 1e9, y: 0.0 }, (116.0, 100.0));
        assert_eq!(far.x, width - 116.0);
        // Narrow content cannot scroll sideways.
        let narrow = doc.frame(Zoom::default().stepped(-2), 116.0);
        assert_eq!(
            doc.clamp(narrow, Scroll { x: 40.0, y: 0.0 }, (116.0, 100.0))
                .x,
            0.0
        );
    }

    #[test]
    fn zoom_steps_snap_clamp_and_set_exact_scales() {
        assert!(Zoom::default().is_fit());
        assert!(Zoom::default().stepped(1).stepped(-1).is_fit());
        assert_eq!(Zoom::default().stepped(100), Zoom::default().stepped(100));
        assert_eq!(Zoom::with_scale(1e9, 1.0), Zoom::with_scale(MAX_ZOOM, 1.0));
        let doc = doc(1);
        let fit = doc.fit_scale(216.0);
        let zoom = Zoom::with_scale(1.5, fit);
        assert!((doc.frame(zoom, 216.0).scale - 1.5).abs() < 1e-5);
        assert!(Zoom::with_scale(f32::NAN, fit).is_fit());
    }

    #[test]
    fn rezoom_keeps_the_page_point_under_the_anchor() {
        let doc = doc(6);
        let viewport = (216.0, 300.0);
        let old = doc.frame(Zoom::default(), viewport.0);
        let new = doc.frame(Zoom::default().stepped(2), viewport.0);
        let scroll = Scroll { x: 0.0, y: 700.0 };
        let anchor = (80.0, 140.0);
        let after = doc.rezoom(old, new, scroll, anchor, viewport);
        // Page point before: page index and fraction at content y 840.
        let page_of = |frame, y| doc.first_ending_after(frame, y);
        let page = page_of(old, 840.0);
        let fraction = (840.0 - doc.page_top(old, page)) / doc.page_size(old, page).1;
        let y = after.y + anchor.1;
        assert_eq!(page_of(new, y), page);
        let now = (y - doc.page_top(new, page)) / doc.page_size(new, page).1;
        assert!((now - fraction).abs() < 1e-4);
        // The horizontal point moves proportionally.
        let (old_width, _) = doc.content_size(old);
        let (new_width, _) = doc.content_size(new);
        let before = (anchor.0 - 0.0) / old_width;
        let after_x = (after.x + anchor.0) / new_width;
        assert!((before - after_x).abs() < 1e-4);
    }

    #[test]
    fn rezoom_out_to_fit_returns_to_the_top_left() {
        let doc = doc(3);
        let viewport = (216.0, 300.0);
        let zoomed = doc.frame(Zoom::default().stepped(3), viewport.0);
        let fit = doc.frame(Zoom::default(), viewport.0);
        let after = doc.rezoom(zoomed, fit, Scroll::default(), (0.0, 0.0), viewport);
        assert_eq!(after, Scroll::default());
    }

    #[test]
    fn render_width_follows_display_and_respects_the_pixel_cap() {
        assert_eq!(render_width((100.0, 200.0), 300.0, 1.0, 16_000_000), 300);
        assert_eq!(render_width((100.0, 200.0), 300.0, 2.0, 16_000_000), 600);
        let capped = render_width((100.0, 200.0), 9000.0, 2.0, 16_000_000);
        let height = f64::from(capped) * 2.0;
        assert!(f64::from(capped) * height <= 16_000_000.0);
        assert!(capped > 2000);
        assert_eq!(render_width((100.0, 200.0), 0.0, 1.0, 100), 1);
    }

    #[test]
    fn resolution_tolerance() {
        assert!(satisfies(600, 600));
        assert!(satisfies(560, 600));
        assert!(!satisfies(500, 600));
        assert!(satisfies(1200, 600));
        assert!(!satisfies(1300, 600));
    }

    struct Fixture {
        cached: HashMap<usize, Cached>,
        running: HashMap<usize, u32>,
        failed: HashMap<usize, u32>,
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                cached: HashMap::new(),
                running: HashMap::new(),
                failed: HashMap::new(),
            }
        }

        fn plan(&self, wanted: &[(usize, u32)], settled: bool, center: usize) -> super::Plan {
            plan(&Situation {
                wanted,
                cached: &self.cached,
                running: &self.running,
                failed: &self.failed,
                settled,
                distance: &|page| (page as f32 - center as f32).abs(),
            })
        }
    }

    fn cached(width: u32) -> Cached {
        Cached {
            width,
            bytes: width as usize * 1000,
        }
    }

    #[test]
    fn plan_starts_missing_pages_up_to_the_concurrency_limit() {
        let fixture = Fixture::new();
        let plan = fixture.plan(&[(3, 600), (4, 600), (2, 600)], true, 3);
        assert_eq!(plan.render, [(3, 600), (4, 600)]);
    }

    #[test]
    fn plan_skips_satisfied_running_and_failed_pages() {
        let mut fixture = Fixture::new();
        fixture.cached.insert(1, cached(600));
        fixture.running.insert(2, 600);
        fixture.failed.insert(3, 600);
        let plan = fixture.plan(&[(1, 600), (2, 600), (3, 600), (4, 600)], true, 2);
        assert_eq!(plan.render, [(4, 600)]);
        assert!(plan.cancel.is_empty());
        // A different size retries the failed page.
        let plan = fixture.plan(&[(3, 900)], true, 3);
        assert_eq!(plan.render, [(3, 900)]);
    }

    #[test]
    fn plan_waits_for_the_zoom_to_settle_before_upgrading_cached_pages() {
        let mut fixture = Fixture::new();
        fixture.cached.insert(1, cached(300));
        assert!(fixture.plan(&[(1, 900), (2, 900)], false, 1).render == [(2, 900)]);
        assert_eq!(
            fixture.plan(&[(1, 900)], true, 1).render,
            [(1, 900)],
            "upgrades once settled"
        );
    }

    #[test]
    fn plan_cancels_running_renders_that_are_unwanted_or_stale() {
        let mut fixture = Fixture::new();
        fixture.running.insert(9, 600);
        fixture.running.insert(2, 300);
        let plan = fixture.plan(&[(2, 900), (3, 900)], true, 2);
        assert_eq!(plan.cancel, [2, 9]);
        assert_eq!(plan.render, [(2, 900), (3, 900)]);
    }

    #[test]
    fn plan_evicts_the_farthest_unwanted_pages_over_the_limit() {
        let mut fixture = Fixture::new();
        for page in 0..(MAX_CACHED + 3) {
            fixture.cached.insert(page, cached(100));
        }
        let plan = fixture.plan(&[(0, 100)], true, 0);
        assert_eq!(plan.evict, [10, 9, 8]);
        // Pages on the wanted list are never evicted, even over budget.
        let all: Vec<(usize, u32)> = (0..11).map(|p| (p, 100)).collect();
        assert!(fixture.plan(&all, true, 0).evict.is_empty());
    }

    #[test]
    fn plan_evicts_over_the_byte_budget() {
        let mut fixture = Fixture::new();
        for page in 0..3 {
            fixture.cached.insert(
                page,
                Cached {
                    width: 100,
                    bytes: super::MAX_CACHE_BYTES / 2,
                },
            );
        }
        let plan = fixture.plan(&[(0, 100)], true, 0);
        assert_eq!(plan.evict, [2]);
        assert!(!plan.is_empty());
    }

    #[test]
    fn thumb_is_absent_when_the_content_fits() {
        assert_eq!(Thumb::new(100.0, 100.0, 0.0), None);
        assert_eq!(Thumb::new(50.0, 100.0, 0.0), None);
    }

    #[test]
    fn thumb_spans_the_track_with_the_scroll() {
        // 1000 px of content in a 100 px viewport: a 24 px minimum thumb.
        let start = Thumb::new(1000.0, 100.0, 0.0).expect("content overflows");
        assert_eq!((start.top, start.length), (0.0, MIN_THUMB));
        let end = Thumb::new(1000.0, 100.0, 900.0).expect("content overflows");
        assert_eq!(end.top, 100.0 - MIN_THUMB);
        let past = Thumb::new(1000.0, 100.0, 5000.0).expect("content overflows");
        assert_eq!(past.top, end.top);
    }

    #[test]
    fn thumb_position_maps_back_to_the_whole_document() {
        let thumb = Thumb::new(400.0, 200.0, 0.0).expect("content overflows");
        assert_eq!(thumb.length, 100.0);
        assert_eq!(thumb.scroll_for(0.0), 0.0);
        assert_eq!(thumb.scroll_for(50.0), 100.0);
        assert_eq!(thumb.scroll_for(100.0), 200.0);
        // Dragging past either end stops at the document's ends.
        assert_eq!(thumb.scroll_for(-30.0), 0.0);
        assert_eq!(thumb.scroll_for(500.0), 200.0);
    }

    #[test]
    fn grabbing_the_track_centers_the_thumb_under_the_pointer() {
        let thumb = Thumb::new(400.0, 200.0, 100.0).expect("content overflows");
        assert_eq!(thumb.top, 50.0);
        // On the thumb: keep the offset, so it does not jump.
        assert_eq!(thumb.grab(70.0), 20.0);
        // On the track below it: the thumb's middle goes to the pointer.
        let grab = thumb.grab(190.0);
        assert_eq!(grab, 50.0);
        assert_eq!(thumb.scroll_for(190.0 - grab), 200.0);
    }
}
