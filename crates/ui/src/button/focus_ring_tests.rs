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
