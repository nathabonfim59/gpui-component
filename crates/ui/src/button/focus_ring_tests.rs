//! Tests for the theme-driven focus ring, through real `Button` rendering.
//!
//! The ring is painted by `FocusableExt::focus_ring` as a border-only quad
//! around the focused element. These tests render an actual focused `Button`
//! in a headless window and read the painted `Scene::quads`, so they prove the
//! theme color reaches the drawn ring rather than only the theme getter.
//!
//! `QuadRecorder` is the whole test adapter: a `PlatformHeadlessRenderer` that
//! keeps the quads of the last drawn frame and paints nothing.

use std::{
    rc::Rc,
    sync::{Arc, Mutex},
};

use gpui::{
    AnyWindowHandle, AppContext as _, Context, Corners, DevicePixels, HeadlessAppContext, Hsla,
    IntoElement, NoopTextSystem, ParentElement as _, PlatformAtlas, PlatformHeadlessRenderer, Quad,
    Render, ScaledPixels, Scene, Size, Styled as _, Window, div, hsla, px, size,
};
use schemars::schema_for;

use crate::{
    ActiveTheme as _, Disableable as _, Selectable as _, Theme, ThemeConfig, ThemeMode,
    button::{Button, ButtonRounded, ButtonVariants as _},
    checkbox::Checkbox,
    radio::Radio,
};

const BUTTON_ID: &str = "focus-ring-button";
/// Width of the ring border drawn by `FocusableExt::focus_ring`.
const RING_WIDTH: f32 = 1.5;
/// Alpha of the stock ring, as drawn before the ring became theme-driven.
const STOCK_RING_ALPHA: f32 = 0.2;

/// An atlas that stores nothing: the buttons under test draw no glyphs.
struct NoAtlas;

impl PlatformAtlas for NoAtlas {
    fn get_or_insert_with<'a>(
        &self,
        _key: &gpui::AtlasKey,
        _build: &mut dyn FnMut() -> anyhow::Result<
            Option<(Size<DevicePixels>, std::borrow::Cow<'a, [u8]>)>,
        >,
    ) -> anyhow::Result<Option<gpui::AtlasTile>> {
        Ok(None)
    }

    fn remove(&self, _key: &gpui::AtlasKey) {}
}

/// Records the quads of the most recent scene instead of rendering it.
struct QuadRecorder {
    quads: Arc<Mutex<Vec<Quad>>>,
}

impl QuadRecorder {
    /// Fails when the log is poisoned: a stale scene must never be read back
    /// as if it were the frame just drawn.
    fn record(&self, scene: &Scene) -> anyhow::Result<()> {
        let mut quads = self
            .quads
            .lock()
            .map_err(|_| anyhow::anyhow!("quad log mutex poisoned"))?;
        *quads = scene.quads.clone();
        Ok(())
    }
}

impl PlatformHeadlessRenderer for QuadRecorder {
    fn render_scene_to_image(
        &mut self,
        scene: &Scene,
        _size: Size<DevicePixels>,
    ) -> anyhow::Result<image::RgbaImage> {
        self.record(scene)?;
        Ok(image::RgbaImage::new(1, 1))
    }

    fn render_scene(&mut self, scene: &Scene, _size: Size<DevicePixels>) -> anyhow::Result<()> {
        self.record(scene)
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        Arc::new(NoAtlas)
    }
}

/// Root view: one fixed-size `Button` and nothing else, so the only tab stop
/// in the window is the button itself.
struct RingHost {
    configure: fn(Button) -> Button,
}

impl Render for RingHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().p(px(20.)).child((self.configure)(
            Button::new(BUTTON_ID).w(px(96.)).h(px(32.)),
        ))
    }
}

/// Which label-row control a [`ControlHost`] mounts.
#[derive(Clone, Copy)]
enum Control {
    Checkbox,
    Radio,
}

/// Padding of the host around its control, and the fixed size the control's root
/// is given. The root of a `Checkbox` or `Radio` paints no quad of its own, so its
/// mounted bounds are the host padding plus this configured size.
const CONTROL_PAD: f32 = 20.;
const CONTROL_W: f32 = 120.;
const CONTROL_H: f32 = 32.;

/// An opaque fill nothing else in the fixtures uses, given to the root of the
/// control under test through the ordinary `Styled::bg`. The root then paints a quad
/// of its own, whose bounds and radii are the real laid-out and styled root.
fn root_fill() -> Hsla {
    hsla(0.55, 0.6, 0.5, 1.0)
}

/// Root view: one `Checkbox` or `Radio` whose root is exactly `CONTROL_W` by
/// `CONTROL_H` at `CONTROL_PAD`, filled with [`root_fill`], and nothing else.
struct ControlHost {
    control: Control,
}

impl Render for ControlHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let host = div().p(px(CONTROL_PAD));
        match self.control {
            Control::Checkbox => host.child(
                Checkbox::new("focus-ring-checkbox")
                    .w(px(CONTROL_W))
                    .h(px(CONTROL_H))
                    .bg(root_fill()),
            ),
            Control::Radio => host.child(
                Radio::new("focus-ring-radio")
                    .w(px(CONTROL_W))
                    .h(px(CONTROL_H))
                    .bg(root_fill()),
            ),
        }
    }
}

struct Harness {
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
    quads: Arc<Mutex<Vec<Quad>>>,
}

impl Harness {
    fn new(configure: fn(Button) -> Button) -> Self {
        Self::open(RingHost { configure })
    }

    /// A harness around any host view; `new` is this with the `Button` host.
    fn open<V: Render + 'static>(host: V) -> Self {
        let quads = Arc::new(Mutex::new(Vec::new()));
        let recorder_quads = quads.clone();
        let mut cx = HeadlessAppContext::with_platform(
            Arc::new(NoopTextSystem::new()),
            Arc::new(()),
            move || {
                Some(Box::new(QuadRecorder {
                    quads: recorder_quads.clone(),
                }) as Box<dyn PlatformHeadlessRenderer>)
            },
        );
        cx.update(crate::init);

        let window = cx
            .open_window(size(px(200.), px(100.)), move |_, cx| cx.new(|_| host))
            .unwrap();

        let mut harness = Self {
            cx,
            window: window.into(),
            quads,
        };
        // First frame: registers the button's tab stop.
        harness.draw();
        harness
    }

    /// Draw a frame and return the quads painted by it.
    fn draw(&mut self) -> Vec<Quad> {
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.draw(cx).clear();
                window.render_to_image().map(|_| ())
            })
            .and_then(|drawn| drawn)
            .unwrap();
        self.quads.lock().unwrap().clone()
    }

    /// Move focus with the same tab traversal a keyboard user gets. Returns
    /// whether something in the window is now focused: a button that is not a
    /// tab stop (a disabled one) leaves focus where it was.
    fn try_focus(&mut self) -> bool {
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.focus_next(cx);
                window.focused(cx).is_some()
            })
            .unwrap()
    }

    /// Focus the mounted button by tab traversal and assert that it took focus.
    fn focus(&mut self) {
        assert!(self.try_focus(), "tab traversal did not focus the button");
    }

    fn has_focus(&mut self) -> bool {
        self.cx
            .update_window(self.window, |_, window, cx| window.focused(cx).is_some())
            .unwrap()
    }

    fn blur(&mut self) {
        self.cx
            .update_window(self.window, |_, window, _| window.blur())
            .unwrap();
    }

    fn scale_factor(&mut self) -> f32 {
        self.cx
            .update_window(self.window, |_, window, _| window.scale_factor())
            .unwrap()
    }

    fn update_theme(&mut self, f: impl FnOnce(&mut Theme)) {
        self.cx.update(|cx| f(Theme::global_mut(cx)));
    }

    fn apply_config(&mut self, mode: &str, colors: serde_json::Value) {
        let config = serde_json::from_value::<ThemeConfig>(serde_json::json!({
            "name": "Focus Ring Test",
            "mode": mode,
            "colors": colors,
        }))
        .unwrap();
        self.update_theme(|theme| theme.apply_config(&Rc::new(config)));
    }

    /// Like [`Self::apply_config`], also setting the top-level
    /// `focus.ring_offset` key when `offset` is given.
    fn apply_config_with(
        &mut self,
        mode: &str,
        colors: serde_json::Value,
        offset: Option<serde_json::Value>,
    ) {
        let mut value = serde_json::json!({
            "name": "Focus Ring Test",
            "mode": mode,
            "colors": colors,
        });
        if let Some(offset) = offset {
            value["focus.ring_offset"] = offset;
        }
        let config = serde_json::from_value::<ThemeConfig>(value).unwrap();
        self.update_theme(|theme| theme.apply_config(&Rc::new(config)));
    }

    fn ring_color(&mut self) -> Hsla {
        self.cx.update(|cx| cx.theme().ring)
    }

    /// The focus ring quads of a frame: border-only quads that are exactly
    /// the ring's width on every side. The button's own border is 1px.
    fn ring_quads(&mut self, quads: &[Quad]) -> Vec<Quad> {
        let width = RING_WIDTH * self.scale_factor();
        quads
            .iter()
            .filter(|quad| {
                let widths = quad.border_widths;
                [widths.top, widths.right, widths.bottom, widths.left]
                    .iter()
                    .all(|w| (w.0 - width).abs() < 0.01)
            })
            .copied()
            .collect()
    }

    fn single_ring(&mut self) -> Quad {
        let quads = self.draw();
        let rings = self.ring_quads(&quads);
        assert_eq!(rings.len(), 1, "expected exactly one ring quad: {quads:#?}");
        rings[0]
    }
}

fn same_color(a: Hsla, b: Hsla) -> bool {
    [(a.h, b.h), (a.s, b.s), (a.l, b.l), (a.a, b.a)]
        .iter()
        .all(|(x, y)| (x - y).abs() < 1e-4)
}

fn geometry(quad: &Quad) -> String {
    format!(
        "{:?} {:?} {:?}",
        quad.bounds, quad.corner_radii, quad.border_widths
    )
}

/// An opaque color nothing in the stock theme uses.
fn override_color() -> Hsla {
    hsla(0.08, 0.9, 0.5, 1.0)
}

#[test]
fn stock_theme_has_no_override_and_resolves_to_ring_at_20_percent() {
    let mut harness = Harness::new(|button| button);
    harness.cx.update(|cx| {
        let theme = cx.theme();
        assert!(theme.focus_ring.is_none());
        assert!(same_color(
            theme.focus_ring_color(),
            theme.ring.alpha(STOCK_RING_ALPHA)
        ));
    });
}

#[test]
fn stock_focused_button_draws_ring_at_20_percent() {
    let mut harness = Harness::new(|button| button);
    harness.focus();
    let ring = harness.single_ring();
    let expected = harness.ring_color().alpha(STOCK_RING_ALPHA);
    assert!(
        same_color(ring.border_color, expected),
        "stock ring {:?} != ring at 20% {:?}",
        ring.border_color,
        expected
    );
    assert!((ring.border_color.a - STOCK_RING_ALPHA).abs() < 1e-4);
}

#[test]
fn override_reaches_the_ring_of_every_focused_variant() {
    let variants: [(&str, fn(Button) -> Button); 6] = [
        ("default", |b| b),
        ("primary", |b| b.primary()),
        ("secondary", |b| b.secondary()),
        ("danger", |b| b.danger()),
        ("ghost", |b| b.ghost()),
        ("selected", |b| b.selected(true)),
    ];
    for (name, configure) in variants {
        let mut harness = Harness::new(configure);
        harness.focus();
        let stock = harness.single_ring();

        harness.update_theme(|theme| theme.focus_ring = Some(override_color()));
        let ring = harness.single_ring();

        assert!(
            same_color(ring.border_color, override_color()),
            "{name}: ring {:?} did not take the override",
            ring.border_color
        );
        assert!(
            (ring.border_color.a - 1.0).abs() < 1e-4,
            "{name}: not opaque"
        );
        assert!(
            !same_color(ring.border_color, stock.border_color),
            "{name}: override identical to stock"
        );
    }
}

#[test]
fn override_keeps_ring_geometry() {
    let mut harness = Harness::new(|button| button.primary());
    harness.focus();
    let stock = harness.single_ring();

    harness.update_theme(|theme| theme.focus_ring = Some(override_color()));
    let ring = harness.single_ring();

    assert_eq!(geometry(&ring), geometry(&stock));
}

#[test]
fn override_changes_only_the_ring_quad() {
    let mut harness = Harness::new(|button| button);
    harness.focus();
    let before = harness.draw();

    harness.update_theme(|theme| theme.focus_ring = Some(override_color()));
    let after = harness.draw();

    assert_eq!(before.len(), after.len());
    let differing = before
        .iter()
        .zip(after.iter())
        .filter(|(a, b)| format!("{a:?}") != format!("{b:?}"))
        .count();
    assert_eq!(differing, 1, "only the ring quad may change");
}

#[test]
fn unfocused_button_draws_no_ring_and_ignores_override() {
    let mut harness = Harness::new(|button| button);
    let stock = harness.draw();
    assert!(harness.ring_quads(&stock).is_empty());

    harness.update_theme(|theme| theme.focus_ring = Some(override_color()));
    let with_override = harness.draw();

    assert!(harness.ring_quads(&with_override).is_empty());
    assert_eq!(format!("{stock:?}"), format!("{with_override:?}"));
}

#[test]
fn blur_removes_the_overridden_ring() {
    let mut harness = Harness::new(|button| button);
    harness.update_theme(|theme| theme.focus_ring = Some(override_color()));
    harness.focus();
    let focused = harness.draw();
    assert_eq!(harness.ring_quads(&focused).len(), 1);

    harness.blur();
    assert!(!harness.has_focus());
    let blurred = harness.draw();
    assert!(harness.ring_quads(&blurred).is_empty());
}

#[test]
fn disabled_button_cannot_take_focus_and_draws_no_ring() {
    for overridden in [false, true] {
        let mut enabled = Harness::new(|button| button);
        let mut disabled = Harness::new(|button| button.disabled(true));
        for harness in [&mut enabled, &mut disabled] {
            if overridden {
                harness.update_theme(|theme| theme.focus_ring = Some(override_color()));
            }
        }

        // The enabled twin proves the traversal and the ring work here.
        enabled.focus();
        let enabled_quads = enabled.draw();
        assert_eq!(
            enabled.ring_quads(&enabled_quads).len(),
            1,
            "override={overridden}: enabled button lost its ring"
        );

        // A disabled button is not a tab stop: it never takes focus and its
        // rendering is untouched by the ring color.
        assert!(
            !disabled.try_focus(),
            "override={overridden}: disabled button took focus"
        );
        let disabled_quads = disabled.draw();
        assert!(disabled.ring_quads(&disabled_quads).is_empty());
    }
}

#[test]
fn live_theme_update_applies_and_removal_leaves_no_stale_color() {
    let mut harness = Harness::new(|button| button);
    harness.focus();

    // A dark theme that sets the ring color.
    harness.apply_config("dark", serde_json::json!({ "focus.ring": "#FF8800" }));
    let ring = harness.single_ring();
    let orange = harness.cx.update(|cx| cx.theme().focus_ring);
    assert!(orange.is_some());
    assert!(same_color(ring.border_color, orange.unwrap()));
    assert!((ring.border_color.a - 1.0).abs() < 1e-4);

    // The real dark -> light switch loads the light theme, which sets no
    // ring color: the dark theme's override must not survive it.
    harness
        .cx
        .update(|cx| Theme::change(ThemeMode::Light, None, cx));
    assert!(harness.cx.update(|cx| !cx.theme().is_dark()));
    assert!(harness.cx.update(|cx| cx.theme().focus_ring.is_none()));
    let ring = harness.single_ring();
    let expected = harness.ring_color().alpha(STOCK_RING_ALPHA);
    assert!(
        same_color(ring.border_color, expected),
        "stale ring color {:?}, expected {:?}",
        ring.border_color,
        expected
    );

    // Within one mode: set, then a config without the key removes it.
    harness.apply_config("light", serde_json::json!({ "focus.ring": "#00AA55" }));
    let ring = harness.single_ring();
    assert!(!same_color(
        ring.border_color,
        harness.ring_color().alpha(STOCK_RING_ALPHA)
    ));
    harness.apply_config("light", serde_json::json!({ "ring": "#2563EB" }));
    assert!(harness.cx.update(|cx| cx.theme().focus_ring.is_none()));
    let ring = harness.single_ring();
    let expected = harness.ring_color().alpha(STOCK_RING_ALPHA);
    assert!(same_color(ring.border_color, expected));

    // An unparsable value falls back to the stock ring too.
    harness.apply_config("light", serde_json::json!({ "focus.ring": "not-a-color" }));
    assert!(harness.cx.update(|cx| cx.theme().focus_ring.is_none()));
    let ring = harness.single_ring();
    let expected = harness.ring_color().alpha(STOCK_RING_ALPHA);
    assert!(same_color(ring.border_color, expected));
}

#[test]
fn semi_transparent_override_keeps_its_own_alpha() {
    let mut harness = Harness::new(|button| button);
    harness.focus();
    let translucent = hsla(0.6, 0.8, 0.5, 0.5);
    harness.update_theme(|theme| theme.focus_ring = Some(translucent));
    let ring = harness.single_ring();
    assert!(same_color(ring.border_color, translucent));
}

// ---------------------------------------------------------------------------
// Ring offset: `Theme::focus_ring_offset`, a gap between control and ring.
//
// All geometry below is read from painted quads, in device pixels. The headless
// platform's window has a fixed scale factor of 2, so these run at 2x only;
// every expectation is written in logical pixels times `scale_factor()`, so a
// 1x window would be held to the same logical gap (2px is whole device pixels
// at both scales).
// ---------------------------------------------------------------------------

type Edges4 = [f32; 4];

const VARIANTS: [(&str, fn(Button) -> Button); 6] = [
    ("default", |b| b),
    ("primary", |b| b.primary()),
    ("secondary", |b| b.secondary()),
    ("danger", |b| b.danger()),
    ("ghost", |b| b.ghost()),
    ("selected", |b| b.selected(true)),
];

/// `[left, top, right, bottom]` of a quad's bounds.
fn edges(quad: &Quad) -> Edges4 {
    let b = quad.bounds;
    [
        b.origin.x.0,
        b.origin.y.0,
        b.origin.x.0 + b.size.width.0,
        b.origin.y.0 + b.size.height.0,
    ]
}

fn outset(e: Edges4, by: f32) -> Edges4 {
    [e[0] - by, e[1] - by, e[2] + by, e[3] + by]
}

fn assert_edges(what: &str, got: Edges4, want: Edges4) {
    for (g, w) in got.iter().zip(want.iter()) {
        assert!(
            (g - w).abs() < 0.01,
            "{what}: edges {got:?} differ from expected {want:?}"
        );
    }
}

/// Whether `inner` lies within `outer`, to a hundredth of a device pixel.
fn inside(inner: Edges4, outer: Edges4) -> bool {
    const EPS: f32 = 0.01;
    inner[0] >= outer[0] - EPS
        && inner[1] >= outer[1] - EPS
        && inner[2] <= outer[2] + EPS
        && inner[3] <= outer[3] + EPS
}

/// Asserts the four sides' gaps `(left, top, right, bottom)` all equal `want`.
fn assert_gap(what: &str, got: (f32, f32, f32, f32), want: f32) {
    for side in [got.0, got.1, got.2, got.3] {
        assert!(
            (side - want).abs() < 0.01,
            "{what}: gaps {got:?} differ from {want}"
        );
    }
}

/// Everything painted about a quad except its draw order.
fn paint(quad: &Quad) -> String {
    format!(
        "{:?} {:?} {:?} {:?} {:?}",
        quad.bounds, quad.background, quad.border_color, quad.corner_radii, quad.border_widths
    )
}

/// Corner radii as `[top_left, top_right, bottom_right, bottom_left]`, in device
/// pixels. The order is clockwise from the top left, and every helper below uses it.
type Radii4 = [f32; 4];

fn radii(corners: &Corners<ScaledPixels>) -> Radii4 {
    [
        corners.top_left.0,
        corners.top_right.0,
        corners.bottom_right.0,
        corners.bottom_left.0,
    ]
}

/// Signed distance from `p` to a rounded rectangle with a radius per corner,
/// negative inside. The corner is the one in the quadrant of `p`.
fn rounded_rect_sdf(p: (f32, f32), e: Edges4, radii: Radii4) -> f32 {
    let (cx, cy) = ((e[0] + e[2]) / 2., (e[1] + e[3]) / 2.);
    let (hx, hy) = ((e[2] - e[0]) / 2., (e[3] - e[1]) / 2.);
    let radius = match (p.0 >= cx, p.1 >= cy) {
        (false, false) => radii[0],
        (true, false) => radii[1],
        (true, true) => radii[2],
        (false, true) => radii[3],
    };
    let qx = (p.0 - cx).abs() - hx + radius;
    let qy = (p.1 - cy).abs() - hy + radius;
    qx.max(0.).hypot(qy.max(0.)) + qx.max(qy).min(0.) - radius
}

/// Points along the outline of a rounded rectangle with a radius per corner: the
/// four corner arcs first (a square corner contributes its one corner point,
/// repeated), then the four straight edges. `ARC_POINTS` points per corner.
const ARC_POINTS: usize = 65;

fn outline(e: Edges4, radii: Radii4) -> Vec<(f32, f32)> {
    let steps = ARC_POINTS - 1;
    let limit = ((e[2] - e[0]) / 2.).min((e[3] - e[1]) / 2.);
    let r = radii.map(|v| v.min(limit));
    let arcs = [
        (e[0] + r[0], e[1] + r[0], 180., r[0]),
        (e[2] - r[1], e[1] + r[1], 270., r[1]),
        (e[2] - r[2], e[3] - r[2], 0., r[2]),
        (e[0] + r[3], e[3] - r[3], 90., r[3]),
    ];
    let mut points = Vec::new();
    for (cx, cy, start, radius) in arcs {
        for i in 0..=steps {
            let angle = (start + 90. * i as f32 / steps as f32).to_radians();
            points.push((cx + radius * angle.cos(), cy + radius * angle.sin()));
        }
    }
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let top = e[0] + r[0] + t * (e[2] - r[1] - (e[0] + r[0]));
        let bottom = e[0] + r[3] + t * (e[2] - r[2] - (e[0] + r[3]));
        let left = e[1] + r[0] + t * (e[3] - r[3] - (e[1] + r[0]));
        let right = e[1] + r[1] + t * (e[3] - r[2] - (e[1] + r[1]));
        points.extend([(top, e[1]), (bottom, e[3]), (e[0], left), (e[2], right)]);
    }
    points
}

/// The least and the most of the gaps `outline(control)` leaves to the ring's inner
/// outline, per corner arc and over the straight edges. Each is the distance from a
/// point of the control's outline to the nearest point of the ring's inner edge.
struct Gaps {
    corners: [(f32, f32); 4],
    edges: (f32, f32),
}

fn gaps(control: Edges4, control_radii: Radii4, inner: Edges4, inner_radii: Radii4) -> Gaps {
    let distances: Vec<f32> = outline(control, control_radii)
        .into_iter()
        .map(|p| -rounded_rect_sdf(p, inner, inner_radii))
        .collect();
    let span = |points: &[f32]| {
        (
            points.iter().cloned().fold(f32::MAX, f32::min),
            points.iter().cloned().fold(f32::MIN, f32::max),
        )
    };
    let corner = |i: usize| span(&distances[i * ARC_POINTS..(i + 1) * ARC_POINTS]);
    Gaps {
        corners: [corner(0), corner(1), corner(2), corner(3)],
        edges: span(&distances[4 * ARC_POINTS..]),
    }
}

impl Harness {
    /// The painted quads of a frame that are not the ring.
    fn non_ring(&mut self, quads: &[Quad]) -> Vec<Quad> {
        let rings = self.ring_quads(quads);
        quads
            .iter()
            .filter(|quad| !rings.iter().any(|ring| paint(ring) == paint(quad)))
            .copied()
            .collect()
    }

    fn set_offset(&mut self, offset: f32) {
        self.update_theme(|theme| theme.focus_ring_offset = px(offset));
    }

    fn stored_offset(&mut self) -> f32 {
        self.cx.update(|cx| cx.theme().focus_ring_offset.as_f32())
    }
}

/// The control's own outer edges and corner radii, taken from the stock ring
/// (offset 0), which hugs the control: the ring is the control outset by its
/// width, and each outer corner is the control's radius plus that width, square
/// corners included.
fn control_from_stock_ring(harness: &mut Harness) -> (Edges4, Radii4) {
    let s = harness.scale_factor();
    harness.set_offset(0.);
    let ring = harness.single_ring();
    (
        outset(edges(&ring), -RING_WIDTH * s),
        radii(&ring.corner_radii).map(|v| v - RING_WIDTH * s),
    )
}

/// A control's configurations by corner: every corner rounded at each stock size,
/// every corner square, and two square corners opposite two rounded ones.
const CORNERS: [(&str, fn(Button) -> Button); 6] = [
    ("medium", |b| b),
    ("small", |b| b.rounded(ButtonRounded::Small)),
    ("large", |b| b.rounded(ButtonRounded::Large)),
    ("ten px", |b| b.rounded(px(10.))),
    ("square", |b| b.rounded(ButtonRounded::None)),
    ("mixed", |b| b.rounded_tl(px(0.)).rounded_br(px(0.))),
];

/// The ring radius a corner of control radius `v` gets at `offset`, all in device
/// pixels: concentric for a rounded corner, the stock ring width alone for a
/// square one.
fn expected_ring_radius(v: f32, offset: f32, scale: f32) -> f32 {
    if v > 0. {
        v + (offset + RING_WIDTH) * scale
    } else {
        RING_WIDTH * scale
    }
}

#[test]
fn default_offset_is_zero_and_the_ring_hugs_the_control() {
    for (name, configure) in VARIANTS {
        let mut harness = Harness::new(configure);
        let s = harness.scale_factor();
        assert_eq!(harness.stored_offset(), 0., "{name}: stock offset");
        assert_eq!(
            harness.cx.update(|cx| cx.theme().focus_ring_offset()),
            px(0.),
            "{name}: stock accessor"
        );

        let unfocused = harness.draw();
        harness.focus();
        let ring = harness.single_ring();

        // Where the variant paints a quad of its own, the ring is exactly that
        // quad outset by the ring width: no gap, stock geometry.
        let control: Vec<Quad> = unfocused
            .iter()
            .copied()
            .filter(|q| !q.background.is_transparent() || q.border_color.a > 0.)
            .collect();
        for quad in &control {
            assert_edges(
                &format!("{name}: ring vs the control's own quad"),
                edges(&ring),
                outset(edges(quad), RING_WIDTH * s),
            );
            assert!(
                (ring.corner_radii.top_left.0 - (quad.corner_radii.top_left.0 + RING_WIDTH * s))
                    .abs()
                    < 0.01,
                "{name}: stock ring corner is control radius plus ring width"
            );
        }
    }
}

#[test]
fn offset_of_two_puts_the_ring_two_pixels_out_with_nothing_painted_in_the_gap() {
    for (name, configure) in VARIANTS {
        let mut harness = Harness::new(configure);
        let s = harness.scale_factor();
        harness.focus();
        let (control, _) = control_from_stock_ring(&mut harness);

        harness.set_offset(2.);
        let quads = harness.draw();
        let ring = harness.single_ring();

        // The ring's outer edge is offset + width out; its inner edge, the
        // border's inside, is exactly `offset` out from the control on every side.
        assert_edges(
            &format!("{name}: ring outer"),
            edges(&ring),
            outset(control, (2. + RING_WIDTH) * s),
        );
        assert_edges(
            &format!("{name}: ring inner"),
            outset(edges(&ring), -RING_WIDTH * s),
            outset(control, 2. * s),
        );

        // The gap is the surrounding surface: the ring quad has no fill, and no
        // other quad reaches outside the control.
        assert!(
            ring.background.is_transparent(),
            "{name}: the ring quad must not fill the gap"
        );
        for quad in harness.non_ring(&quads) {
            assert!(
                inside(edges(&quad), control),
                "{name}: a non-ring quad {:?} paints outside the control {control:?}",
                edges(&quad)
            );
        }
    }
}

/// Every variant and every corner configuration, with the gap measured against
/// the ring's inner edge: exactly the offset on every straight edge and on every
/// corner, rounded or square. (The ring used to leave `offset * sqrt(2)` at a
/// rounded corner, because its radius ignored the offset; that oracle is gone.)
#[test]
fn gap_equals_the_offset_on_every_edge_and_corner() {
    let configurations: Vec<(String, fn(Button) -> Button)> = VARIANTS
        .iter()
        .map(|(n, c)| (format!("variant {n}"), *c))
        .chain(CORNERS.iter().map(|(n, c)| (format!("corners {n}"), *c)))
        .collect();
    for (name, configure) in configurations {
        for offset in [0., 1., 2., 4.] {
            let mut harness = Harness::new(configure);
            let s = harness.scale_factor();
            harness.focus();
            let (control, control_radii) = control_from_stock_ring(&mut harness);

            harness.set_offset(offset);
            let ring = harness.single_ring();
            let inner = outset(edges(&ring), -RING_WIDTH * s);
            let inner_radii = radii(&ring.corner_radii).map(|v| v - RING_WIDTH * s);

            let measured = gaps(control, control_radii, inner, inner_radii);
            let want = offset * s;
            let (least, most) = measured.edges;
            assert!(
                least >= want - 0.02,
                "{name} offset {offset}: edge gap {least} device px is under {want}"
            );
            assert!(
                most <= want + 0.02,
                "{name} offset {offset}: edge gap {most} device px is over {want}"
            );
            for (i, (least, most)) in measured.corners.into_iter().enumerate() {
                assert!(
                    least >= want - 0.02,
                    "{name} offset {offset}: corner {i} gap {least} device px is under {want}"
                );
                assert!(
                    most <= want + 0.02,
                    "{name} offset {offset}: corner {i} gap {most} device px is over {want}"
                );
            }
        }
    }
}

#[test]
fn offset_moves_only_the_ring_quad() {
    for (name, configure) in VARIANTS {
        let mut harness = Harness::new(configure);
        harness.focus();
        let stock_quads = harness.draw();
        let stock_rest: Vec<String> = harness.non_ring(&stock_quads).iter().map(paint).collect();
        let stock_ring = harness.single_ring();

        harness.set_offset(2.);
        let quads = harness.draw();
        let rest: Vec<String> = harness.non_ring(&quads).iter().map(paint).collect();
        let ring = harness.single_ring();

        assert_eq!(rest, stock_rest, "{name}: a non-ring quad changed");
        assert_ne!(
            paint(&ring),
            paint(&stock_ring),
            "{name}: ring did not move"
        );
        assert!(same_color(ring.border_color, stock_ring.border_color));
        assert_eq!(
            format!("{:?}", ring.border_widths),
            format!("{:?}", stock_ring.border_widths),
            "{name}: the ring width must not change with the offset"
        );
    }
}

#[test]
fn unfocused_and_disabled_buttons_draw_no_ring_at_any_offset() {
    for offset in [0., 2., 5.] {
        let mut unfocused = Harness::new(|button| button);
        unfocused.set_offset(offset);
        let quads = unfocused.draw();
        assert!(unfocused.ring_quads(&quads).is_empty(), "offset {offset}");

        let mut disabled = Harness::new(|button| button.disabled(true));
        disabled.set_offset(offset);
        assert!(
            !disabled.try_focus(),
            "offset {offset}: disabled took focus"
        );
        let quads = disabled.draw();
        assert!(disabled.ring_quads(&quads).is_empty(), "offset {offset}");

        // The focusable twin still gets its ring, offset applied.
        let mut enabled = Harness::new(|button| button);
        enabled.set_offset(offset);
        enabled.focus();
        let quads = enabled.draw();
        assert_eq!(enabled.ring_quads(&quads).len(), 1, "offset {offset}");
    }
}

#[test]
fn offset_does_not_touch_ring_color_or_focus_behavior() {
    let mut harness = Harness::new(|button| button);
    harness.set_offset(2.);

    // Stock color, offset applied.
    harness.focus();
    let ring = harness.single_ring();
    let stock = harness.ring_color().alpha(STOCK_RING_ALPHA);
    assert!(same_color(ring.border_color, stock));

    // Color override, offset applied.
    harness.update_theme(|theme| theme.focus_ring = Some(override_color()));
    let ring = harness.single_ring();
    assert!(same_color(ring.border_color, override_color()));

    // Focus moves in and out as before.
    harness.blur();
    assert!(!harness.has_focus());
    let quads = harness.draw();
    assert!(harness.ring_quads(&quads).is_empty());
    harness.focus();
    assert!(harness.has_focus());
    let quads = harness.draw();
    assert_eq!(harness.ring_quads(&quads).len(), 1);
}

#[test]
fn ring_with_an_offset_stays_inside_its_content_mask() {
    let mut harness = Harness::new(|button| button);
    harness.focus();
    harness.set_offset(2.);
    let ring = harness.single_ring();
    let mask = ring.content_mask.bounds;
    let mask_edges = [
        mask.origin.x.0,
        mask.origin.y.0,
        mask.origin.x.0 + mask.size.width.0,
        mask.origin.y.0 + mask.size.height.0,
    ];
    let e = edges(&ring);
    assert!(
        e[0] >= mask_edges[0]
            && e[1] >= mask_edges[1]
            && e[2] <= mask_edges[2]
            && e[3] <= mask_edges[3],
        "ring {e:?} reaches outside its mask {mask_edges:?}"
    );
}

#[test]
fn offset_follows_live_theme_changes_and_resets_on_removal() {
    let mut harness = Harness::new(|button| button);
    harness.focus();
    let s = harness.scale_factor();
    let (control, _) = control_from_stock_ring(&mut harness);
    let inner_gap = |harness: &mut Harness| {
        let ring = harness.single_ring();
        let inner = outset(edges(&ring), -RING_WIDTH * s);
        (
            control[0] - inner[0],
            control[1] - inner[1],
            inner[2] - control[2],
            inner[3] - control[3],
        )
    };

    // Programmatic route: 0 -> 2 -> 0.
    assert_gap("stock", inner_gap(&mut harness), 0.);
    harness.set_offset(2.);
    assert_gap("set to 2", inner_gap(&mut harness), 2. * s);
    harness.set_offset(0.);
    assert_gap("set back to 0", inner_gap(&mut harness), 0.);

    // Config route: a theme that sets it, then one that does not.
    harness.apply_config_with("dark", serde_json::json!({}), Some(serde_json::json!(3)));
    assert_eq!(harness.stored_offset(), 3.);
    assert_gap("config 3", inner_gap(&mut harness), 3. * s);
    harness.apply_config_with("dark", serde_json::json!({}), None);
    assert_eq!(
        harness.stored_offset(),
        0.,
        "a theme without the key resets it"
    );
    assert_gap("config removed", inner_gap(&mut harness), 0.);

    // The real dark -> light switch must not carry the dark theme's gap over.
    harness.apply_config_with("dark", serde_json::json!({}), Some(serde_json::json!(2)));
    assert_eq!(harness.stored_offset(), 2.);
    harness
        .cx
        .update(|cx| Theme::change(ThemeMode::Light, None, cx));
    assert!(harness.cx.update(|cx| !cx.theme().is_dark()));
    assert_eq!(harness.stored_offset(), 0., "light theme sets no offset");
    assert_gap("after dark to light", inner_gap(&mut harness), 0.);

    // Fractional values are honoured as authored.
    harness.apply_config_with("light", serde_json::json!({}), Some(serde_json::json!(2.5)));
    assert_gap("config 2.5", inner_gap(&mut harness), 2.5 * s);
}

#[test]
fn invalid_offsets_never_reach_geometry() {
    let mut harness = Harness::new(|button| button);
    harness.focus();
    let stock = harness.single_ring();

    // Config route: stored as the documented fallback, 0.
    for bad in [-4., f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut config = ThemeConfig::default();
        config.name = "Bad Offset".into();
        config.mode = ThemeMode::Light;
        config.focus_ring_offset = Some(bad);
        harness.update_theme(|theme| theme.apply_config(&Rc::new(config)));
        assert_eq!(
            harness.stored_offset(),
            0.,
            "config offset {bad} must fall back to 0"
        );
        assert_eq!(
            geometry(&harness.single_ring()),
            geometry(&stock),
            "config offset {bad}"
        );
    }
    // A JSON number cannot be NaN, but a negative one can be written.
    harness.apply_config_with(
        "light",
        serde_json::json!({}),
        Some(serde_json::json!(-1.5)),
    );
    assert_eq!(harness.stored_offset(), 0.);

    // Programmatic route: the field is public, so the accessor the Button reads
    // must hold the same line.
    for bad in [-4., f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        harness.set_offset(bad);
        assert_eq!(
            harness.cx.update(|cx| cx.theme().focus_ring_offset()),
            px(0.),
            "field {bad} must read as 0"
        );
        let ring = harness.single_ring();
        assert_eq!(
            geometry(&ring),
            geometry(&stock),
            "field {bad} reached geometry"
        );
        assert!(edges(&ring).iter().all(|v| v.is_finite()));
    }
}

#[test]
fn schema_exposes_the_offset_and_the_checked_in_file_matches() {
    fn has_key(value: &serde_json::Value, key: &str) -> bool {
        match value {
            serde_json::Value::Object(map) => {
                map.contains_key(key) || map.values().any(|v| has_key(v, key))
            }
            serde_json::Value::Array(items) => items.iter().any(|v| has_key(v, key)),
            _ => false,
        }
    }
    let generated = serde_json::to_value(schema_for!(ThemeConfig)).unwrap();
    assert!(has_key(&generated, "focus.ring_offset"), "schemars output");
    let checked_in: serde_json::Value =
        serde_json::from_str(include_str!("../../../../.theme-schema.json")).unwrap();
    assert!(
        has_key(&checked_in, "focus.ring_offset"),
        ".theme-schema.json"
    );
    // The theme object itself (de)serializes without the new field, as before.
    let theme = serde_json::to_value(Theme::default()).unwrap();
    let mut legacy = theme.clone();
    legacy.as_object_mut().unwrap().remove("focus_ring_offset");
    let back: Theme = serde_json::from_value(legacy).unwrap();
    assert_eq!(back.focus_ring_offset, px(0.));
}

// ---------------------------------------------------------------------------
// Concentric corners: the ring's corner radius is the control's radius plus the
// offset plus the ring width on every rounded corner, and the stock radius plus
// the ring width alone on a square one. At offset 0 the two agree, so the stock
// ring is untouched.
// ---------------------------------------------------------------------------

/// The painted quad with the largest area: the control's own quad in an
/// unfocused frame.
fn largest_quad(quads: &[Quad]) -> Quad {
    let area = |q: &Quad| q.bounds.size.width.0 * q.bounds.size.height.0;
    quads
        .iter()
        .copied()
        .max_by(|a, b| area(a).total_cmp(&area(b)))
        .expect("the control painted no quad")
}

fn assert_radii(what: &str, got: Radii4, want: Radii4) {
    for (i, (g, w)) in got.iter().zip(want.iter()).enumerate() {
        assert!(
            (g - w).abs() < 0.01,
            "{what}: corner {i} radius {g} differs from {w} (all: {got:?} vs {want:?})"
        );
    }
}

#[test]
fn ring_corner_radius_is_concentric_for_every_rounded_corner() {
    for (name, configure) in CORNERS {
        for offset in [0., 1., 2., 4.] {
            let mut harness = Harness::new(configure);
            let s = harness.scale_factor();
            // The default variant paints a quad of its own, so the control's radii are
            // what was painted, not something derived from the ring under test.
            let control = largest_quad(&harness.draw());
            let control_radii = radii(&control.corner_radii);
            match name {
                "square" => assert!(control_radii.iter().all(|v| *v == 0.), "{name}: fixture"),
                "mixed" => assert!(
                    control_radii[0] == 0.
                        && control_radii[2] == 0.
                        && control_radii[1] > 0.
                        && control_radii[3] > 0.,
                    "{name}: fixture is not two square and two rounded corners: {control_radii:?}"
                ),
                _ => assert!(control_radii.iter().all(|v| *v > 0.), "{name}: fixture"),
            }

            harness.focus();
            harness.set_offset(offset);
            let ring = harness.single_ring();
            assert_radii(
                &format!("corners {name} offset {offset}"),
                radii(&ring.corner_radii),
                control_radii.map(|v| expected_ring_radius(v, offset, s)),
            );
        }
    }
}

#[test]
fn square_corners_keep_the_stock_ring_radius_at_every_offset() {
    for (name, configure) in [CORNERS[4], CORNERS[5]] {
        let mut harness = Harness::new(configure);
        let s = harness.scale_factor();
        let control_radii = radii(&largest_quad(&harness.draw()).corner_radii);
        harness.focus();
        harness.set_offset(0.);
        let stock = radii(&harness.single_ring().corner_radii);

        for offset in [0., 2., 4.] {
            harness.set_offset(offset);
            let got = radii(&harness.single_ring().corner_radii);
            for i in 0..4 {
                if control_radii[i] == 0. {
                    // The old outer radius: the ring width alone, whatever the offset.
                    assert!(
                        (got[i] - RING_WIDTH * s).abs() < 0.01 && (got[i] - stock[i]).abs() < 0.01,
                        "{name} offset {offset}: square corner {i} ring radius {} must stay {}",
                        got[i],
                        RING_WIDTH * s
                    );
                } else {
                    assert!(
                        (got[i] - (stock[i] + offset * s)).abs() < 0.01,
                        "{name} offset {offset}: rounded corner {i} ring radius {} must be the stock {} plus the offset",
                        got[i],
                        stock[i]
                    );
                }
            }
        }
    }
}

#[test]
fn offset_zero_radii_match_the_stock_golden_values() {
    // Written out by hand from the helper as it was before the offset existed: the ring's
    // corner radius was the control's radius plus the 1.5px ring width, square corners
    // included. These are not recomputed from the code under test.
    let cases: [(&str, fn(Button) -> Button, f32); 5] = [
        ("medium", |b| b, 6. + 1.5),
        ("small", |b| b.rounded(ButtonRounded::Small), 3. + 1.5),
        ("large", |b| b.rounded(ButtonRounded::Large), 12. + 1.5),
        ("ten px", |b| b.rounded(px(10.)), 10. + 1.5),
        ("square", |b| b.rounded(ButtonRounded::None), 0. + 1.5),
    ];
    for (name, configure, logical) in cases {
        let mut harness = Harness::new(configure);
        let s = harness.scale_factor();
        assert_eq!(
            harness.cx.update(|cx| cx.theme().radius),
            px(6.),
            "the golden values assume the stock theme radius"
        );
        let control = largest_quad(&harness.draw());
        harness.focus();
        let ring = harness.single_ring();

        assert_radii(
            &format!("{name}: stock golden ring radius {logical}px"),
            radii(&ring.corner_radii),
            [logical * s; 4],
        );
        assert_edges(
            &format!("{name}: stock ring bounds"),
            edges(&ring),
            outset(edges(&control), RING_WIDTH * s),
        );
    }
}

#[test]
fn ring_corners_follow_live_offset_changes_and_resets() {
    let mut harness = Harness::new(|button| button.rounded_tl(px(0.)).rounded_br(px(0.)));
    let s = harness.scale_factor();
    let control_radii = radii(&largest_quad(&harness.draw()).corner_radii);
    assert!(control_radii[0] == 0. && control_radii[1] > 0., "fixture");
    harness.focus();

    let check = |harness: &mut Harness, what: &str, offset: f32| {
        assert_eq!(harness.stored_offset(), offset, "{what}: stored offset");
        assert_radii(
            what,
            radii(&harness.single_ring().corner_radii),
            control_radii.map(|v| expected_ring_radius(v, offset, s)),
        );
    };

    // Programmatic route.
    check(&mut harness, "stock", 0.);
    harness.set_offset(2.);
    check(&mut harness, "set to 2", 2.);
    harness.set_offset(0.);
    check(&mut harness, "set back to 0", 0.);

    // Config route: a theme that sets it, then one that does not.
    harness.apply_config_with("dark", serde_json::json!({}), Some(serde_json::json!(3)));
    check(&mut harness, "config 3", 3.);
    harness.apply_config_with("dark", serde_json::json!({}), None);
    check(&mut harness, "config removed", 0.);

    // The real dark -> light switch must not carry the dark theme's gap over.
    harness.apply_config_with("dark", serde_json::json!({}), Some(serde_json::json!(2)));
    check(&mut harness, "dark config 2", 2.);
    harness
        .cx
        .update(|cx| Theme::change(ThemeMode::Light, None, cx));
    check(&mut harness, "after dark to light", 0.);

    // Focus behavior is unchanged: blurred draws no ring at any offset, and a disabled
    // button never takes focus.
    harness.set_offset(2.);
    harness.blur();
    let quads = harness.draw();
    assert!(harness.ring_quads(&quads).is_empty(), "blurred");
    let mut disabled = Harness::new(|button| button.disabled(true));
    disabled.set_offset(2.);
    assert!(!disabled.try_focus(), "disabled took focus");
    let quads = disabled.draw();
    assert!(disabled.ring_quads(&quads).is_empty(), "disabled");
}

/// Checkbox and Radio mount their ring through the same helper with a fixed 2px
/// margin, on a label row rounded at half the theme radius. Their ring keeps its
/// edges and gains the concentric corner: the corner radius grows by exactly the 2px
/// margin. This pins that impact. The root is given an opaque fill through the
/// ordinary `Styled::bg`, so it paints a quad of its own: the unfocused frame's root
/// quad is the actual laid-out, styled and painted root, and the expected ring is
/// measured against it, never against the ring itself. The fixture size and origin
/// are asserted on that quad independently.
#[test]
fn checkbox_and_radio_rings_keep_their_edges_and_become_concentric() {
    for (name, control) in [("checkbox", Control::Checkbox), ("radio", Control::Radio)] {
        let mut harness = Harness::open(ControlHost { control });
        let s = harness.scale_factor();

        // The actual root: the one quad painted with the root fill.
        let unfocused = harness.draw();
        let want_fill = format!("{:?}", gpui::Background::from(root_fill()));
        let roots: Vec<Quad> = unfocused
            .iter()
            .copied()
            .filter(|quad| format!("{:?}", quad.background) == want_fill)
            .collect();
        assert_eq!(
            roots.len(),
            1,
            "{name}: expected exactly one root quad, painted: {unfocused:#?}"
        );
        let root = edges(&roots[0]);
        // The fixture, checked against what was actually laid out: the root is the
        // configured size, mounted at the host padding.
        assert_edges(
            &format!("{name}: mounted root"),
            root,
            [
                CONTROL_PAD * s,
                CONTROL_PAD * s,
                (CONTROL_PAD + CONTROL_W) * s,
                (CONTROL_PAD + CONTROL_H) * s,
            ],
        );
        // Both roots are `.rounded(theme.radius * 0.5)`: the configured radius, and the
        // radius the root quad was actually painted with.
        let configured = harness.cx.update(|cx| cx.theme().radius.as_f32()) * 0.5 * s;
        assert!(configured > 0., "{name}: fixture needs a rounded root");
        let root_radii = radii(&roots[0].corner_radii);
        assert_radii(&format!("{name}: root"), root_radii, [configured; 4]);

        harness.focus();
        let ring = harness.single_ring();
        let margin = 2.;
        assert_edges(
            &format!("{name}: ring edges are the root outset by margin + width"),
            edges(&ring),
            outset(root, (margin + RING_WIDTH) * s),
        );
        let stock_before = root_radii[0] + RING_WIDTH * s;
        assert_radii(
            &format!("{name}: concentric ring radius"),
            radii(&ring.corner_radii),
            root_radii.map(|v| v + (margin + RING_WIDTH) * s),
        );
        assert!(
            (radii(&ring.corner_radii)[0] - stock_before - margin * s).abs() < 0.01,
            "{name}: the corner radius grows by exactly the 2px margin over the old {stock_before}"
        );

        // The gap is the margin all the way round, corners included.
        let inner = outset(edges(&ring), -RING_WIDTH * s);
        let inner_radii = radii(&ring.corner_radii).map(|v| v - RING_WIDTH * s);
        let measured = gaps(root, root_radii, inner, inner_radii);
        for (i, (least, most)) in measured.corners.into_iter().enumerate() {
            assert!(
                (least - margin * s).abs() < 0.02 && (most - margin * s).abs() < 0.02,
                "{name}: corner {i} gap {least}..{most} device px is not {}",
                margin * s
            );
        }
        assert!(
            (measured.edges.0 - margin * s).abs() < 0.02
                && (measured.edges.1 - margin * s).abs() < 0.02,
            "{name}: edge gap {:?} device px is not {}",
            measured.edges,
            margin * s
        );

        // Their margin is fixed: the theme offset belongs to Button and changes nothing here.
        harness.set_offset(4.);
        let after = harness.single_ring();
        assert_eq!(geometry(&after), geometry(&ring), "{name}: theme offset");
    }
}

// ---------------------------------------------------------------------------
// `Button::no_focus_ring`: the opt-out is default-preserving. Without the call the
// ring is drawn exactly as before; with it, a focused button draws no ring and
// nothing else about the frame changes.
// ---------------------------------------------------------------------------

use std::sync::atomic::{AtomicBool, Ordering};

use gpui::prelude::FluentBuilder as _;

use crate::menu::DropdownMenu as _;

const OPT_OUT_VARIANTS: [(&str, fn(Button) -> Button); 6] = [
    ("default", |b| b.no_focus_ring()),
    ("primary", |b| b.primary().no_focus_ring()),
    ("secondary", |b| b.secondary().no_focus_ring()),
    ("danger", |b| b.danger().no_focus_ring()),
    ("ghost", |b| b.ghost().no_focus_ring()),
    ("selected", |b| b.selected(true).no_focus_ring()),
];

/// Every painted quad of a frame, as text: bounds, fills, border, radii and widths.
fn painted(quads: &[Quad]) -> Vec<String> {
    quads.iter().map(paint).collect()
}

/// Root view for the live-switch tests: one `Button` whose opt-out is read from a flag on
/// every frame, optionally behind a dropdown menu (the shape of an always-enabled
/// chevron). Switching the flag never touches the window's focus.
struct OptOutHost {
    opt_out: Arc<AtomicBool>,
    menu: bool,
}

impl Render for OptOutHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let button = Button::new(BUTTON_ID)
            .w(px(96.))
            .h(px(32.))
            .when(self.opt_out.load(Ordering::SeqCst), |b| b.no_focus_ring());
        let host = div().p(px(20.));
        if self.menu {
            host.child(button.dropdown_menu(|menu, _, _| menu))
        } else {
            host.child(button)
        }
    }
}

fn opt_out_host(opt_out: bool, menu: bool) -> (Harness, Arc<AtomicBool>) {
    let flag = Arc::new(AtomicBool::new(opt_out));
    let harness = Harness::open(OptOutHost {
        opt_out: flag.clone(),
        menu,
    });
    (harness, flag)
}

#[test]
fn default_button_still_draws_the_ring_and_no_focus_ring_draws_none() {
    for ((name, stock), (_, opted)) in VARIANTS.into_iter().zip(OPT_OUT_VARIANTS) {
        let mut default = Harness::new(stock);
        default.focus();
        let default_focused = default.draw();
        assert_eq!(
            default.ring_quads(&default_focused).len(),
            1,
            "{name}: a button that never called no_focus_ring lost its ring"
        );

        let mut opt_out = Harness::new(opted);
        let opt_out_unfocused = opt_out.draw();
        assert!(
            opt_out.ring_quads(&opt_out_unfocused).is_empty(),
            "{name}: ring drawn before focus"
        );
        opt_out.focus();
        assert!(
            opt_out.has_focus(),
            "{name}: the opt-out button must still take focus"
        );
        let opt_out_focused = opt_out.draw();
        assert!(
            opt_out.ring_quads(&opt_out_focused).is_empty(),
            "{name}: no_focus_ring still drew a ring: {opt_out_focused:#?}"
        );
        // Nothing but the ring is different: the opt-out frame is the default
        // frame with the ring quad removed, and focus changes nothing else.
        assert_eq!(
            painted(&opt_out_focused),
            painted(&default.non_ring(&default_focused)),
            "{name}: no_focus_ring changed more than the ring"
        );
        assert_eq!(
            painted(&opt_out_focused),
            painted(&opt_out_unfocused),
            "{name}: focus alone changed the opt-out button's paint"
        );
    }
}

#[test]
fn no_focus_ring_ignores_the_theme_ring_color_and_offset() {
    for (color, offset) in [
        (None, 0.),
        (Some(override_color()), 0.),
        (Some(override_color()), 2.),
    ] {
        let mut default = Harness::new(|b| b);
        let mut opt_out = Harness::new(|b| b.no_focus_ring());
        for harness in [&mut default, &mut opt_out] {
            harness.update_theme(|theme| {
                theme.focus_ring = color;
                theme.focus_ring_offset = px(offset);
            });
            harness.focus();
        }
        let default_quads = default.draw();
        assert_eq!(
            default.ring_quads(&default_quads).len(),
            1,
            "offset {offset}: the default button lost its ring"
        );
        let opt_out_quads = opt_out.draw();
        assert!(
            opt_out.ring_quads(&opt_out_quads).is_empty(),
            "offset {offset}: no_focus_ring drew a ring"
        );
    }
}

#[test]
fn switching_the_opt_out_while_focused_adds_and_removes_only_the_ring() {
    for menu in [false, true] {
        let (mut harness, flag) = opt_out_host(false, menu);
        harness.focus();
        let with_ring = harness.draw();
        assert_eq!(
            harness.ring_quads(&with_ring).len(),
            1,
            "menu={menu}: the default button has no ring when focused"
        );

        flag.store(true, Ordering::SeqCst);
        let without_ring = harness.draw();
        assert!(
            harness.has_focus(),
            "menu={menu}: focus moved with the opt-out"
        );
        assert!(
            harness.ring_quads(&without_ring).is_empty(),
            "menu={menu}: the ring survived the opt-out while focused"
        );
        assert_eq!(
            painted(&without_ring),
            painted(&harness.non_ring(&with_ring)),
            "menu={menu}: the opt-out changed more than the ring"
        );

        flag.store(false, Ordering::SeqCst);
        let back = harness.draw();
        assert!(
            harness.has_focus(),
            "menu={menu}: focus lost when the ring came back"
        );
        assert_eq!(
            painted(&back),
            painted(&with_ring),
            "menu={menu}: the ring did not come back identically"
        );
    }
}

#[test]
fn opt_out_from_the_start_then_cleared_while_focused_draws_the_ring() {
    for menu in [false, true] {
        let (mut harness, flag) = opt_out_host(true, menu);
        harness.focus();
        let opted = harness.draw();
        assert!(
            harness.ring_quads(&opted).is_empty(),
            "menu={menu}: a button built with the opt-out drew a ring"
        );
        flag.store(false, Ordering::SeqCst);
        let default = harness.draw();
        assert_eq!(
            harness.ring_quads(&default).len(),
            1,
            "menu={menu}: clearing the opt-out did not restore the ring"
        );
        assert_eq!(
            painted(&harness.non_ring(&default)),
            painted(&opted),
            "menu={menu}: restoring the ring changed something else"
        );
    }
}
