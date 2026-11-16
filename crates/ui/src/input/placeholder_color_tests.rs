//! Tests for the theme's optional input placeholder color (`Theme::input_placeholder_color`), through a
//! real `Input` rendered in a headless window.
//!
//! What is recorded: the glyph sprites the draw produced, with the exact color each was painted with, plus
//! the quads, shadows and a count of every other primitive. The text system and atlas here are test
//! doubles: `GlyphTextSystem` wraps gpui's `NoopTextSystem` (one glyph per character, fixed advances) and
//! only gives every glyph a fixed non-zero raster box, and `TileAtlas` answers every glyph with one fixed
//! tile, so `Window::paint_glyph` records a sprite per placeholder glyph. THE LIMIT OF WHAT IS PROVEN: which
//! color, alpha included, each glyph is painted with, how many glyphs there are, in what order, and that
//! nothing else in the recorded scene changes. Positions and advances come from the no-op font model and no
//! bitmap is rendered, so nothing here proves real font metrics, glyph shapes or pixels. A "frame" is that
//! recorded scene compared as `Debug` text (every field), never an image; the dummy images
//! `render_to_image` returns are not compared.
//!
//! The configured placeholder color is painted exactly, alpha included, with no pre-compensation: the only
//! dimming an `Input` applies is its existing halving when the input is disabled. The headless window has
//! one fixed scale factor and it is used as it is.

use std::{
    borrow::Cow,
    cell::Cell,
    rc::Rc,
    sync::{Arc, Mutex},
};

use gpui::{
    AnyWindowHandle, AppContext as _, AtlasKey, AtlasTextureId, AtlasTextureKind, AtlasTile,
    Bounds, Context, DevicePixels, Entity, Font, FontId, FontMetrics, FontRun, GlyphId,
    HeadlessAppContext, Hsla, IntoElement, LineLayout, NoopTextSystem, ParentElement as _, Pixels,
    PlatformAtlas, PlatformHeadlessRenderer, PlatformTextSystem, Render, RenderGlyphParams, Scene,
    Size, Styled as _, TextRenderingMode, TileId, Window, div, hsla, point, px, size,
};
use schemars::schema_for;

use crate::{
    ActiveTheme as _, Theme, ThemeColor, ThemeConfig,
    input::{Input, InputState},
    try_parse_color,
};

const PLACEHOLDER: &str = "Placeholder";
const TYPED: &str = "typed text";

/// A color nothing in the stock theme uses, with an alpha that is not 1: if the painted glyph color were
/// dimmed, premultiplied or re-quantized anywhere, it would no longer equal this.
fn sentinel() -> Hsla {
    hsla(0.08, 0.9, 0.5, 0.8)
}

/// Wraps the no-op text system and gives every glyph one fixed non-zero raster box, which is what makes
/// `Window::paint_glyph` record a sprite at all.
struct GlyphTextSystem(NoopTextSystem);

impl PlatformTextSystem for GlyphTextSystem {
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> anyhow::Result<()> {
        self.0.add_fonts(fonts)
    }

    fn all_font_names(&self) -> Vec<String> {
        self.0.all_font_names()
    }

    fn font_id(&self, descriptor: &Font) -> anyhow::Result<FontId> {
        self.0.font_id(descriptor)
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        self.0.font_metrics(font_id)
    }

    fn typographic_bounds(
        &self,
        font_id: FontId,
        glyph_id: GlyphId,
    ) -> anyhow::Result<Bounds<f32>> {
        self.0.typographic_bounds(font_id, glyph_id)
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> anyhow::Result<Size<f32>> {
        self.0.advance(font_id, glyph_id)
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        self.0.glyph_for_char(font_id, ch)
    }

    fn glyph_raster_bounds(
        &self,
        _params: &RenderGlyphParams,
    ) -> anyhow::Result<Bounds<DevicePixels>> {
        Ok(Bounds {
            origin: point(DevicePixels(0), DevicePixels(-8)),
            size: size(DevicePixels(6), DevicePixels(8)),
        })
    }

    fn rasterize_glyph(
        &self,
        params: &RenderGlyphParams,
        raster_bounds: Bounds<DevicePixels>,
    ) -> anyhow::Result<(Size<DevicePixels>, Vec<u8>)> {
        self.0.rasterize_glyph(params, raster_bounds)
    }

    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        self.0.layout_line(text, font_size, runs)
    }

    fn recommended_rendering_mode(&self, font_id: FontId, font_size: Pixels) -> TextRenderingMode {
        self.0.recommended_rendering_mode(font_id, font_size)
    }
}

/// An atlas that answers every glyph with the same fixed tile (the bitmaps are never rendered).
struct TileAtlas;

impl PlatformAtlas for TileAtlas {
    fn get_or_insert_with<'a>(
        &self,
        _key: &AtlasKey,
        _build: &mut dyn FnMut() -> anyhow::Result<Option<(Size<DevicePixels>, Cow<'a, [u8]>)>>,
    ) -> anyhow::Result<Option<AtlasTile>> {
        Ok(Some(AtlasTile {
            texture_id: AtlasTextureId {
                index: 0,
                kind: AtlasTextureKind::Monochrome,
            },
            tile_id: TileId(0),
            padding: 0,
            bounds: Bounds {
                origin: point(DevicePixels(0), DevicePixels(0)),
                size: size(DevicePixels(6), DevicePixels(8)),
            },
        }))
    }

    fn remove(&self, _key: &AtlasKey) {}
}

/// What one draw recorded.
#[derive(Clone, Default)]
struct Frame {
    quads: Vec<String>,
    shadows: Vec<String>,
    /// Every glyph sprite (monochrome and subpixel alike), in paint order: its exact color, and the rest of
    /// the sprite (order, bounds, content mask, tile, transformation) as `Debug` text.
    sprites: Vec<(Hsla, String)>,
    /// How many primitives of every other kind (paths, underlines, polychrome sprites, surfaces) were drawn.
    other_primitives: usize,
}

impl Frame {
    fn colors(&self) -> Vec<Hsla> {
        self.sprites.iter().map(|(color, _)| *color).collect()
    }

    /// The whole recorded scene as text, glyph colors included.
    fn identity(&self) -> String {
        format!(
            "{:#?}\n{:#?}\n{:#?}\nother primitives: {}",
            self.quads, self.shadows, self.sprites, self.other_primitives
        )
    }

    /// The recorded scene with the glyph colors left out: everything else about every sprite, quad and shadow.
    fn identity_without_glyph_colors(&self) -> String {
        let geometry: Vec<&String> = self.sprites.iter().map(|(_, rest)| rest).collect();
        format!(
            "{:#?}\n{:#?}\n{:#?}\nother primitives: {}",
            self.quads, self.shadows, geometry, self.other_primitives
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
        let mut sprites: Vec<(Hsla, String)> = Vec::new();
        for sprite in &scene.monochrome_sprites {
            sprites.push((
                sprite.color,
                format!(
                    "monochrome order {:?} pad {:?} bounds {:?} mask {:?} tile {:?} transformation {:?}",
                    sprite.order,
                    sprite.pad,
                    sprite.bounds,
                    sprite.content_mask,
                    sprite.tile,
                    sprite.transformation
                ),
            ));
        }
        for sprite in &scene.subpixel_sprites {
            sprites.push((
                sprite.color,
                format!(
                    "subpixel order {:?} pad {:?} bounds {:?} mask {:?} tile {:?} transformation {:?}",
                    sprite.order,
                    sprite.pad,
                    sprite.bounds,
                    sprite.content_mask,
                    sprite.tile,
                    sprite.transformation
                ),
            ));
        }
        *frame = Frame {
            quads: scene.quads.iter().map(|q| format!("{q:?}")).collect(),
            shadows: scene.shadows.iter().map(|s| format!("{s:?}")).collect(),
            sprites,
            other_primitives: scene.paths.len()
                + scene.underlines.len()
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
        Arc::new(TileAtlas)
    }
}

/// Root view: one `Input` with a placeholder, in a text color the test can name.
struct Host {
    state: Entity<InputState>,
    disabled: Rc<Cell<bool>>,
    foreground: Hsla,
}

impl Render for Host {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().w(px(240.)).text_color(self.foreground).child(
            Input::new(&self.state)
                .appearance(false)
                .disabled(self.disabled.get()),
        )
    }
}

/// The theme values the assertions are written against, read once from the real theme.
struct Stock {
    muted: Hsla,
    foreground: Hsla,
}

struct Harness {
    // Rust drops fields in declaration order. `state` is a strong `Entity` handle and `cx` owns the app whose
    // leak detector panics at drop for any handle still alive, so the handle is declared BEFORE `cx`: it is
    // released while the app is still alive and the detector sees nothing left.
    state: Entity<InputState>,
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
    frame: Arc<Mutex<Frame>>,
    disabled: Rc<Cell<bool>>,
    stock: Stock,
}

impl Harness {
    fn new() -> Self {
        let frame = Arc::new(Mutex::new(Frame::default()));
        let recorder_frame = frame.clone();
        let mut cx = HeadlessAppContext::with_platform(
            Arc::new(GlyphTextSystem(NoopTextSystem::new())),
            Arc::new(()),
            move || {
                Some(Box::new(SceneRecorder {
                    frame: recorder_frame.clone(),
                }) as Box<dyn PlatformHeadlessRenderer>)
            },
        );
        cx.update(crate::init);
        let stock = cx.update(|cx| Stock {
            muted: cx.theme().muted_foreground,
            foreground: cx.theme().foreground,
        });

        let disabled = Rc::new(Cell::new(false));
        let host_disabled = disabled.clone();
        let foreground = stock.foreground;
        let state_slot: Rc<Cell<Option<Entity<InputState>>>> = Rc::new(Cell::new(None));
        let slot = state_slot.clone();
        let window = cx
            .open_window(size(px(300.), px(80.)), move |window, cx| {
                let state = cx.new(|cx| InputState::new(window, cx).placeholder(PLACEHOLDER));
                slot.set(Some(state.clone()));
                cx.new(|_| Host {
                    state,
                    disabled: host_disabled,
                    foreground,
                })
            })
            .unwrap();
        let state = state_slot.take().expect("the window built its input state");
        let mut harness = Self {
            cx,
            window: window.into(),
            frame,
            state,
            disabled,
            stock,
        };
        harness.draw();
        harness
    }

    /// Draw a frame and return what it recorded. The other primitive lists must be empty: the fixture has no
    /// path, underline, emoji or surface.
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
            "the fixture drew a primitive that is not a quad, a shadow or a glyph sprite"
        );
        frame
    }

    fn set_placeholder_override(&mut self, color: Option<Hsla>) {
        self.cx
            .update(|cx| Theme::global_mut(cx).input_placeholder = color);
    }

    fn set_disabled(&mut self, disabled: bool) {
        self.disabled.set(disabled);
    }

    fn set_value(&mut self, value: &'static str) {
        let state = self.state.clone();
        self.cx
            .update_window(self.window, |_, window, cx| {
                state.update(cx, |state, cx| state.set_value(value, window, cx));
            })
            .unwrap();
    }
}

fn assert_all_colors(frame: &Frame, want: Hsla, what: &str) {
    let colors = frame.colors();
    assert!(
        !colors.is_empty(),
        "{what}: the input painted no glyph sprite at all (the recorder saw nothing)"
    );
    for (ix, color) in colors.iter().enumerate() {
        assert_eq!(
            *color, want,
            "{what}: glyph {ix} is painted {color:?}, expected exactly {want:?}"
        );
    }
}

/// No override: the placeholder is painted with the stock color, `muted_foreground`, exactly: the same color the
/// code painted before the theme could set one, with no dimming for an enabled input.
#[test]
fn default_placeholder_is_the_stock_muted_color() {
    let mut harness = Harness::new();
    let frame = harness.draw();
    assert_all_colors(&frame, harness.stock.muted, "default placeholder, enabled");
    assert_ne!(
        harness.stock.muted, harness.stock.foreground,
        "the fixture cannot tell the placeholder from typed text"
    );
}

/// The default path IS the stock path: with the theme field unset the whole recorded frame equals, field for
/// field, the frame with the field explicitly set to `muted_foreground`.
#[test]
fn default_frame_is_raw_identical_to_explicit_stock_muted() {
    let mut harness = Harness::new();
    let default_frame = harness.draw();
    let muted = harness.stock.muted;
    harness.set_placeholder_override(Some(muted));
    let explicit = harness.draw();
    assert!(
        !default_frame.colors().is_empty(),
        "no glyph sprite was recorded"
    );
    assert_eq!(
        explicit.identity(),
        default_frame.identity(),
        "an explicit stock color paints differently from the unset field"
    );
}

/// An enabled input with the override paints EVERY placeholder glyph with exactly the configured color, its
/// alpha included (the sentinel's is not 1), with no extra dim and no compensation; and only those colors
/// move: every quad, shadow and sprite field other than the glyph color is the default's.
#[test]
fn override_reaches_every_placeholder_glyph_with_its_exact_color_and_nothing_else() {
    let mut harness = Harness::new();
    let default_frame = harness.draw();
    let custom = sentinel();
    assert!(
        custom.a != 1.,
        "the sentinel must have an alpha that is not 1"
    );
    assert_ne!(
        custom, harness.stock.muted,
        "the sentinel is the stock muted color"
    );
    assert_ne!(
        custom, harness.stock.foreground,
        "the sentinel is the typed text color"
    );
    harness.set_placeholder_override(Some(custom));
    let frame = harness.draw();
    assert_all_colors(&frame, custom, "overridden placeholder, enabled");
    assert_eq!(
        frame.colors().len(),
        default_frame.colors().len(),
        "the override changed the number of glyphs"
    );
    assert_eq!(
        frame.identity_without_glyph_colors(),
        default_frame.identity_without_glyph_colors(),
        "the override changed more of the scene than the glyph colors"
    );
}

/// A disabled input keeps its existing dim and nothing else: the stock placeholder is `muted_foreground` at
/// half opacity, the overridden one is the configured color at half opacity, both through the one halving the
/// input already applies (nothing is pre-compensated).
#[test]
fn disabled_placeholder_keeps_its_existing_half_opacity() {
    let mut harness = Harness::new();
    harness.set_disabled(true);
    let muted = harness.stock.muted;
    let stock_frame = harness.draw();
    assert_all_colors(
        &stock_frame,
        muted.opacity(0.5),
        "default placeholder, disabled",
    );
    let custom = sentinel();
    harness.set_placeholder_override(Some(custom));
    let frame = harness.draw();
    assert_all_colors(
        &frame,
        custom.opacity(0.5),
        "overridden placeholder, disabled",
    );
    assert_eq!(
        frame.identity_without_glyph_colors(),
        stock_frame.identity_without_glyph_colors(),
        "the override changed more of the disabled scene than the glyph colors"
    );
}

/// Typed text is not a placeholder: with a value in the input every glyph is the text color and the whole
/// recorded frame is the same with and without the override.
#[test]
fn typed_text_ignores_the_placeholder_override() {
    let mut harness = Harness::new();
    harness.set_value(TYPED);
    let plain = harness.draw();
    assert_all_colors(&plain, harness.stock.foreground, "typed text");
    harness.set_placeholder_override(Some(sentinel()));
    let with = harness.draw();
    assert_eq!(
        with.identity(),
        plain.identity(),
        "the placeholder override changed typed text"
    );
}

/// The theme field: unset by default and for legacy theme JSON, the accessor is the stock color, a set field
/// is returned exactly, a theme config sets it and the next config without it resets it, and the key is in
/// both the generated schema and the checked-in `.theme-schema.json`.
#[test]
fn config_sets_and_resets_the_placeholder_and_the_schema_has_the_key() {
    fn has_key(value: &serde_json::Value, key: &str) -> bool {
        match value {
            serde_json::Value::Object(map) => {
                map.contains_key(key) || map.values().any(|v| has_key(v, key))
            }
            serde_json::Value::Array(items) => items.iter().any(|v| has_key(v, key)),
            _ => false,
        }
    }
    let mut theme = Theme::default();
    assert!(theme.input_placeholder.is_none());
    assert_eq!(
        theme.input_placeholder_color(),
        theme.muted_foreground,
        "the default accessor is not muted_foreground"
    );

    theme.input_placeholder = Some(sentinel());
    assert_eq!(
        theme.input_placeholder_color(),
        sentinel(),
        "the accessor did not return the field exactly"
    );

    let with = serde_json::from_value::<ThemeConfig>(serde_json::json!({
        "name": "Placeholder Test",
        "mode": "dark",
        "colors": { "input.placeholder": "#33669980" },
    }))
    .unwrap();
    theme.apply_config(&Rc::new(with));
    assert_eq!(
        theme.input_placeholder,
        Some(try_parse_color("#33669980").unwrap()),
        "the config key did not reach the theme"
    );
    let without = serde_json::from_value::<ThemeConfig>(serde_json::json!({
        "name": "Placeholder Test 2",
        "mode": "dark",
        "colors": {},
    }))
    .unwrap();
    theme.apply_config(&Rc::new(without));
    assert!(
        theme.input_placeholder.is_none(),
        "a theme switch inherited the previous theme's placeholder"
    );
    assert_eq!(
        theme.input_placeholder_color(),
        theme.muted_foreground,
        "after the reset the accessor is not muted_foreground"
    );

    // A legacy theme object (no such field) deserializes to None.
    let mut legacy = serde_json::to_value(ThemeColor::default()).unwrap();
    legacy.as_object_mut().unwrap().remove("input_placeholder");
    let back: ThemeColor = serde_json::from_value(legacy).unwrap();
    assert!(back.input_placeholder.is_none());

    let generated = serde_json::to_value(schema_for!(ThemeConfig)).unwrap();
    assert!(has_key(&generated, "input.placeholder"), "schemars output");
    let checked_in: serde_json::Value =
        serde_json::from_str(include_str!("../../../../.theme-schema.json")).unwrap();
    assert!(
        has_key(&checked_in, "input.placeholder"),
        ".theme-schema.json"
    );
}
