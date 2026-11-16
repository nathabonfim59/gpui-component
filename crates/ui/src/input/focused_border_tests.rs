//! Tests for the focused edge of a field (`StyledExt::focused_border`), through a real `Input` and a real
//! `Select` rendered in a headless window.
//!
//! What is recorded: the scene's quads and shadows, which is where the field's border, fill and shadow are
//! painted, and a count of every other primitive list. A "frame" is exactly that recorded scene compared as
//! `Debug` text (every field of every quad), never an image; the dummy images `render_to_image` returns are
//! never compared. The `Input` is empty, and the `Select` may lay out its default localized placeholder
//! (`Select::render_placeholder`). The adapter records no glyph or icon: `NoopTextSystem` gives no glyph a
//! raster box and the atlas stores nothing, so no label, caret glyph or icon sprite is in the recorded scene,
//! and every draw asserts the other primitive lists are empty; that is the limit of what is proven. Nothing
//! here proves real font metrics, glyph shapes or pixels, or how the edge looks against any surface.
//!
//! Frames are compared raw, except where the override changes the edge color: there the frame with the
//! override is compared with the default frame whose edge quad is given the override color, and only the
//! never-drawn alpha-0 RGB GPUI stores beside a color is zeroed (`visible_identity`): a solid `background`
//! whose alpha is exactly 0 and a `border_color` whose alpha is exactly 0 are never drawn, so their RGB is
//! invisible metadata. Anything with a non-zero alpha is left exactly as it is.
//!
//! The host is wrapped in a real `Root` (`bordered(false)`, so no client-side window border is drawn): a
//! focused `Input` records itself on the `Root` (`Root::read` / `Root::update`) and panics without one. The
//! `Root` adds one fill quad (its background, no border) to every frame, the same in every frame compared.
//!
//! The headless window has one fixed scale factor, read from the window and used as it is; no other scale
//! is exercised. The popup of an open `Select` is not exercised.

use std::{
    cell::Cell,
    rc::Rc,
    sync::{Arc, Mutex},
};

use gpui::{
    AnyWindowHandle, AppContext as _, Background, Context, DevicePixels, Entity, Focusable as _,
    HeadlessAppContext, Hsla, IntoElement, NoopTextSystem, ParentElement as _, PlatformAtlas,
    PlatformHeadlessRenderer, Quad, Render, Scene, Size, Styled as _, Window, div, hsla, px, size,
};

use crate::{
    ActiveTheme as _, Root, Theme,
    input::{Input, InputState},
    searchable_list::SearchableVec,
    select::{Select, SelectState},
};

/// The width of the field's edge: `border_1`.
const EDGE_WIDTH: f32 = 1.;

type Items = SearchableVec<&'static str>;

/// A color nothing in the stock theme uses, with an alpha that is not 1: if the painted edge color were
/// dimmed, premultiplied or re-quantized anywhere, it would no longer equal this.
fn sentinel() -> Hsla {
    hsla(0.08, 0.9, 0.5, 0.8)
}

/// An atlas that stores nothing: no glyph or icon sprite is recorded.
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

/// What one draw recorded.
#[derive(Clone, Default)]
struct Frame {
    quads: Vec<Quad>,
    /// `Debug` of each shadow of the scene (`Scene::shadows` is a list of its own).
    shadows: Vec<String>,
    /// How many primitives of every other kind (paths, underlines, sprites, surfaces) were drawn.
    other_primitives: usize,
}

impl Frame {
    /// The whole recorded scene as text: every field of every quad and shadow, in order.
    fn identity(&self) -> String {
        format!(
            "{:#?}\n{:#?}\nother primitives: {}",
            self.quads, self.shadows, self.other_primitives
        )
    }
}

/// Records the scene of the most recent draw instead of rendering it.
struct SceneRecorder {
    frame: Arc<Mutex<Frame>>,
}

impl SceneRecorder {
    /// Fails when the log is poisoned: a stale scene must never be read back as the frame just drawn.
    fn record(&self, scene: &Scene) -> anyhow::Result<()> {
        let mut frame = self
            .frame
            .lock()
            .map_err(|_| anyhow::anyhow!("frame log mutex poisoned"))?;
        *frame = Frame {
            quads: scene.quads.clone(),
            shadows: scene.shadows.iter().map(|s| format!("{s:?}")).collect(),
            other_primitives: scene.paths.len()
                + scene.underlines.len()
                + scene.monochrome_sprites.len()
                + scene.subpixel_sprites.len()
                + scene.polychrome_sprites.len()
                + scene.surfaces.len(),
        };
        Ok(())
    }
}

impl PlatformHeadlessRenderer for SceneRecorder {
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

/// Which field the host draws.
#[derive(Clone, Copy)]
enum Kind {
    Input,
    Select,
}

/// The host-side flags of the field: every one of them suppresses the focused edge.
#[derive(Clone, Copy)]
struct Flags {
    disabled: bool,
    appearance: bool,
    bordered: bool,
    focus_bordered: bool,
}

impl Flags {
    fn stock() -> Self {
        Self {
            disabled: false,
            appearance: true,
            bordered: true,
            focus_bordered: true,
        }
    }
}

/// Root view: the one field of `kind`, and nothing else.
struct Host {
    kind: Kind,
    flags: Rc<Cell<Flags>>,
    input: Entity<InputState>,
    select: Entity<SelectState<Items>>,
}

impl Render for Host {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let flags = self.flags.get();
        let field = match self.kind {
            Kind::Input => Input::new(&self.input)
                .disabled(flags.disabled)
                .appearance(flags.appearance)
                .bordered(flags.bordered)
                .focus_bordered(flags.focus_bordered)
                .into_any_element(),
            Kind::Select => Select::new(&self.select)
                .disabled(flags.disabled)
                .into_any_element(),
        };
        div().w(px(200.)).p(px(10.)).child(field)
    }
}

/// The theme values the assertions are written against, read once from the real theme.
struct Stock {
    input: Hsla,
    ring: Hsla,
    focus_ring: Option<Hsla>,
}

struct Harness {
    // Rust drops fields in declaration order. The two state handles are strong `Entity` handles and `cx` owns
    // the app whose leak detector panics at drop for any handle still alive, so the handles are declared
    // BEFORE `cx`: they are released while the app is still alive and the detector sees nothing left.
    input: Entity<InputState>,
    select: Entity<SelectState<Items>>,
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
    frame: Arc<Mutex<Frame>>,
    flags: Rc<Cell<Flags>>,
    kind: Kind,
}

impl Harness {
    fn new(kind: Kind) -> Self {
        let frame = Arc::new(Mutex::new(Frame::default()));
        let recorder_frame = frame.clone();
        let mut cx = HeadlessAppContext::with_platform(
            Arc::new(NoopTextSystem::new()),
            Arc::new(()),
            move || {
                Some(Box::new(SceneRecorder {
                    frame: recorder_frame.clone(),
                }) as Box<dyn PlatformHeadlessRenderer>)
            },
        );
        cx.update(crate::init);

        let flags = Rc::new(Cell::new(Flags::stock()));
        let host_flags = flags.clone();
        type Slot = Rc<Cell<Option<(Entity<InputState>, Entity<SelectState<Items>>)>>>;
        let slot: Slot = Rc::new(Cell::new(None));
        let build_slot = slot.clone();
        let window = cx
            .open_window(size(px(300.), px(120.)), move |window, cx| {
                let input = cx.new(|cx| InputState::new(window, cx));
                let select = cx.new(|cx| {
                    SelectState::new(SearchableVec::new(vec!["Rust", "Go"]), None, window, cx)
                });
                build_slot.set(Some((input.clone(), select.clone())));
                let host = cx.new(|_| Host {
                    kind,
                    flags: host_flags,
                    input,
                    select,
                });
                cx.new(|cx| Root::new(host, window, cx).bordered(false))
            })
            .unwrap();
        let (input, select) = slot.take().expect("the window built its field states");
        let mut harness = Self {
            input,
            select,
            cx,
            window: window.into(),
            frame,
            flags,
            kind,
        };
        // First frame: registers the focus handles.
        harness.draw();
        harness
    }

    /// Draw a frame and return what it recorded. The other primitive lists must be empty: the adapter
    /// records no glyph or sprite.
    fn draw(&mut self) -> Frame {
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.draw(cx).clear();
                window.render_to_image().map(|_| ())
            })
            .and_then(|drawn| drawn)
            .unwrap();
        let frame = self.frame.lock().unwrap().clone();
        assert_eq!(
            frame.other_primitives, 0,
            "the glyphless fixture drew a primitive that is not a quad or a shadow"
        );
        frame
    }

    fn set_flags(&mut self, flags: Flags) {
        self.flags.set(flags);
    }

    fn set_focus_ring(&mut self, color: Option<Hsla>) {
        self.cx
            .update(|cx| Theme::global_mut(cx).focus_ring = color);
    }

    fn scale(&mut self) -> f32 {
        self.cx
            .update_window(self.window, |_, window, _| window.scale_factor())
            .unwrap()
    }

    fn stock(&mut self) -> Stock {
        self.cx.update(|cx| {
            let theme = cx.theme();
            Stock {
                input: theme.input,
                ring: theme.ring,
                focus_ring: theme.focus_ring,
            }
        })
    }

    /// Give the field the keyboard focus, as a Tab or a click does, and assert that it holds it.
    fn focus(&mut self) {
        let kind = self.kind;
        let input = self.input.clone();
        let select = self.select.clone();
        let focused = self
            .cx
            .update_window(self.window, |_, window, cx| {
                let handle = match kind {
                    Kind::Input => input.read(cx).focus_handle(cx),
                    Kind::Select => select.read(cx).focus_handle(cx),
                };
                handle.focus(window, cx);
                handle.is_focused(window)
            })
            .unwrap();
        assert!(focused, "the field did not take the focus");
        // One settling frame, so the frames a test compares are both drawn with the focus already in place.
        self.draw();
    }
}

/// The quads that are a field's edge: a border `EDGE_WIDTH` wide on every side with a color that is drawn
/// (alpha above 0). The fill quad has no border and the focus ring of a button is not in these fixtures.
fn edges(frame: &Frame, scale: f32) -> Vec<Quad> {
    frame
        .quads
        .iter()
        .filter(|quad| {
            let w = quad.border_widths;
            quad.border_color.a > 0.
                && [w.top, w.right, w.bottom, w.left]
                    .iter()
                    .all(|v| (v.0 - EDGE_WIDTH * scale).abs() < 0.01)
        })
        .copied()
        .collect()
}

fn one_edge(frame: &Frame, scale: f32) -> Quad {
    let found = edges(frame, scale);
    assert_eq!(
        found.len(),
        1,
        "expected exactly one edge quad: {}",
        frame.identity()
    );
    found[0]
}

/// The frame with the color of its edge quads replaced and nothing else changed.
fn with_edge_color(frame: &Frame, scale: f32, color: Hsla) -> Frame {
    let mut out = frame.clone();
    for quad in out.quads.iter_mut() {
        let w = quad.border_widths;
        let is_edge = quad.border_color.a > 0.
            && [w.top, w.right, w.bottom, w.left]
                .iter()
                .all(|v| (v.0 - EDGE_WIDTH * scale).abs() < 0.01);
        if is_edge {
            quad.border_color = color;
        }
    }
    out
}

/// The quad with the RGB of its two alpha-0 color fields zeroed, and nothing else changed.
fn invisible_rgb_zeroed(quad: &Quad) -> Quad {
    let mut quad = *quad;
    if quad
        .background
        .as_solid()
        .is_some_and(|color| color.a == 0.)
    {
        quad.background = Background::from(hsla(0., 0., 0., 0.));
    }
    if quad.border_color.a == 0. {
        quad.border_color = hsla(0., 0., 0., 0.);
    }
    quad
}

/// Like [`Frame::identity`] with only that invisible RGB zeroed: every quad, every shadow, every count.
fn visible_identity(frame: &Frame) -> String {
    let quads: Vec<Quad> = frame.quads.iter().map(invisible_rgb_zeroed).collect();
    format!(
        "{quads:#?}\n{:#?}\nother primitives: {}",
        frame.shadows, frame.other_primitives
    )
}

/// Whether any quad of the frame is painted with `color`, as its border or as its solid fill.
fn carries(frame: &Frame, color: Hsla) -> bool {
    frame
        .quads
        .iter()
        .any(|quad| quad.border_color == color || quad.background.as_solid() == Some(color))
}

/// No override: a focused, bordered `Input` edge is the stock one, `ring` at half its alpha, 1px: the color the
/// code painted before the theme could set one.
#[test]
fn default_focused_input_edge_is_the_stock_ring_half() {
    let mut harness = Harness::new(Kind::Input);
    harness.focus();
    let frame = harness.draw();
    let scale = harness.scale();
    let stock = harness.stock();
    assert!(
        stock.focus_ring.is_none(),
        "the stock theme already sets a focus ring: the fixture cannot test the default"
    );
    assert_ne!(
        stock.ring.opacity(0.5),
        stock.input,
        "the fixture cannot tell the focused edge from the unfocused one"
    );
    let edge = one_edge(&frame, scale);
    assert_eq!(
        edge.border_color,
        stock.ring.opacity(0.5),
        "the default focused edge is not the stock ring at half alpha"
    );
}

/// The default path IS the stock path: with the theme field unset the whole recorded frame equals, field for
/// field, the frame with the field explicitly set to `ring` at half alpha.
#[test]
fn default_frame_is_raw_identical_to_explicit_stock_ring_half() {
    let mut harness = Harness::new(Kind::Input);
    harness.focus();
    let default_frame = harness.draw();
    let stock = harness.stock();
    assert!(
        !edges(&default_frame, harness.scale()).is_empty(),
        "no edge quad was recorded"
    );
    harness.set_focus_ring(Some(stock.ring.opacity(0.5)));
    let explicit = harness.draw();
    assert_eq!(
        explicit.identity(),
        default_frame.identity(),
        "an explicit stock color paints differently from the unset field"
    );
}

/// A focused `Input` with the override paints its edge with exactly the configured color, its alpha included
/// (the sentinel's is not 1), with no extra dim; and only that color moves: the frame equals the default's with
/// the edge color replaced, the never-drawn alpha-0 RGB aside.
#[test]
fn override_reaches_the_focused_edge_exactly_and_nothing_else() {
    let mut harness = Harness::new(Kind::Input);
    harness.focus();
    let default_frame = harness.draw();
    let scale = harness.scale();
    let stock = harness.stock();
    let custom = sentinel();
    assert!(
        custom.a != 1.,
        "the sentinel must have an alpha that is not 1"
    );
    assert_ne!(
        custom,
        stock.ring.opacity(0.5),
        "the sentinel is the stock edge color"
    );
    assert_ne!(
        custom, stock.input,
        "the sentinel is the unfocused edge color"
    );
    harness.set_focus_ring(Some(custom));
    let frame = harness.draw();
    assert_eq!(
        one_edge(&frame, scale).border_color,
        custom,
        "the focused edge is not exactly the configured focus ring"
    );
    assert_eq!(
        visible_identity(&frame),
        visible_identity(&with_edge_color(&default_frame, scale, custom)),
        "the override changed more of the scene than the edge color"
    );
}

/// An unfocused field never shows the override: its edge is the theme's `input` border, and the whole recorded
/// frame is the same with and without the override.
#[test]
fn unfocused_edge_ignores_the_override() {
    let mut harness = Harness::new(Kind::Input);
    let plain = harness.draw();
    let scale = harness.scale();
    let stock = harness.stock();
    assert_eq!(
        one_edge(&plain, scale).border_color,
        stock.input,
        "the unfocused edge is not the theme's input border"
    );
    harness.set_focus_ring(Some(sentinel()));
    let with = harness.draw();
    assert_eq!(
        with.identity(),
        plain.identity(),
        "the focus ring override changed an unfocused field"
    );
}

/// Every host flag that suppresses the focused edge still does with the override set: a disabled input, an
/// input without an appearance, without a border, or with its focus border turned off paints a frame
/// raw-identical to the one without the override, and none of them carries the override color. The control, an
/// input with the stock flags, does carry it, so the check is not vacuous.
#[test]
fn host_flags_still_suppress_the_override() {
    let custom = sentinel();
    let stock_flags = Flags::stock();
    let cases = [
        (
            "disabled",
            Flags {
                disabled: true,
                ..stock_flags
            },
        ),
        (
            "appearance(false)",
            Flags {
                appearance: false,
                ..stock_flags
            },
        ),
        (
            "bordered(false)",
            Flags {
                bordered: false,
                ..stock_flags
            },
        ),
        (
            "focus_bordered(false)",
            Flags {
                focus_bordered: false,
                ..stock_flags
            },
        ),
    ];

    let mut control = Harness::new(Kind::Input);
    control.focus();
    control.set_focus_ring(Some(custom));
    let control_frame = control.draw();
    assert!(
        carries(&control_frame, custom),
        "the control input does not carry the override: the cases below prove nothing"
    );

    for (name, flags) in cases {
        let mut harness = Harness::new(Kind::Input);
        harness.set_flags(flags);
        harness.focus();
        let plain = harness.draw();
        harness.set_focus_ring(Some(custom));
        let with = harness.draw();
        assert_eq!(
            with.identity(),
            plain.identity(),
            "{name}: the override changed a field whose host flag suppresses the focused edge"
        );
        assert!(
            !carries(&with, custom),
            "{name}: a quad carries the override color"
        );
    }
}

/// The helper is shared: a focused `Select` takes the same override on its edge, exactly and alone, and is the
/// stock edge without it; an unfocused `Select` ignores it, and a disabled one never shows it even holding the
/// focus.
#[test]
fn select_focused_edge_follows_the_override_and_a_disabled_select_never() {
    let custom = sentinel();

    let mut harness = Harness::new(Kind::Select);
    harness.focus();
    let default_frame = harness.draw();
    let scale = harness.scale();
    let stock = harness.stock();
    assert_eq!(
        one_edge(&default_frame, scale).border_color,
        stock.ring.opacity(0.5),
        "the default focused select edge is not the stock ring at half alpha"
    );
    harness.set_focus_ring(Some(custom));
    let frame = harness.draw();
    assert_eq!(
        one_edge(&frame, scale).border_color,
        custom,
        "the focused select edge is not exactly the configured focus ring"
    );
    assert_eq!(
        visible_identity(&frame),
        visible_identity(&with_edge_color(&default_frame, scale, custom)),
        "the override changed more of the select scene than the edge color"
    );

    let mut unfocused = Harness::new(Kind::Select);
    let plain = unfocused.draw();
    assert_eq!(
        one_edge(&plain, scale).border_color,
        stock.input,
        "the unfocused select edge is not the theme's input border"
    );
    unfocused.set_focus_ring(Some(custom));
    assert_eq!(
        unfocused.draw().identity(),
        plain.identity(),
        "the focus ring override changed an unfocused select"
    );

    let mut disabled = Harness::new(Kind::Select);
    disabled.set_flags(Flags {
        disabled: true,
        ..Flags::stock()
    });
    disabled.focus();
    let plain = disabled.draw();
    disabled.set_focus_ring(Some(custom));
    let with = disabled.draw();
    assert_eq!(
        with.identity(),
        plain.identity(),
        "the override changed a disabled select that holds the focus"
    );
    assert!(
        !carries(&with, custom),
        "a quad of the disabled select carries the override color"
    );
}
