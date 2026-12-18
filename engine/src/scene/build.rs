//! A scene document becomes layers.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use wepaper_json::Value;

use crate::doc::{
    Blending, Dyn, EffectDoc, EffectFbo, EffectUse, ImageObject, MaterialDoc, MaterialPass, ModelDoc, Object,
    ObjectKind, Project, Scene, TextObject,
};
use crate::glsl::Combos;
use crate::gpu::{Blend, Mesh, TextureFormat};
use crate::math::Mat4;
use crate::read::Files;
use crate::read::puppet::layers_from_scene;
use crate::{Engine, Fill, LoadError, Viewport};

use super::bindings::{Bindings, SceneField, Slot, holds};
use super::particles::ParticleLayer;
use super::puppet::PuppetState;
use super::shade::{Feed, PassInput, Shade, TextureChoice, TextureRef, value_floats};
use super::{BufferSpec, Effect, ImageLayer, ImageMode, Layer, LayerKind, SceneInstance, SoundLayer, Step};

impl SceneInstance {
    /// Builds a playing copy of the scene in `files` for an output of `viewport`.
    ///
    /// `values` are the user's property values; properties not in it keep the
    /// wallpaper's own. A layer that cannot be built is skipped and noted.
    pub(crate) fn build(
        engine: &mut Engine,
        files: Rc<Files>,
        project: Project,
        viewport: Viewport,
        values: &[(String, Value)],
    ) -> Result<Self, LoadError> {
        let text = files.read_text(&project.file).map_err(|e| LoadError(format!("{}: {e}", project.file)))?;
        let document = wepaper_json::parse(&text).map_err(|e| LoadError(format!("{}: {e}", project.file)))?;
        let scene = Scene::parse(&document);

        let mut bindings = Bindings::default();
        // What is built from a property's value (a particle system's size) needs the
        // values before the layers exist; what follows a property is set after.
        for property in project.properties.iter().filter(|property| !property.default.is_null()) {
            bindings.properties.insert(property.name.clone(), property.default.clone());
        }
        for (name, value) in values.iter().filter(|(_, value)| !value.is_null()) {
            bindings.properties.insert(name.clone(), value.clone());
        }
        let mut skipped = Vec::new();
        let index_of: HashMap<i64, usize> =
            scene.objects.iter().enumerate().map(|(index, object)| (object.id, index)).collect();
        // Pre-scan which layer ids are referenced by `_rt_imageLayerComposite_<id>` and which
        // objects are initially visible so hidden non-read layers defer texture decode/upload.
        let mut referenced_ids: HashSet<i64> = HashSet::new();
        for object in &scene.objects {
            let effects = match &object.kind {
                ObjectKind::Image(image) => image.effects.as_slice(),
                ObjectKind::Text(text) => text.effects.as_slice(),
                _ => &[],
            };
            for effect in effects {
                for pass in &effect.passes {
                    for tex in pass.textures.iter().flatten() {
                        if let Some(rest) = tex.strip_prefix("_rt_imageLayerComposite_")
                            && let Some(id) = rest.split('_').next().and_then(|s| s.parse::<i64>().ok())
                        {
                            referenced_ids.insert(id);
                        }
                    }
                }
            }
        }
        let mut initially_shown = vec![false; scene.objects.len()];
        for (index, object) in scene.objects.iter().enumerate() {
            let self_visible = match &object.visible.user {
                Some(link) => bindings
                    .properties
                    .get(&link.name)
                    .map_or(object.visible.value, |v| holds(v, link.condition.as_deref())),
                None => object.visible.value,
            };
            let parent_shown = object
                .parent
                .and_then(|id| index_of.get(&id).copied())
                .filter(|&p| p < index)
                .is_none_or(|p| initially_shown[p]);
            initially_shown[index] = self_visible && parent_shown;
        }
        // A 3D scene has no size of its own: its flat layers measure against a screen.
        let mut scene_size = match scene.general.orthogonal {
            Some(size) => Some(size).filter(|s| s[0] > 0.0 && s[1] > 0.0),
            None => Some([1920.0, 1080.0]),
        };
        // Lit passes are compiled for the lights there are, so they are counted first.
        bindings.lights =
            scene.objects.iter().filter(|object| matches!(object.kind, ObjectKind::Light(_))).count();
        let mut lights = super::lights::Lights::default();
        let mut camera_layer: Option<super::camera::CameraLayer> = None;

        let general = &scene.general;
        bindings.link(&general.zoom, Slot::Scene(SceneField::Zoom));
        bindings.link(&general.clear_color, Slot::Scene(SceneField::Clear));
        bindings.link(&general.bloom, Slot::Scene(SceneField::Bloom));
        bindings.link(&general.parallax, Slot::Scene(SceneField::Parallax));
        bindings.link(&general.parallax_amount, Slot::Scene(SceneField::ParallaxAmount));
        bindings.link(&general.parallax_delay, Slot::Scene(SceneField::ParallaxDelay));
        bindings.link(&general.parallax_mouse_influence, Slot::Scene(SceneField::ParallaxMouse));
        bindings.link(&general.shake, Slot::Scene(SceneField::Shake));
        bindings.link(&general.shake_amplitude, Slot::Scene(SceneField::ShakeAmplitude));
        bindings.link(&general.shake_roughness, Slot::Scene(SceneField::ShakeRoughness));
        bindings.link(&general.shake_speed, Slot::Scene(SceneField::ShakeSpeed));
        bindings.link(&general.ambient, Slot::Scene(SceneField::Ambient));
        bindings.link(&general.skylight, Slot::Scene(SceneField::Skylight));
        let hdr = scene.general.hdr && engine.allow_hdr;
        bindings.hdr = hdr;
        // The bloom is built when the scene can ever bloom and bloom is enabled for this engine.
        // A scene in a high dynamic range has its own.
        let blooms = engine.allow_bloom && (scene.general.bloom.value || scene.general.bloom.user.is_some());
        let bloom = (blooms && !hdr)
            .then(|| build_bloom(engine, &files, &mut bindings, &scene))
            .and_then(|bloom| bloom.inspect_err(|why| log::warn!("bloom: {why}")).ok());
        let hdr_bloom = (blooms && hdr)
            .then(|| super::hdr::HdrBloom::build(engine, &files, &mut bindings, &scene.general.bloom_hdr))
            .and_then(|bloom| bloom.inspect_err(|why| log::warn!("hdr bloom: {why}")).ok())
            .map(|mut bloom| {
                bloom.enabled = scene.general.bloom.value;
                bloom
            });
        let mut layers = Vec::with_capacity(scene.objects.len());
        for (index, object) in scene.objects.iter().enumerate() {
            bindings.owner = (index, None);
            let is_provider = referenced_ids.contains(&object.id);
            let lazy = !initially_shown[index] && !is_provider;
            let kind = match &object.kind {
                ObjectKind::Image(image) => {
                    match build_image(
                        engine,
                        &files,
                        &mut bindings,
                        index,
                        image,
                        scene_size.unwrap_or([1920.0, 1080.0]),
                        is_provider,
                        lazy,
                    ) {
                        Ok(layer) => {
                            // A scene without a size of its own takes its first picture's.
                            scene_size.get_or_insert(layer.size);
                            LayerKind::Image(Box::new(layer))
                        }
                        Err(why) => {
                            log::warn!("layer {} ({}) is skipped: {why}", object.name, object.id);
                            skipped.push(format!("layer {}: {why}", object.name));
                            LayerKind::Group
                        }
                    }
                }
                ObjectKind::Text(text) => match build_text(engine, &files, &mut bindings, text, lazy) {
                    Ok(layer) => LayerKind::Image(Box::new(layer)),
                    Err(why) => {
                        log::warn!("text layer {} ({}) is skipped: {why}", object.name, object.id);
                        skipped.push(format!("layer {}: {why}", object.name));
                        LayerKind::Group
                    }
                },
                ObjectKind::Sound(sound) => {
                    let on_disk: Vec<_> = sound
                        .files
                        .iter()
                        .filter_map(|file| {
                            engine
                                .share
                                .on_disk(&files, file)
                                .inspect_err(|why| log::warn!("sound {file}: {why}"))
                                .ok()
                        })
                        .collect();
                    LayerKind::Sound(SoundLayer::new(
                        on_disk,
                        &sound.mode,
                        (sound.min_time, sound.max_time),
                        sound.volume.value,
                        sound.start_silent,
                        object.id as u64,
                    ))
                }
                ObjectKind::Particle(particles) => {
                    // The object's id as the seed: the same wallpaper plays the same.
                    match ParticleLayer::build(
                        engine,
                        &files,
                        &mut bindings,
                        particles,
                        index,
                        object.id as u64,
                        lazy,
                    ) {
                        Ok(layer) => LayerKind::Particles(Box::new(layer)),
                        Err(why) => {
                            log::warn!("particles {} ({}) are skipped: {why}", object.name, object.id);
                            skipped.push(format!("layer {}: {why}", object.name));
                            LayerKind::Group
                        }
                    }
                }
                ObjectKind::Model(model) => {
                    match super::model::ModelLayer::build(
                        engine,
                        &files,
                        &mut bindings,
                        model,
                        index,
                        &mut skipped,
                        lazy,
                    ) {
                        Ok(layer) => LayerKind::Model(Box::new(layer)),
                        Err(why) => {
                            log::warn!("model {} ({}) is skipped: {why}", object.name, object.id);
                            skipped.push(format!("layer {}: {why}", object.name));
                            LayerKind::Group
                        }
                    }
                }
                // A light draws nothing itself: it is a place the lit passes read.
                ObjectKind::Light(light) => {
                    lights.add(&mut bindings, index, light);
                    LayerKind::Group
                }
                // The camera of a 3D scene: the one called `default`, else the first.
                ObjectKind::Camera(camera) => {
                    if camera_layer.is_none() || camera.name == "default" {
                        camera_layer.get_or_insert(super::camera::CameraLayer {
                            index,
                            fov: camera.fov,
                            zoom: camera.zoom,
                        });
                    }
                    LayerKind::Group
                }
                ObjectKind::Unsupported(what) => {
                    skipped.push(format!("layer {}: {what} objects are not drawn", object.name));
                    LayerKind::Group
                }
                _ => LayerKind::Group,
            };
            bind_object(&mut bindings, index, object);
            let parent = object.parent.and_then(|id| index_of.get(&id).copied());
            // An attachment names a point of the parent's model, which is built by now.
            let attachment = object.attachment.as_deref().and_then(|name| {
                match &layers.get(parent?).map(|layer: &Layer| &layer.kind) {
                    Some(LayerKind::Model(model)) => model.attachment(name),
                    _ => None,
                }
            });
            layers.push(Layer {
                id: object.id,
                name: object.name.clone(),
                parent,
                attachment,
                visible: object.visible.value,
                origin: object.origin.value,
                scale: object.scale.value,
                angles: object.angles.value,
                parallax_depth: object.parallax_depth.value,
                world: Mat4::IDENTITY,
                shown: true,
                read: false,
                provides: false,
                reflects: false,
                kind,
            });
        }

        let mut layers_by_name = HashMap::with_capacity(layers.len());
        let mut layers_by_id = HashMap::with_capacity(layers.len());
        for (index, layer) in layers.iter().enumerate() {
            layers_by_name.entry(layer.name.clone()).or_insert(index);
            layers_by_id.entry(layer.id).or_insert(index);
        }

        bindings.settle_followers();
        let mut instance = Self {
            order: (0..layers.len()).collect(),
            layers,
            layers_by_name,
            layers_by_id,
            bindings,
            #[cfg(feature = "script")]
            scripts: None,
            scene_size: scene_size.unwrap_or([1920.0, 1080.0]),
            clear: scene.general.clear_color.value,
            zoom: scene.general.zoom.value.max(0.01),
            viewport,
            fill: Fill::Cover,
            frame: crate::Frame::default(),
            view_projection: Mat4::IDENTITY,
            skipped,
            project,
            files,
            bloom,
            hdr,
            hdr_bloom,
            reads: Vec::new(),
            any_reflects: false,
            videos: Vec::new(),
            parallax: super::Parallax {
                enabled: scene.general.parallax.value,
                amount: scene.general.parallax_amount.value,
                delay: scene.general.parallax_delay.value.max(0.0),
                mouse_influence: scene.general.parallax_mouse_influence.value,
            },
            eased_pointer: [0.5, 0.5],
            last_pointer: [0.5, 0.5],
            shake: super::Shake {
                enabled: scene.general.shake.value,
                amplitude: scene.general.shake_amplitude.value,
                roughness: scene.general.shake_roughness.value,
                speed: scene.general.shake_speed.value,
            },
            last_time: 0.0,
            last_evict_check: 0.0,
            wants_audio: false,
            paused: false,
            sound: (false, 0.0),
            perspective: scene.general.orthogonal.is_none().then_some(super::camera::Perspective {
                eye: scene.eye,
                center: scene.center,
                up: scene.up,
                fov: scene.general.fov.value,
                near: scene.general.near,
                far: scene.general.far,
            }),
            camera_layer: None,
            attached: false,
            view: None,
            lights,
            ambient: scene.general.ambient.value,
            skylight: scene.general.skylight.value,
            transforms_dirty: true,
            effect_scale: engine.effect_scale,
            scratch_passed: Vec::new(),
            scratch_changes: Vec::new(),
            scratch_pictures: Vec::new(),
            scratch_named: Vec::new(),
            cache: Default::default(),
        };
        instance.camera_layer = camera_layer.filter(|_| instance.perspective.is_some());
        instance.attached = instance.layers.iter().any(|layer| layer.attachment.is_some());
        instance.hold_videos(engine);
        let (sound, volume) = (engine.share.videos.options.audio, engine.share.videos.options.volume);
        instance.set_sound(sound, volume);
        // Every property takes effect once: the wallpaper's own value, or the user's.
        let defaults: Vec<(String, Value)> =
            instance.project.properties.iter().map(|p| (p.name.clone(), p.default.clone())).collect();
        for (name, value) in defaults.iter().chain(values) {
            if !value.is_null() {
                instance.set_property(name, value);
            }
        }
        #[cfg(feature = "script")]
        {
            let files = Rc::clone(&instance.files);
            instance.attach_scripts(&files);
        }
        instance.update_transforms();
        Ok(instance)
    }
}

impl SceneInstance {
    /// Takes a place on every video the layers show, each video once.
    fn hold_videos(&mut self, engine: &Engine) {
        let mut streams: Vec<crate::video::SharedVideo> = Vec::new();
        let mut wants_audio = false;
        let mut provides = std::collections::HashSet::new();
        let mut reads: Vec<(usize, i64)> = Vec::new();
        let mut reader = 0;
        let mut note = |shade: &Shade, reader: usize| {
            wants_audio |= shade.wants_audio;
            for (_, _, source) in &shade.samplers {
                if let TextureRef::Layer(id) = source {
                    provides.insert(*id);
                    if !reads.contains(&(reader, *id)) {
                        reads.push((reader, *id));
                    }
                }
            }
            for (_, _, source) in &shade.samplers {
                if let TextureRef::Video(video) = source
                    && !streams.iter().any(|known| std::rc::Rc::ptr_eq(known, video))
                {
                    streams.push(video.clone());
                }
            }
        };
        for layer in &self.layers {
            match &layer.kind {
                LayerKind::Image(image) => {
                    note(&image.base, reader);
                    for step in image.effects.iter().flat_map(|e| &e.steps) {
                        if let Step::Draw { shade, .. } = step {
                            note(shade, reader);
                        }
                    }
                }
                LayerKind::Particles(particles) => {
                    particles.parts.iter().for_each(|part| note(&part.shade, reader));
                }
                LayerKind::Model(model) => model.passes().for_each(|shade| note(shade, reader)),
                _ => {}
            }
            reader += 1;
        }
        self.videos = streams.into_iter().map(crate::video::VideoHold::new).collect();
        self.wants_audio = wants_audio;
        self.reads = reads
            .into_iter()
            .filter_map(|(reader, id)| Some((reader, self.layers_by_id.get(&id).copied()?)))
            .collect();
        let mut any_reflects = false;
        for layer in &mut self.layers {
            layer.provides = provides.contains(&layer.id);
            if layer.provides
                && let LayerKind::Image(image) = &mut layer.kind
                && image.mode != ImageMode::Fullscreen
                && image.extent != [1.0, 1.0]
                && (image.quad_unit.is_none() || image.base_quad.is_none())
                && let Ok((_, quad_unit, base_quad)) =
                    quads(engine, image.mode, image.size, image.center, image.extent, true, true)
            {
                if image.quad_unit.is_none() {
                    image.quad_unit = quad_unit;
                }
                if image.base_quad.is_none() {
                    image.base_quad = base_quad;
                }
            }
            layer.reflects = match &layer.kind {
                LayerKind::Model(model) => model.passes().any(|shade| shade.wants_reflection),
                LayerKind::Image(image) => image.base.wants_reflection,
                _ => false,
            };
            any_reflects |= layer.reflects;
        }
        self.any_reflects = any_reflects;
    }
}

/// The scene's bloom passes, from the stock shaders.
fn build_bloom(
    engine: &mut Engine,
    files: &Rc<Files>,
    bindings: &mut Bindings,
    scene: &Scene,
) -> Result<super::Bloom, String> {
    let general = &scene.general;
    let number = |value: &Dyn<f32>| Dyn {
        value: Value::from(value.value),
        user: value.user.clone(),
        script: None,
        animation: None,
    };
    let constants = [
        ("bloomstrength".to_owned(), number(&general.bloom_strength)),
        ("bloomthreshold".to_owned(), number(&general.bloom_threshold)),
    ];
    let mut pass = |shader: &str, textures: &[TextureChoice], constants: &[(String, Dyn<Value>)]| {
        Shade::compile(
            &mut engine.share,
            files,
            &PassInput {
                shader,
                textures,
                combos: &Combos::new(),
                constants,
                buffers: &["_bloom".to_owned()],
                slots: &[],
                lazy: false,
            },
            bindings,
        )
    };
    Ok(super::Bloom {
        bright: pass("downsample_quarter_bloom", &[TextureChoice::Previous], &constants)?,
        across: pass("downsample_eighth_blur_v", &[TextureChoice::Previous], &[])?,
        down: pass("blur_h_bloom", &[TextureChoice::Previous], &[])?,
        combine: pass("combine", &[TextureChoice::Previous, TextureChoice::Buffer(0)], &[])?,
        enabled: general.bloom.value,
    })
}

/// Registers what drives an object's own fields.
fn bind_object(bindings: &mut Bindings, index: usize, object: &Object) {
    bindings.link(&object.visible, Slot::LayerVisible(index));
    bindings.link(&object.origin, Slot::LayerOrigin(index));
    bindings.link(&object.scale, Slot::LayerScale(index));
    bindings.link(&object.angles, Slot::LayerAngles(index));
    if let ObjectKind::Image(image) = &object.kind {
        bindings.link(&image.alpha, Slot::LayerAlpha(index));
        bindings.link(&image.color, Slot::LayerColor(index));
        for (effect_index, effect) in image.effects.iter().enumerate() {
            bindings.link(&effect.visible, Slot::EffectVisible(index, effect_index));
        }
    }
    if let ObjectKind::Sound(sound) = &object.kind {
        bindings.link(&sound.volume, Slot::LayerVolume(index));
    }
    if let ObjectKind::Text(text) = &object.kind {
        bindings.link(&text.text, Slot::LayerText(index));
        bindings.link(&text.alpha, Slot::LayerAlpha(index));
        bindings.link(&text.color, Slot::LayerColor(index));
        for (effect_index, effect) in text.effects.iter().enumerate() {
            bindings.link(&effect.visible, Slot::EffectVisible(index, effect_index));
        }
    }
}

/// How a pass of `blending` is drawn over what is there.
pub(super) fn blend(blending: Blending) -> Blend {
    match blending {
        Blending::Translucent => Blend::Alpha,
        Blending::Additive => Blend::Additive,
        Blending::Premultiplied => Blend::Premultiplied,
        Blending::Normal | Blending::Opaque => Blend::None,
    }
}

pub(super) fn read_doc(files: &Files, path: &str) -> Result<Value, String> {
    let text = files.read_text(path).map_err(|e| e.to_string())?;
    wepaper_json::parse(&text).map_err(|e| format!("{path}: {e}"))
}

pub(super) fn choices(textures: &[Option<String>]) -> Vec<TextureChoice> {
    textures.iter().map(|t| t.clone().map_or(TextureChoice::Default, TextureChoice::Named)).collect()
}

/// A pass's textures with the user's own pictures in the slots that take one: a
/// property the user gave a file for wins over what the material names.
fn user_choices(pass: &MaterialPass, bindings: &Bindings) -> Vec<TextureChoice> {
    let mut textures = choices(&pass.textures);
    for (slot, property) in pass.user_textures.iter().enumerate() {
        let file = property
            .as_ref()
            .and_then(|name| bindings.properties.get(name))
            .and_then(Value::as_str)
            .filter(|file| std::path::Path::new(file).is_file());
        if let Some(file) = file {
            if textures.len() <= slot {
                textures.resize(slot + 1, TextureChoice::Default);
            }
            textures[slot] = TextureChoice::Named(file.to_owned());
        }
    }
    textures
}

/// A material's constants. A constant may follow a user property (`{"user": ..., "value": ...}`)
/// as a layer's own values do.
pub(super) fn constants(pass: &MaterialPass) -> Vec<(String, Dyn<Value>)> {
    pass.constants.iter().map(|(name, value)| (name.clone(), Dyn::read(value, Value::Null))).collect()
}

#[allow(clippy::too_many_arguments)]
fn build_image(
    engine: &mut Engine,
    files: &Rc<Files>,
    bindings: &mut Bindings,
    index: usize,
    image: &ImageObject,
    scene_size: [f32; 2],
    is_provider: bool,
    lazy: bool,
) -> Result<ImageLayer, String> {
    let model = ModelDoc::parse(&read_doc(files, &image.image)?);
    let material = MaterialDoc::parse(&read_doc(files, &model.material)?);
    let pass = material.passes.first().ok_or("the material has no passes")?;
    let mode = match (model.passthrough, model.fullscreen) {
        (true, true) => ImageMode::Fullscreen,
        (true, false) => ImageMode::Compose,
        _ => ImageMode::Normal,
    };

    let base = Shade::compile(
        &mut engine.share,
        files,
        &PassInput {
            shader: &pass.shader,
            textures: &user_choices(pass, bindings),
            combos: &pass.combos,
            constants: &constants(pass),
            buffers: &[],
            slots: &[],
            lazy,
        },
        bindings,
    )?;

    // The picture: its size and how much of its texture it fills.
    let picture =
        base.samplers.iter().find(|(_, unit, _)| *unit == 0).and_then(|(_, _, source)| match source {
            TextureRef::Shared(texture) => Some(texture.clone()),
            _ => None,
        });
    let (picture_size, extent) = match &picture {
        Some(texture) if texture.sprites.is_some() => {
            let frame = texture.sprites.as_ref().and_then(|s| s.frames.first().copied());
            (
                frame.map(|f| [f.width.abs().max(f.skew.1.abs()), f.height.abs().max(f.skew.0.abs())]),
                [1.0, 1.0],
            )
        }
        Some(texture) => {
            let r = texture.resolution;
            (Some([r[2], r[3]]), [(r[2] / r[0]).min(1.0), (r[3] / r[1]).min(1.0)])
        }
        None => (None, [1.0, 1.0]),
    };
    let size = if mode == ImageMode::Fullscreen {
        scene_size
    } else {
        image.size.or(model.size).or(picture_size).unwrap_or(scene_size)
    };

    // The origin sits on the picture where the alignment says: the centre, an edge, a corner.
    let center = [
        -f32::from(image.alignment.horizontal) * size[0] / 2.0,
        -f32::from(image.alignment.vertical) * size[1] / 2.0,
    ];
    let (effects, buffers) = build_effects(engine, files, bindings, &image.effects, lazy);
    let blend_pass = blend_pass(engine, files, bindings, image.blend_mode);
    let needs_chain_quads =
        mode == ImageMode::Compose || !effects.is_empty() || blend_pass.is_some() || is_provider;
    let (quad, quad_unit, base_quad) =
        quads(engine, mode, size, center, extent, needs_chain_quads, needs_chain_quads)?;
    // A puppet: the picture goes on a mesh that bones bend.
    let use_warp = !effects.is_empty() || blend_pass.is_some() || is_provider;
    let puppet = model.puppet.as_deref().and_then(|path| {
        let made = engine.share.puppet(files, path, extent).and_then(|shared| {
            let layers = layers_from_scene(&image.animation_layers);
            PuppetState::new(engine, files, bindings, shared, layers, pass, index, use_warp, lazy)
        });
        match made {
            Ok(mut puppet) => {
                // The mesh is measured from the picture's centre; the layer's origin may sit elsewhere.
                puppet.offset = center;
                Some(puppet)
            }
            Err(why) => {
                log::warn!("the layer is drawn flat: {why}");
                None
            }
        }
    });
    let plain_passthrough = mode == ImageMode::Fullscreen
        && pass.shader == "passthrough"
        && pass.combos.get("UNPREMULTIPLY").copied().unwrap_or(0) == 0
        && pass.combos.get("BLENDMODE").copied().unwrap_or(0) == 0
        && base.samplers.len() == 1
        && matches!(base.samplers[0].2, TextureRef::Background)
        && !base.feeds.iter().any(|(_, feed)| {
            matches!(
                feed,
                Feed::Color
                    | Feed::Color4
                    | Feed::Alpha
                    | Feed::Brightness
                    | Feed::Time
                    | Feed::Daytime
                    | Feed::PointerPosition
                    | Feed::ParallaxPosition
                    | Feed::Audio { .. }
            )
        });

    let mut layer = ImageLayer {
        mode,
        size,
        center,
        extent,
        alpha: image.alpha.value,
        color: image.color.value,
        brightness: image.brightness.value,
        blend: blend(pass.blending),
        base,
        effects,
        buffers,
        quad,
        quad_unit,
        base_quad,
        text: None,
        blend_pass,
        puppet,
        plain_passthrough,
        last_use: Vec::new(),
        visible_steps_count: 0,
        effects_want_background: false,
        effects_dirty: true,
    };
    layer.refresh_effect_cache();
    Ok(layer)
}

/// The pass that composites a layer with blend mode `mode`; `None` for plain blending.
fn blend_pass(engine: &mut Engine, files: &Rc<Files>, bindings: &mut Bindings, mode: i32) -> Option<Shade> {
    if mode == 0 {
        return None;
    }
    let combos: Combos = [("BLENDMODE".to_owned(), mode), ("TRANSFORM".to_owned(), 1)].into();
    let textures = [TextureChoice::Previous, TextureChoice::Named("_rt_FullFrameBuffer".to_owned())];
    Shade::compile(
        &mut engine.share,
        files,
        &PassInput {
            shader: "passthroughblend",
            textures: &textures,
            combos: &combos,
            constants: &[],
            buffers: &[],
            slots: &[],
            lazy: false,
        },
        bindings,
    )
    .inspect_err(|why| log::warn!("blend mode {mode}: {why}"))
    .ok()
}

pub(super) type LayerQuads = (Option<Mesh>, Option<Mesh>, Option<Mesh>);

/// The quads a layer is drawn with: in layer space over the picture, in layer
/// space over a whole buffer (omitted when equal to `quad` or unused), and in clip
/// space over the picture (omitted when `engine.fullscreen` matches or unused).
pub(super) fn quads(
    engine: &Engine,
    mode: ImageMode,
    size: [f32; 2],
    center: [f32; 2],
    extent: [f32; 2],
    needs_unit: bool,
    needs_base: bool,
) -> Result<LayerQuads, String> {
    if mode == ImageMode::Fullscreen {
        return Ok((None, None, None));
    }
    // Where the picture's centre is from the layer's origin.
    let (w, h) = (size[0], size[1]);
    let [ax, ay] = center;
    let (x0, x1, y0, y1) = (ax - w / 2.0, ax + w / 2.0, ay - h / 2.0, ay + h / 2.0);
    let [u, v] = extent;
    let mesh = |corners: &[[f32; 5]; 4]| Mesh::quad(&engine.gl, corners).map_err(|e| e.to_string());
    let unit = extent == [1.0, 1.0];
    let quad =
        mesh(&[[x0, y0, 0.0, 0.0, v], [x1, y0, 0.0, u, v], [x0, y1, 0.0, 0.0, 0.0], [x1, y1, 0.0, u, 0.0]])?;
    let quad_unit = if needs_unit && !unit {
        Some(mesh(&[
            [x0, y0, 0.0, 0.0, 1.0],
            [x1, y0, 0.0, 1.0, 1.0],
            [x0, y1, 0.0, 0.0, 0.0],
            [x1, y1, 0.0, 1.0, 0.0],
        ])?)
    } else {
        None
    };
    let base_quad = if needs_base && !unit {
        Some(mesh(&[
            [-1.0, -1.0, 0.0, 0.0, 0.0],
            [1.0, -1.0, 0.0, u, 0.0],
            [-1.0, 1.0, 0.0, 0.0, v],
            [1.0, 1.0, 0.0, u, v],
        ])?)
    } else {
        None
    };
    Ok((Some(quad), quad_unit, base_quad))
}

/// A layer's effects and the buffers they declare. An effect that cannot be built
/// is kept switched off, so the chain still joins up and the layer shows without it.
fn build_effects(
    engine: &mut Engine,
    files: &Rc<Files>,
    bindings: &mut Bindings,
    uses: &[EffectUse],
    lazy: bool,
) -> (Vec<Effect>, Vec<BufferSpec>) {
    let mut buffers: Vec<BufferSpec> = Vec::new();
    let mut effects = Vec::new();
    for (effect_index, effect_use) in uses.iter().enumerate() {
        // What scripts and animations the effect's values carry belongs to it.
        bindings.owner.1 = Some(effect_index);
        // Scenes rarely name their effects: the effect's folder does.
        let name = if effect_use.name.is_empty() {
            effect_use.file.rsplit('/').nth(1).unwrap_or(&effect_use.file).to_owned()
        } else {
            effect_use.name.clone()
        };
        match build_effect(engine, files, bindings, effect_use, &mut buffers, lazy) {
            Ok(steps) => effects.push(Effect { name, visible: effect_use.visible.value, steps }),
            Err(why) => {
                log::warn!("effect {} is skipped: {why}", effect_use.file);
                effects.push(Effect { name, visible: false, steps: Vec::new() });
            }
        }
    }
    bindings.owner.1 = None;
    (effects, buffers)
}

/// A text layer: an image layer whose picture is rasterised text.
fn build_text(
    engine: &mut Engine,
    files: &Rc<Files>,
    bindings: &mut Bindings,
    text: &TextObject,
    lazy: bool,
) -> Result<ImageLayer, String> {
    use super::text::{TextState, TextStyleSpec, TextSurface};
    let (font, font_name) = [text.font.as_str(), "fonts/NotoSans-Regular.ttf", "systemfont_sans"]
        .into_iter()
        .find_map(|name| engine.share.font(files, name).map(|f| (f, name.to_owned())))
        .ok_or_else(|| format!("font {} is not there and neither is a fallback", text.font))?;
    let side = |name: &str, low: &str, high: &str| {
        if name == low {
            -1
        } else if name == high {
            1
        } else {
            0
        }
    };
    let style = TextStyleSpec {
        point_size: text.point_size.value,
        horizontal: side(&text.horizontal_align, "left", "right"),
        vertical: side(&text.vertical_align, "bottom", "top"),
        // Padding is room for effects; Wallpaper Engine gives a layer without them none.
        padding: if text.effects.is_empty() { 0.0 } else { text.padding },
        max_width: if text.limit_width { text.max_width.value } else { 0.0 },
    };
    // The box is as large as the text. The scene's own number for it is the same
    // to a pixel or two for the text it was saved with, and stale for any other.
    let size = TextState::fit(&font, &text.text.value, &style);
    let surface = std::rc::Rc::new(TextSurface::default());
    let base = Shade::compile(
        &mut engine.share,
        files,
        &PassInput {
            shader: "font",
            textures: &[TextureChoice::Text(surface.clone())],
            combos: &Combos::new(),
            constants: &[],
            buffers: &[],
            slots: &[],
            lazy,
        },
        bindings,
    )?;
    let static_text = !text.text.is_driven();
    let state = TextState::new(text.text.value.clone(), font, font_name, static_text, style, size, surface);
    let center = state.offset();
    let (quad, quad_unit, base_quad) =
        quads(engine, ImageMode::Normal, size, center, [1.0, 1.0], false, false)?;
    let (effects, buffers) = build_effects(engine, files, bindings, &text.effects, lazy);
    let mut layer = ImageLayer {
        mode: ImageMode::Normal,
        size,
        center,
        extent: [1.0, 1.0],
        alpha: text.alpha.value,
        color: text.color.value,
        brightness: text.brightness.value,
        blend: Blend::Alpha,
        base,
        effects,
        buffers,
        quad,
        quad_unit,
        base_quad,
        text: Some(state),
        blend_pass: blend_pass(engine, files, bindings, text.blend_mode),
        puppet: None,
        plain_passthrough: false,
        last_use: Vec::new(),
        visible_steps_count: 0,
        effects_want_background: false,
        effects_dirty: true,
    };
    layer.refresh_effect_cache();
    Ok(layer)
}

/// Maps an effect FBO `"format"` name to a GPU texture format (`None` inherits `frame.layer_format`).
fn parse_fbo_format(name: &str) -> Option<TextureFormat> {
    match name.to_ascii_lowercase().as_str() {
        "r8" => Some(TextureFormat::R8),
        "rg88" | "rg8" => Some(TextureFormat::Rg8),
        "rgba8888" | "rgba8" => Some(TextureFormat::Rgba8),
        _ => None,
    }
}

/// Whether `blurprecise`'s static `"scale"` constant is at least `0.5` on every axis.
fn blurprecise_scale_ge_half(effect_use: &EffectUse) -> bool {
    for pass in effect_use.passes.iter().take(2) {
        if let Some((_, dyn_val)) = pass.constants.iter().find(|(name, _)| name == "scale") {
            if dyn_val.is_driven() {
                return false;
            }
            let vals = value_floats(&dyn_val.value, 2);
            if vals.iter().any(|&v| v < 0.5) {
                return false;
            }
        }
    }
    true
}

/// Effective FBO divisor for an effect's named intermediate target.
///
/// Low-frequency multi-tap effects (`shine`, `godrays`, `blurprecise`) use `state.authored` for
/// `g_Texture0Resolution` so downsampling their scratch blur/ray FBOs preserves UV radii while
/// sharply cutting fragment shading and FBO memory.
fn effect_fbo_scale(effect: &EffectDoc, effect_use: &EffectUse, fbo: &EffectFbo, software: bool) -> f32 {
    if fbo.width.is_some() || fbo.height.is_some() || fbo.fit.is_some() {
        return fbo.scale;
    }
    let has_material =
        |needle: &str| effect.passes.iter().any(|p| p.material.to_ascii_lowercase().contains(needle));
    if (has_material("shine_cast") || has_material("godrays_cast"))
        && matches!(fbo.name.as_str(), "_rt_HalfCompoBuffer1" | "_rt_HalfCompoBuffer2")
        && fbo.scale >= 2.0
    {
        return if software { fbo.scale.max(4.0) } else { fbo.scale.max(3.0) };
    }
    if has_material("blur_precise_gaussian")
        && fbo.name == "_rt_FullCompoBuffer1"
        && (software || blurprecise_scale_ge_half(effect_use))
    {
        return fbo.scale.max(2.0);
    }
    fbo.scale
}

/// Computed properties for a named effect FBO prior to constructing [`BufferSpec`].
struct FboProps {
    scale: f32,
    format: Option<TextureFormat>,
    size_override: Option<(u32, u32)>,
    fit: Option<u32>,
    repeat: bool,
}

fn fbo_props(effect: &EffectDoc, effect_use: &EffectUse, fbo: &EffectFbo, software: bool) -> FboProps {
    FboProps {
        scale: effect_fbo_scale(effect, effect_use, fbo, software),
        format: parse_fbo_format(&fbo.format),
        size_override: fbo.width.zip(fbo.height),
        fit: fbo.fit,
        repeat: fbo.uvs.eq_ignore_ascii_case("repeat"),
    }
}

/// Registers an effect-declared FBO, merging conservatively if another effect on the same
/// layer already declared the same buffer name.
fn declare_fbo(buffers: &mut Vec<BufferSpec>, name: &str, props: FboProps) -> usize {
    if let Some(slot) = buffers.iter().position(|b| b.name == name) {
        let existing = &mut buffers[slot];
        // Keep the higher-resolution (smaller divisor) requirement when two effects share a name.
        existing.scale = existing.scale.min(props.scale);
        if existing.format != props.format {
            existing.format = None;
        }
        if existing.size_override != props.size_override {
            existing.size_override = None;
        }
        if existing.fit != props.fit {
            existing.fit = None;
        }
        existing.repeat |= props.repeat;
        return slot;
    }
    buffers.push(BufferSpec {
        name: name.to_owned(),
        scale: props.scale,
        format: props.format,
        size_override: props.size_override,
        fit: props.fit,
        repeat: props.repeat,
    });
    buffers.len() - 1
}

/// The slot of the layer buffer called `name`, declared on first mention.
fn buffer_slot(buffers: &mut Vec<BufferSpec>, name: &str, scale: f32) -> usize {
    if let Some(slot) = buffers.iter().position(|b| b.name == name) {
        return slot;
    }
    buffers.push(BufferSpec {
        name: name.to_owned(),
        scale,
        format: None,
        size_override: None,
        fit: None,
        repeat: false,
    });
    buffers.len() - 1
}

fn build_effect(
    engine: &mut Engine,
    files: &Rc<Files>,
    bindings: &mut Bindings,
    effect_use: &crate::doc::EffectUse,
    buffers: &mut Vec<BufferSpec>,
    lazy: bool,
) -> Result<Vec<Step>, String> {
    let effect = EffectDoc::parse(&read_doc(files, &effect_use.file)?);
    let software = engine.gl.caps().software;
    for fbo in &effect.fbos {
        let props = fbo_props(&effect, effect_use, fbo, software);
        declare_fbo(buffers, &fbo.name, props);
    }
    let mut steps = Vec::new();
    // Overrides in the scene are per drawing pass, in order; commands do not count.
    let mut drawing = 0;
    for pass in &effect.passes {
        if pass.command.as_deref() == Some("copy") {
            let (Some(source), Some(target)) = (&pass.source, &pass.target) else { continue };
            steps.push(Step::Copy {
                source: buffer_slot(buffers, source, 1.0),
                target: buffer_slot(buffers, target, 1.0),
            });
            continue;
        }
        let material = MaterialDoc::parse(&read_doc(files, &pass.material)?);
        let base = material.passes.first().ok_or("an effect material has no passes")?;
        let overrides = effect_use.passes.get(drawing);
        drawing += 1;

        let mut textures = choices(&base.textures);
        let mut combos: Combos = base.combos.clone();
        let mut values = constants(base);
        if let Some(overrides) = overrides {
            for (slot, texture) in overrides.textures.iter().enumerate().take(crate::glsl::TEXTURE_SLOTS) {
                if let Some(name) = texture {
                    if textures.len() <= slot {
                        textures.resize(slot + 1, TextureChoice::Default);
                    }
                    textures[slot] = TextureChoice::Named(name.clone());
                }
            }
            combos.extend(overrides.combos.iter().map(|(k, v)| (k.clone(), *v)));
            for (name, value) in &overrides.constants {
                match values.iter_mut().find(|(n, _)| n == name) {
                    Some(slot) => slot.1 = value.clone(),
                    None => values.push((name.clone(), value.clone())),
                }
            }
        }
        // A bind names a texture slot; one beyond the slots there are is ignored (a
        // number from a document must never size anything).
        for bind in pass.binds.iter().filter(|bind| bind.slot < crate::glsl::TEXTURE_SLOTS) {
            if textures.len() <= bind.slot {
                textures.resize(bind.slot + 1, TextureChoice::Default);
            }
            textures[bind.slot] = match bind.name.as_str() {
                "previous" => TextureChoice::Previous,
                name if buffers.iter().any(|b| b.name == name) => {
                    TextureChoice::Buffer(buffer_slot(buffers, name, 1.0))
                }
                name => TextureChoice::Named(name.to_owned()),
            };
        }
        // An effect works on the layer's picture unless it says otherwise.
        if textures.is_empty() {
            textures.push(TextureChoice::Previous);
        } else if matches!(textures[0], TextureChoice::Default) {
            textures[0] = TextureChoice::Previous;
        }

        let names: Vec<String> = buffers.iter().map(|b| b.name.clone()).collect();
        let shade = Shade::compile_effect(
            &mut engine.share,
            files,
            &PassInput {
                shader: &base.shader,
                textures: &textures,
                combos: &combos,
                constants: &values,
                buffers: &names,
                slots: &[],
                lazy,
            },
            bindings,
            software,
        )?;
        let target = pass.target.as_ref().map(|name| buffer_slot(buffers, name, 1.0));
        steps.push(Step::Draw { shade, target });
    }
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{EffectPass, PassOverride};

    fn make_fbo(name: &str, scale: f32) -> EffectFbo {
        EffectFbo {
            name: name.to_owned(),
            scale,
            format: "rgba_backbuffer".to_owned(),
            width: None,
            height: None,
            fit: None,
            uvs: String::new(),
        }
    }

    #[test]
    fn parses_fbo_formats_and_downsampled_scales() {
        assert_eq!(parse_fbo_format("r8"), Some(TextureFormat::R8));
        assert_eq!(parse_fbo_format("rg88"), Some(TextureFormat::Rg8));
        assert_eq!(parse_fbo_format("rgba8888"), Some(TextureFormat::Rgba8));
        assert_eq!(parse_fbo_format("rgba_backbuffer"), None);
        assert_eq!(parse_fbo_format(""), None);

        let shine = EffectDoc {
            name: "shine".to_owned(),
            passes: vec![EffectPass {
                material: "materials/effects/shine_cast.json".to_owned(),
                ..EffectPass::default()
            }],
            fbos: vec![make_fbo("_rt_HalfCompoBuffer1", 2.0)],
        };
        let empty_use = EffectUse {
            id: 0,
            file: "effects/shine/effect.json".to_owned(),
            name: String::new(),
            visible: Dyn::constant(true),
            passes: Vec::new(),
        };
        assert_eq!(effect_fbo_scale(&shine, &empty_use, &shine.fbos[0], false), 3.0);
        assert_eq!(effect_fbo_scale(&shine, &empty_use, &shine.fbos[0], true), 4.0);

        let blur = EffectDoc {
            name: "blurprecise".to_owned(),
            passes: vec![EffectPass {
                material: "materials/effects/blur_precise_gaussian_x.json".to_owned(),
                ..EffectPass::default()
            }],
            fbos: vec![make_fbo("_rt_FullCompoBuffer1", 1.0)],
        };
        // Default scale (1.0 >= 0.5): half-res on both GPU and SW.
        assert_eq!(effect_fbo_scale(&blur, &empty_use, &blur.fbos[0], false), 2.0);
        assert_eq!(effect_fbo_scale(&blur, &empty_use, &blur.fbos[0], true), 2.0);

        // Small explicit scale (0.2 < 0.5): keep full-res on GPU, still half-res on SW.
        let small_use = EffectUse {
            passes: vec![PassOverride {
                constants: vec![("scale".to_owned(), Dyn::constant(Value::String("0.2 0.2".to_owned())))],
                ..PassOverride::default()
            }],
            ..empty_use.clone()
        };
        assert_eq!(effect_fbo_scale(&blur, &small_use, &blur.fbos[0], false), 1.0);
        assert_eq!(effect_fbo_scale(&blur, &small_use, &blur.fbos[0], true), 2.0);

        // Motionblur must never be downsampled.
        let motion = EffectDoc {
            name: "motionblur".to_owned(),
            passes: vec![EffectPass {
                material: "materials/effects/motionblur_combine.json".to_owned(),
                ..EffectPass::default()
            }],
            fbos: vec![make_fbo("_rt_FullCompoBuffer1", 1.0)],
        };
        assert_eq!(effect_fbo_scale(&motion, &empty_use, &motion.fbos[0], true), 1.0);
    }
}
