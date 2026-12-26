use std::array;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};

use glam::{Mat3, Vec2};
use niri_config::{BlockOutFrom, CornerRadius};
use smithay::backend::renderer::element::{Element, Id, RenderElement};
use smithay::backend::renderer::gles::{
    GlesError, GlesFrame, GlesRenderer, GlesTexProgram, Uniform,
};
use smithay::backend::renderer::utils::{CommitCounter, OpaqueRegions};
use smithay::backend::renderer::Color32F;
use smithay::utils::user_data::UserDataMap;
use smithay::utils::{Buffer, Logical, Physical, Point, Rectangle, Scale, Size, Transform};
use wayland_server::backend::ObjectId;

use crate::backend::tty::{TtyFrame, TtyRenderer, TtyRendererError};
use crate::render_helpers::background_effect::RenderParams;
use crate::render_helpers::effect_buffer::EffectBuffer;
use crate::render_helpers::renderer::AsGlesFrame as _;
use crate::render_helpers::shaders::{mat3_uniform, Shaders};
use crate::render_helpers::{RenderCtx, RenderIntent, RenderTarget};
use crate::utils::region::TransformedRegion;

#[derive(Debug)]
pub struct Xray {
    // The buffers are per-render-target to avoid constant rerendering when screencasting.
    pub background: [Rc<RefCell<EffectBuffer>>; RenderTarget::COUNT],
    pub workspace_backgrounds: HashMap<u64, [Rc<RefCell<EffectBuffer>>; RenderTarget::COUNT]>,
    pub backdrop: [Rc<RefCell<EffectBuffer>>; RenderTarget::COUNT],
    pub backdrop_color: Color32F,
    pub workspaces: Vec<(u64, Rectangle<f64, Logical>, Color32F)>,
    capture_protection: RefCell<CaptureProtection>,
}

#[derive(Debug, Default)]
struct CaptureProtection {
    layers: Vec<(ObjectId, BlockOutFrom)>,
    generation: Rc<()>,
}

/// Position for drawing xray background.
#[derive(Debug, Clone, Copy)]
pub struct XrayPos {
    /// Position of geometry relative to the backdrop in zoomed coordinates.
    ///
    /// Should be upscaled by `zoom` to get position in backdrop coordinates.
    pub pos_in_backdrop: Point<f64, Logical>,

    /// Zoom factor between backdrop coordinates and geometry.
    pub zoom: f64,
}

impl XrayPos {
    pub fn new(pos_in_backdrop: Point<f64, Logical>, zoom: f64) -> Self {
        Self {
            pos_in_backdrop: pos_in_backdrop.downscale(zoom),
            zoom,
        }
    }

    pub fn offset(mut self, offset: Point<f64, Logical>) -> Self {
        self.pos_in_backdrop += offset;
        self
    }
}

impl Default for XrayPos {
    fn default() -> Self {
        Self {
            pos_in_backdrop: Point::new(0., 0.),
            zoom: 1.,
        }
    }
}

#[derive(Debug)]
enum XrayBuffer {
    Live(Rc<RefCell<EffectBuffer>>),
    Snapshot(Weak<RefCell<EffectBuffer>>),
}

impl XrayBuffer {
    fn new(buffer: &Rc<RefCell<EffectBuffer>>, intent: RenderIntent) -> Self {
        match intent {
            RenderIntent::UnmapSnapshot { .. } => Self::Snapshot(Rc::downgrade(buffer)),
            _ => Self::Live(Rc::clone(buffer)),
        }
    }
}

#[derive(Debug)]
pub struct XrayElement {
    buffer: XrayBuffer,
    id: Id,
    geometry: Rectangle<f64, Logical>,
    src: Rectangle<f64, Buffer>,
    subregion: Option<TransformedRegion>,
    input_to_clip_geo: Mat3,
    clip_geo_size: Vec2,
    corner_radius: CornerRadius,
    scale: f32,
    blur: bool,
    noise: f32,
    saturation: f32,
    bg_color: Color32F,
    program: Option<GlesTexProgram>,
}

impl Xray {
    pub fn new() -> Self {
        Self {
            background: array::from_fn(|_| Rc::new(RefCell::new(EffectBuffer::new()))),
            workspace_backgrounds: HashMap::new(),
            backdrop: array::from_fn(|_| Rc::new(RefCell::new(EffectBuffer::new()))),
            backdrop_color: Color32F::TRANSPARENT,
            workspaces: Vec::new(),
            capture_protection: RefCell::default(),
        }
    }

    pub(crate) fn update_capture_protection(
        &self,
        layers: impl Iterator<Item = (ObjectId, BlockOutFrom)>,
    ) -> bool {
        let layers: Vec<_> = layers.collect();
        let mut protection = self.capture_protection.borrow_mut();
        if protection.layers != layers {
            protection.layers = layers;
            protection.generation = Rc::new(());
        }
        !protection.layers.is_empty()
    }

    pub(crate) fn capture_protection_token(&self) -> Weak<()> {
        Rc::downgrade(&self.capture_protection.borrow().generation)
    }

    pub(crate) fn matches_capture_protection(&self, token: &Weak<()>) -> bool {
        let protection = self.capture_protection.borrow();
        token.as_ptr() == Rc::as_ptr(&protection.generation)
    }

    /// 同步当前输出中可见且有专属层的工作区；删除的缓存随最后一个渲染引用释放。
    pub fn sync_workspace_backgrounds(&mut self, workspaces: HashSet<u64>) {
        self.workspace_backgrounds
            .retain(|workspace, _| workspaces.contains(workspace));
        for workspace in workspaces {
            self.workspace_backgrounds
                .entry(workspace)
                .or_insert_with(|| array::from_fn(|_| Rc::new(RefCell::new(EffectBuffer::new()))));
        }
        if self.workspace_backgrounds.is_empty() {
            self.workspace_backgrounds.shrink_to_fit();
        }
    }

    /// 枚举共享及专属缓存，供尺寸更新和全部渲染目标的帧末清理使用。
    pub fn background_buffers(&self) -> impl Iterator<Item = &Rc<RefCell<EffectBuffer>>> {
        self.background
            .iter()
            .chain(self.workspace_backgrounds.values().flatten())
    }

    fn background_for_workspace(
        &self,
        workspace: u64,
        target: RenderTarget,
    ) -> &Rc<RefCell<EffectBuffer>> {
        &self
            .workspace_backgrounds
            .get(&workspace)
            .unwrap_or(&self.background)[target as usize]
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &self,
        ctx: RenderCtx<GlesRenderer>,
        params: RenderParams,
        xray_pos: XrayPos,
        blur: bool,
        noise: f32,
        saturation: f32,
        push: &mut dyn FnMut(XrayElement),
    ) {
        let program = Shaders::get(ctx.renderer).postprocess_and_clip.clone();

        let zoom = xray_pos.zoom;
        let pos_in_backdrop = xray_pos.pos_in_backdrop.upscale(zoom);

        let (clip_geo, corner_radius) = params
            .clip
            .unwrap_or((params.geometry, CornerRadius::default()));

        let clip_offset = clip_geo.loc - params.geometry.loc;
        let clip_pos_in_backdrop = pos_in_backdrop + clip_offset.upscale(zoom);

        let geo_in_backdrop = Rectangle::new(pos_in_backdrop, params.geometry.size.upscale(zoom));

        let background_target = match ctx.intent {
            RenderIntent::UnmapSnapshot { background_target } => background_target,
            _ => ctx.target,
        };
        let backdrop_buffer = &self.backdrop[background_target as usize];
        let mut backdrop = backdrop_buffer.borrow_mut();
        let backdrop_geo = Rectangle::from_size(backdrop.logical_size());
        let intersection_with_backdrop = backdrop_geo.intersection(geo_in_backdrop);

        let mut skip_backdrop = intersection_with_backdrop.is_none();

        for (workspace, ws_geo, bg_color) in &self.workspaces {
            // If the background color is opaque, check if the workspace fully covers the
            // element. In this case, we will skip the backdrop element since it's fully
            // covered.
            //
            // FIXME: also implement some way to check if the background elements are fully
            // covered in opaque regions, and not just the niri background color is opaque
            let covers_element = bg_color.is_opaque() && ws_geo.contains_rect(geo_in_backdrop);
            let crop = if covers_element {
                // No need to intersect, we know it's fully covered.
                Some(geo_in_backdrop)
            } else {
                ws_geo.intersection(geo_in_backdrop)
            };

            let Some(crop) = crop else {
                continue;
            };

            let buffer = self.background_for_workspace(*workspace, background_target);
            let mut background = buffer.borrow_mut();
            let prev = background.commit();
            if !background.prepare(ctx.renderer, blur) {
                continue;
            }
            if background.commit() != prev {
                trace!("background damaged");
            }
            skip_backdrop |= covers_element;
            let clip_geo_size = Vec2::new(clip_geo.size.w as f32, clip_geo.size.h as f32);
            let buf_size = background.logical_size();

            // If crop contains the intersection with backdrop, then the workspace fully
            // covers the backdrop, so we can skip the backdrop.
            //
            // This can happen when the overview is closed (so workspaces align left/right with
            // the backdrop) and the window is peeking out off screen to the side. In this
            // case, this off-screen part is on top of nothing, neither workspace nor backdrop,
            // but since the window doesn't fully cover the workspace, the check above doesn't
            // skip the backdrop.
            if bg_color.is_opaque()
                && intersection_with_backdrop.is_some_and(|backdrop| crop.contains_rect(backdrop))
            {
                skip_backdrop = true;
            }

            // This can be different from zoom for surfaces that do not scale with
            // workspaces, e.g. layer-shell top and overlay layer.
            let ws_zoom = ws_geo.size / buf_size;

            let src = Rectangle::new(crop.loc - ws_geo.loc, crop.size).downscale(ws_zoom);
            let src = src.to_buffer(background.scale(), Transform::Normal, &buf_size);

            let buf_size = Vec2::new(buf_size.w as f32, buf_size.h as f32);
            let pos_against_buf = (clip_pos_in_backdrop - ws_geo.loc).downscale(ws_zoom);
            let pos_against_buf = Vec2::new(pos_against_buf.x as f32, pos_against_buf.y as f32);
            let ws_zoom_vec = Vec2::new(ws_zoom.x as f32, ws_zoom.y as f32);
            let input_to_clip_geo = Mat3::from_scale(ws_zoom_vec / zoom as f32)
                * Mat3::from_scale(buf_size / clip_geo_size)
                * Mat3::from_translation(-pos_against_buf / buf_size);

            let mut geometry =
                Rectangle::new(crop.loc - geo_in_backdrop.loc, crop.size).downscale(zoom);
            geometry.loc += params.geometry.loc;

            let elem = XrayElement {
                buffer: XrayBuffer::new(buffer, ctx.intent),
                id: background.id().clone(),
                geometry,
                src,
                subregion: params.subregion.clone(),
                input_to_clip_geo,
                clip_geo_size,
                corner_radius,
                scale: params.scale as f32,
                blur,
                noise,
                saturation,
                bg_color: *bg_color,
                program: program.clone(),
            };
            push(elem);
        }

        // If the backdrop is fully covered by opaque background, we can skip it.
        if skip_backdrop {
            return;
        }

        let prev = backdrop.commit();
        if backdrop.prepare(ctx.renderer, blur) {
            if backdrop.commit() != prev {
                trace!("backdrop damaged");
            }

            let buf_size = backdrop.logical_size();
            let src = geo_in_backdrop.to_buffer(backdrop.scale(), Transform::Normal, &buf_size);

            let mut clip_geo_in_backdrop = Rectangle::new(clip_offset, clip_geo.size).upscale(zoom);
            clip_geo_in_backdrop.loc += geo_in_backdrop.loc;

            let clip_pos_in_backdrop = Vec2::new(
                clip_geo_in_backdrop.loc.x as f32,
                clip_geo_in_backdrop.loc.y as f32,
            );
            let clip_geo_size = Vec2::new(
                clip_geo_in_backdrop.size.w as f32,
                clip_geo_in_backdrop.size.h as f32,
            );

            let buf_size = Vec2::new(buf_size.w as f32, buf_size.h as f32);
            let input_to_clip_geo = Mat3::from_scale(buf_size / clip_geo_size)
                * Mat3::from_translation(-clip_pos_in_backdrop / buf_size);

            let elem = XrayElement {
                buffer: XrayBuffer::new(backdrop_buffer, ctx.intent),
                id: backdrop.id().clone(),
                geometry: params.geometry,
                src,
                subregion: params.subregion.clone(),
                input_to_clip_geo,
                clip_geo_size,
                corner_radius: corner_radius.scaled_by(zoom as f32),
                scale: params.scale as f32,
                blur,
                noise,
                saturation,
                bg_color: self.backdrop_color,
                program: program.clone(),
            };
            push(elem);
        }
    }
}

impl XrayElement {
    fn compute_uniforms(&self) -> [Uniform<'static>; 7] {
        [
            Uniform::new("niri_scale", self.scale),
            Uniform::new("geo_size", <[f32; 2]>::from(self.clip_geo_size)),
            Uniform::new("corner_radius", <[f32; 4]>::from(self.corner_radius)),
            mat3_uniform("input_to_geo", self.input_to_clip_geo),
            Uniform::new("noise", self.noise),
            Uniform::new("saturation", self.saturation),
            Uniform::new("bg_color", self.bg_color.components()),
        ]
    }
}

impl Element for XrayElement {
    fn id(&self) -> &Id {
        &self.id
    }

    fn current_commit(&self) -> CommitCounter {
        match &self.buffer {
            XrayBuffer::Live(buffer) => buffer.borrow().commit(),
            XrayBuffer::Snapshot(buffer) => buffer
                .upgrade()
                .map(|buffer| buffer.borrow().commit())
                .unwrap_or_default(),
        }
    }

    fn src(&self) -> Rectangle<f64, Buffer> {
        self.src
    }

    fn geometry(&self, scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.geometry.to_physical_precise_round(scale)
    }

    fn opaque_regions(&self, _scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        // FIXME: if bg_color alpha is 1 then compute opaque regions here taking corners into
        // account
        OpaqueRegions::default()
    }
}

impl RenderElement<GlesRenderer> for XrayElement {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        _opaque_regions: &[Rectangle<i32, Physical>],
        _cache: Option<&UserDataMap>,
    ) -> Result<(), GlesError> {
        let snapshot_buffer;
        let mut buffer = match &self.buffer {
            XrayBuffer::Live(buffer) => buffer.borrow_mut(),
            XrayBuffer::Snapshot(buffer) => {
                let Some(buffer) = buffer.upgrade() else {
                    return Ok(());
                };
                snapshot_buffer = buffer;
                snapshot_buffer.borrow_mut()
            }
        };
        let texture = match buffer.render(frame, self.blur) {
            Ok(x) => x,
            Err(err) => {
                warn!("error rendering effect buffer: {err:?}");
                return Ok(());
            }
        };

        // FIXME: avoid reallocating a fresh Vec here somehow.
        let mut filtered_damage = Vec::new();
        let damage = if let Some(subregion) = &self.subregion {
            let src_to_geo = self.geometry.size / self.src.size;

            // Compute crop in geometry coordinates.
            let mut crop = src;
            crop.loc -= self.src.loc;
            crop = crop.upscale(src_to_geo);
            let mut crop = crop.to_logical(1., Transform::Normal, &Size::default());

            // Then convert to subregion coordinates.
            crop.loc += self.geometry.loc;

            subregion.filter_damage(crop, dst, damage, &mut filtered_damage);

            if filtered_damage.is_empty() {
                return Ok(());
            }
            &filtered_damage[..]
        } else {
            damage
        };

        let uniforms = self.program.is_some().then(|| self.compute_uniforms());
        let uniforms = uniforms.as_ref().map_or(&[][..], |x| &x[..]);

        frame.render_texture_from_to(
            &texture,
            src,
            dst,
            damage,
            // FIXME: opaque regions need to be filtered like damage.
            &[],
            Transform::Normal,
            1.,
            self.program.as_ref(),
            uniforms,
        )
    }
}

#[cfg(test)]
mod workspace_background_tests {
    use smithay::backend::allocator::Fourcc;
    use smithay::backend::egl::native::EGLSurfacelessDisplay;
    use smithay::backend::egl::{EGLContext, EGLDisplay};
    use smithay::backend::renderer::element::Kind;

    use super::*;
    use crate::render_helpers::blur::BlurOptions;
    use crate::render_helpers::solid_color::{SolidColorBuffer, SolidColorRenderElement};
    use crate::render_helpers::{render_to_vec, resources, shaders};

    #[test]
    fn disabled_workspaces_keep_one_shared_buffer_set() {
        let mut xray = Xray::new();
        let shared = Rc::downgrade(&xray.background[0]);
        for _ in 0..3 {
            xray.sync_workspace_backgrounds(HashSet::new());
            assert_eq!(xray.background_buffers().count(), RenderTarget::COUNT);
            assert_eq!(xray.workspace_backgrounds.capacity(), 0);
            for workspace in [1, 2, 3] {
                assert!(Rc::ptr_eq(
                    xray.background_for_workspace(workspace, RenderTarget::Output),
                    &shared.upgrade().unwrap()
                ));
            }
        }
    }

    #[test]
    fn scoped_workspaces_and_capture_targets_use_distinct_buffers() {
        let mut xray = Xray::new();
        xray.sync_workspace_backgrounds(HashSet::from([42, 84]));
        let mut ids = HashSet::new();
        for buffers in std::iter::once(&xray.background).chain(xray.workspace_backgrounds.values())
        {
            for buffer in buffers {
                assert!(ids.insert(buffer.borrow().id().clone()));
            }
        }
        assert_eq!(ids.len(), 3 * RenderTarget::COUNT);
        for target in [
            RenderTarget::Output,
            RenderTarget::Screencast,
            RenderTarget::ScreenCapture,
        ] {
            assert!(!Rc::ptr_eq(
                xray.background_for_workspace(42, target),
                xray.background_for_workspace(84, target)
            ));
            assert!(Rc::ptr_eq(
                xray.background_for_workspace(100, target),
                &xray.background[target as usize]
            ));
        }
    }

    #[test]
    fn switching_deleting_and_disabling_release_unused_cache_sets() {
        let mut xray = Xray::new();
        let shared = Rc::downgrade(&xray.background[0]);
        xray.sync_workspace_backgrounds(HashSet::from([42, 84]));
        let removed: Vec<_> = xray.workspace_backgrounds[&42]
            .iter()
            .map(Rc::downgrade)
            .collect();
        let retained: Vec<_> = xray.workspace_backgrounds[&84]
            .iter()
            .map(Rc::downgrade)
            .collect();
        xray.sync_workspace_backgrounds(HashSet::from([84, 126]));
        assert!(removed.iter().all(|buffer| buffer.upgrade().is_none()));
        for (index, buffer) in retained.iter().enumerate() {
            assert!(Rc::ptr_eq(
                &buffer.upgrade().unwrap(),
                &xray.workspace_backgrounds[&84][index]
            ));
        }
        let new: Vec<_> = xray.workspace_backgrounds[&126]
            .iter()
            .map(Rc::downgrade)
            .collect();
        xray.sync_workspace_backgrounds(HashSet::new());
        assert!(retained
            .iter()
            .chain(new.iter())
            .all(|buffer| buffer.upgrade().is_none()));
        assert_eq!(xray.workspace_backgrounds.capacity(), 0);
        assert!(Rc::ptr_eq(&shared.upgrade().unwrap(), &xray.background[0]));
    }

    #[test]
    fn output_removal_releases_every_cache() {
        let mut xray = Xray::new();
        xray.sync_workspace_backgrounds(HashSet::from([42]));
        let buffers: Vec<_> = xray
            .background_buffers()
            .chain(xray.backdrop.iter())
            .map(Rc::downgrade)
            .collect();
        drop(xray);
        assert!(buffers.iter().all(|buffer| buffer.upgrade().is_none()));
    }

    fn test_renderer() -> GlesRenderer {
        let mut renderer = unsafe {
            let display = EGLDisplay::new(EGLSurfacelessDisplay).unwrap();
            let context = EGLContext::new(&display).unwrap();
            GlesRenderer::new(context).unwrap()
        };
        resources::init(&mut renderer);
        shaders::init(&mut renderer);
        renderer
    }

    #[test]
    fn unmap_snapshot_routes_scoped_shared_and_backdrop_buffers() {
        let mut renderer = test_renderer();
        let mut xray = Xray::new();
        xray.sync_workspace_backgrounds(HashSet::from([42]));
        let region = |left| Rectangle::new((left, 0.).into(), (8., 8.).into());
        xray.workspaces = vec![
            (42, region(0.), Color32F::TRANSPARENT),
            (84, region(8.), Color32F::TRANSPARENT),
        ];
        let output_colors = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]];
        let cast_colors = [[0, 0, 255, 255], [255, 0, 0, 255], [0, 255, 0, 255]];
        let capture_colors = [[0, 255, 255, 255], [255, 0, 255, 255], [255, 255, 0, 255]];
        for (target, colors) in [
            (RenderTarget::Output, output_colors),
            (RenderTarget::Screencast, cast_colors),
            (RenderTarget::ScreenCapture, capture_colors),
        ] {
            let target = target as usize;
            for ((buffer, width), color) in [
                (&xray.workspace_backgrounds[&42][target], 8),
                (&xray.background[target], 8),
                (&xray.backdrop[target], 24),
            ]
            .into_iter()
            .zip(colors)
            {
                let mut buffer = buffer.borrow_mut();
                buffer.update_size((width, 8).into(), 1.0.into());
                let solid = SolidColorBuffer::new(
                    (f64::from(width), 8.),
                    color.map(|channel| f32::from(channel) / 255.),
                );
                buffer.elements().push(
                    SolidColorRenderElement::from_buffer(&solid, (0., 0.), 1., Kind::Unspecified)
                        .into(),
                );
            }
        }

        let snapshot = |background_target| RenderIntent::UnmapSnapshot { background_target };
        for (target, intent, expected) in [
            (RenderTarget::Output, RenderIntent::Normal, output_colors),
            (
                RenderTarget::Output,
                snapshot(RenderTarget::Screencast),
                cast_colors,
            ),
            (
                RenderTarget::Screencast,
                snapshot(RenderTarget::Screencast),
                cast_colors,
            ),
            (
                RenderTarget::Screencast,
                snapshot(RenderTarget::Output),
                output_colors,
            ),
            (
                RenderTarget::ScreenCapture,
                RenderIntent::Normal,
                capture_colors,
            ),
            (RenderTarget::Output, RenderIntent::Normal, output_colors),
        ] {
            let pixels =
                render_background(&mut renderer, &xray, target, intent, (24, 8).into(), false);
            for (column, color) in [4, 12, 20].into_iter().zip(expected) {
                assert_pixel(&pixels, 24, column, 4, color);
            }
        }
    }

    #[test]
    fn unmap_snapshot_reads_live_background_without_retaining_removed_cache() {
        let mut renderer = test_renderer();
        let mut xray = Xray::new();
        let workspace = 42;
        let size = Size::<i32, Physical>::from((16, 16));
        let target = RenderTarget::Output;
        let intent = RenderIntent::UnmapSnapshot {
            background_target: target,
        };
        xray.sync_workspace_backgrounds(HashSet::from([workspace]));
        xray.workspaces = vec![(
            workspace,
            Rectangle::from_size(size.to_f64().to_logical(1.)),
            Color32F::BLACK,
        )];
        let cache = &xray.workspace_backgrounds[&workspace][target as usize];
        cache.borrow_mut().update_size(size, 1.0.into());
        let set_background = |color| {
            let solid = SolidColorBuffer::new((16., 16.), color);
            let mut buffer = cache.borrow_mut();
            let elements = buffer.elements();
            elements.clear();
            elements.push(
                SolidColorRenderElement::from_buffer(&solid, (0., 0.), 1., Kind::Unspecified)
                    .into(),
            );
        };
        set_background([1., 0., 0., 1.]);
        let elements = background_elements(&mut renderer, &xray, target, intent, size, false);
        let draw_snapshot = |renderer: &mut GlesRenderer| {
            render_to_vec(
                renderer,
                size,
                1.0.into(),
                Transform::Normal,
                Fourcc::Abgr8888,
                elements.iter().rev(),
            )
            .unwrap()
        };
        assert_pixel(&draw_snapshot(&mut renderer), 16, 8, 8, [255, 0, 0, 255]);

        set_background([0., 0., 1., 1.]);
        let live = render_background(
            &mut renderer,
            &xray,
            target,
            RenderIntent::Normal,
            size,
            false,
        );
        assert_pixel(&live, 16, 8, 8, [0, 0, 255, 255]);
        assert_pixel(&draw_snapshot(&mut renderer), 16, 8, 8, [0, 0, 255, 255]);

        let removed = Rc::downgrade(cache);
        xray.sync_workspace_backgrounds(HashSet::new());
        assert!(removed.upgrade().is_none());
        assert_pixel(&draw_snapshot(&mut renderer), 16, 8, 8, [0; 4]);
    }

    #[test]
    fn workspace_background_pixels_stay_isolated_with_blur_and_capture() {
        let mut renderer = test_renderer();
        let mut xray = Xray::new();
        xray.sync_workspace_backgrounds(HashSet::from([42, 84]));

        for target in [
            RenderTarget::Output,
            RenderTarget::Screencast,
            RenderTarget::ScreenCapture,
        ] {
            let first_color = if target == RenderTarget::Output {
                [1., 0., 0., 1.]
            } else {
                [0., 0., 0., 1.]
            };
            for (workspace, color) in [
                (42, first_color),
                (84, [0., 1., 0., 1.]),
                (126, [0., 0., 1., 1.]),
            ] {
                let mut buffer = xray
                    .background_for_workspace(workspace, target)
                    .borrow_mut();
                buffer.update_size((64, 64).into(), 1.0.into());
                buffer.update_blur_options(BlurOptions {
                    passes: 2,
                    offset: 1.,
                });
                let solid = SolidColorBuffer::new((64., 64.), color);
                buffer.elements().push(
                    SolidColorRenderElement::from_buffer(&solid, (0., 0.), 1., Kind::Unspecified)
                        .into(),
                );
            }
            xray.backdrop[target as usize]
                .borrow_mut()
                .update_size((64, 64).into(), 1.0.into());

            for blur in [false, true] {
                for zoom in [1., 0.5] {
                    xray.workspaces = vec![
                        (
                            42,
                            Rectangle::new((0., 0.).into(), (64. * zoom, 64. * zoom).into()),
                            Color32F::TRANSPARENT,
                        ),
                        (
                            84,
                            Rectangle::new(
                                (64. * zoom, 0.).into(),
                                (64. * zoom, 64. * zoom).into(),
                            ),
                            Color32F::TRANSPARENT,
                        ),
                    ];
                    let size = Size::from(((128. * zoom) as i32, (64. * zoom) as i32));
                    let pixels = render_background(
                        &mut renderer,
                        &xray,
                        target,
                        RenderIntent::Normal,
                        size,
                        blur,
                    );
                    let first = if target == RenderTarget::Output {
                        [255, 0, 0, 255]
                    } else {
                        [0, 0, 0, 255]
                    };
                    assert_pixel(
                        &pixels,
                        size.w as usize,
                        (16. * zoom) as usize,
                        (32. * zoom) as usize,
                        first,
                    );
                    assert_pixel(
                        &pixels,
                        size.w as usize,
                        (96. * zoom) as usize,
                        (32. * zoom) as usize,
                        [0, 255, 0, 255],
                    );
                }

                xray.workspaces = vec![(
                    84,
                    Rectangle::from_size((64., 64.).into()),
                    Color32F::TRANSPARENT,
                )];
                let pixels = render_background(
                    &mut renderer,
                    &xray,
                    target,
                    RenderIntent::Normal,
                    (64, 64).into(),
                    blur,
                );
                assert_pixel(&pixels, 64, 32, 32, [0, 255, 0, 255]);
            }
        }

        let removed = Rc::downgrade(&xray.workspace_backgrounds[&84][0]);
        xray.sync_workspace_backgrounds(HashSet::new());
        assert!(removed.upgrade().is_none());
        let pixels = render_background(
            &mut renderer,
            &xray,
            RenderTarget::Output,
            RenderIntent::Normal,
            (64, 64).into(),
            true,
        );
        assert_pixel(&pixels, 64, 32, 32, [0, 0, 255, 255]);
    }

    fn render_background(
        renderer: &mut GlesRenderer,
        xray: &Xray,
        target: RenderTarget,
        intent: RenderIntent,
        size: Size<i32, Physical>,
        blur: bool,
    ) -> Vec<u8> {
        let elements = background_elements(renderer, xray, target, intent, size, blur);
        render_to_vec(
            renderer,
            size,
            1.0.into(),
            Transform::Normal,
            Fourcc::Abgr8888,
            elements.into_iter().rev(),
        )
        .unwrap()
    }

    fn background_elements(
        renderer: &mut GlesRenderer,
        xray: &Xray,
        target: RenderTarget,
        intent: RenderIntent,
        size: Size<i32, Physical>,
        blur: bool,
    ) -> Vec<XrayElement> {
        let mut elements = Vec::new();
        xray.render(
            RenderCtx {
                renderer,
                target,
                intent,
                xray: None,
            },
            RenderParams {
                geometry: Rectangle::from_size(size.to_f64().to_logical(1.)),
                subregion: None,
                clip: None,
                scale: 1.,
            },
            XrayPos::default(),
            blur,
            0.,
            1.,
            &mut |element| elements.push(element),
        );
        elements
    }

    fn assert_pixel(pixels: &[u8], width: usize, column: usize, row: usize, expected: [u8; 4]) {
        let offset = (row * width + column) * 4;
        for (actual, expected) in pixels[offset..offset + 4].iter().zip(expected) {
            assert!(
                actual.abs_diff(expected) <= 1,
                "{:?} != {expected:?}",
                &pixels[offset..offset + 4]
            );
        }
    }
}

impl<'render> RenderElement<TtyRenderer<'render>> for XrayElement {
    fn draw(
        &self,
        frame: &mut TtyFrame<'_, '_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque_regions: &[Rectangle<i32, Physical>],
        cache: Option<&UserDataMap>,
    ) -> Result<(), TtyRendererError<'render>> {
        let gles_frame = frame.as_gles_frame();
        RenderElement::<GlesRenderer>::draw(
            &self,
            gles_frame,
            src,
            dst,
            damage,
            opaque_regions,
            cache,
        )?;
        Ok(())
    }
}
