//! Headless Bevy ECS (`MinimalPlugins`) + HTML5 `CanvasRenderingContext2d` fallback presenter.
//!
//! When a browser cannot create a WebGL2 context (for example `--disable-gpu`,
//! remote desktops, virtual machines, or disabled hardware acceleration) but
//! supports standard 2D Canvas, `pixel_world_bridge` runs the exact same Bevy
//! ECS world reconciliation, camera auto-fit, hit-testing, material attachment,
//! and label budget systems and presents the resulting ECS scene onto the 2D
//! canvas without introducing a second JS world renderer.
use super::*;
use bevy::asset::AssetId;
use bevy::camera::visibility::RenderLayers;
#[cfg(target_arch = "wasm32")]
use bevy::math::DVec2;
#[cfg(target_arch = "wasm32")]
use web_sys::CanvasRenderingContext2d;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum BackendMode {
    #[default]
    WebGl2,
    Canvas2d,
}

impl BackendMode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::WebGl2 => "webgl2",
            Self::Canvas2d => "canvas2d",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Canvas2dDrawItem {
    pub layer: u8,
    pub z: f32,
    pub entity_bits: u64,
    pub canvas_x: f64,
    pub canvas_y: f64,
    pub rotation_rad: f64,
    pub kind: Canvas2dDrawKind,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Canvas2dDrawKind {
    SolidRect {
        width: f64,
        height: f64,
        rgba: [u8; 4],
    },
    TexturedQuad {
        image_id: AssetId<Image>,
        width: f64,
        height: f64,
        tint_rgba: [u8; 4],
    },
    Label {
        text: String,
        font_size_px: f32,
        rgba: [u8; 4],
    },
}

#[cfg(target_arch = "wasm32")]
#[derive(Default)]
struct SpriteAtlasCache {
    entries: HashMap<(AssetId<Image>, [u8; 4]), HtmlCanvasElement>,
}

thread_local! {
    static CANVAS2D_APP: RefCell<Option<App>> = const { RefCell::new(None) };
    #[cfg(target_arch = "wasm32")]
    static CANVAS2D_ATLAS_CACHE: RefCell<SpriteAtlasCache> = RefCell::new(SpriteAtlasCache::default());
    #[cfg(target_arch = "wasm32")]
    static CANVAS2D_MEASURE_CTX: RefCell<Option<CanvasRenderingContext2d>> = const { RefCell::new(None) };
}

#[cfg(target_arch = "wasm32")]
fn requested_canvas2d_override() -> bool {
    let Some(search) = web_sys::window().and_then(|window| {
        let location = Reflect::get(&window, &JsValue::from_str("location")).ok()?;
        Reflect::get(&location, &JsValue::from_str("search"))
            .ok()?
            .as_string()
    }) else {
        return false;
    };
    search
        .trim_start_matches('?')
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .any(|(key, value)| {
            key == "pixel_world_backend" && value.trim().eq_ignore_ascii_case("canvas2d")
        })
}

#[cfg(target_arch = "wasm32")]
fn mark_canvas_backend_dom(canvas: &HtmlCanvasElement, mode: BackendMode) {
    let _ = canvas.set_attribute("data-renderer-backend", mode.as_str());
    if let Some(parent) = canvas.parent_element() {
        let _ = parent.set_attribute("data-renderer-backend", mode.as_str());
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn detect_canvas2d_only(canvas: &HtmlCanvasElement) -> Result<BackendMode, String> {
    match canvas.get_context("2d") {
        Ok(Some(ctx)) if ctx.has_type::<CanvasRenderingContext2d>() => {
            let _ = canvas.set_attribute("alt", "Pixel World Embedded Runtime");
            mark_canvas_backend_dom(canvas, BackendMode::Canvas2d);
            Ok(BackendMode::Canvas2d)
        }
        Ok(_) => Err(
            "canvas.getContext('2d') returned null; replaced canvas already holds an incompatible graphics context"
                .to_string(),
        ),
        Err(error) => Err(format!(
            "canvas.getContext('2d') threw exception: {}",
            error
                .as_string()
                .unwrap_or_else(|| "unknown 2d canvas context error".to_string())
        )),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn detect_canvas2d_only(_canvas: &HtmlCanvasElement) -> Result<BackendMode, String> {
    Ok(BackendMode::Canvas2d)
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn detect_canvas_backend(canvas: &HtmlCanvasElement) -> Result<BackendMode, String> {
    if !requested_canvas2d_override() {
        let options = Object::new();
        let _ = Reflect::set(
            &options,
            &JsValue::from_str("antialias"),
            &JsValue::from_bool(false),
        );
        let _ = Reflect::set(
            &options,
            &JsValue::from_str("depth"),
            &JsValue::from_bool(true),
        );
        let _ = Reflect::set(
            &options,
            &JsValue::from_str("stencil"),
            &JsValue::from_bool(true),
        );
        if let Ok(Some(_webgl2)) = canvas.get_context_with_context_options("webgl2", &options) {
            mark_canvas_backend_dom(canvas, BackendMode::WebGl2);
            return Ok(BackendMode::WebGl2);
        }
    }
    match canvas.get_context("2d") {
        Ok(Some(ctx)) if ctx.has_type::<CanvasRenderingContext2d>() => {
            mark_canvas_backend_dom(canvas, BackendMode::Canvas2d);
            Ok(BackendMode::Canvas2d)
        }
        Ok(_) => {
            Err("canvas.getContext() returned null; webgl2 and 2d contexts unavailable".to_string())
        }
        Err(error) => Err(format!(
            "canvas.getContext() threw exception: {}",
            error
                .as_string()
                .unwrap_or_else(|| "unknown canvas context error".to_string())
        )),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn detect_canvas_backend(_canvas: &HtmlCanvasElement) -> Result<BackendMode, String> {
    Ok(BackendMode::Canvas2d)
}

pub(crate) fn build_headless_canvas2d_app() -> App {
    let mut app = App::new();
    app.insert_resource(ClearColor(Color::srgb_u8(10, 18, 26)));
    app.insert_resource(BevyRuntimeState::default());
    app.insert_resource(AppBackendTag(BackendMode::Canvas2d));
    app.add_plugins(MinimalPlugins);
    app.init_resource::<Assets<Image>>();
    app.world_mut().spawn((
        Window {
            title: "Pixel World Embedded Runtime (Canvas2D)".to_string(),
            resolution: (960u32, 540u32).into(),
            ..default()
        },
        PrimaryWindow,
    ));
    app.add_systems(
        Update,
        (
            runtime_loop::sync_external_state,
            sync_canvas2d_backing,
            render::render_scene,
            world_materials::reconcile,
            render::label_budget::enforce_label_budget,
            pixel_pipeline::assign_layers,
        )
            .chain(),
    );
    app.add_systems(
        PostUpdate,
        (display_metrics::observe_headless, present_canvas2d).chain(),
    );
    app
}

pub(crate) fn boot_or_step() {
    CANVAS2D_APP.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let app = borrow.get_or_insert_with(build_headless_canvas2d_app);
        app.update();
    });
}

pub(crate) fn step_if_active() {
    let active =
        BRIDGE_SHARED.with(|shared| shared.borrow().backend_mode == Some(BackendMode::Canvas2d));
    if active {
        CANVAS2D_APP.with(|cell| {
            if let Some(app) = cell.borrow_mut().as_mut() {
                app.update();
            }
        });
    }
}

fn sync_canvas2d_backing(
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
    mut runtime: ResMut<BevyRuntimeState>,
) {
    #[cfg(target_arch = "wasm32")]
    {
        let request = (|| {
            let browser = web_sys::window()?;
            let canvas = active_dom_canvas()?;
            let _ = canvas.set_attribute("alt", "Pixel World Embedded Runtime");
            let _ = canvas.style().set_property("width", "100%");
            let _ = canvas.style().set_property("height", "100%");
            let rect = canvas.get_bounding_client_rect();
            let frame = pixel_pipeline::desired_frame(
                DVec2::new(rect.width(), rect.height()),
                browser.device_pixel_ratio(),
            )?;
            let mut resized = false;
            if canvas.width() != frame.x || canvas.height() != frame.y {
                canvas.set_width(frame.x);
                canvas.set_height(frame.y);
                resized = true;
            }
            Some((frame, resized))
        })();
        if let Some((frame, resized)) = request {
            if let Ok(mut window) = windows.single_mut()
                && (window.physical_width() != frame.x || window.physical_height() != frame.y)
            {
                window.resolution.set_physical_resolution(frame.x, frame.y);
            }
            if resized {
                runtime.needs_reconcile = true;
                runtime.hit_regions_dirty = true;
            }
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (&mut windows, &mut runtime);
}

#[cfg(target_arch = "wasm32")]
fn label_font_css(font_size_px: f32) -> String {
    format!(
        "600 {:.1}px 'Noto Sans SC', 'PingFang SC', 'Microsoft YaHei', system-ui, sans-serif",
        font_size_px
    )
}

fn is_zero_width_scalar(ch: char) -> bool {
    matches!(
        ch,
        '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{feff}'
    )
}

fn fallback_script_aware_extents(
    text: &str,
    font_size_px: f32,
    visible_glyphs: usize,
) -> Option<(f64, f64, f64, f64, usize)> {
    let font_px = f64::from(font_size_px);
    if !font_px.is_finite() || font_px <= 0.0 {
        return None;
    }
    let advance: f64 = text
        .chars()
        .filter(|ch| !is_zero_width_scalar(*ch))
        .map(|ch| match ch {
            '\u{2e80}'..='\u{9fff}'
            | '\u{ac00}'..='\u{d7af}'
            | '\u{f900}'..='\u{faff}'
            | '\u{fe30}'..='\u{fe4f}'
            | '\u{ff01}'..='\u{ff60}'
            | '\u{ffe0}'..='\u{ffe6}' => font_px,
            _ if (ch as u32) >= 0x1f300 => font_px,
            'i' | 'l' | 'I' | '1' | '.' | ',' | ':' | ';' | '\'' | '!' | '|' | ' ' => {
                font_px * 0.34
            }
            'W' | 'M' | 'm' | 'w' | '@' | '%' => font_px * 0.82,
            _ => font_px * 0.58,
        })
        .sum();
    if advance <= 0.0 {
        return None;
    }
    let half_w = advance / 2.0 + 1.0;
    let half_h = font_px * 0.55 + 1.0;
    Some((half_w, half_w, half_h, half_h, visible_glyphs))
}

#[cfg(target_arch = "wasm32")]
fn active_or_offscreen_measure_ctx() -> Option<CanvasRenderingContext2d> {
    if let Some(ctx) = active_dom_canvas().and_then(|canvas| {
        canvas
            .get_context("2d")
            .ok()??
            .dyn_into::<CanvasRenderingContext2d>()
            .ok()
    }) {
        return Some(ctx);
    }
    CANVAS2D_MEASURE_CTX.with(|cell| {
        let mut borrow = cell.borrow_mut();
        if let Some(existing) = borrow.as_ref() {
            return Some(existing.clone());
        }
        let document = web_sys::window()?.document()?;
        let canvas = document
            .create_element("canvas")
            .ok()?
            .dyn_into::<HtmlCanvasElement>()
            .ok()?;
        canvas.set_width(1);
        canvas.set_height(1);
        let ctx = canvas
            .get_context("2d")
            .ok()??
            .dyn_into::<CanvasRenderingContext2d>()
            .ok()?;
        *borrow = Some(ctx.clone());
        Some(ctx)
    })
}

fn measure_label_local_extents(
    text: &str,
    font_size_px: f32,
) -> Option<(f64, f64, f64, f64, usize)> {
    let visible_glyphs = text.chars().filter(|ch| !is_zero_width_scalar(*ch)).count();
    if visible_glyphs == 0 {
        return None;
    }
    #[cfg(target_arch = "wasm32")]
    if let Some(ctx) = active_or_offscreen_measure_ctx() {
        ctx.set_font(&label_font_css(font_size_px));
        ctx.set_text_align("center");
        ctx.set_text_baseline("middle");
        if let Ok(measure_fn) = Reflect::get(&ctx, &JsValue::from_str("measureText"))
            && let Ok(measure_fn) = measure_fn.dyn_into::<Function>()
            && let Ok(metrics) = measure_fn.call1(&ctx, &JsValue::from_str(text))
        {
            let read_num = |key: &str| {
                Reflect::get(&metrics, &JsValue::from_str(key))
                    .ok()
                    .and_then(|v| v.as_f64())
                    .filter(|n| n.is_finite())
            };
            let width = read_num("width").unwrap_or(0.0);
            let actual_left = read_num("actualBoundingBoxLeft");
            let actual_right = read_num("actualBoundingBoxRight");
            let (left_ext, right_ext) = match (actual_left, actual_right) {
                (Some(l), Some(r)) if (l + r) > 0.0 => (l.max(0.0), r.max(0.0)),
                _ if width > 0.0 => (width / 2.0, width / 2.0),
                _ => return None,
            };
            let actual_ascent = read_num("actualBoundingBoxAscent");
            let actual_descent = read_num("actualBoundingBoxDescent");
            let (ascent, descent) = match (actual_ascent, actual_descent) {
                (Some(a), Some(d)) if (a + d) > 0.0 => (a.max(0.0), d.max(0.0)),
                _ => {
                    let half_h = f64::from(font_size_px) * 0.55;
                    (half_h, half_h)
                }
            };
            // Add 1 CSS px padding on each side for the 2px outline stroke in present_canvas2d.
            return Some((
                left_ext + 1.0,
                right_ext + 1.0,
                ascent + 1.0,
                descent + 1.0,
                visible_glyphs,
            ));
        }
    }
    fallback_script_aware_extents(text, font_size_px, visible_glyphs)
}

pub(crate) fn measure_label_in_view_css_rect(
    text: &str,
    font_size_px: f32,
    transform: &Transform,
    css_w: f64,
    css_h: f64,
) -> Option<([f64; 4], usize)> {
    if css_w <= 0.0 || css_h <= 0.0 {
        return None;
    }
    let (left_ext, right_ext, ascent, descent, glyph_count) =
        measure_label_local_extents(text, font_size_px)?;
    let corners = [
        Vec3::new(-(left_ext as f32), ascent as f32, 0.0),
        Vec3::new(right_ext as f32, ascent as f32, 0.0),
        Vec3::new(-(left_ext as f32), -(descent as f32), 0.0),
        Vec3::new(right_ext as f32, -(descent as f32), 0.0),
    ]
    .map(|corner| transform.transform_point(corner))
    .map(|world_pt| {
        [
            css_w / 2.0 + f64::from(world_pt.x),
            css_h / 2.0 - f64::from(world_pt.y),
        ]
    });
    let min_x = corners.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
    let max_x = corners
        .iter()
        .map(|p| p[0])
        .fold(f64::NEG_INFINITY, f64::max);
    let min_y = corners.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
    let max_y = corners
        .iter()
        .map(|p| p[1])
        .fold(f64::NEG_INFINITY, f64::max);
    let left = min_x.max(0.0);
    let top = min_y.max(0.0);
    let right = max_x.min(css_w);
    let bottom = max_y.min(css_h);
    if right <= left || bottom <= top {
        return None;
    }
    Some(([left, top, right, bottom], glyph_count))
}

pub(crate) fn color_to_rgba_u8(color: Color) -> [u8; 4] {
    let srgba = color.to_srgba();
    [
        (srgba.red.clamp(0.0, 1.0) * 255.0).round() as u8,
        (srgba.green.clamp(0.0, 1.0) * 255.0).round() as u8,
        (srgba.blue.clamp(0.0, 1.0) * 255.0).round() as u8,
        (srgba.alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
    ]
}

#[cfg(target_arch = "wasm32")]
fn rgba_css(rgba: [u8; 4]) -> String {
    if rgba[3] == 255 {
        format!("rgb({},{},{})", rgba[0], rgba[1], rgba[2])
    } else {
        format!(
            "rgba({},{},{},{:.4})",
            rgba[0],
            rgba[1],
            rgba[2],
            f64::from(rgba[3]) / 255.0
        )
    }
}

pub(crate) fn collect_canvas2d_draw_items(
    world: &mut World,
    css_width: f64,
    css_height: f64,
) -> Vec<Canvas2dDrawItem> {
    let mut items = Vec::new();
    if css_width <= 0.0 || css_height <= 0.0 {
        return items;
    }
    let image_dimensions = world
        .get_resource::<Assets<Image>>()
        .map(|assets| {
            assets
                .iter()
                .map(|(id, image)| (id, (image.width(), image.height())))
                .collect::<HashMap<_, _>>()
        })
        .unwrap_or_default();

    let mut query = world.query::<EntityRef>();
    for entity in query.iter(world) {
        if entity.contains::<pixel_pipeline::Composite>()
            || entity.get::<Visibility>() == Some(&Visibility::Hidden)
        {
            continue;
        }
        let Some(transform) = entity.get::<Transform>() else {
            continue;
        };
        let layer = if entity.get::<RenderLayers>() == Some(&RenderLayers::layer(1))
            || !render::is_world_visual(&entity)
        {
            1
        } else {
            0
        };
        let canvas_x = css_width / 2.0 + f64::from(transform.translation.x);
        let canvas_y = css_height / 2.0 - f64::from(transform.translation.y);
        let (bevy_z_rot, _, _) = transform.rotation.to_euler(EulerRot::ZYX);
        let rotation_rad = -f64::from(bevy_z_rot);
        let scale_x = f64::from(transform.scale.x.abs());
        let scale_y = f64::from(transform.scale.y.abs());

        if let Some(sprite) = entity.get::<Sprite>() {
            let image_id = sprite.image.id();
            let image_dims = image_dimensions.get(&image_id).copied();
            let Some((raw_w, raw_h)) = sprite
                .custom_size
                .map(|size| (f64::from(size.x), f64::from(size.y)))
                .or_else(|| image_dims.map(|(w, h)| (f64::from(w), f64::from(h))))
            else {
                continue;
            };
            let width = raw_w * scale_x;
            let height = raw_h * scale_y;
            if width <= 0.0 || height <= 0.0 {
                continue;
            }
            let rgba = color_to_rgba_u8(sprite.color);
            if rgba[3] == 0 {
                continue;
            }
            let kind = if image_dims.is_some() {
                Canvas2dDrawKind::TexturedQuad {
                    image_id,
                    width,
                    height,
                    tint_rgba: rgba,
                }
            } else {
                Canvas2dDrawKind::SolidRect {
                    width,
                    height,
                    rgba,
                }
            };
            items.push(Canvas2dDrawItem {
                layer,
                z: transform.translation.z,
                entity_bits: entity.id().to_bits(),
                canvas_x,
                canvas_y,
                rotation_rad,
                kind,
            });
        } else if let Some(text) = entity.get::<Text2d>() {
            if text.0.is_empty() {
                continue;
            }
            let font_size_px = match entity.get::<TextFont>().map(|font| font.font_size) {
                Some(FontSize::Px(px)) => px,
                _ => 10.0,
            };
            let rgba = entity
                .get::<TextColor>()
                .map(|color| color_to_rgba_u8(color.0))
                .unwrap_or([226, 232, 240, 220]);
            if rgba[3] == 0 {
                continue;
            }
            items.push(Canvas2dDrawItem {
                layer,
                z: transform.translation.z,
                entity_bits: entity.id().to_bits(),
                canvas_x,
                canvas_y,
                rotation_rad,
                kind: Canvas2dDrawKind::Label {
                    text: text.0.clone(),
                    font_size_px,
                    rgba,
                },
            });
        }
    }

    items.sort_by(|left, right| {
        left.layer
            .cmp(&right.layer)
            .then_with(|| left.z.total_cmp(&right.z))
            .then_with(|| left.entity_bits.cmp(&right.entity_bits))
    });
    items
}

#[cfg(target_arch = "wasm32")]
impl SpriteAtlasCache {
    fn get_or_build(
        &mut self,
        document: &web_sys::Document,
        images: &Assets<Image>,
        image_id: AssetId<Image>,
        tint: [u8; 4],
    ) -> Option<HtmlCanvasElement> {
        if let Some(cached) = self.entries.get(&(image_id, tint)) {
            return Some(cached.clone());
        }
        let image = images.get(image_id)?;
        let width = image.width();
        let height = image.height();
        let data = image.data.as_deref()?;
        let expected_len = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        if width == 0 || height == 0 || data.len() < expected_len {
            return None;
        }
        if self.entries.len() >= 128 {
            self.entries.clear();
        }
        let offscreen = document
            .create_element("canvas")
            .ok()?
            .dyn_into::<HtmlCanvasElement>()
            .ok()?;
        offscreen.set_width(width);
        offscreen.set_height(height);
        let ctx = offscreen
            .get_context("2d")
            .ok()??
            .dyn_into::<CanvasRenderingContext2d>()
            .ok()?;
        for y in 0..height {
            for x in 0..width {
                let offset = ((y * width + x) * 4) as usize;
                let alpha = ((u16::from(data[offset + 3]) * u16::from(tint[3]) + 127) / 255) as u8;
                if alpha == 0 {
                    continue;
                }
                let r = ((u16::from(data[offset]) * u16::from(tint[0]) + 127) / 255) as u8;
                let g = ((u16::from(data[offset + 1]) * u16::from(tint[1]) + 127) / 255) as u8;
                let b = ((u16::from(data[offset + 2]) * u16::from(tint[2]) + 127) / 255) as u8;
                ctx.set_fill_style_str(&rgba_css([r, g, b, alpha]));
                ctx.fill_rect(f64::from(x), f64::from(y), 1.0, 1.0);
            }
        }
        self.entries.insert((image_id, tint), offscreen.clone());
        Some(offscreen)
    }
}

fn present_canvas2d(world: &mut World) {
    #[cfg(target_arch = "wasm32")]
    {
        let (mounted, layout, render_version, has_render_state) = {
            let runtime = world.resource::<BevyRuntimeState>();
            (
                runtime.mounted,
                runtime.last_pixel_layout,
                runtime.render_version,
                runtime.render_state.is_some(),
            )
        };
        let Some((document, canvas, ctx)) = (|| {
            let document = web_sys::window()?.document()?;
            let canvas = active_dom_canvas()?;
            let ctx = canvas
                .get_context("2d")
                .ok()??
                .dyn_into::<CanvasRenderingContext2d>()
                .ok()?;
            Some((document, canvas, ctx))
        })() else {
            return;
        };

        let _ = ctx.set_transform(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
        ctx.set_fill_style_str("#0a121a");
        ctx.fill_rect(
            0.0,
            0.0,
            f64::from(canvas.width().max(1)),
            f64::from(canvas.height().max(1)),
        );
        if !mounted {
            return;
        }
        let Some(layout) = layout else {
            return;
        };
        if layout.css.x <= 0.0 || layout.css.y <= 0.0 {
            return;
        }

        let items = collect_canvas2d_draw_items(world, layout.css.x, layout.css.y);
        let scale_x = f64::from(layout.frame.x) / layout.css.x;
        let scale_y = f64::from(layout.frame.y) / layout.css.y;
        let _ = ctx.set_transform(scale_x, 0.0, 0.0, scale_y, 0.0, 0.0);
        ctx.set_image_smoothing_enabled(false);
        ctx.set_text_align("center");
        ctx.set_text_baseline("middle");
        ctx.set_line_join("round");

        let Some(images) = world.get_resource::<Assets<Image>>() else {
            return;
        };
        CANVAS2D_ATLAS_CACHE.with(|cache_cell| {
            let mut cache = cache_cell.borrow_mut();
            for item in &items {
                match &item.kind {
                    Canvas2dDrawKind::SolidRect {
                        width,
                        height,
                        rgba,
                    } => {
                        ctx.set_fill_style_str(&rgba_css(*rgba));
                        if item.rotation_rad.abs() <= 1e-5 {
                            ctx.fill_rect(
                                item.canvas_x - width / 2.0,
                                item.canvas_y - height / 2.0,
                                *width,
                                *height,
                            );
                        } else {
                            ctx.save();
                            let _ = ctx.translate(item.canvas_x, item.canvas_y);
                            let _ = ctx.rotate(item.rotation_rad);
                            ctx.fill_rect(-width / 2.0, -height / 2.0, *width, *height);
                            ctx.restore();
                        }
                    }
                    Canvas2dDrawKind::TexturedQuad {
                        image_id,
                        width,
                        height,
                        tint_rgba,
                    } => {
                        let Some(offscreen) =
                            cache.get_or_build(&document, images, *image_id, *tint_rgba)
                        else {
                            continue;
                        };
                        if item.rotation_rad.abs() <= 1e-5 {
                            let _ = ctx.draw_image_with_html_canvas_element_and_dw_and_dh(
                                &offscreen,
                                item.canvas_x - width / 2.0,
                                item.canvas_y - height / 2.0,
                                *width,
                                *height,
                            );
                        } else {
                            ctx.save();
                            let _ = ctx.translate(item.canvas_x, item.canvas_y);
                            let _ = ctx.rotate(item.rotation_rad);
                            let _ = ctx.draw_image_with_html_canvas_element_and_dw_and_dh(
                                &offscreen,
                                -width / 2.0,
                                -height / 2.0,
                                *width,
                                *height,
                            );
                            ctx.restore();
                        }
                    }
                    Canvas2dDrawKind::Label {
                        text,
                        font_size_px,
                        rgba,
                    } => {
                        ctx.set_font(&label_font_css(*font_size_px));
                        ctx.set_stroke_style_str("rgba(10,18,26,0.78)");
                        ctx.set_line_width(2.0);
                        let _ = ctx.stroke_text(text, item.canvas_x, item.canvas_y);
                        ctx.set_fill_style_str(&rgba_css(*rgba));
                        let _ = ctx.fill_text(text, item.canvas_x, item.canvas_y);
                    }
                }
            }
        });
        if has_render_state {
            notify_frame_presented(BackendMode::Canvas2d, render_version);
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = world;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headless_canvas2d_app_reconciles_bevy_scene_materials_labels_and_metrics() {
        let input = json!({
            "locale": "zh",
            "snapshot": {
                "config": { "space": { "width_cm": 100_000, "depth_cm": 100_000, "height_cm": 10_000 } },
                "model": {
                    "module_visual_entities": {
                        "smelter-0": {
                            "entity_id": "smelter-0",
                            "module_id": "runtime_factory",
                            "kind": "factory",
                            "factory_kind": "factory.smelter.mk1",
                            "anchor": { "type": "absolute", "data": { "pos": { "x_cm": 70_000, "y_cm": 35_000, "z_cm": 0 } } }
                        }
                    }
                }
            },
            "lists": {
                "locations": [{
                    "id": "loc-0",
                    "name": "主矿场锚点",
                    "pos": { "x_cm": 30_000, "y_cm": 40_000, "z_cm": 0 },
                    "fragment_profile": {
                        "blocks": {
                            "blocks": [{
                                "origin_cm": { "x_cm": 0, "y_cm": 0, "z_cm": 0 },
                                "size_cm": { "x_cm": 18_000, "y_cm": 8_000, "z_cm": 18_000 },
                                "density_kg_per_m3": 3200,
                                "compounds": { "ppm": { "silicate_matrix": 900_000 } }
                            }]
                        }
                    }
                }],
                "agents": [{
                    "id": "agent-0",
                    "name": "先锋采掘机",
                    "location_id": "loc-0",
                    "pos": { "x_cm": 55_000, "y_cm": 50_000, "z_cm": 0 }
                }]
            },
            "selection": { "kind": "agent", "id": "agent-0" }
        });
        let render_state: RenderState =
            serde_json::from_value(host_state::build_render_state(&input)).unwrap();

        BRIDGE_SHARED.with(|shared| {
            let mut shared = shared.borrow_mut();
            shared.mounted = true;
            shared.backend_mode = Some(BackendMode::Canvas2d);
            shared.render_state = Some(render_state);
            shared.render_version = 42;
        });

        let mut app = build_headless_canvas2d_app();
        app.update();

        let items = collect_canvas2d_draw_items(app.world_mut(), 960.0, 540.0);
        assert!(!items.is_empty());

        let textured_count = items
            .iter()
            .filter(|item| matches!(item.kind, Canvas2dDrawKind::TexturedQuad { .. }))
            .count();
        assert!(
            textured_count >= 2,
            "expected textured quads for agent.png and material shells, got {textured_count}"
        );

        let labels = items
            .iter()
            .filter_map(|item| match &item.kind {
                Canvas2dDrawKind::Label { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(
            labels.iter().any(|text| text.contains("先锋采掘机")),
            "expected selected CJK agent label in Canvas2D draw items, got {labels:?}"
        );

        // Verify two-pass layer ordering: all layer-0 world items precede layer-1 UI/text items.
        let first_ui = items.iter().position(|item| item.layer == 1).unwrap();
        assert!(items[..first_ui].iter().all(|item| item.layer == 0));
        assert!(items[first_ui..].iter().all(|item| item.layer == 1));

        let metrics: Value = serde_json::from_str(&display_metrics::display_metrics()).unwrap();
        assert_eq!(metrics["status"], "observed");
        assert_eq!(metrics["render_version"], 42);
        assert_eq!(metrics["agent_body_sprites"], 1);
        assert_eq!(metrics["renderer_backend"], "canvas2d");

        BRIDGE_SHARED.with(|shared| {
            let mut shared = shared.borrow_mut();
            shared.mounted = false;
            shared.backend_mode = None;
            shared.render_state = None;
        });
    }

    #[test]
    fn hidden_entities_are_excluded_from_canvas2d_draw_items() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        app.init_resource::<Assets<Image>>();
        app.world_mut().spawn((
            Sprite::from_color(Color::srgb_u8(110, 231, 183), Vec2::new(16.0, 12.0)),
            Transform::from_xyz(10.0, -20.0, 1.0),
        ));
        app.world_mut().spawn((
            Text2d::new("visible-label"),
            Transform::from_xyz(0.0, 0.0, 3.0),
            Visibility::Visible,
        ));
        app.world_mut().spawn((
            Text2d::new("budget-hidden-label"),
            Transform::from_xyz(0.0, 10.0, 3.0),
            Visibility::Hidden,
        ));

        let items = collect_canvas2d_draw_items(app.world_mut(), 800.0, 600.0);
        assert_eq!(items.len(), 2);
        assert!(matches!(items[0].kind, Canvas2dDrawKind::SolidRect { .. }));
        assert_eq!(items[0].canvas_x, 410.0);
        assert_eq!(items[0].canvas_y, 320.0);
        assert!(matches!(
            &items[1].kind,
            Canvas2dDrawKind::Label { text, .. } if text == "visible-label"
        ));
    }

    #[test]
    fn label_layout_measurement_distinguishes_cjk_widths_clamps_edges_and_skips_zero_width() {
        let center = Transform::from_xyz(0.0, 0.0, 3.0);
        let (cjk_rect, cjk_glyphs) =
            measure_label_in_view_css_rect("先锋采掘", 12.0, &center, 800.0, 600.0).unwrap();
        let (narrow_rect, narrow_glyphs) =
            measure_label_in_view_css_rect("iiii", 12.0, &center, 800.0, 600.0).unwrap();
        assert_eq!(cjk_glyphs, 4);
        assert_eq!(narrow_glyphs, 4);
        assert!(
            (cjk_rect[2] - cjk_rect[0]) > (narrow_rect[2] - narrow_rect[0]) * 2.0,
            "full-width CJK rect must be wider than narrow Latin rect"
        );

        // Zero-width format characters produce no laid-out box.
        assert!(
            measure_label_in_view_css_rect("\u{200b}\u{feff}", 12.0, &center, 800.0, 600.0)
                .is_none()
        );

        // Partially clipped edge label clamps within [0..css_w, 0..css_h], while fully off-canvas returns None.
        let left_edge = Transform::from_xyz(-395.0, 0.0, 3.0);
        let (clamped, _) =
            measure_label_in_view_css_rect("先锋采掘", 12.0, &left_edge, 800.0, 600.0).unwrap();
        assert_eq!(clamped[0], 0.0);
        assert!(clamped[2] > 0.0 && clamped[2] <= 800.0);

        let off_screen = Transform::from_xyz(-500.0, 0.0, 3.0);
        assert!(
            measure_label_in_view_css_rect("先锋采掘", 12.0, &off_screen, 800.0, 600.0).is_none()
        );
    }
}
