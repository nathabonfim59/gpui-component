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
    AnyWindowHandle, AppContext as _, Context, DevicePixels, HeadlessAppContext, Hsla, IntoElement,
    NoopTextSystem, ParentElement as _, PlatformAtlas, PlatformHeadlessRenderer, Quad, Render,
    Scene, Size, Styled as _, Window, div, hsla, px, size,
};
use schemars::schema_for;

use crate::{
    ActiveTheme as _, Disableable as _, Selectable as _, Theme, ThemeConfig, ThemeMode,
    button::{Button, ButtonVariants as _},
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

struct Harness {
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
    quads: Arc<Mutex<Vec<Quad>>>,
}

impl Harness {
    fn new(configure: fn(Button) -> Button) -> Self {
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
            .open_window(size(px(200.), px(100.)), move |_, cx| {
                cx.new(|_| RingHost { configure })
            })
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

/// Signed distance from `p` to a rounded rectangle, negative inside.
fn rounded_rect_sdf(p: (f32, f32), e: Edges4, radius: f32) -> f32 {
    let (cx, cy) = ((e[0] + e[2]) / 2., (e[1] + e[3]) / 2.);
    let (hx, hy) = ((e[2] - e[0]) / 2., (e[3] - e[1]) / 2.);
    let qx = (p.0 - cx).abs() - hx + radius;
    let qy = (p.1 - cy).abs() - hy + radius;
    qx.max(0.).hypot(qy.max(0.)) + qx.max(qy).min(0.) - radius
}

/// Points along the outline of a rounded rectangle: the four corner arcs and
/// the four straight edges.
fn outline(e: Edges4, radius: f32) -> Vec<(f32, f32)> {
    const STEPS: usize = 64;
    let r = radius.min((e[2] - e[0]) / 2.).min((e[3] - e[1]) / 2.);
    let mut points = Vec::new();
    let arcs = [
        (e[0] + r, e[1] + r, 180.),
        (e[2] - r, e[1] + r, 270.),
        (e[2] - r, e[3] - r, 0.),
        (e[0] + r, e[3] - r, 90.),
    ];
    for (cx, cy, start) in arcs {
        for i in 0..=STEPS {
            let angle = (start + 90. * i as f32 / STEPS as f32).to_radians();
            points.push((cx + r * angle.cos(), cy + r * angle.sin()));
        }
    }
    for i in 0..=STEPS {
        let t = i as f32 / STEPS as f32;
        let x = e[0] + r + t * (e[2] - e[0] - 2. * r);
        let y = e[1] + r + t * (e[3] - e[1] - 2. * r);
        points.extend([(x, e[1]), (x, e[3]), (e[0], y), (e[2], y)]);
    }
    points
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

/// The control's own outer edges and corner radius, taken from the stock ring
/// (offset 0), which hugs the control: the ring is the control outset by its
/// width, and its outer corner is the control's radius plus that width.
fn control_from_stock_ring(harness: &mut Harness) -> (Edges4, f32) {
    let s = harness.scale_factor();
    harness.set_offset(0.);
    let ring = harness.single_ring();
    (
        outset(edges(&ring), -RING_WIDTH * s),
        ring.corner_radii.top_left.0 - RING_WIDTH * s,
    )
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

#[test]
fn gap_is_at_least_the_offset_on_every_edge_and_corner() {
    for (name, configure) in VARIANTS {
        for offset in [0., 1., 2., 4.] {
            let mut harness = Harness::new(configure);
            let s = harness.scale_factor();
            harness.focus();
            let (control, control_radius) = control_from_stock_ring(&mut harness);

            harness.set_offset(offset);
            let ring = harness.single_ring();
            let inner = outset(edges(&ring), -RING_WIDTH * s);
            let inner_radius = ring.corner_radii.top_left.0 - RING_WIDTH * s;

            // Distance from every point of the control's outline to the ring's
            // inner outline: the least of them is the visible gap.
            let gaps: Vec<f32> = outline(control, control_radius)
                .into_iter()
                .map(|p| -rounded_rect_sdf(p, inner, inner_radius))
                .collect();
            let least = gaps.iter().cloned().fold(f32::MAX, f32::min);
            let most = gaps.iter().cloned().fold(f32::MIN, f32::max);
            assert!(
                least >= offset * s - 0.02,
                "{name} offset {offset}: gap {least} device px is under {}",
                offset * s
            );
            // The helper rounds the ring's corner at the control's radius plus
            // the ring width, not plus the offset, so the gap opens toward the
            // corners: at most offset * sqrt(2) on the diagonal.
            assert!(
                most <= offset * s * std::f32::consts::SQRT_2 + 0.05,
                "{name} offset {offset}: corner gap {most} device px is wider than the diagonal"
            );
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
