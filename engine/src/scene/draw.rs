//! Drawing a frame.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::gpu::{Blend, Depth, Gl, Target, Texture, TextureFormat, bucket_side};
use crate::math::Mat4;
use crate::share::{MaskBounds, TextureBudget};
use crate::{Engine, Fill};

use super::bindings::{Playing, Slot};
use super::particles::ParticleLayer;
use super::shade::{Feed, MaskRegion, Shade, TextureRef};
use super::{
    BufferSpec, FrameInput, ImageLayer, ImageMode, Layer, LayerCacheKey, LayerEffectCache, LayerKind,
    SceneCache, SceneInstance, Step, UnderlayCache, UnderlayKey,
};

/// How far in front of a flat scene its camera is said to be.
const EYE_DISTANCE: f32 = 1000.0;

/// How often (in scene seconds) idle hidden-layer textures are checked for eviction.
const EVICT_CHECK_INTERVAL: f64 = 5.0;

/// What is the same for every pass of a frame.
pub(super) struct Frame<'a> {
    time: f32,
    time_f64: f64,
    daytime: f32,
    pointer: [f32; 2],
    pub(super) screen: [f32; 2],
    pub(super) view_projection: Mat4,
    values: &'a [Vec<f32>],
    /// The pointer as the parallax sees it.
    eased_pointer: [f32; 2],
    /// What the pointer's place adds to every layer's position, before its depth.
    parallax: Option<([f32; 2], f32)>,
    scene_center: [f32; 2],
    audio: Option<&'a crate::audio::Spectrum>,
    /// Where spectrum bands are gathered before they go to a uniform.
    scratch: RefCell<Vec<f32>>,
    /// Where the camera is, and its right, up and the way it looks.
    eye: [f32; 3],
    axes: [[f32; 3]; 3],
    /// The scene's light from above and from below, and its lights.
    ambient: [f32; 3],
    skylight: [f32; 3],
    lights: &'a super::lights::Lights,
    /// The scene behind the first layer that reflects it, with its smaller levels.
    reflection: RefCell<Option<Target>>,
    /// Format for full-frame scene/background/reflection targets (`R11fG11fB10f` in HDR, `Rgba8` in LDR).
    scene_format: TextureFormat,
    /// Format for layer effect chains that need alpha (`Rgba16F` in HDR, `Rgba8` in LDR).
    layer_format: TextureFormat,
    /// Intermediate effect target resolution scale (`1.0` on GPU, lower on software GL).
    effect_scale: f32,
    /// Whether the active GL context is a software rasteriser (`llvmpipe`, etc.).
    software: bool,
    /// Whether any audio-reactive shader is currently hearing non-silent audio.
    audio_active: bool,
    /// Current texture upload budget for on-demand lazy textures.
    texture_budget: TextureBudget,
}

/// What is the same for every pass of a layer.
pub(super) struct LayerState {
    pub(super) mvp: Mat4,
    pub(super) model: Mat4,
    mvp_inverse: Cell<Option<Mat4>>,
    model_inverse: Cell<Option<Mat4>>,
    pub(super) color: [f32; 3],
    pub(super) alpha: f32,
    pub(super) brightness: f32,
    /// The size shaders are told the layer's buffers have: the authored one.
    pub(super) authored: [f32; 2],
    /// `g_RenderVar0` and `g_RenderVar1`, for particles.
    pub(super) vars: [[f32; 4]; 2],
}

impl LayerState {
    pub(super) fn new(
        mvp: Mat4,
        model: Mat4,
        color: [f32; 3],
        alpha: f32,
        brightness: f32,
        authored: [f32; 2],
        vars: [[f32; 4]; 2],
    ) -> Self {
        Self {
            mvp,
            model,
            mvp_inverse: Cell::new(None),
            model_inverse: Cell::new(None),
            color,
            alpha,
            brightness,
            authored,
            vars,
        }
    }

    fn with_mvp(&self, mvp: Mat4) -> Self {
        Self {
            mvp,
            model: self.model,
            mvp_inverse: Cell::new(None),
            model_inverse: Cell::new(self.model_inverse.get()),
            color: self.color,
            alpha: self.alpha,
            brightness: self.brightness,
            authored: self.authored,
            vars: self.vars,
        }
    }

    fn mvp_inverse(&self) -> Mat4 {
        if let Some(inv) = self.mvp_inverse.get() {
            return inv;
        }
        let inv = self.mvp.inverse();
        self.mvp_inverse.set(Some(inv));
        inv
    }

    fn model_inverse(&self) -> Mat4 {
        if let Some(inv) = self.model_inverse.get() {
            return inv;
        }
        let inv = self.model.inverse();
        self.model_inverse.set(Some(inv));
        inv
    }

    fn normal_matrix(&self) -> [f32; 9] {
        let inverse = self.model_inverse().0;
        [
            inverse[0],
            inverse[4],
            inverse[8],
            inverse[1],
            inverse[5],
            inverse[9],
            inverse[2],
            inverse[6],
            inverse[10],
        ]
    }
}

/// Where the frame is drawn: a framebuffer (or the current surface) and its size.
#[derive(Clone, Copy)]
pub(super) struct Canvas {
    framebuffer: Option<glow::Framebuffer>,
    size: (u32, u32),
}

impl Canvas {
    pub(super) fn bind(&self, gl: &Gl) {
        gl.bind_framebuffer(self.framebuffer, self.size);
    }
}

/// Backing texture for a finished layer picture held for downstream `_rt_imageLayerComposite_` readers.
pub(super) enum PictureTex {
    /// Pooled render target returned to `engine.pool` once its last reader finishes.
    Owned(Target),
    /// Borrowed raw GL texture handle owned by `SceneCache` (live for the whole `draw` call).
    Cached(glow::Texture),
}

impl PictureTex {
    pub(super) fn raw(&self) -> glow::Texture {
        match self {
            Self::Owned(target) => target.texture.raw(),
            Self::Cached(raw) => *raw,
        }
    }
}

/// One finished layer picture held for downstream readers: `(layer_id, texture, authored_size, last_reader_pos)`.
pub(super) type Picture = (i64, PictureTex, [f32; 2], usize);

/// Which region of the `_rt_FullFrameBuffer` copy is currently synchronized with the scene canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BgValid {
    /// Nothing in `background` is synchronized with `scene`.
    Empty,
    /// `background` matches `scene` inside `[x0, y0, x1, y1]` (GL bottom-left pixel coords).
    Rect([i32; 4]),
    /// The entire `scene` canvas is synchronized into `background` (or `underlay_bg`).
    Full,
}

fn rect_contains(outer: [i32; 4], inner: [i32; 4]) -> bool {
    outer[0] <= inner[0] && outer[1] <= inner[1] && outer[2] >= inner[2] && outer[3] >= inner[3]
}

fn rect_area(rect: [i32; 4]) -> u64 {
    u64::from((rect[2] - rect[0]).max(0) as u32) * u64::from((rect[3] - rect[1]).max(0) as u32)
}

impl SceneInstance {
    /// Advances the scene simulation once for `input` (videos, timelines, scripts,
    /// sounds, transforms, skeletons, lights, parallax, camera rig, particles).
    ///
    /// Returns the clamped frame step `dt` in seconds. Multiple outputs sharing one
    /// scene call `step` once and then [`draw`](Self::draw) per output.
    pub fn step(&mut self, engine: &mut Engine, input: &FrameInput) -> f32 {
        for video in &self.videos {
            let mut stream = video.stream.borrow_mut();
            let need_restore = !stream.has_frame();
            stream.poll_or_redraw(need_restore);
        }
        let before = self.last_time;
        let dt = (input.time - before).clamp(0.0, 0.25) as f32;
        let stretch = (input.time - before).max(0.0) as f32;
        self.last_time = input.time;
        self.last_pointer = input.pointer;

        // What the timelines passed this frame, for the scripts on the same values.
        let mut passed = std::mem::take(&mut self.scratch_passed);
        passed.clear();
        if !self.bindings.animations.is_empty() {
            let mut changes = std::mem::take(&mut self.scratch_changes);
            changes.clear();
            self.bindings.animate(dt, &mut changes, &mut passed);
            for change in changes.drain(..) {
                self.apply(change);
            }
            self.scratch_changes = changes;
        }
        #[cfg(feature = "script")]
        self.run_scripts(engine, input, dt, &passed);
        self.scratch_passed = passed;
        self.play_sounds();
        self.update_transforms();

        // Puppets and models play on: this frame's bones go into the value table shaders read.
        let mut model_moved = false;
        for layer in &mut self.layers {
            if !layer.shown && !layer.read {
                continue;
            }
            match &mut layer.kind {
                LayerKind::Image(image) => {
                    if let Some(puppet) = &mut image.puppet {
                        puppet.update(stretch, &mut self.bindings.values);
                    }
                }
                LayerKind::Model(model) => {
                    model.update(stretch, &mut self.bindings.values);
                    model_moved |= !model.places.is_empty();
                }
                _ => {}
            }
        }
        // What hangs from a bone follows the pose of this frame.
        if self.attached && model_moved {
            self.transforms_dirty = true;
            self.update_transforms();
        }
        if self.lights.count() > 0 {
            self.lights.update(&self.layers, &self.bindings.values);
            if self.cache.last_light_colors != self.lights.color_radius
                || self.cache.last_light_places != self.lights.position_exponent
            {
                self.cache.last_light_colors.clear();
                self.cache.last_light_colors.extend_from_slice(&self.lights.color_radius);
                self.cache.last_light_places.clear();
                self.cache.last_light_places.extend_from_slice(&self.lights.position_exponent);
                self.cache.lights_epoch = self.cache.lights_epoch.wrapping_add(1);
            }
        }
        // The parallax camera trails the pointer.
        if self.parallax.enabled {
            let parallax = &self.parallax;
            let ease = if parallax.delay > 0.0 { (dt / parallax.delay).min(1.0) } else { 1.0 };
            for axis in 0..2 {
                self.eased_pointer[axis] += (input.pointer[axis] - self.eased_pointer[axis]) * ease;
            }
        }
        // A camera object takes the camera where it is this frame.
        if let (Some(camera), Some(rig)) = (&mut self.perspective, self.camera_layer)
            && let Some(layer) = self.layers.get(rig.index)
        {
            *camera = rig.place(&layer.world, camera.near, camera.far);
        }
        self.update_camera(input.time as f32);

        // Particles live on, and this frame's vertices reach the GPU once per step.
        let pointer = self.pointer_in_scene(input.pointer);
        for layer in &mut self.layers {
            if let LayerKind::Particles(particles) = &mut layer.kind
                && layer.shown
            {
                particles.update(&engine.gl, stretch, input.time as f32, &layer.world, Some(pointer));
            }
        }

        // Periodically evict hidden-layer textures that have been unused for >30s.
        if input.time - self.last_evict_check >= EVICT_CHECK_INTERVAL {
            self.last_evict_check = input.time;
            self.evict_hidden_textures(input.time);
        }
        dt
    }

    /// Draws the stepped scene for `input` into `to` (`None`: the current surface) of
    /// `size` pixels. Does NOT call `engine.pool.end_frame()`; the caller calls
    /// [`Engine::end_frame`] once per render round.
    pub fn draw(
        &mut self,
        engine: &mut Engine,
        input: &FrameInput,
        to: Option<glow::Framebuffer>,
        size: (u32, u32),
    ) {
        self.viewport = crate::Viewport { width: size.0.max(1), height: size.1.max(1) };
        let size = (self.viewport.width, self.viewport.height);
        self.update_transforms();
        self.update_camera(input.time as f32);

        // Restore any scene video textures whose buffers were dropped by Tier-3 `trim_paused()`
        // before binding framebuffers or shader state (mpv GL render invalidates GL state).
        for video in &self.videos {
            let mut stream = video.stream.borrow_mut();
            if !stream.has_frame() {
                stream.poll_or_redraw(true);
            }
        }

        // How many output pixels one scene unit covers: text and layer buffers size by it.
        let screen = [self.viewport.width as f32, self.viewport.height as f32];
        let density = (self.view_projection.0[0] * screen[0] / 2.0)
            .abs()
            .max((self.view_projection.0[5] * screen[1] / 2.0).abs());

        // Refresh dirty effect caches and dirty text textures before borrowing `self` immutably.
        let mut dropped_static_font = false;
        let files = Rc::clone(&self.files);
        for (layer_index, layer) in self.layers.iter_mut().enumerate() {
            if let LayerKind::Image(image) = &mut layer.kind {
                image.refresh_effect_cache();
                if let Some(text) = &mut image.text
                    && (layer.shown || layer.read)
                    && text.dirty
                    && let Some(font) = text.ensure_font(&mut engine.share, &files)
                {
                    // Other text takes another box: the layer is as large as its text.
                    if text.refit(&font) {
                        let center = text.offset();
                        match super::build::quads(
                            engine,
                            ImageMode::Normal,
                            text.size,
                            center,
                            [1.0, 1.0],
                            false,
                            false,
                        ) {
                            Ok((quad, quad_unit, base_quad)) => {
                                (image.quad, image.quad_unit, image.base_quad) = (quad, quad_unit, base_quad);
                                image.size = text.size;
                                image.center = center;
                                self.cache.bump_layer_transform(layer_index);
                            }
                            Err(error) => log::warn!("text layer {}: {error}", layer.name),
                        }
                    }
                    let scale = layer.world.0[0]
                        .hypot(layer.world.0[1])
                        .max(layer.world.0[4].hypot(layer.world.0[5]));
                    let reach = density * scale;
                    dropped_static_font |= text.refresh(&engine.gl, &font, reach.min(1.0));
                    self.cache.bump_layer_content(layer_index);
                }
            }
        }
        if dropped_static_font {
            engine.share.sweep_fonts();
        }

        // A scene that blooms is drawn into a buffer first: the bloom reads the finished
        // frame. A 3D scene is too: it needs a depth buffer, and the surface has none. And
        // so is a scene in a high dynamic range: the surface keeps nothing over one.
        let deep = self.perspective.is_some();
        let scene_format = if self.hdr { super::hdr::SCENE_FORMAT } else { TextureFormat::Rgba8 };
        let layer_format = if self.hdr { super::hdr::LAYER_FORMAT } else { TextureFormat::Rgba8 };
        let staged = if deep {
            engine
                .pool
                .take_with_depth(size.0, size.1, scene_format)
                .inspect_err(|e| log::warn!("3D scene: {e}"))
                .ok()
        } else if self.hdr || self.bloom.as_ref().is_some_and(|bloom| bloom.enabled) {
            engine.pool.take(size.0, size.1, scene_format).inspect_err(|e| log::warn!("bloom: {e}")).ok()
        } else {
            None
        };
        let canvas =
            Canvas { framebuffer: staged.as_ref().map_or(to, |target| Some(target.framebuffer())), size };

        // Precompute last consumers in `self.order` for early pool returns (zero allocs).
        let mut last_bg_pos: Option<usize> = None;
        let mut last_refl_pos: Option<usize> = None;
        for (pos, &layer_index) in self.order.iter().enumerate() {
            let Some(layer) = self.layers.get(layer_index) else { continue };
            if !layer.shown && !layer.read {
                continue;
            }
            if layer.reflects {
                last_refl_pos = Some(pos);
            }
            match &layer.kind {
                LayerKind::Image(image) => {
                    let wants_bg = image.mode != ImageMode::Normal
                        || image.blend_pass.is_some()
                        || image.base.wants_background
                        || image.effects_want_background;
                    if wants_bg {
                        last_bg_pos = Some(pos);
                    }
                }
                LayerKind::Model(model) if model.passes().any(|shade| shade.wants_background) => {
                    last_bg_pos = Some(pos);
                }
                _ => {}
            }
        }

        // Copy audio spectrum only when a shader of this scene actually reads it.
        let spectrum = self.wants_audio.then(|| engine.listener.spectrum().clone());
        let audio_active = self.wants_audio && engine.listening() && !engine.listener.spectrum().is_silent();
        let software = engine.gl.caps().software;
        let frame = Frame {
            time: input.time as f32,
            time_f64: input.time,
            daytime: input.daytime,
            pointer: input.pointer,
            screen,
            view_projection: self.view_projection,
            values: &self.bindings.values,
            eased_pointer: self.eased_pointer,
            // The pointer counts from the top left; the scene's y points up. A 3D scene's
            // camera moves itself.
            parallax: Some(self.parallax).filter(|p| p.enabled && !deep).map(|p| {
                let pointer = [
                    (0.5 - self.eased_pointer[0]) * self.scene_size[0],
                    (self.eased_pointer[1] - 0.5) * self.scene_size[1],
                ];
                ([pointer[0] * p.mouse_influence, pointer[1] * p.mouse_influence], p.amount)
            }),
            scene_center: [self.scene_size[0] / 2.0, self.scene_size[1] / 2.0],
            audio: spectrum.as_ref(),
            scratch: RefCell::new(Vec::new()),
            // A flat scene is seen head on, from in front of its centre.
            eye: self
                .view
                .map_or([self.scene_size[0] / 2.0, self.scene_size[1] / 2.0, EYE_DISTANCE], |view| view.eye),
            axes: self.view.map_or([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], |view| {
                [view.right, view.up, view.forward.map(|n| -n)]
            }),
            ambient: self.ambient,
            skylight: self.skylight,
            lights: &self.lights,
            reflection: RefCell::new(None),
            scene_format,
            layer_format,
            effect_scale: self.effect_scale,
            software,
            audio_active,
            texture_budget: engine.share.texture_budget(),
        };

        let mut cache = std::mem::take(&mut self.cache);
        cache.ensure_layers(self.layers.len());

        let mut background: Option<Target> = None;
        let mut bg_valid = BgValid::Empty;
        let mut use_underlay_bg = false;
        let mut pictures = std::mem::take(&mut self.scratch_pictures);
        pictures.clear();
        let mut named_scratch = std::mem::take(&mut self.scratch_named);

        let underlay_key = self.plan_underlay(&cache, size, scene_format, input, audio_active);
        let mut start_pos = 0usize;
        let mut bake_underlay: Option<(UnderlayKey, Target)> = None;

        if let Some(key) = underlay_key {
            if cache.underlay.as_ref().is_some_and(|u| u.key == key) {
                let u = cache.underlay.as_ref().expect("checked");
                engine.gl.copy_framebuffer(Some(u.target.framebuffer()), size, canvas.framebuffer, size);
                start_pos = key.split;
                bg_valid = BgValid::Full;
                use_underlay_bg = true;
            } else {
                cache.drop_underlay();
                let est_bytes = scene_format.level_size(size.0, size.1);
                if cache.underlay_probe.observe(key.hash64())
                    && cache.can_fit(est_bytes, software)
                    && let Ok(target) = Target::new(&engine.gl, size.0, size.1, scene_format)
                {
                    bake_underlay = Some((key, target));
                }
            }
        } else {
            cache.drop_underlay();
            cache.underlay_probe.reset();
        }

        if let Some((key, bake_target)) = bake_underlay {
            for &idx in &self.order[..key.split] {
                cache.evict_layer(idx);
            }
            let bake_canvas = Canvas { framebuffer: Some(bake_target.framebuffer()), size };
            bake_canvas.bind(&engine.gl);
            engine.clear([self.clear[0], self.clear[1], self.clear[2], 1.0]);
            self.draw_layer_range(
                engine,
                &frame,
                0..key.split,
                bake_canvas,
                density,
                deep,
                last_bg_pos,
                last_refl_pos,
                false,
                &mut cache,
                &mut background,
                &mut bg_valid,
                &mut use_underlay_bg,
                &mut pictures,
                &mut named_scratch,
            );
            if let Some(bg) = background.take() {
                engine.pool.give(bg);
            }
            engine.gl.copy_framebuffer(Some(bake_target.framebuffer()), size, canvas.framebuffer, size);
            cache.set_underlay(UnderlayCache { key, target: bake_target });
            start_pos = key.split;
            bg_valid = BgValid::Full;
            use_underlay_bg = true;
        } else if start_pos == 0 {
            canvas.bind(&engine.gl);
            if deep && staged.is_some() {
                engine.gl.clear_with_depth([self.clear[0], self.clear[1], self.clear[2], 1.0]);
            } else {
                engine.clear([self.clear[0], self.clear[1], self.clear[2], 1.0]);
            }
        }

        self.draw_layer_range(
            engine,
            &frame,
            start_pos..self.order.len(),
            canvas,
            density,
            deep,
            last_bg_pos,
            last_refl_pos,
            true,
            &mut cache,
            &mut background,
            &mut bg_valid,
            &mut use_underlay_bg,
            &mut pictures,
            &mut named_scratch,
        );
        if deep {
            // What comes after, and other scenes after this one, draw flat again.
            engine.gl.set_depth(Depth::default());
            engine.gl.set_cull(false);
        }
        if let (Some(staged), Some(bloom)) = (&staged, self.bloom.as_ref().filter(|bloom| bloom.enabled)) {
            let flat = LayerState::new(
                Mat4::IDENTITY,
                Mat4::IDENTITY,
                [1.0; 3],
                1.0,
                1.0,
                frame.screen,
                [[0.0; 4]; 2],
            );
            let run = |engine: &mut Engine,
                       shade: &super::shade::Shade,
                       input: &Texture,
                       extra: Option<&Texture>| {
                engine.gl.set_blend(Blend::None);
                apply(
                    &engine.gl,
                    shade,
                    &frame,
                    &flat,
                    Some(input),
                    &[extra],
                    None,
                    &pictures,
                    engine.white(),
                );
                engine.fullscreen.draw();
            };
            let small = |divisor: u32| ((size.0 / divisor).max(1), (size.1 / divisor).max(1));
            let targets = (
                engine.pool.take(small(4).0, small(4).1, TextureFormat::Rgba8),
                engine.pool.take(small(8).0, small(8).1, TextureFormat::Rgba8),
                engine.pool.take(small(8).0, small(8).1, TextureFormat::Rgba8),
            );
            if let (Ok(quarter), Ok(across), Ok(down)) = targets {
                quarter.bind();
                run(engine, &bloom.bright, &staged.texture, None);
                across.bind();
                run(engine, &bloom.across, &quarter.texture, None);
                down.bind();
                run(engine, &bloom.down, &across.texture, None);
                engine.gl.bind_framebuffer(to, size);
                run(engine, &bloom.combine, &staged.texture, Some(&down.texture));
                for target in [quarter, across, down] {
                    engine.pool.give(target);
                }
            } else {
                // No memory for the bloom's buffers: the frame without it.
                staged.blit(to, size);
            }
        } else if let (Some(staged), Some(bloom)) =
            (&staged, self.hdr_bloom.as_ref().filter(|bloom| bloom.enabled))
        {
            bloom.finish(engine, &frame, staged, to, size);
        } else if let Some(staged) = &staged {
            // Out of half floats, a copy clamps to what the output holds.
            staged.blit(to, size);
        }
        let reflection = frame.reflection.into_inner();
        for target in background
            .into_iter()
            .chain(pictures.drain(..).filter_map(|(_, pic, _, _)| match pic {
                PictureTex::Owned(target) => Some(target),
                PictureTex::Cached(_) => None,
            }))
            .chain(staged)
            .chain(reflection)
        {
            engine.pool.give(target);
        }
        self.scratch_pictures = pictures;
        named_scratch.clear();
        self.scratch_named = named_scratch;
        self.cache = cache;
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_layer_range(
        &self,
        engine: &mut Engine,
        frame: &Frame<'_>,
        range: std::ops::Range<usize>,
        canvas: Canvas,
        density: f32,
        deep: bool,
        last_bg_pos: Option<usize>,
        last_refl_pos: Option<usize>,
        allow_layer_cache: bool,
        cache: &mut SceneCache,
        background: &mut Option<Target>,
        bg_valid: &mut BgValid,
        use_underlay_bg: &mut bool,
        pictures: &mut Vec<Picture>,
        named_scratch: &mut Vec<Option<Target>>,
    ) {
        for pos in range {
            let Some(&layer_index) = self.order.get(pos) else { continue };
            let Some(layer) = self.layers.get(layer_index) else { continue };
            if !layer.shown && !layer.read {
                continue;
            }
            if deep {
                // Flat things in a 3D scene are hidden by what is nearer, and hide nothing.
                engine.gl.set_depth(Depth { test: true, write: false });
                engine.gl.set_cull(false);
            }
            if self.any_reflects && layer.reflects {
                reflect(engine, frame, canvas);
            }
            match &layer.kind {
                LayerKind::Image(image) => {
                    let last_reader = if layer.provides { self.last_reader_pos(layer_index) } else { None };
                    let keep_picture = last_reader.filter(|&last| last > pos);
                    let layer_density = match &self.view {
                        Some(view) => view.pixels_per_unit(
                            [layer.world.0[12], layer.world.0[13], layer.world.0[14]],
                            frame.screen[1],
                        ),
                        None => density,
                    };
                    let drew = draw_image(
                        engine,
                        frame,
                        layer_index,
                        layer,
                        image,
                        canvas,
                        background,
                        bg_valid,
                        use_underlay_bg,
                        pictures,
                        named_scratch,
                        keep_picture,
                        layer_density,
                        deep,
                        allow_layer_cache,
                        cache,
                        &self.bindings.animations,
                    );
                    if drew {
                        *bg_valid = BgValid::Empty;
                        *use_underlay_bg = false;
                    }
                }
                LayerKind::Particles(particles) if layer.shown => {
                    if draw_particles(engine, frame, layer, particles, canvas, pictures) {
                        *bg_valid = BgValid::Empty;
                        *use_underlay_bg = false;
                    }
                }
                LayerKind::Particles(_) => {}
                LayerKind::Model(model) => {
                    let wants_bg = model.passes().any(|shade| shade.wants_background);
                    let bg_tex = if wants_bg {
                        if *use_underlay_bg
                            && *bg_valid == BgValid::Full
                            && background.is_none()
                            && let Some(u) = cache.underlay.as_ref()
                        {
                            Some(&u.target.texture)
                        } else {
                            if background.is_none() || *bg_valid != BgValid::Full {
                                let copy = match background.take() {
                                    Some(copy) => Some(copy),
                                    None => engine
                                        .pool
                                        .take(canvas.size.0, canvas.size.1, frame.scene_format)
                                        .inspect_err(|error| log::warn!("layer {}: {error}", layer.name))
                                        .ok(),
                                };
                                if let Some(copy) = copy {
                                    engine.gl.copy_framebuffer(
                                        canvas.framebuffer,
                                        canvas.size,
                                        Some(copy.framebuffer()),
                                        canvas.size,
                                    );
                                    *background = Some(copy);
                                    *bg_valid = BgValid::Full;
                                }
                            }
                            background.as_ref().map(|t| &t.texture)
                        }
                    } else {
                        None
                    };
                    model.draw(engine, frame, &layer.world, canvas, bg_tex, pictures);
                    *bg_valid = BgValid::Empty;
                    *use_underlay_bg = false;
                }
                LayerKind::Sound(_) | LayerKind::Group => {}
            }

            // Early pool return once the last consumer of each transient buffer finishes.
            if last_bg_pos == Some(pos)
                && let Some(bg) = background.take()
            {
                engine.pool.give(bg);
                *bg_valid = BgValid::Empty;
            }
            if last_refl_pos == Some(pos)
                && let Some(refl) = frame.reflection.borrow_mut().take()
            {
                engine.pool.give(refl);
            }
            let mut i = 0;
            while i < pictures.len() {
                if pictures[i].3 <= pos {
                    if let (_, PictureTex::Owned(target), _, _) = pictures.swap_remove(i) {
                        engine.pool.give(target);
                    }
                } else {
                    i += 1;
                }
            }
        }
    }

    /// Classifies whether bottom layers `0..split` can be baked into a cached static underlay.
    fn plan_underlay(
        &self,
        cache: &SceneCache,
        size: (u32, u32),
        scene_format: TextureFormat,
        input: &FrameInput,
        audio_active: bool,
    ) -> Option<UnderlayKey> {
        if self.perspective.is_some()
            || (self.shake.enabled && self.shake.amplitude != 0.0 && self.shake.speed != 0.0)
        {
            return None;
        }
        let mut raw_split = 0usize;
        for (pos, &layer_index) in self.order.iter().enumerate() {
            let Some(layer) = self.layers.get(layer_index) else {
                raw_split = pos + 1;
                continue;
            };
            if !layer.shown && !layer.read {
                raw_split = pos + 1;
                continue;
            }
            if layer.reflects
                || has_active_animation_for_layer(&self.bindings.animations, layer_index, true)
                || !layer_is_static_underlay(layer, audio_active)
            {
                break;
            }
            raw_split = pos + 1;
        }
        if raw_split == 0 {
            return None;
        }

        // Shrink `split` so `0..split` has no cross-boundary `_rt_imageLayerComposite_` edges.
        let mut split = raw_split;
        loop {
            let mut broken = None;
            for pos in 0..split {
                let idx = self.order[pos];
                let layer = &self.layers[idx];
                if !layer.shown && !layer.read {
                    continue;
                }
                if layer.provides && self.last_reader_pos(idx).is_some_and(|last| last >= split) {
                    broken = Some(pos);
                    break;
                }
                if !self.reads.is_empty()
                    && self.reads.iter().any(|&(reader, read)| {
                        reader == idx && self.order.iter().position(|&i| i == read).is_none_or(|p| p >= split)
                    })
                {
                    broken = Some(pos);
                    break;
                }
            }
            match broken {
                Some(pos) => split = pos,
                None => break,
            }
        }
        if split == 0 || split >= self.order.len() {
            return None;
        }

        // Never bake an underlay if nothing dynamic renders after `split` (0-FPS static scene).
        let has_dynamic_above = self.order[split..].iter().any(|&idx| {
            self.layers.get(idx).is_some_and(|layer| {
                layer.shown
                    && match &layer.kind {
                        LayerKind::Image(img) => img.mode == ImageMode::Normal || img.visible_steps_count > 0,
                        LayerKind::Particles(_) | LayerKind::Model(_) => true,
                        LayerKind::Sound(_) | LayerKind::Group => false,
                    }
            })
        });
        if !has_dynamic_above {
            return None;
        }

        let parallax_on =
            self.parallax.enabled && self.parallax.amount != 0.0 && self.parallax.mouse_influence != 0.0;
        let mut prefix_cost = 0usize;
        let mut prefix_epoch_hash = 0xcbf2_9ce4_8422_2325u64;
        let mut values_hash = 0xcbf2_9ce4_8422_2325u64;
        let mut uses_lights = false;
        let mut uses_pointer = false;

        for &idx in &self.order[..split] {
            let Some(layer) = self.layers.get(idx) else { continue };
            if !layer.shown && !layer.read {
                continue;
            }
            prefix_epoch_hash = fnv_mix(prefix_epoch_hash, idx as u64);
            prefix_epoch_hash = fnv_mix(prefix_epoch_hash, cache.layer_content_epoch(idx));
            prefix_epoch_hash = fnv_mix(prefix_epoch_hash, cache.layer_transform_epoch(idx));
            if parallax_on && layer.parallax_depth != [0.0, 0.0] {
                uses_pointer = true;
            }
            if let LayerKind::Image(img) = &layer.kind {
                if layer.shown && (img.mode == ImageMode::Normal || img.visible_steps_count > 0) {
                    prefix_cost += 1
                        + img.visible_steps_count
                        + usize::from(img.blend_pass.is_some() || img.puppet.is_some());
                }
                let mut note = |shade: &Shade| {
                    uses_pointer |= shade.uses_pointer;
                    uses_lights |= shade_uses_lights(shade);
                    values_hash = mix_shade_values(values_hash, shade, cache);
                };
                note(&img.base);
                for effect in &img.effects {
                    if !effect.visible {
                        continue;
                    }
                    for shade in effect.passes() {
                        note(shade);
                    }
                }
                if let Some(blend) = &img.blend_pass {
                    note(blend);
                }
                if let Some(puppet) = &img.puppet {
                    for shade in puppet.passes() {
                        note(shade);
                    }
                }
            }
        }
        if prefix_cost < 2 {
            return None;
        }

        let pointer_bits = uses_pointer.then(|| {
            [
                input.pointer[0].to_bits(),
                input.pointer[1].to_bits(),
                self.eased_pointer[0].to_bits(),
                self.eased_pointer[1].to_bits(),
            ]
        });

        Some(UnderlayKey {
            split,
            size,
            format: scene_format,
            vp_bits: self.view_projection.0.map(f32::to_bits),
            clear_bits: self.clear.map(f32::to_bits),
            effect_scale_bits: self.effect_scale.to_bits(),
            global_epoch: cache.global_epoch,
            lights_epoch: if uses_lights { cache.lights_epoch } else { 0 },
            prefix_epoch_hash,
            values_hash,
            pointer_bits,
            audio_silent: !audio_active,
        })
    }

    /// Steps and draws the frame for `input` into `to` (`None`: the current surface) of
    /// `size` pixels, then ends the pool frame. Convenience wrapper for single-output
    /// callers and tests.
    pub fn render(
        &mut self,
        engine: &mut Engine,
        input: &FrameInput,
        to: Option<glow::Framebuffer>,
        size: (u32, u32),
    ) {
        self.viewport = crate::Viewport { width: size.0.max(1), height: size.1.max(1) };
        self.step(engine, input);
        self.draw(engine, input, to, size);
        engine.pool.end_frame();
    }

    /// Latest position in `self.order` of any shown/read layer that reads `provider_index`.
    fn last_reader_pos(&self, provider_index: usize) -> Option<usize> {
        let mut last: Option<usize> = None;
        for &(reader, read) in &self.reads {
            if read != provider_index {
                continue;
            }
            let Some(reader_layer) = self.layers.get(reader) else { continue };
            if !reader_layer.shown && !reader_layer.read {
                continue;
            }
            if let Some(pos) = self.order.iter().position(|&idx| idx == reader) {
                last = Some(last.map_or(pos, |prev| prev.max(pos)));
            }
        }
        last
    }

    /// Recomputes `self.view` and `self.view_projection` for the current `viewport`, `fill` and `frame`.
    fn update_camera(&mut self, time: f32) {
        self.view = self.perspective.map(|camera| self.perspective_view(&camera, time));
        self.view_projection = match &self.view {
            Some(view) => view.view_projection,
            None => self.camera(time),
        };
        if self.frame != crate::Frame::default() {
            self.view_projection = self.frame.matrix().mul(&self.view_projection);
        }
    }

    /// Where a point of the output (0 to 1 from the top left) is in the scene, as the
    /// camera showed it last: a scene that is cropped or zoomed to fill an output does
    /// not start in the output's corner.
    pub(super) fn pointer_in_scene(&self, pointer: [f32; 2]) -> [f32; 2] {
        // The pointer counts from the top left; the scene's y points up.
        let clip = [pointer[0] * 2.0 - 1.0, 1.0 - pointer[1] * 2.0, 0.0];
        if self.view_projection == Mat4::IDENTITY {
            // Nothing was drawn yet: the scene as if it filled the output exactly.
            return [pointer[0] * self.scene_size[0], (1.0 - pointer[1]) * self.scene_size[1]];
        }
        let at = self.view_projection.inverse().transform_point(clip);
        [at[0], at[1]]
    }

    /// Recomputes every layer's place in the scene from its own values and its parents',
    /// skipping work when nothing changed since the last pass.
    pub(super) fn update_transforms(&mut self) {
        if !self.transforms_dirty {
            return;
        }
        self.transforms_dirty = false;
        let mut any_shown_changed = false;
        for index in 0..self.layers.len() {
            let layer = &self.layers[index];
            let mut local = Mat4::translation(layer.origin);
            if layer.angles != [0.0; 3] {
                local = local.mul(&Mat4::rotation(layer.angles));
            }
            if layer.scale != [1.0; 3] {
                local = local.mul(&Mat4::scaling(layer.scale));
            }
            // Parents come before their children in a scene; one that does not is ignored.
            let parent = layer.parent.filter(|&p| p < index).map(|p| {
                let parent = &self.layers[p];
                let world = match (layer.attachment, &parent.kind) {
                    (Some(at), LayerKind::Model(model)) => {
                        model.places.get(at).map_or(parent.world, |place| parent.world.mul(place))
                    }
                    _ => parent.world,
                };
                (world, parent.shown)
            });
            let (world, shown) = match parent {
                Some((parent_world, parent_shown)) => {
                    (parent_world.mul(&local), parent_shown && layer.visible)
                }
                None => (local, layer.visible),
            };
            let layer = &mut self.layers[index];
            let changed = layer.world != world || layer.shown != shown;
            any_shown_changed |= layer.shown != shown;
            layer.world = world;
            layer.shown = shown;
            layer.read = false;
            if changed {
                self.cache.bump_layer_transform(index);
            }
        }
        // A hidden layer that is read may itself read another: until nothing changes.
        let mut changed = !self.reads.is_empty();
        while changed {
            changed = false;
            for &(reader, read) in &self.reads {
                let wanted = self.layers[reader].shown || self.layers[reader].read;
                let layer = &mut self.layers[read];
                if wanted && !layer.shown && !layer.read {
                    layer.read = true;
                    changed = true;
                }
            }
        }
        if any_shown_changed {
            self.cache.bump_global();
        }
    }

    /// The projection that puts the scene on the output the way `fill` says.
    fn camera(&self, time: f32) -> Mat4 {
        let [scene_w, scene_h] = self.scene_size;
        let (out_w, out_h) = (self.viewport.width as f32, self.viewport.height as f32);
        let (sx, sy) = (out_w / scene_w, out_h / scene_h);
        // The part of the scene that is shown, around its centre.
        let (half_w, half_h) = match self.fill {
            Fill::Stretch => (scene_w / 2.0, scene_h / 2.0),
            Fill::Cover => (out_w / sx.max(sy) / 2.0, out_h / sx.max(sy) / 2.0),
            Fill::Contain => (out_w / sx.min(sy) / 2.0, out_h / sx.min(sy) / 2.0),
        };
        let (half_w, half_h) = (half_w / self.zoom, half_h / self.zoom);
        let (mut cx, mut cy) = (scene_w / 2.0, scene_h / 2.0);
        if let Some(shake) = Some(&self.shake).filter(|shake| shake.enabled) {
            // Two sines an axis at unrelated rates wander without repeating visibly;
            // roughness adds the faster one.
            let t = time * shake.speed;
            let wander = |a: f32, b: f32| (t * a).sin() + shake.roughness * 0.5 * (t * b + 1.7).sin();
            let reach = shake.amplitude * scene_h * 0.01;
            cx += wander(1.0, 2.9) * reach;
            cy += wander(1.3, 3.7) * reach;
        }
        Mat4::orthographic(cx - half_w, cx + half_w, cy - half_h, cy + half_h, -10000.0, 10000.0)
    }
}

/// Where a layer is this frame: its place in the scene, moved by the parallax.
///
/// Parallax moves a layer by how far it is from the camera's centre and from the
/// pointer, scaled by its depth: near layers travel further than far ones.
fn placed(frame: &Frame<'_>, layer: &Layer) -> Mat4 {
    match frame.parallax {
        Some((pointer, amount)) if layer.parallax_depth != [0.0, 0.0] => {
            let from_center =
                [layer.world.0[12] - frame.scene_center[0], layer.world.0[13] - frame.scene_center[1]];
            let shift = [
                (from_center[0] + pointer[0]) * layer.parallax_depth[0] * amount,
                (from_center[1] + pointer[1]) * layer.parallax_depth[1] * amount,
            ];
            Mat4::translation([shift[0], shift[1], 0.0]).mul(&layer.world)
        }
        _ => layer.world,
    }
}

/// Projects a 2D quad into GL bottom-left viewport pixel coordinates `[x0, y0, x1, y1]`,
/// padded by `pad` pixels and clamped to `[0..viewport.0, 0..viewport.1]`.
/// Returns `None` if any corner projects non-finitely (caller falls back to full viewport).
fn screen_aabb_2d(
    mvp: &Mat4,
    size: [f32; 2],
    center: [f32; 2],
    viewport: (u32, u32),
    pad: i32,
) -> Option<[i32; 4]> {
    let (hw, hh) = (size[0] * 0.5, size[1] * 0.5);
    let [ax, ay] = center;
    let corners =
        [[ax - hw, ay - hh, 0.0], [ax + hw, ay - hh, 0.0], [ax - hw, ay + hh, 0.0], [ax + hw, ay + hh, 0.0]];
    let (mut min_x, mut max_x) = (f32::INFINITY, f32::NEG_INFINITY);
    let (mut min_y, mut max_y) = (f32::INFINITY, f32::NEG_INFINITY);
    for corner in corners {
        let p = mvp.transform_point(corner);
        if !p[0].is_finite() || !p[1].is_finite() {
            return None;
        }
        min_x = min_x.min(p[0]);
        max_x = max_x.max(p[0]);
        min_y = min_y.min(p[1]);
        max_y = max_y.max(p[1]);
    }
    let (w, h) = (viewport.0 as i32, viewport.1 as i32);
    let x0 = (((min_x * 0.5 + 0.5) * viewport.0 as f32).floor() as i32 - pad).clamp(0, w);
    let x1 = (((max_x * 0.5 + 0.5) * viewport.0 as f32).ceil() as i32 + pad).clamp(0, w);
    let y0 = (((min_y * 0.5 + 0.5) * viewport.1 as f32).floor() as i32 - pad).clamp(0, h);
    let y1 = (((max_y * 0.5 + 0.5) * viewport.1 as f32).ceil() as i32 + pad).clamp(0, h);
    Some([x0, y0, x1, y1])
}

/// FNV-1a 64-bit step for compact cache key hashing.
#[inline]
fn fnv_mix(hash: u64, value: u64) -> u64 {
    (hash ^ value).wrapping_mul(0x0000_0100_0000_01b3)
}

fn shade_uses_lights(shade: &Shade) -> bool {
    shade.feeds.iter().any(|(_, feed)| {
        matches!(feed, Feed::LightColors | Feed::LightPlaces | Feed::Ambient | Feed::Skylight)
    })
}

fn mix_shade_values(mut hash: u64, shade: &Shade, cache: &SceneCache) -> u64 {
    for (_, feed) in &shade.feeds {
        if let Feed::Value(slot) = *feed {
            hash = fnv_mix(hash, slot as u64);
            hash = fnv_mix(hash, cache.value_epoch(slot));
        }
    }
    hash
}

fn shade_is_static_underlay(shade: &Shade, audio_active: bool) -> bool {
    !shade.uses_time
        && !shade.uses_daytime
        && !shade.has_spritesheet
        && !shade.has_video
        && !(shade.wants_audio && audio_active)
}

fn shade_is_static_layer(shade: &Shade, audio_active: bool) -> bool {
    if !shade_is_static_underlay(shade, audio_active) || shade.wants_background || shade.wants_reflection {
        return false;
    }
    if shade.samplers.iter().any(|(_, _, src)| {
        matches!(src, TextureRef::Background | TextureRef::Reflection | TextureRef::Layer(_))
    }) {
        return false;
    }
    !shade.feeds.iter().any(|(_, feed)| {
        matches!(
            feed,
            Feed::Eye
                | Feed::Axis(_)
                | Feed::Ambient
                | Feed::Skylight
                | Feed::LightColors
                | Feed::LightPlaces
                | Feed::ViewProjection
                | Feed::Model
                | Feed::ModelInverse
                | Feed::NormalModel
                | Feed::MvpInverse
                | Feed::Screen
                | Feed::TexelSize
                | Feed::TexelSizeHalf
        )
    })
}

fn layer_is_static_underlay(layer: &Layer, audio_active: bool) -> bool {
    match &layer.kind {
        LayerKind::Group | LayerKind::Sound(_) => true,
        LayerKind::Particles(particles) => {
            !layer.shown || (!particles.is_active() && particles.parts.iter().all(|p| p.vertices == 0))
        }
        LayerKind::Model(_) => false,
        LayerKind::Image(image) => {
            if image.text.as_ref().is_some_and(|t| t.dirty) {
                return false;
            }
            if let Some(puppet) = &image.puppet
                && (puppet.skeleton.is_animating(&puppet.shared.puppet)
                    || !puppet.passes().all(|s| shade_is_static_underlay(s, audio_active)))
            {
                return false;
            }
            if !shade_is_static_underlay(&image.base, audio_active) {
                return false;
            }
            if let Some(blend) = &image.blend_pass
                && !shade_is_static_underlay(blend, audio_active)
            {
                return false;
            }
            image
                .effects
                .iter()
                .filter(|e| e.visible)
                .flat_map(super::Effect::passes)
                .all(|s| shade_is_static_underlay(s, audio_active))
        }
    }
}

fn has_active_animation_for_layer(
    animations: &[Playing],
    layer_index: usize,
    include_transforms: bool,
) -> bool {
    animations.iter().any(|playing| {
        if (!playing.running && !playing.stale) || playing.layer != layer_index {
            return false;
        }
        if include_transforms {
            return true;
        }
        !matches!(
            playing.slot,
            Slot::LayerOrigin(_)
                | Slot::LayerScale(_)
                | Slot::LayerAngles(_)
                | Slot::LayerVisible(_)
                | Slot::Puppet(..)
        )
    })
}

/// Plans a unified per-layer static cache (full post-effect, static effect prefix, or static hidden provider).
#[allow(clippy::too_many_arguments)]
fn plan_layer_cache(
    layer_index: usize,
    image: &ImageLayer,
    size: (u32, u32),
    frame: &Frame<'_>,
    cache: &SceneCache,
    animations: &[Playing],
    keep_picture: bool,
    shown: bool,
) -> Option<(LayerCacheKey, usize)> {
    if image.mode != ImageMode::Normal
        || image.base.wants_background
        || !shade_is_static_layer(&image.base, frame.audio_active)
        || image.text.as_ref().is_some_and(|t| t.dirty)
    {
        return None;
    }
    let step_count = image.visible_steps_count;
    let base_driven = animations.iter().any(|p| {
        (p.running || p.stale)
            && p.layer == layer_index
            && matches!(p.slot, Slot::LayerAlpha(_) | Slot::LayerColor(_) | Slot::LayerText(_))
    });
    if base_driven {
        return None;
    }

    // Walk visible effect boundaries to find the largest self-contained static prefix `0..cut_steps`.
    let mut cut_steps = 0usize;
    let mut step_cursor = 0usize;
    let mut written_mask = 0u64;
    let mut written_overflow = false;
    let mut running_pointer = image.base.uses_pointer;
    let mut running_values = mix_shade_values(0xcbf2_9ce4_8422_2325u64, &image.base, cache);
    let mut prefix_uses_pointer = running_pointer;
    let mut values_hash = running_values;

    for (effect_index, effect) in image.effects.iter().enumerate() {
        if !effect.visible {
            continue;
        }
        let eff_end = step_cursor + effect.steps.len();
        let eff_animated = animations.iter().any(|p| {
            (p.running || p.stale)
                && p.layer == layer_index
                && (p.effect == Some(effect_index)
                    || matches!(p.slot, Slot::EffectVisible(_, ei) if ei == effect_index))
        });
        if eff_animated {
            break;
        }
        let mut eff_static = true;
        let mut eff_pointer = running_pointer;
        let mut eff_values = running_values;
        let mut eff_written = written_mask;
        let mut eff_overflow = written_overflow;

        for step in &effect.steps {
            match step {
                Step::Copy { target, .. } => {
                    if *target < 64 {
                        eff_written |= 1u64 << *target;
                    } else {
                        eff_overflow = true;
                    }
                }
                Step::Draw { shade, target } => {
                    if !shade_is_static_layer(shade, frame.audio_active) {
                        eff_static = false;
                        break;
                    }
                    eff_pointer |= shade.uses_pointer;
                    eff_values = mix_shade_values(eff_values, shade, cache);
                    if let Some(slot) = *target {
                        if slot < 64 {
                            eff_written |= 1u64 << slot;
                        } else {
                            eff_overflow = true;
                        }
                    }
                }
            }
        }
        if !eff_static || eff_overflow {
            break;
        }
        // Ensure no named buffer written in `0..eff_end` is read by a later step `>= eff_end`.
        let leaks_named = (0..image.last_use.len().min(64)).any(|slot| {
            (eff_written & (1u64 << slot)) != 0
                && image.last_use[slot] != usize::MAX
                && image.last_use[slot] >= eff_end
        });
        step_cursor = eff_end;
        written_mask = eff_written;
        written_overflow = eff_overflow;
        running_pointer = eff_pointer;
        running_values = eff_values;
        if !leaks_named {
            cut_steps = eff_end;
            prefix_uses_pointer = running_pointer;
            values_hash = running_values;
        }
    }

    let is_static_provider = keep_picture && !shown && cut_steps == step_count;
    let worthwhile = if frame.software {
        cut_steps >= 1 || is_static_provider
    } else {
        cut_steps >= 2 || is_static_provider
    };
    if !worthwhile {
        return None;
    }

    let pointer_bits = prefix_uses_pointer.then(|| {
        [
            frame.pointer[0].to_bits(),
            frame.pointer[1].to_bits(),
            frame.eased_pointer[0].to_bits(),
            frame.eased_pointer[1].to_bits(),
        ]
    });

    Some((
        LayerCacheKey {
            cached_steps: cut_steps,
            size,
            format: frame.layer_format,
            effect_scale_bits: frame.effect_scale.to_bits(),
            layer_epoch: cache.layer_content_epoch(layer_index),
            values_hash,
            pointer_bits,
            audio_silent: !frame.audio_active,
        },
        cut_steps,
    ))
}

/// Active-mask scissoring decision for one local-mask stock effect pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MaskAction {
    /// Mask is empty / neutral across the entire layer: pass is a guaranteed no-op.
    Skip,
    /// Active pixel sub-rect `[x0, y0, x1, y1]` in FBO pixel coordinates (GL bottom-left origin).
    SubRect([i32; 4]),
    /// Run full-frame pass normally.
    Full,
}

fn sampler_mask_bounds(shade: &Shade, unit: u32) -> Option<MaskBounds> {
    shade.samplers.iter().find_map(|(_, u, src)| {
        if *u != unit {
            return None;
        }
        match src {
            TextureRef::Shared(shared) => Some(shared.mask_bounds.get()),
            _ => None,
        }
    })
}

fn uv_to_fbo_rect(uv: [f32; 4], size: (u32, u32)) -> MaskAction {
    if uv[0] >= uv[2] || uv[1] >= uv[3] {
        return MaskAction::Skip;
    }
    let (wi, hi) = (size.0 as i32, size.1 as i32);
    let x0 = ((uv[0] * size.0 as f32).floor() as i32 - 2).clamp(0, wi);
    let y0 = ((uv[1] * size.1 as f32).floor() as i32 - 2).clamp(0, hi);
    let x1 = ((uv[2] * size.0 as f32).ceil() as i32 + 2).clamp(x0, wi);
    let y1 = ((uv[3] * size.1 as f32).ceil() as i32 + 2).clamp(y0, hi);
    if x1 <= x0 || y1 <= y0 {
        MaskAction::Skip
    } else if x0 == 0 && y0 == 0 && x1 == wi && y1 == hi {
        MaskAction::Full
    } else {
        MaskAction::SubRect([x0, y0, x1, y1])
    }
}

fn resolve_mask_action(shade: &Shade, size: (u32, u32)) -> MaskAction {
    let Some(region) = shade.mask_region else {
        return MaskAction::Full;
    };
    match region {
        MaskRegion::NonZeroR(unit) => match sampler_mask_bounds(shade, unit).and_then(|b| b.nonzero_r) {
            Some(uv) => uv_to_fbo_rect(uv, size),
            None => MaskAction::Full,
        },
        MaskRegion::NonNeutralRg(unit) => {
            match sampler_mask_bounds(shade, unit).and_then(|b| b.non_neutral_rg) {
                Some(uv) => uv_to_fbo_rect(uv, size),
                None => MaskAction::Full,
            }
        }
        MaskRegion::NonNeutralRgWithOpacity { flow, opacity } => {
            if let Some(op) = sampler_mask_bounds(shade, opacity).and_then(|b| b.nonzero_r)
                && (op[0] >= op[2] || op[1] >= op[3])
            {
                return MaskAction::Skip;
            }
            match sampler_mask_bounds(shade, flow).and_then(|b| b.non_neutral_rg) {
                Some(uv) => uv_to_fbo_rect(uv, size),
                None => MaskAction::Full,
            }
        }
    }
}

/// Returns whether a 2D image quad projects completely outside the visible NDC clip box
/// (with a 25% safety margin for vertex-shader displacement).
fn off_screen_2d(mvp: &Mat4, size: [f32; 2], center: [f32; 2]) -> bool {
    const MARGIN: f32 = 1.25;
    let (hw, hh) = (size[0] * 0.5, size[1] * 0.5);
    let [ax, ay] = center;
    let corners =
        [[ax - hw, ay - hh, 0.0], [ax + hw, ay - hh, 0.0], [ax - hw, ay + hh, 0.0], [ax + hw, ay + hh, 0.0]];
    let (mut min_x, mut max_x) = (f32::INFINITY, f32::NEG_INFINITY);
    let (mut min_y, mut max_y) = (f32::INFINITY, f32::NEG_INFINITY);
    for corner in corners {
        let p = mvp.transform_point(corner);
        if !p[0].is_finite() || !p[1].is_finite() {
            return false;
        }
        min_x = min_x.min(p[0]);
        max_x = max_x.max(p[0]);
        min_y = min_y.min(p[1]);
        max_y = max_y.max(p[1]);
    }
    max_x < -MARGIN || min_x > MARGIN || max_y < -MARGIN || min_y > MARGIN
}

/// Copies the scene drawn so far for the reflections of this frame, once: at half its
/// size, with every smaller level made from it, so a rough surface reads a blurred one.
fn reflect(engine: &mut Engine, frame: &Frame<'_>, canvas: Canvas) {
    if frame.reflection.borrow().is_some() {
        return;
    }
    let (width, height) = ((canvas.size.0 / 2).max(1), (canvas.size.1 / 2).max(1));
    match engine.pool.take_mipmapped(width, height, frame.scene_format) {
        Ok(copy) => {
            engine.gl.copy_framebuffer(
                canvas.framebuffer,
                canvas.size,
                Some(copy.framebuffer()),
                (width, height),
            );
            copy.generate_mipmaps();
            *frame.reflection.borrow_mut() = Some(copy);
        }
        Err(error) => log::warn!("reflections: {error}"),
    }
}

/// Draws a particle layer: each of its systems with its own material, straight into the scene.
/// Returns whether any vertices were drawn into `scene`.
fn draw_particles(
    engine: &mut Engine,
    frame: &Frame<'_>,
    layer: &Layer,
    particles: &ParticleLayer,
    scene: Canvas,
    pictures: &[Picture],
) -> bool {
    let world = placed(frame, layer);
    let mvp = frame.view_projection.mul(&world);
    let mut drew = false;
    for part in &particles.parts {
        let Some(mesh) = part.mesh.as_ref().filter(|_| part.vertices > 0) else { continue };
        if !drew {
            scene.bind(&engine.gl);
            drew = true;
        }
        let state = LayerState::new(mvp, world, [1.0; 3], 1.0, 1.0, frame.screen, [part.trail, part.sheet]);
        engine.gl.set_blend(part.blend);
        apply(&engine.gl, &part.shade, frame, &state, None, &[], None, pictures, engine.white());
        mesh.draw();
    }
    drew
}

/// Composites a finished layer buffer texture into `scene` via puppet warp, custom blend pass,
/// or plain quad blit.
#[allow(clippy::too_many_arguments)]
fn composite_to_scene(
    engine: &Engine,
    frame: &Frame<'_>,
    image: &ImageLayer,
    state: &LayerState,
    scene: Canvas,
    result_tex: &Texture,
    background_texture: Option<&Texture>,
    pictures: &[Picture],
    fullscreen: bool,
) {
    scene.bind(&engine.gl);
    match (&image.blend_pass, &image.puppet) {
        // The mesh bends the finished picture on its way into the scene. The
        // layer's tint and opacity are in the picture already when warping.
        (_, Some(puppet)) if !fullscreen => {
            engine.gl.set_blend(image.blend);
            if let Some(warp) = &puppet.warp {
                let mut warped = state.with_mvp(state.mvp.mul(&puppet.placement()));
                warped.color = [1.0; 3];
                warped.alpha = 1.0;
                warped.brightness = 1.0;
                apply(
                    &engine.gl,
                    warp,
                    frame,
                    &warped,
                    Some(result_tex),
                    &[],
                    background_texture,
                    pictures,
                    engine.white(),
                );
                puppet.shared.mesh.draw();
            } else if let Some(direct) = &puppet.direct {
                // Direct pass samples the source texture directly: keep layer tint/alpha/brightness.
                let placed = state.with_mvp(state.mvp.mul(&puppet.placement()));
                apply(
                    &engine.gl,
                    direct,
                    frame,
                    &placed,
                    None,
                    &[],
                    background_texture,
                    pictures,
                    engine.white(),
                );
                puppet.shared.texture_mesh().draw();
            }
        }
        // The blend shader reads the frame behind the layer and writes the mix.
        (Some(blend), _) if !fullscreen => {
            engine.gl.set_blend(Blend::None);
            apply(
                &engine.gl,
                blend,
                frame,
                state,
                Some(result_tex),
                &[],
                background_texture,
                pictures,
                engine.white(),
            );
            image.unit_quad(&engine.fullscreen).draw();
        }
        _ => {
            engine.gl.set_blend(image.blend);
            let mvp = if fullscreen { Mat4::IDENTITY } else { state.mvp };
            engine.composite(result_tex, &mvp, 1.0);
            if fullscreen {
                engine.fullscreen.draw();
            } else {
                image.unit_quad(&engine.fullscreen).draw();
            }
        }
    }
}

/// Draws one image layer: its base pass, then each visible effect's steps, the last
/// of them straight into the scene. Returns whether anything was drawn into `scene`.
#[allow(clippy::too_many_arguments)]
fn draw_image(
    engine: &mut Engine,
    frame: &Frame<'_>,
    layer_index: usize,
    layer: &Layer,
    image: &ImageLayer,
    scene: Canvas,
    background: &mut Option<Target>,
    bg_valid: &mut BgValid,
    use_underlay_bg: &mut bool,
    pictures: &mut Vec<Picture>,
    named_scratch: &mut Vec<Option<Target>>,
    keep_picture: Option<usize>,
    density: f32,
    deep: bool,
    allow_layer_cache: bool,
    cache: &mut SceneCache,
    animations: &[Playing],
) -> bool {
    let step_count = image.visible_steps_count;
    if step_count == 0 && image.mode != ImageMode::Normal {
        return false; // A compose/fullscreen layer without effects changes nothing.
    }
    if image.alpha <= 0.0
        && image.mode == ImageMode::Normal
        && keep_picture.is_none()
        && image.blend != Blend::None
        && image.blend_pass.is_none()
    {
        return false;
    }

    let world = placed(frame, layer);
    let mvp = frame.view_projection.mul(&world);
    if !deep
        && image.mode == ImageMode::Normal
        && image.puppet.is_none()
        && keep_picture.is_none()
        && off_screen_2d(&mvp, image.size, image.center)
    {
        return false;
    }

    let state =
        LayerState::new(mvp, world, image.color, image.alpha, image.brightness, image.size, [[0.0; 4]; 2]);

    let max_buf_side = scene.size.0.max(scene.size.1).max(1024);
    let max_buf_f = max_buf_side as f32;
    let fullscreen = image.mode == ImageMode::Fullscreen;
    let scaled_fs_size = if fullscreen && frame.effect_scale < 1.0 {
        (
            bucket_side(((scene.size.0 as f32 * frame.effect_scale).ceil() as u32).max(1), max_buf_side),
            bucket_side(((scene.size.1 as f32 * frame.effect_scale).ceil() as u32).max(1), max_buf_side),
        )
    } else {
        scene.size
    };
    let skip_bg_for_scaled_fs = image.plain_passthrough
        && scaled_fs_size != scene.size
        && !image.effects_want_background
        && image.blend_pass.is_none();

    let needs_background = !skip_bg_for_scaled_fs
        && (image.mode != ImageMode::Normal
            || image.blend_pass.is_some()
            || image.base.wants_background
            || image.effects_want_background);

    // Determine tight screen-space AABB for local `_rt_FullFrameBuffer` copy when provably safe.
    let mut req_bg_rect: Option<[i32; 4]> = None;
    if needs_background
        && !deep
        && !fullscreen
        && image.puppet.is_none()
        && !image.effects_want_background
        && (image.mode == ImageMode::Compose || !image.base.wants_background)
        && let Some(rect) = screen_aabb_2d(&mvp, image.size, image.center, scene.size, 4)
    {
        let area = rect_area(rect);
        if area == 0 && keep_picture.is_none() {
            return false;
        }
        let vp_area = u64::from(scene.size.0) * u64::from(scene.size.1);
        if area > 0 && area * 100 < vp_area * 85 {
            req_bg_rect = Some(rect);
        }
    }

    let bg_uses_underlay = needs_background
        && *use_underlay_bg
        && *bg_valid == BgValid::Full
        && background.is_none()
        && cache.underlay.is_some();

    if needs_background && !bg_uses_underlay {
        let already_valid = background.is_some()
            && match (*bg_valid, req_bg_rect) {
                (BgValid::Full, _) => true,
                (BgValid::Rect(valid), Some(req)) => rect_contains(valid, req),
                _ => false,
            };
        if !already_valid {
            let copy = match background.take() {
                Some(copy) => copy,
                None => match engine.pool.take(scene.size.0, scene.size.1, frame.scene_format) {
                    Ok(copy) => copy,
                    Err(error) => {
                        log::warn!("layer {}: {error}", layer.name);
                        return false;
                    }
                },
            };
            if let Some(rect) = req_bg_rect {
                engine.gl.copy_framebuffer_rect(scene.framebuffer, Some(copy.framebuffer()), rect);
                *bg_valid = BgValid::Rect(rect);
            } else {
                engine.gl.copy_framebuffer(
                    scene.framebuffer,
                    scene.size,
                    Some(copy.framebuffer()),
                    scene.size,
                );
                *bg_valid = BgValid::Full;
            }
            *background = Some(copy);
        }
    }
    // A layer with a blend mode, one others read, or a puppet that runs effects / has only
    // a warp pass always ends in a buffer.
    let needs_chain = keep_picture.is_some()
        || image.blend_pass.is_some()
        || image.puppet.as_ref().is_some_and(|p| p.direct.is_none() || step_count > 0);
    if step_count == 0 && !needs_chain {
        if allow_layer_cache {
            cache.evict_layer(layer_index);
        }
        if !layer.shown {
            return false;
        }
        let background_texture = if bg_uses_underlay {
            cache.underlay.as_ref().map(|u| &u.target.texture)
        } else {
            background.as_ref().map(|t| &t.texture)
        };
        scene.bind(&engine.gl);
        engine.gl.set_blend(image.blend);
        // A puppet's mesh stands in for the quad, placed from the picture's centre.
        let (shade, direct) = match &image.puppet {
            Some(puppet) => (
                puppet.direct.as_ref().expect("direct pass compiled when no effects"),
                state.with_mvp(state.mvp.mul(&puppet.placement())),
            ),
            None => (&image.base, state),
        };
        apply(&engine.gl, shade, frame, &direct, None, &[], background_texture, pictures, engine.white());
        match &image.puppet {
            Some(puppet) => puppet.shared.texture_mesh().draw(),
            None => image.picture_quad(&engine.fullscreen).draw(),
        }
        return true;
    }

    // The layer's buffers: sized to output reach * effect_scale, clamped and bucketed.
    let col_scale = world.0[0].hypot(world.0[1]).max(world.0[4].hypot(world.0[5])).max(1e-6);
    let reach = density * col_scale;
    let scale = (reach * frame.effect_scale).min(1.0);
    let size = if fullscreen {
        scaled_fs_size
    } else {
        // Both sides shrink together when one is over the limit: a layer keeps its shape.
        let longest = image.size[0].max(image.size[1]) * scale;
        let scale = if longest > max_buf_f { scale * max_buf_f / longest } else { scale };
        let raw_w = ((image.size[0] * scale).ceil() as u32).clamp(1, max_buf_side);
        let raw_h = ((image.size[1] * scale).ceil() as u32).clamp(1, max_buf_side);
        (bucket_side(raw_w, max_buf_side), bucket_side(raw_h, max_buf_side))
    };

    // Unified per-layer static cache (full static effects, static effect prefix, or static hidden provider).
    let layer_plan = if allow_layer_cache && !layer.reflects {
        plan_layer_cache(
            layer_index,
            image,
            size,
            frame,
            cache,
            animations,
            keep_picture.is_some(),
            layer.shown,
        )
    } else {
        None
    };

    let mut cache_hit_steps: Option<usize> = None;
    let mut bake_plan: Option<(LayerCacheKey, usize)> = None;

    if let Some((key, cut_steps)) = layer_plan {
        if cache.layers.get(layer_index).and_then(|s| s.entry.as_ref()).is_some_and(|e| e.key == key) {
            cache_hit_steps = Some(cut_steps);
        } else {
            cache.drop_layer(layer_index);
            let est_bytes = frame.layer_format.level_size(size.0, size.1);
            let stable = cache.layers[layer_index].probe.observe(key.hash64());
            if stable && cache.can_fit(est_bytes, frame.software) {
                bake_plan = Some((key, cut_steps));
            }
        }
    } else if allow_layer_cache {
        cache.evict_layer(layer_index);
    }

    let bg_target_ref: Option<&Target> =
        if bg_uses_underlay { cache.underlay.as_ref().map(|u| &u.target) } else { background.as_ref() };
    let background_texture = bg_target_ref.map(|t| &t.texture);

    // Fast path: full post-effect / static provider cache hit (0 pooled FBOs, 0 effect shaders).
    if cache_hit_steps == Some(step_count)
        && let Some(entry) = cache.layers.get(layer_index).and_then(|s| s.entry.as_ref())
    {
        let mut wrote_scene = false;
        if layer.shown {
            composite_to_scene(
                engine,
                frame,
                image,
                &state,
                scene,
                &entry.target.texture,
                background_texture,
                pictures,
                fullscreen,
            );
            wrote_scene = true;
        }
        if let Some(last_reader) = keep_picture {
            pictures.push((
                layer.id,
                PictureTex::Cached(entry.target.texture.raw()),
                image.size,
                last_reader,
            ));
        }
        return wrote_scene;
    }

    let prefix_target: Option<&Target> = cache_hit_steps
        .and_then(|_| cache.layers.get(layer_index).and_then(|s| s.entry.as_ref()))
        .map(|e| &e.target);
    let start_step = cache_hit_steps.unwrap_or(0);
    let bake_cut = bake_plan.map(|(_, cut)| cut);
    let mut baked_target: Option<Target> = None;

    let mut ping: [Option<Target>; 2] = [None, None];
    let mut current: Option<usize> = None;
    named_scratch.clear();
    named_scratch.resize_with(image.buffers.len(), || None);
    let mut wrote_scene = false;
    let total_pixels = u64::from(size.0) * u64::from(size.1);

    let ok = (|| -> Result<(), crate::gpu::GpuError> {
        if prefix_target.is_some() {
            // Static prefix hit: skip `base` and steps `0..start_step`; step `start_step` reads
            // `prefix_target` directly as `previous` (or materializes `ping[0]` only if scissored).
        } else if image.plain_passthrough
            && size == scene.size
            && background_texture.is_some()
            && keep_picture.is_none()
        {
            // Plain-passthrough fullscreen at full resolution: step 0 reads `background` directly.
        } else if image.plain_passthrough {
            let first = engine.pool.take(size.0, size.1, frame.layer_format)?;
            match bg_target_ref.filter(|_| *bg_valid == BgValid::Full) {
                Some(bg) if (bg.width(), bg.height()) == size => {
                    engine.gl.copy_target_subrect(bg, &first, [0, 0, size.0 as i32, size.1 as i32]);
                }
                Some(bg) => engine.gl.copy_framebuffer(
                    Some(bg.framebuffer()),
                    scene.size,
                    Some(first.framebuffer()),
                    size,
                ),
                None => {
                    engine.gl.copy_framebuffer(scene.framebuffer, scene.size, Some(first.framebuffer()), size)
                }
            }
            ping[0] = Some(first);
            current = Some(0);
        } else {
            let first = engine.pool.take(size.0, size.1, frame.layer_format)?;
            first.bind();
            engine.gl.set_blend(Blend::None);
            match image.mode {
                // The compose shader places itself by texture coordinate and reads the scene by position.
                ImageMode::Compose => {
                    apply(
                        &engine.gl,
                        &image.base,
                        frame,
                        &state,
                        None,
                        &[],
                        background_texture,
                        pictures,
                        engine.white(),
                    );
                    image.unit_quad(&engine.fullscreen).draw();
                }
                ImageMode::Fullscreen => {
                    let flat = state.with_mvp(Mat4::IDENTITY);
                    apply(
                        &engine.gl,
                        &image.base,
                        frame,
                        &flat,
                        None,
                        &[],
                        background_texture,
                        pictures,
                        engine.white(),
                    );
                    engine.fullscreen.draw();
                }
                ImageMode::Normal => {
                    let flat = state.with_mvp(Mat4::IDENTITY);
                    apply(
                        &engine.gl,
                        &image.base,
                        frame,
                        &flat,
                        None,
                        &[],
                        background_texture,
                        pictures,
                        engine.white(),
                    );
                    image.clip_base_quad(&engine.fullscreen).draw();
                }
            }
            if bake_cut == Some(0)
                && let Ok(bake) = Target::new(&engine.gl, size.0, size.1, frame.layer_format)
            {
                engine.gl.copy_target_subrect(&first, &bake, [0, 0, size.0 as i32, size.1 as i32]);
                baked_target = Some(bake);
            }
            ping[0] = Some(first);
            current = Some(0);
        }

        let last_use = &image.last_use;
        let mut landed = false;
        let mut index = 0usize;
        for effect in &image.effects {
            if !effect.visible {
                continue;
            }
            for step in &effect.steps {
                if index < start_step {
                    index += 1;
                    continue;
                }
                let last = index + 1 == step_count;
                match step {
                    Step::Copy { source, target } => {
                        ensure_named(
                            engine,
                            named_scratch,
                            image,
                            *target,
                            size,
                            max_buf_side,
                            frame.layer_format,
                        )?;
                        if let (Some(from), Some(to)) =
                            (named_scratch[*source].as_ref(), named_scratch[*target].as_ref())
                        {
                            from.copy_to(to);
                        }
                    }
                    Step::Draw { shade, target } => {
                        let mask_action = if target.is_none() {
                            resolve_mask_action(shade, size)
                        } else {
                            MaskAction::Full
                        };
                        let suppress_to_scene = bake_cut == Some(step_count);
                        let mut to_scene =
                            last && target.is_none() && !needs_chain && layer.shown && !suppress_to_scene;

                        if mask_action == MaskAction::Skip {
                            // Guaranteed no-op outside empty mask: skip draw & ping-pong swap.
                        } else {
                            let scissor_rect = match mask_action {
                                MaskAction::SubRect(rect) if target.is_none() => {
                                    let area = rect_area(rect);
                                    if !to_scene && area * 100 < total_pixels * 55 {
                                        Some(rect)
                                    } else if to_scene && frame.software && area * 100 < total_pixels * 35 {
                                        to_scene = false;
                                        Some(rect)
                                    } else {
                                        None
                                    }
                                }
                                _ => None,
                            };

                            if let Some(rect) = scissor_rect {
                                // Materialize a private mutable `ping[0]` if reading from read-only
                                // `prefix_target` or `background`.
                                if current.is_none() {
                                    let first = engine.pool.take(size.0, size.1, frame.layer_format)?;
                                    if let Some(src) = prefix_target {
                                        engine.gl.copy_target_subrect(
                                            src,
                                            &first,
                                            [0, 0, size.0 as i32, size.1 as i32],
                                        );
                                    } else if let Some(bg) = bg_target_ref {
                                        if (bg.width(), bg.height()) == size {
                                            engine.gl.copy_target_subrect(
                                                bg,
                                                &first,
                                                [0, 0, size.0 as i32, size.1 as i32],
                                            );
                                        } else {
                                            engine.gl.copy_framebuffer(
                                                Some(bg.framebuffer()),
                                                (bg.width(), bg.height()),
                                                Some(first.framebuffer()),
                                                size,
                                            );
                                        }
                                    }
                                    ping[0] = Some(first);
                                    current = Some(0);
                                }
                                let cur = current.expect("materialized above");
                                let next = 1 - cur;
                                if ping[next].is_none() {
                                    ping[next] =
                                        Some(engine.pool.take(size.0, size.1, frame.layer_format)?);
                                }
                                let dst_target = ping[next].as_ref().expect("just ensured");
                                let src_target = ping[cur].as_ref().expect("current exists");
                                dst_target.bind();
                                engine.gl.set_blend(Blend::None);
                                engine.gl.set_scissor(Some(rect));
                                let reading_len = named_scratch.len();
                                let mut reading_stack: [Option<&Texture>; 32] = [None; 32];
                                let mut reading_heap: Vec<Option<&Texture>> = Vec::new();
                                let reading: &[Option<&Texture>] = if reading_len <= reading_stack.len() {
                                    for (i, t) in named_scratch.iter().enumerate() {
                                        reading_stack[i] = t.as_ref().map(|t| &t.texture);
                                    }
                                    &reading_stack[..reading_len]
                                } else {
                                    reading_heap
                                        .extend(named_scratch.iter().map(|t| t.as_ref().map(|t| &t.texture)));
                                    &reading_heap
                                };
                                let flat = state.with_mvp(Mat4::IDENTITY);
                                apply(
                                    &engine.gl,
                                    shade,
                                    frame,
                                    &flat,
                                    Some(&src_target.texture),
                                    reading,
                                    background_texture,
                                    pictures,
                                    engine.white(),
                                );
                                engine.fullscreen.draw();
                                engine.gl.set_scissor(None);
                                engine.gl.copy_target_subrect(dst_target, src_target, rect);
                            } else {
                                let next = 1 - current.unwrap_or(1);
                                if to_scene {
                                    scene.bind(&engine.gl);
                                    engine.gl.set_blend(image.blend);
                                } else if let Some(slot) = target {
                                    ensure_named(
                                        engine,
                                        named_scratch,
                                        image,
                                        *slot,
                                        size,
                                        max_buf_side,
                                        frame.layer_format,
                                    )?;
                                    named_scratch[*slot].as_ref().expect("just ensured").bind();
                                    engine.gl.set_blend(Blend::None);
                                } else {
                                    if ping[next].is_none() {
                                        ping[next] =
                                            Some(engine.pool.take(size.0, size.1, frame.layer_format)?);
                                    }
                                    ping[next].as_ref().expect("just ensured").bind();
                                    engine.gl.set_blend(Blend::None);
                                }
                                let previous = current
                                    .and_then(|c| ping[c].as_ref())
                                    .map(|t| &t.texture)
                                    .or_else(|| prefix_target.map(|t| &t.texture))
                                    .or_else(|| {
                                        image.plain_passthrough.then_some(background_texture).flatten()
                                    });
                                // A named target may be one this very pass reads: GL forbids that, so it reads white instead.
                                let named_len = named_scratch.len();
                                let mut reading_stack: [Option<&Texture>; 32] = [None; 32];
                                let mut reading_heap: Vec<Option<&Texture>> = Vec::new();
                                let reading: &[Option<&Texture>] = if named_len <= reading_stack.len() {
                                    for (i, t) in named_scratch.iter().enumerate() {
                                        if Some(i) != *target {
                                            reading_stack[i] = t.as_ref().map(|t| &t.texture);
                                        }
                                    }
                                    &reading_stack[..named_len]
                                } else {
                                    reading_heap.extend(named_scratch.iter().enumerate().map(|(i, t)| {
                                        if Some(i) == *target { None } else { t.as_ref().map(|t| &t.texture) }
                                    }));
                                    &reading_heap
                                };
                                if to_scene && !fullscreen {
                                    apply(
                                        &engine.gl,
                                        shade,
                                        frame,
                                        &state,
                                        previous,
                                        reading,
                                        background_texture,
                                        pictures,
                                        engine.white(),
                                    );
                                    image.unit_quad(&engine.fullscreen).draw();
                                } else {
                                    let flat = state.with_mvp(Mat4::IDENTITY);
                                    apply(
                                        &engine.gl,
                                        shade,
                                        frame,
                                        &flat,
                                        previous,
                                        reading,
                                        background_texture,
                                        pictures,
                                        engine.white(),
                                    );
                                    engine.fullscreen.draw();
                                }
                                if to_scene {
                                    landed = true;
                                    wrote_scene = true;
                                } else if target.is_none() {
                                    current = Some(next);
                                }
                            }
                        }
                    }
                }
                if bake_cut == Some(index + 1)
                    && let Some(cur) = current
                    && let Some(src) = ping[cur].as_ref()
                    && let Ok(bake) = Target::new(&engine.gl, size.0, size.1, frame.layer_format)
                {
                    engine.gl.copy_target_subrect(src, &bake, [0, 0, size.0 as i32, size.1 as i32]);
                    baked_target = Some(bake);
                }
                for (slot, &last_step) in last_use.iter().enumerate() {
                    if last_step == index
                        && let Some(done) = named_scratch[slot].take()
                    {
                        engine.pool.give(done);
                    }
                }
                index += 1;
            }
        }
        // The chain ended in a buffer: put its picture into the scene, unless the layer
        // is hidden and drawn for its picture alone (or every step on a normal plain passthrough skipped).
        let passthrough_noop = image.plain_passthrough
            && current.is_none()
            && keep_picture.is_none()
            && image.blend_pass.is_none()
            && image.puppet.is_none()
            && matches!(image.blend, Blend::None | Blend::Alpha);
        if !landed
            && layer.shown
            && !passthrough_noop
            && let Some(result_tex) = current
                .and_then(|c| ping[c].as_ref())
                .map(|t| &t.texture)
                .or_else(|| prefix_target.map(|t| &t.texture))
                .or_else(|| image.plain_passthrough.then_some(background_texture).flatten())
        {
            composite_to_scene(
                engine,
                frame,
                image,
                &state,
                scene,
                result_tex,
                background_texture,
                pictures,
                fullscreen,
            );
            wrote_scene = true;
        }
        Ok(())
    })();
    engine.gl.set_scissor(None);
    if let Err(error) = &ok {
        log::warn!("layer {}: {error}", layer.name);
    }

    let baked_raw = if ok.is_ok()
        && let (Some((key, cut_steps)), Some(target)) = (bake_plan, baked_target)
    {
        let raw = (cut_steps == step_count).then(|| target.texture.raw());
        cache.set_layer(layer_index, LayerEffectCache { key, target });
        raw
    } else {
        None
    };

    // A layer others read keeps its finished picture until its last reader finishes.
    if let Some(last_reader) = keep_picture
        && ok.is_ok()
    {
        if let Some(raw) = baked_raw {
            pictures.push((layer.id, PictureTex::Cached(raw), image.size, last_reader));
        } else if let Some(idx) = current
            && let Some(picture) = ping[idx].take()
        {
            pictures.push((layer.id, PictureTex::Owned(picture), image.size, last_reader));
        } else if let Some(pt) = cache_hit_steps
            .and_then(|_| cache.layers.get(layer_index).and_then(|s| s.entry.as_ref()))
            .map(|e| e.target.texture.raw())
        {
            pictures.push((layer.id, PictureTex::Cached(pt), image.size, last_reader));
        }
    }
    for target in ping.into_iter().flatten().chain(named_scratch.drain(..).flatten()) {
        engine.pool.give(target);
    }
    wrote_scene
}

/// Computes pixel dimensions `(width, height)` for an effect's named FBO, honoring explicit
/// `size_override`, aspect-preserving `fit`, and relative `scale` divisor.
fn named_buffer_size(spec: &BufferSpec, layer_size: (u32, u32), max_buf_side: u32) -> (u32, u32) {
    let max_side = max_buf_side.max(1);
    if let Some((w, h)) = spec.size_override {
        return (w.clamp(1, max_side), h.clamp(1, max_side));
    }
    let scale = spec.scale.max(1.0);
    let (base_w, base_h) = if let Some(limit) = spec.fit.filter(|&l| l > 0) {
        let longest = layer_size.0.max(layer_size.1).max(1);
        if longest <= limit {
            layer_size
        } else {
            let ratio = limit as f32 / longest as f32;
            (
                ((layer_size.0 as f32 * ratio).ceil() as u32).clamp(1, limit),
                ((layer_size.1 as f32 * ratio).ceil() as u32).clamp(1, limit),
            )
        }
    } else {
        layer_size
    };
    let raw_w = ((base_w as f32 / scale).ceil() as u32).max(1);
    let raw_h = ((base_h as f32 / scale).ceil() as u32).max(1);
    (bucket_side(raw_w, max_side), bucket_side(raw_h, max_side))
}

/// Makes sure the layer's named buffer `slot` exists.
fn ensure_named(
    engine: &mut Engine,
    named: &mut [Option<Target>],
    image: &ImageLayer,
    slot: usize,
    size: (u32, u32),
    max_buf_side: u32,
    layer_format: TextureFormat,
) -> Result<(), crate::gpu::GpuError> {
    if named[slot].is_none() {
        let spec = &image.buffers[slot];
        let (w, h) = named_buffer_size(spec, size, max_buf_side);
        let format = spec.format.unwrap_or(layer_format);
        let target = engine.pool.take(w, h, format)?;
        if spec.repeat {
            target.texture.set_repeat(true);
        }
        named[slot] = Some(target);
    }
    Ok(())
}

/// Binds a pass's program and textures and sets every uniform it has.
#[allow(clippy::too_many_arguments)]
pub(super) fn apply(
    gl: &Gl,
    shade: &Shade,
    frame: &Frame<'_>,
    state: &LayerState,
    previous: Option<&Texture>,
    named: &[Option<&Texture>],
    background: Option<&Texture>,
    pictures: &[Picture],
    white: &Texture,
) {
    shade.program.bind();
    // Per texture unit: the resolution shaders are told, and the sprite frame showing.
    let mut resolutions = [[1.0f32; 4]; 16];
    let mut levels = [0.0f32; 16];
    let reflection = frame.reflection.borrow();
    let mut sprites: [Option<([f32; 4], [f32; 2])>; 16] = [None; 16];
    for (uniform, unit, source) in &shade.samplers {
        let authored = [state.authored[0], state.authored[1], state.authored[0], state.authored[1]];
        let (texture, resolution) = match source {
            TextureRef::Shared(shared) => {
                if let Some(sheet) = &shared.sprites
                    && let Some(sprite) = sheet.frames.get(sheet.frame_at(frame.time))
                {
                    let (w, h) = (shared.resolution[0], shared.resolution[1]);
                    sprites[*unit as usize & 15] = Some((
                        [sprite.width / w, sprite.skew.0 / h, sprite.skew.1 / w, sprite.height / h],
                        [sprite.x / w, sprite.y / h],
                    ));
                }
                (shared.raw_or_upload(gl, frame.texture_budget, frame.time_f64, white), shared.resolution)
            }
            TextureRef::Previous => (previous.unwrap_or(white).raw(), authored),
            TextureRef::Buffer(slot) => {
                (named.get(*slot).copied().flatten().unwrap_or(white).raw(), authored)
            }
            TextureRef::Background => (
                background.unwrap_or(white).raw(),
                [frame.screen[0], frame.screen[1], frame.screen[0], frame.screen[1]],
            ),
            TextureRef::Layer(id) => match pictures.iter().find(|(layer, ..)| layer == id) {
                Some((_, picture, size, _)) => (picture.raw(), [size[0], size[1], size[0], size[1]]),
                // A layer drawn later, or hidden, has no picture yet.
                None => (white.raw(), authored),
            },
            TextureRef::Text(surface) => match surface.texture.borrow().as_ref() {
                Some(texture) => (
                    texture.raw(),
                    [
                        texture.width as f32,
                        texture.height as f32,
                        texture.width as f32,
                        texture.height as f32,
                    ],
                ),
                None => (white.raw(), authored),
            },
            TextureRef::Video(video) => {
                let mut video = video.borrow_mut();
                let size = video.size();
                match (video.ensure_gl_texture(gl), size) {
                    (Some(texture), Some((w, h))) => {
                        (texture.raw(), [w as f32, h as f32, w as f32, h as f32])
                    }
                    // Until its first frame a video shows nothing.
                    _ => (white.raw(), authored),
                }
            }
            TextureRef::Reflection => match reflection.as_ref() {
                Some(copy) => {
                    levels[*unit as usize & 15] = copy.levels() as f32;
                    let (w, h) = (copy.width() as f32, copy.height() as f32);
                    (copy.texture.raw(), [w, h, w, h])
                }
                None => (white.raw(), authored),
            },
        };
        resolutions[*unit as usize & 15] = resolution;
        gl.bind_texture(*unit, texture);
        if let Some(uniform) = uniform {
            shade.program.set_sampler(uniform, *unit);
        }
    }
    for (uniform, feed) in &shade.feeds {
        let set = |values: &[f32]| shade.program.set(uniform, values);
        match feed {
            Feed::Const(values) => set(values),
            Feed::Value(slot) => set(frame.values.get(*slot).map_or(&[][..], Vec::as_slice)),
            Feed::Time => set(&[frame.time]),
            Feed::Daytime => set(&[frame.daytime]),
            Feed::PointerPosition => set(&frame.pointer),
            Feed::ParallaxPosition => set(&frame.eased_pointer),
            Feed::Screen => set(&[frame.screen[0], frame.screen[1], frame.screen[0] / frame.screen[1]]),
            Feed::TexelSize => set(&[1.0 / frame.screen[0], 1.0 / frame.screen[1]]),
            Feed::TexelSizeHalf => set(&[0.5 / frame.screen[0], 0.5 / frame.screen[1]]),
            Feed::Mvp => set(&state.mvp.0),
            Feed::MvpInverse => set(&state.mvp_inverse().0),
            Feed::Model => set(&state.model.0),
            Feed::ModelInverse => set(&state.model_inverse().0),
            Feed::Eye => set(&frame.eye),
            Feed::Axis(axis) => set(&frame.axes[*axis % 3]),
            Feed::Ambient => set(&frame.ambient),
            Feed::Skylight => set(&frame.skylight),
            Feed::NormalModel => set(&state.normal_matrix()),
            Feed::LightColors => set(frame.lights.color_radius.as_flattened()),
            Feed::LightPlaces => set(frame.lights.position_exponent.as_flattened()),
            Feed::MipLevels(unit) => set(&[levels[*unit as usize & 15]]),
            Feed::RenderVar(index) => set(&state.vars[*index & 1]),
            Feed::ViewProjection => set(&frame.view_projection.0),
            Feed::Identity => {
                if uniform.kind == glow::FLOAT_MAT3 {
                    set(&[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);
                } else {
                    set(&Mat4::IDENTITY.0);
                }
            }
            Feed::Resolution(unit) => set(&resolutions[*unit as usize & 15]),
            Feed::SpriteRotation(unit) => {
                set(&sprites[*unit as usize & 15].map_or([1.0, 0.0, 0.0, 1.0], |s| s.0))
            }
            Feed::SpriteTranslation(unit) => set(&sprites[*unit as usize & 15].map_or([0.0, 0.0], |s| s.1)),
            Feed::Color4 => set(&[
                state.color[0] * state.brightness,
                state.color[1] * state.brightness,
                state.color[2] * state.brightness,
                state.alpha,
            ]),
            Feed::Color => set(&state.color),
            Feed::Alpha => set(&[state.alpha]),
            Feed::Brightness => set(&[state.brightness]),
            Feed::Audio { bands, right } => {
                if let Some(audio) = frame.audio {
                    let mut scratch = frame.scratch.borrow_mut();
                    audio.bands(*bands, *right, &mut scratch);
                    set(&scratch);
                } else {
                    let zeros = [0.0f32; 64];
                    set(&zeros[..(*bands).min(64)]);
                }
            }
        }
    }
}

impl Engine {
    /// Fills whatever is bound with `color`.
    pub(crate) fn clear(&self, color: [f32; 4]) {
        use glow::HasContext;
        self.gl.set_scissor(None);
        // SAFETY: plain state and a clear on the bound framebuffer.
        unsafe {
            self.gl.raw().clear_color(color[0], color[1], color[2], color[3]);
            self.gl.raw().clear(glow::COLOR_BUFFER_BIT);
        }
    }

    /// Sets up the built-in program that draws `texture` as it is; the caller draws the mesh.
    pub(crate) fn composite(&self, texture: &Texture, mvp: &Mat4, alpha: f32) {
        self.blit.bind();
        self.gl.bind_texture(0, texture.raw());
        if let Some(uniform) = &self.blit_transform {
            self.blit.set(uniform, &mvp.0);
        }
        if let Some(uniform) = &self.blit_alpha {
            self.blit.set(uniform, &[alpha]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_screen_2d_culls_layers_outside_clip_box_with_margin() {
        let ortho = Mat4::orthographic(0.0, 1920.0, 0.0, 1080.0, -1.0, 1.0);
        // Centered on screen: visible.
        let center = ortho.mul(&Mat4::translation([960.0, 540.0, 0.0]));
        assert!(!off_screen_2d(&center, [200.0, 200.0], [0.0, 0.0]));
        // Just outside the edge (within 25% safety margin): kept visible.
        let near_edge = ortho.mul(&Mat4::translation([2050.0, 540.0, 0.0]));
        assert!(!off_screen_2d(&near_edge, [100.0, 100.0], [0.0, 0.0]));
        // Far off-screen: culled.
        let far_off = ortho.mul(&Mat4::translation([4000.0, 540.0, 0.0]));
        assert!(off_screen_2d(&far_off, [200.0, 200.0], [0.0, 0.0]));
        // Rotated 90 degrees with non-zero scale: hypot stays exact.
        let rot =
            Mat4::rotation([0.0, 0.0, std::f32::consts::FRAC_PI_2]).mul(&Mat4::scaling([2.0, 3.0, 1.0]));
        let scale = rot.0[0].hypot(rot.0[1]).max(rot.0[4].hypot(rot.0[5]));
        assert!((scale - 3.0).abs() < 1e-5);
    }

    #[test]
    fn screen_aabb_2d_projects_and_clamps_gl_bottom_left_rect() {
        let ortho = Mat4::orthographic(0.0, 1920.0, 0.0, 1080.0, -1.0, 1.0);
        // 200x100 quad centered at (300, 150) -> scene [200..400, 100..200], scaled to 1280x720.
        let mvp = ortho.mul(&Mat4::translation([300.0, 150.0, 0.0]));
        let rect = screen_aabb_2d(&mvp, [200.0, 100.0], [0.0, 0.0], (1280, 720), 4).unwrap();
        // 200/1920*1280 = 133.33 -> floor 133 - 4 = 129; 400/1920*1280 = 266.67 -> ceil 267 + 4 = 271.
        // 100/1080*720  = 66.67  -> floor 66  - 4 = 62;  200/1080*720  = 133.33 -> ceil 134 + 4 = 138.
        assert_eq!(rect, [129, 62, 271, 138]);

        // Off-screen quad clamps to empty rect.
        let off = ortho.mul(&Mat4::translation([3000.0, 150.0, 0.0]));
        let empty = screen_aabb_2d(&off, [100.0, 100.0], [0.0, 0.0], (1280, 720), 4).unwrap();
        assert_eq!(rect_area(empty), 0);

        // Non-finite projection falls back to None (full-viewport copy).
        let mut bad = ortho;
        bad.0[12] = f32::NAN;
        assert!(screen_aabb_2d(&bad, [100.0, 100.0], [0.0, 0.0], (1280, 720), 4).is_none());
    }

    #[test]
    fn uv_to_fbo_rect_handles_skip_subrect_and_full() {
        assert_eq!(uv_to_fbo_rect([1.0, 1.0, 0.0, 0.0], (1280, 720)), MaskAction::Skip);
        assert_eq!(uv_to_fbo_rect([0.5, 0.5, 0.5, 0.8], (1280, 720)), MaskAction::Skip);
        assert_eq!(uv_to_fbo_rect([0.0, 0.0, 1.0, 1.0], (1280, 720)), MaskAction::Full);
        // 10% x 10% active region gets +2px padding on every side.
        assert_eq!(
            uv_to_fbo_rect([0.1, 0.2, 0.2, 0.3], (1000, 1000)),
            MaskAction::SubRect([98, 198, 202, 302])
        );
    }

    #[test]
    fn named_buffer_size_honors_override_fit_and_scale() {
        let base = BufferSpec {
            name: "_rt_test".to_owned(),
            scale: 1.0,
            format: None,
            size_override: None,
            fit: None,
            repeat: false,
        };
        // Explicit fixed size (e.g. glitter 256x256).
        let fixed = BufferSpec { size_override: Some((256, 256)), ..base };
        assert_eq!(named_buffer_size(&fixed, (1920, 1080), 2560), (256, 256));
        assert_eq!(named_buffer_size(&fixed, (1920, 1080), 128), (128, 128));

        // Aspect-preserving fit (e.g. cursorripple fit: 512 on 1920x1080 -> 512x288 -> bucket 512x256).
        let fitted = BufferSpec {
            name: "_rt_fit".to_owned(),
            scale: 1.0,
            format: None,
            size_override: None,
            fit: Some(512),
            repeat: false,
        };
        assert_eq!(named_buffer_size(&fitted, (1920, 1080), 2560), (512, 256));
        // Smaller than fit limit preserves bucketed layer size.
        assert_eq!(named_buffer_size(&fitted, (256, 128), 2560), (256, 128));

        // Relative scale divisor (e.g. shine/godrays quarter-res on 1280x720 -> 320x180 -> 256x128).
        let scaled = BufferSpec {
            name: "_rt_quarter".to_owned(),
            scale: 4.0,
            format: None,
            size_override: None,
            fit: None,
            repeat: false,
        };
        assert_eq!(named_buffer_size(&scaled, (1280, 720), 2560), (256, 128));
    }

    #[test]
    fn stable_probe_prevents_multi_output_and_motion_thrash() {
        let mut probe = super::super::StableProbe::default();
        // Alternating monitor keys A, B, A, B never reach stability.
        assert!(!probe.observe(111));
        assert!(!probe.observe(222));
        assert!(!probe.observe(111));
        assert!(!probe.observe(222));
        // Two consecutive identical keys stabilize.
        assert!(probe.observe(222));
        assert!(probe.observe(222));
        // A key change resets immediately.
        assert!(!probe.observe(333));
        assert!(probe.observe(333));
        probe.reset();
        assert!(!probe.observe(333));
    }

    #[test]
    fn scene_cache_tracks_epochs_and_budget() {
        let mut cache = SceneCache::default();
        assert_eq!(cache.layer_content_epoch(5), 0);
        assert_eq!(cache.layer_transform_epoch(5), 0);
        cache.bump_layer_transform(5);
        assert_eq!(cache.layer_transform_epoch(5), 1);
        assert_eq!(cache.layer_content_epoch(5), 0);
        cache.bump_layer_content(5);
        assert_eq!(cache.layer_content_epoch(5), 1);
        cache.bump_value(3);
        assert_eq!(cache.value_epoch(3), 1);
        assert_eq!(cache.value_epoch(2), 0);
        assert!(cache.can_fit(super::super::MAX_CACHE_BYTES_GPU, false));
        assert!(!cache.can_fit(super::super::MAX_CACHE_BYTES_GPU + 1, false));
        assert!(cache.can_fit(super::super::MAX_CACHE_BYTES_CPU, true));
        assert!(!cache.can_fit(super::super::MAX_CACHE_BYTES_CPU + 1, true));
    }

    #[test]
    fn rect_contains_checks_inclusive_bounds() {
        assert!(rect_contains([10, 20, 100, 200], [10, 20, 100, 200]));
        assert!(rect_contains([10, 20, 100, 200], [15, 25, 90, 190]));
        assert!(!rect_contains([10, 20, 100, 200], [9, 25, 90, 190]));
        assert!(!rect_contains([10, 20, 100, 200], [15, 25, 101, 190]));
    }
}
