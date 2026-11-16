//! Tests for `Checkbox::unchecked_border`, through real `Checkbox` rendering.
//!
//! Each test draws a real `Checkbox` in a headless window and reads what the draw recorded: the
//! scene's `quads` and `shadows`, which is where the box's border, fill and shadow are painted. A
//! "frame" below is exactly that recorded scene (quads, shadows, and a count of every other
//! primitive list), compared with `Debug` output so a changed field cannot hide: it is NOT a
//! pixel image. Frames are compared raw, except in the one test that must tell the border color from
//! the never-drawn alpha-0 RGB GPUI stores beside it (`visible_identity`). The adapter paints nothing: its atlas stores nothing and the text system draws no
//! glyphs, so labels and the check mark are not in the recorded scene (the fixtures have no label, and
//! every test asserts the other primitive lists are empty); that is the limit of what is proven. The
//! images `render_to_image` returns are dummies and are never compared.
//!
//! The headless window has one fixed scale factor, read from the window and used as it is; no other
//! scale is exercised.

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, Mutex},
};

use gpui::{
    AnyWindowHandle, AppContext as _, Background, Context, DevicePixels, HeadlessAppContext, Hsla,
    IntoElement, NoopTextSystem, ParentElement as _, PlatformAtlas, PlatformHeadlessRenderer, Quad,
    Render, Scene, Size, Styled as _, Window, div, hsla, px, size,
};

use crate::{ActiveTheme as _, Disableable as _, checkbox::Checkbox, v_flex};

/// Width of the focus ring drawn by `FocusableExt::focus_ring`.
const RING_WIDTH: f32 = 1.5;
/// The box of a medium `Checkbox` is `size_4`: 16 logical pixels, with a 1px border.
const BOX_SIDE: f32 = 16.;
const BOX_BORDER: f32 = 1.;

/// An opaque color nothing in the stock theme uses.
fn override_color() -> Hsla {
    hsla(0.08, 0.9, 0.5, 1.0)
}

/// An atlas that stores nothing: the fixtures draw no glyphs.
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

/// One checkbox of the host.
#[derive(Clone, Copy)]
struct Row {
    checked: bool,
    disabled: bool,
    border: Option<Hsla>,
}

fn row(checked: bool, disabled: bool, border: Option<Hsla>) -> Row {
    Row {
        checked,
        disabled,
        border,
    }
}

/// Root view: the rows as `Checkbox`es, one under the other, and nothing else.
struct Host {
    rows: Rc<RefCell<Vec<Row>>>,
}

impl Render for Host {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.rows.borrow().clone();
        v_flex()
            .p(px(20.))
            .gap(px(12.))
            .children(rows.into_iter().enumerate().map(|(ix, row)| {
                let mut checkbox = Checkbox::new(("unchecked-border-test", ix))
                    .checked(row.checked)
                    .disabled(row.disabled);
                if let Some(color) = row.border {
                    checkbox = checkbox.unchecked_border(color);
                }
                div().child(checkbox)
            }))
    }
}

/// The theme values the assertions are written against, read once from the real theme.
struct Stock {
    input: Hsla,
    primary: Hsla,
    input_background: Hsla,
    radius: f32,
    shadow: bool,
}

struct Harness {
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
    frame: Arc<Mutex<Frame>>,
    rows: Rc<RefCell<Vec<Row>>>,
}

impl Harness {
    fn new(rows: Vec<Row>) -> Self {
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

        let rows = Rc::new(RefCell::new(rows));
        let host_rows = rows.clone();
        let window = cx
            .open_window(size(px(200.), px(160.)), move |_, cx| {
                cx.new(|_| Host { rows: host_rows })
            })
            .unwrap();
        let mut harness = Self {
            cx,
            window: window.into(),
            frame,
            rows,
        };
        // First frame: registers the tab stops.
        harness.draw();
        harness
    }

    /// Draw a frame and return what it recorded. The other primitive lists must be empty: the fixture
    /// has no label and the adapter draws no glyph or sprite.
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

    fn set_rows(&mut self, rows: Vec<Row>) {
        *self.rows.borrow_mut() = rows;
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
                primary: theme.primary,
                input_background: theme.input_background(),
                radius: theme.radius.min(px(4.)).as_f32(),
                shadow: theme.shadow,
            }
        })
    }

    /// Move focus with the same tab traversal a keyboard user gets, and assert that something took it.
    fn focus(&mut self) {
        let focused = self
            .cx
            .update_window(self.window, |_, window, cx| {
                window.focus_next(cx);
                window.focused(cx).is_some()
            })
            .unwrap();
        assert!(focused, "tab traversal did not focus the checkbox");
    }
}

fn same_color(a: Hsla, b: Hsla) -> bool {
    [(a.h, b.h), (a.s, b.s), (a.l, b.l), (a.a, b.a)]
        .iter()
        .all(|(x, y)| (x - y).abs() < 1e-4)
}

/// The quads that are a checkbox's box: `BOX_SIDE` square with a `BOX_BORDER` border on every side
/// (the focus ring is larger and 1.5 wide), top to bottom.
fn boxes(frame: &Frame, scale: f32) -> Vec<Quad> {
    let side = BOX_SIDE * scale;
    let mut found: Vec<Quad> = frame
        .quads
        .iter()
        .filter(|quad| {
            let w = quad.border_widths;
            (quad.bounds.size.width.0 - side).abs() < 0.01
                && (quad.bounds.size.height.0 - side).abs() < 0.01
                && [w.top, w.right, w.bottom, w.left]
                    .iter()
                    .all(|v| (v.0 - BOX_BORDER * scale).abs() < 0.01)
        })
        .copied()
        .collect();
    found.sort_by(|a, b| a.bounds.origin.y.0.total_cmp(&b.bounds.origin.y.0));
    found
}

/// The focus ring quads: border-only quads exactly the ring's width on every side.
fn rings(frame: &Frame, scale: f32) -> Vec<Quad> {
    let width = RING_WIDTH * scale;
    frame
        .quads
        .iter()
        .filter(|quad| {
            let w = quad.border_widths;
            [w.top, w.right, w.bottom, w.left]
                .iter()
                .all(|v| (v.0 - width).abs() < 0.01)
        })
        .copied()
        .collect()
}

fn one_box(frame: &Frame, scale: f32) -> Quad {
    let found = boxes(frame, scale);
    assert_eq!(
        found.len(),
        1,
        "expected exactly one box quad: {}",
        frame.identity()
    );
    found[0]
}

/// The FILL quads of the checkboxes: GPUI paints a styled div as two quads (gpui `Style::paint`), first
/// the fill (`background` = the fill, no border widths, `border_color` = the fill's RGB at alpha 0) and,
/// on top, the border-only quad that `boxes` finds (`background` = the border color's RGB at alpha 0).
/// The fill quads are the box-sized quads with no border at all, top to bottom.
fn fill_quads(frame: &Frame, scale: f32) -> Vec<Quad> {
    let side = BOX_SIDE * scale;
    let mut found: Vec<Quad> = frame
        .quads
        .iter()
        .filter(|quad| {
            let w = quad.border_widths;
            (quad.bounds.size.width.0 - side).abs() < 0.01
                && (quad.bounds.size.height.0 - side).abs() < 0.01
                && [w.top, w.right, w.bottom, w.left].iter().all(|v| v.0 == 0.)
        })
        .copied()
        .collect();
    found.sort_by(|a, b| a.bounds.origin.y.0.total_cmp(&b.bounds.origin.y.0));
    found
}

fn one_fill(frame: &Frame, scale: f32) -> Quad {
    let found = fill_quads(frame, scale);
    assert_eq!(
        found.len(),
        1,
        "expected exactly one fill quad: {}",
        frame.identity()
    );
    found[0]
}

/// The quad with the RGB of its two alpha-0 color fields zeroed, and nothing else changed: a solid
/// `background` whose alpha is exactly 0 and a `border_color` whose alpha is exactly 0 are never drawn
/// (GPUI fills them with the other color's RGB, see `fill_quads`), so their RGB is invisible metadata.
/// Anything with a non-zero alpha is left exactly as it is.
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

/// A frame with `rows`, drawn fresh.
fn frame_of(rows: Vec<Row>) -> (Frame, f32, Stock) {
    let mut harness = Harness::new(rows);
    let frame = harness.draw();
    let scale = harness.scale();
    let stock = harness.stock();
    (frame, scale, stock)
}

fn corner_radii(quad: &Quad) -> [f32; 4] {
    [
        quad.corner_radii.top_left.0,
        quad.corner_radii.top_right.0,
        quad.corner_radii.bottom_right.0,
        quad.corner_radii.bottom_left.0,
    ]
}

/// No override: the unchecked box is the frame it always was. Its BORDER quad: the theme's `input` border, 1px, 16 by
/// 16, the theme radius capped at 4, and no fill of its own (its background is the border color at alpha 0). Its
/// FILL quad, observed on its own: the opaque input background, no border, the same bounds and radii. And the
/// theme's shadow.
#[test]
fn default_unchecked_box_is_the_stock_frame() {
    let (frame, scale, stock) = frame_of(vec![row(false, false, None)]);
    let border = one_box(&frame, scale);
    let fill = one_fill(&frame, scale);
    assert!(
        same_color(border.border_color, stock.input),
        "the default unchecked border is {:?}, the theme's input is {:?}",
        border.border_color,
        stock.input
    );
    assert!(
        border.background.is_transparent(),
        "the border quad paints a fill of its own: {:?}",
        border.background
    );
    assert_eq!(
        format!("{:?}", fill.background),
        format!("{:?}", Background::from(stock.input_background)),
        "the default unchecked fill is the input background"
    );
    assert_eq!(
        format!("{:?}", fill.bounds),
        format!("{:?}", border.bounds),
        "the fill and the border are not the same box"
    );
    for quad in [&border, &fill] {
        for (got, want) in corner_radii(quad).iter().zip([stock.radius * scale; 4]) {
            assert!(
                (got - want).abs() < 0.01,
                "corner radius {got} is not the theme radius capped at 4 ({want})"
            );
        }
    }
    assert_eq!(
        !frame.shadows.is_empty(),
        stock.shadow,
        "an enabled box casts the theme's shadow exactly when the theme has one: {:?}",
        frame.shadows
    );
}

/// An enabled unchecked box with the override: the painted border is exactly the override, the fill quad is untouched
/// (compared raw), and once only that border color is put back every quad and shadow of the recorded scene is the
/// stock one, comparing with only the never-drawn alpha-0 RGB zeroed (`visible_identity`).
#[test]
fn unchecked_override_reaches_the_painted_border_and_nothing_else() {
    let (stock_frame, scale, stock) = frame_of(vec![row(false, false, None)]);
    let (frame, _, _) = frame_of(vec![row(false, false, Some(override_color()))]);
    let default_border = one_box(&stock_frame, scale);
    let overridden = one_box(&frame, scale);
    assert!(
        same_color(overridden.border_color, override_color()),
        "the painted border is {:?}, the override is {:?}",
        overridden.border_color,
        override_color()
    );
    assert!(
        !same_color(overridden.border_color, stock.input),
        "the override is the theme's input: the fixture proves nothing"
    );
    assert!(
        overridden.border_color.a != 0.,
        "the override must be visible for the fixture to prove anything"
    );
    assert_eq!(
        format!("{:?}", one_fill(&frame, scale)),
        format!("{:?}", one_fill(&stock_frame, scale)),
        "the override changed the fill"
    );
    // Put only the default border color back on the overridden border quad; everything else must then be the
    // stock scene, the quads' never-drawn alpha-0 RGB aside.
    let mut restored = frame.clone();
    let ix = restored
        .quads
        .iter()
        .position(|quad| format!("{quad:?}") == format!("{overridden:?}"))
        .expect("the overridden border quad is in its own frame");
    restored.quads[ix].border_color = default_border.border_color;
    assert_eq!(
        visible_identity(&restored),
        visible_identity(&stock_frame),
        "the override changed more of the box than its border color"
    );
    assert_eq!(frame.quads.len(), stock_frame.quads.len());
    assert_eq!(
        frame.shadows, stock_frame.shadows,
        "the override changed the shadow"
    );
}

/// A checked box keeps the primary border and fill: the whole recorded scene is the same with and without
/// the override.
#[test]
fn checked_box_ignores_the_override() {
    let (plain, scale, stock) = frame_of(vec![row(true, false, None)]);
    let (with, _, _) = frame_of(vec![row(true, false, Some(override_color()))]);
    assert!(
        same_color(one_box(&plain, scale).border_color, stock.primary),
        "the checked border is not the theme's primary"
    );
    assert_eq!(
        with.identity(),
        plain.identity(),
        "the override changed a checked checkbox"
    );
}

/// A disabled box, unchecked or checked, is drawn exactly as without the override: the whole recorded
/// scene, not only the box and not only the 50% step.
#[test]
fn disabled_box_ignores_the_override() {
    for checked in [false, true] {
        let (plain, scale, stock) = frame_of(vec![row(checked, true, None)]);
        let (with, _, _) = frame_of(vec![row(checked, true, Some(override_color()))]);
        let quad = one_box(&with, scale);
        let base = if checked { stock.primary } else { stock.input };
        assert!(
            same_color(quad.border_color, base.opacity(0.5)),
            "disabled (checked: {checked}) border is {:?}, not the stock disabled {:?}",
            quad.border_color,
            base.opacity(0.5)
        );
        assert_eq!(
            with.identity(),
            plain.identity(),
            "the override changed a disabled checkbox (checked: {checked})"
        );
    }
}

/// The focus ring of an overridden box is the ring of a stock one (color, 1.5 width, geometry), while the
/// box border is the override.
#[test]
fn override_leaves_the_focus_ring_alone() {
    let mut stock = Harness::new(vec![row(false, false, None)]);
    stock.focus();
    let plain = stock.draw();
    let scale = stock.scale();
    let mut overridden = Harness::new(vec![row(false, false, Some(override_color()))]);
    overridden.focus();
    let with = overridden.draw();

    let plain_rings = rings(&plain, scale);
    let with_rings = rings(&with, scale);
    assert_eq!(
        plain_rings.len(),
        1,
        "a focused checkbox draws one ring: {}",
        plain.identity()
    );
    assert_eq!(
        with_rings.len(),
        1,
        "the overridden one too: {}",
        with.identity()
    );
    assert_eq!(
        format!("{:?}", with_rings[0]),
        format!("{:?}", plain_rings[0]),
        "the override changed the focus ring"
    );
    assert!(
        same_color(one_box(&with, scale).border_color, override_color()),
        "the focused overridden box border is not the override"
    );
}

/// The override belongs to one checkbox: its neighbour is untouched, and it keeps applying after the box is
/// checked (ignored) and unchecked again.
#[test]
fn the_override_is_per_checkbox_and_survives_a_redraw() {
    let mut harness = Harness::new(vec![
        row(false, false, Some(override_color())),
        row(false, false, None),
    ]);
    let scale = harness.scale();
    let stock = harness.stock();
    let both = |harness: &mut Harness| boxes(&harness.draw(), scale);

    let found = both(&mut harness);
    assert_eq!(found.len(), 2, "two checkboxes, two boxes");
    assert!(
        same_color(found[0].border_color, override_color()),
        "the overridden box of the pair is not the override"
    );
    assert!(
        same_color(found[1].border_color, stock.input),
        "the neighbour of the overridden box is not the theme's input"
    );

    harness.set_rows(vec![
        row(true, false, Some(override_color())),
        row(false, false, None),
    ]);
    let found = both(&mut harness);
    assert!(
        same_color(found[0].border_color, stock.primary),
        "checked, the first box ignores the override"
    );
    assert!(
        same_color(found[1].border_color, stock.input),
        "the neighbour changed when the first box was checked"
    );

    harness.set_rows(vec![
        row(false, false, Some(override_color())),
        row(false, false, None),
    ]);
    let found = both(&mut harness);
    assert!(
        same_color(found[0].border_color, override_color()),
        "unchecked again, the first box takes the override again"
    );
    assert!(
        same_color(found[1].border_color, stock.input),
        "the neighbour changed when the first box was unchecked again"
    );
}
