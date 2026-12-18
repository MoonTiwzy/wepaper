//! Drawing a frame.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::gpu::{Blend, Depth, Gl, Target, Texture, TextureFormat, bucket_side};
use crate::math::Mat4;
use crate::share::TextureBudget;
use crate::{Engine, Fill};

use super::particles::ParticleLayer;
use super::shade::{Feed, Shade, TextureRef};
use super::{FrameInput, ImageLayer, ImageMode, Layer, LayerKind, SceneInstance, Step};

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

/// One finished layer picture held for downstream readers: `(layer_id, target, authored_size, last_reader_pos)`.
pub(super) type Picture = (i64, Target, [f32; 2], usize);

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
        for layer in &mut self.layers {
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
                            }
                            Err(error) => log::warn!("text layer {}: {error}", layer.name),
                        }
                    }
                    let scale = layer.world.0[0]
                        .hypot(layer.world.0[1])
                        .max(layer.world.0[4].hypot(layer.world.0[5]));
                    let reach = density * scale;
                    dropped_static_font |= text.refresh(&engine.gl, &font, reach.min(1.0));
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
            texture_budget: engine.share.texture_budget(),
        };
        canvas.bind(&engine.gl);
        if deep && staged.is_some() {
            engine.gl.clear_with_depth([self.clear[0], self.clear[1], self.clear[2], 1.0]);
        } else {
            engine.clear([self.clear[0], self.clear[1], self.clear[2], 1.0]);
        }

        let mut background: Option<Target> = None;
        let mut scene_dirty = true;
        let mut pictures = std::mem::take(&mut self.scratch_pictures);
        pictures.clear();
        let mut named_scratch = std::mem::take(&mut self.scratch_named);

        for (pos, &layer_index) in self.order.iter().enumerate() {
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
                reflect(engine, &frame, canvas);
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
                        &frame,
                        layer,
                        image,
                        canvas,
                        &mut background,
                        &mut scene_dirty,
                        &mut pictures,
                        &mut named_scratch,
                        keep_picture,
                        layer_density,
                        deep,
                    );
                    if drew {
                        scene_dirty = true;
                    }
                }
                LayerKind::Particles(particles) if layer.shown => {
                    if draw_particles(engine, &frame, layer, particles, canvas, &pictures) {
                        scene_dirty = true;
                    }
                }
                LayerKind::Particles(_) => {}
                LayerKind::Model(model) => {
                    if model.passes().any(|shade| shade.wants_background)
                        && (background.is_none() || scene_dirty)
                    {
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
                            background = Some(copy);
                        }
                    }
                    model.draw(
                        engine,
                        &frame,
                        &layer.world,
                        canvas,
                        background.as_ref().map(|t| &t.texture),
                        &pictures,
                    );
                    scene_dirty = true;
                }
                LayerKind::Sound(_) | LayerKind::Group => {}
            }

            // Early pool return once the last consumer of each transient buffer finishes.
            if last_bg_pos == Some(pos)
                && let Some(bg) = background.take()
            {
                engine.pool.give(bg);
            }
            if last_refl_pos == Some(pos)
                && let Some(refl) = frame.reflection.borrow_mut().take()
            {
                engine.pool.give(refl);
            }
            let mut i = 0;
            while i < pictures.len() {
                if pictures[i].3 <= pos {
                    let (_, target, _, _) = pictures.swap_remove(i);
                    engine.pool.give(target);
                } else {
                    i += 1;
                }
            }
        }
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
            .chain(pictures.drain(..).map(|(_, target, _, _)| target))
            .chain(staged)
            .chain(reflection)
        {
            engine.pool.give(target);
        }
        self.scratch_pictures = pictures;
        named_scratch.clear();
        self.scratch_named = named_scratch;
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
            layer.world = world;
            layer.shown = shown;
            layer.read = false;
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

/// Draws one image layer: its base pass, then each visible effect's steps, the last
/// of them straight into the scene. Returns whether anything was drawn into `scene`.
#[allow(clippy::too_many_arguments)]
fn draw_image(
    engine: &mut Engine,
    frame: &Frame<'_>,
    layer: &Layer,
    image: &ImageLayer,
    scene: Canvas,
    background: &mut Option<Target>,
    scene_dirty: &mut bool,
    pictures: &mut Vec<Picture>,
    named_scratch: &mut Vec<Option<Target>>,
    keep_picture: Option<usize>,
    density: f32,
    deep: bool,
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
    if needs_background && (background.is_none() || *scene_dirty) {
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
        engine.gl.copy_framebuffer(scene.framebuffer, scene.size, Some(copy.framebuffer()), scene.size);
        *background = Some(copy);
        *scene_dirty = false;
    }
    let background_texture = background.as_ref().map(|t| &t.texture);

    // A layer with a blend mode, one others read, or a puppet that runs effects / has only
    // a warp pass always ends in a buffer.
    let needs_chain = keep_picture.is_some()
        || image.blend_pass.is_some()
        || image.puppet.as_ref().is_some_and(|p| p.direct.is_none() || step_count > 0);
    if step_count == 0 && !needs_chain {
        if !layer.shown {
            return false;
        }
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

    let mut ping: [Option<Target>; 2] = [None, None];
    let mut current: Option<usize> = None;
    named_scratch.clear();
    named_scratch.resize_with(image.buffers.len(), || None);
    let mut wrote_scene = false;

    let ok = (|| -> Result<(), crate::gpu::GpuError> {
        // Plain-passthrough fullscreen optimization:
        // - At full resolution, step 0 reads `background` directly as `previous` (saves 1 FBO + 1 pass).
        // - At scaled resolution, blit straight from scene/background into scaled `ping[0]` (skips shader).
        if image.plain_passthrough && size == scene.size && background_texture.is_some() {
            // `current` stays `None`; step 0 falls back to `background_texture` as `previous`.
        } else if image.plain_passthrough && size != scene.size {
            let first = engine.pool.take(size.0, size.1, frame.layer_format)?;
            match background.as_ref().filter(|_| !*scene_dirty) {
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
                        let to_scene = last && target.is_none() && !needs_chain && layer.shown;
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
                                ping[next] = Some(engine.pool.take(size.0, size.1, frame.layer_format)?);
                            }
                            ping[next].as_ref().expect("just ensured").bind();
                            engine.gl.set_blend(Blend::None);
                        }
                        let previous = current
                            .and_then(|c| ping[c].as_ref())
                            .map(|t| &t.texture)
                            .or_else(|| image.plain_passthrough.then_some(background_texture).flatten());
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
        // is hidden and drawn for its picture alone.
        if !landed
            && layer.shown
            && let Some(result) = current.and_then(|c| ping[c].as_ref())
        {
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
                            Some(&result.texture),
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
                        &state,
                        Some(&result.texture),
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
                    engine.composite(&result.texture, &mvp, 1.0);
                    if fullscreen {
                        engine.fullscreen.draw();
                    } else {
                        image.unit_quad(&engine.fullscreen).draw();
                    }
                }
            }
            wrote_scene = true;
        }
        Ok(())
    })();
    if let Err(error) = &ok {
        log::warn!("layer {}: {error}", layer.name);
    }
    // A layer others read keeps its finished picture until its last reader finishes.
    if let Some(last_reader) = keep_picture
        && ok.is_ok()
        && let Some(idx) = current
        && let Some(picture) = ping[idx].take()
    {
        pictures.push((layer.id, picture, image.size, last_reader));
    }
    for target in ping.into_iter().flatten().chain(named_scratch.drain(..).flatten()) {
        engine.pool.give(target);
    }
    wrote_scene
}

/// Makes sure the layer's named buffer `slot` exists.
fn ensure_named(
    engine: &mut Engine,
    named: &mut [Option<Target>],
    image: &ImageLayer,
    slot: usize,
    size: (u32, u32),
    max_buf_side: u32,
    format: TextureFormat,
) -> Result<(), crate::gpu::GpuError> {
    if named[slot].is_none() {
        let scale = image.buffers[slot].scale.max(1.0);
        let raw_w = ((size.0 as f32 / scale).ceil() as u32).max(1);
        let raw_h = ((size.1 as f32 / scale).ceil() as u32).max(1);
        let (w, h) = (bucket_side(raw_w, max_buf_side), bucket_side(raw_h, max_buf_side));
        named[slot] = Some(engine.pool.take(w, h, format)?);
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
                Some((_, picture, size, _)) => (picture.texture.raw(), [size[0], size[1], size[0], size[1]]),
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
}
