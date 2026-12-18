//! Scene wallpapers: a scene document becomes layers, layers become passes.
//!
//! A [`SceneInstance`] is one playing copy of a scene, for one output. It owns only
//! what is its own: transforms, the values properties drive, its scene target.
//! Textures and programs come from the engine's cache and are shared with every
//! other instance; effect buffers are borrowed from the engine's pool for the time
//! a layer is being drawn.

mod bindings;
mod build;
mod camera;
mod draw;
mod hdr;
mod lights;
mod model;
mod particles;
mod puppet;
#[cfg(feature = "script")]
mod scripts;
mod shade;
mod skeleton;
mod sound;
mod text;
mod tree;

use std::collections::HashMap;
use std::rc::Rc;

use wepaper_json::Value;

use crate::doc::Project;
use crate::gpu::{Blend, Mesh, Target, TextureFormat};
use crate::math::Mat4;
use crate::read::Files;
use crate::{Engine, Fill, Viewport};

pub(crate) use text::system_font;

use bindings::{Bindings, Change, PuppetField, SceneField, Slot};
use shade::{Shade, TextureRef};

/// How an image layer gets its picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ImageMode {
    /// From its own texture.
    Normal,
    /// From the scene behind it, within its own rectangle.
    Compose,
    /// From the whole scene behind it.
    Fullscreen,
}

/// One step of an effect.
pub(crate) enum Step {
    /// Draw a pass into the chain's next buffer, or into a named one.
    Draw { shade: Shade, target: Option<usize> },
    /// Copy one named buffer into another.
    Copy { source: usize, target: usize },
}

/// An effect on a layer.
pub(crate) struct Effect {
    pub(crate) name: String,
    pub(crate) visible: bool,
    pub(crate) steps: Vec<Step>,
}

impl Effect {
    /// The passes of the effect.
    fn passes(&self) -> impl Iterator<Item = &Shade> {
        self.steps.iter().filter_map(|step| match step {
            Step::Draw { shade, .. } => Some(shade),
            Step::Copy { .. } => None,
        })
    }

    /// The current value of the effect's constant `name`.
    #[cfg_attr(not(feature = "script"), allow(dead_code))]
    pub(crate) fn constant<'a>(&'a self, name: &str, values: &'a [Vec<f32>]) -> Option<&'a [f32]> {
        self.passes().find_map(|shade| {
            let (_, feed) = shade.constants.iter().find(|(constant, _)| constant == name)?;
            Some(shade.constant(*feed, values))
        })
    }

    /// Sets the effect's constant `name` in every pass that has it; whether any did.
    #[cfg_attr(not(feature = "script"), allow(dead_code))]
    pub(crate) fn set_constant(&mut self, name: &str, floats: &[f32], values: &mut [Vec<f32>]) -> bool {
        let mut found = false;
        for step in &mut self.steps {
            if let Step::Draw { shade, .. } = step {
                found |= shade.set_constant_floats(name, floats, values);
            }
        }
        found
    }
}

/// A buffer an effect declares, by name.
pub(crate) struct BufferSpec {
    pub(crate) name: String,
    /// How many times smaller than the layer it is.
    pub(crate) scale: f32,
    /// Explicit pixel format override (`None` uses the scene's `layer_format`).
    pub(crate) format: Option<TextureFormat>,
    /// Fixed pixel dimensions (`width, height`), overriding layer-relative scaling.
    pub(crate) size_override: Option<(u32, u32)>,
    /// Fits the longest side to this many pixels while preserving layer aspect ratio.
    pub(crate) fit: Option<u32>,
    /// Whether the buffer samples with `GL_REPEAT` instead of `GL_CLAMP_TO_EDGE`.
    pub(crate) repeat: bool,
}

/// An image layer.
pub(crate) struct ImageLayer {
    pub(crate) mode: ImageMode,
    /// The layer's size in scene units.
    pub(crate) size: [f32; 2],
    /// Where the picture's centre is from the layer's origin.
    pub(crate) center: [f32; 2],
    /// How much of its texture the layer's picture fills (`[1.0, 1.0]` when unpadded).
    pub(crate) extent: [f32; 2],
    pub(crate) alpha: f32,
    pub(crate) color: [f32; 3],
    pub(crate) brightness: f32,
    pub(crate) blend: Blend,
    pub(crate) base: Shade,
    pub(crate) effects: Vec<Effect>,
    pub(crate) buffers: Vec<BufferSpec>,
    /// Layer space, texture coordinates over the picture (`None` for fullscreen layers).
    pub(crate) quad: Option<Mesh>,
    /// Layer space, texture coordinates over a whole buffer (`None` when equal to `quad` or unused).
    pub(crate) quad_unit: Option<Mesh>,
    /// Clip space, texture coordinates over the picture (`None` when `engine.fullscreen` matches).
    pub(crate) base_quad: Option<Mesh>,
    /// The layer's text, when its picture is text.
    pub(crate) text: Option<text::TextState>,
    /// The pass that puts the layer's picture into the frame with a blend mode
    /// (multiply, screen, ...) instead of plain blending, when it has one.
    pub(crate) blend_pass: Option<Shade>,
    /// The mesh and bones the picture is drawn on, when the layer is a puppet.
    pub(crate) puppet: Option<puppet::PuppetState>,
    /// Fullscreen layer whose base pass is a plain passthrough copy of `_rt_FullFrameBuffer`.
    pub(crate) plain_passthrough: bool,
    /// Cached per-named-buffer last visible step index (`usize::MAX` if unused).
    pub(crate) last_use: Vec<usize>,
    /// Total steps across currently visible effects.
    pub(crate) visible_steps_count: usize,
    /// Whether any visible effect step samples `_rt_FullFrameBuffer`.
    pub(crate) effects_want_background: bool,
    /// Whether `last_use` / `visible_steps_count` / `effects_want_background` need recomputing.
    pub(crate) effects_dirty: bool,
}

impl ImageLayer {
    /// Layer-space quad over the picture (with texture extent UVs).
    pub(crate) fn picture_quad<'a>(&'a self, fullscreen: &'a Mesh) -> &'a Mesh {
        self.quad.as_ref().unwrap_or(fullscreen)
    }

    /// Layer-space quad over a full `[0..1]` buffer (reuses `quad` when `extent == [1, 1]`).
    pub(crate) fn unit_quad<'a>(&'a self, fullscreen: &'a Mesh) -> &'a Mesh {
        self.quad_unit.as_ref().or(self.quad.as_ref()).unwrap_or(fullscreen)
    }

    /// Clip-space quad over the picture (reuses `engine.fullscreen` when `extent == [1, 1]`).
    pub(crate) fn clip_base_quad<'a>(&'a self, fullscreen: &'a Mesh) -> &'a Mesh {
        self.base_quad.as_ref().unwrap_or(fullscreen)
    }

    /// Recomputes cached effect metadata when an effect's visibility changed.
    pub(crate) fn refresh_effect_cache(&mut self) {
        if !self.effects_dirty {
            return;
        }
        self.effects_dirty = false;
        self.last_use.clear();
        self.last_use.resize(self.buffers.len(), usize::MAX);
        let mut count = 0usize;
        let mut wants_bg = false;
        for effect in &self.effects {
            if !effect.visible {
                continue;
            }
            for step in &effect.steps {
                let mut used = |slot: usize| {
                    if let Some(last) = self.last_use.get_mut(slot) {
                        *last = count;
                    }
                };
                match step {
                    Step::Copy { source, target } => {
                        used(*source);
                        used(*target);
                    }
                    Step::Draw { shade, target } => {
                        wants_bg |= shade.wants_background;
                        if let Some(slot) = *target {
                            used(slot);
                        }
                        for (_, _, source) in &shade.samplers {
                            if let TextureRef::Buffer(slot) = source {
                                used(*slot);
                            }
                        }
                    }
                }
                count += 1;
            }
        }
        self.visible_steps_count = count;
        self.effects_want_background = wants_bg;
    }

    /// Drops GPU textures sampled by this layer (`min_idle = None` evicts all).
    pub(crate) fn evict_textures(&mut self, min_idle: Option<(f64, f64)>) {
        self.base.evict_textures(min_idle);
        for effect in &self.effects {
            for shade in effect.passes() {
                shade.evict_textures(min_idle);
            }
        }
        if let Some(blend) = &self.blend_pass {
            blend.evict_textures(min_idle);
        }
        if let Some(puppet) = &self.puppet {
            for shade in puppet.passes() {
                shade.evict_textures(min_idle);
            }
        }
        if min_idle.is_none()
            && let Some(text) = &mut self.text
        {
            text.evict();
        }
    }
}

/// What a layer is.
pub(crate) enum LayerKind {
    Image(Box<ImageLayer>),
    /// A particle system.
    Particles(Box<particles::ParticleLayer>),
    /// A sound, playing while the engine's sound is on.
    Sound(SoundLayer),
    /// A 3D model.
    Model(Box<model::ModelLayer>),
    /// Nothing drawn (yet): keeps the hierarchy and its transforms.
    Group,
}

pub(crate) use sound::{Player, SoundLayer};

/// One object of the scene, as it plays.
pub(crate) struct Layer {
    pub(crate) id: i64,
    pub(crate) name: String,
    pub(crate) parent: Option<usize>,
    /// The attachment point of the parent's model the layer hangs from.
    pub(crate) attachment: Option<usize>,
    pub(crate) visible: bool,
    pub(crate) origin: [f32; 3],
    pub(crate) scale: [f32; 3],
    pub(crate) angles: [f32; 3],
    pub(crate) parallax_depth: [f32; 2],
    /// The layer's place in the scene, parents included.
    pub(crate) world: Mat4,
    /// Whether it and every parent are visible.
    pub(crate) shown: bool,
    /// Not shown, but a layer that is reads its picture: it is drawn, into that
    /// picture only. Scenes build a globe out of a map, its clouds and a mask this way.
    pub(crate) read: bool,
    /// Another layer samples this layer's finished picture (`_rt_imageLayerComposite_<id>`).
    pub(crate) provides: bool,
    /// A pass of this layer reflects the scene behind it (`_rt_MipMappedFrameBuffer`).
    pub(crate) reflects: bool,
    pub(crate) kind: LayerKind,
}

impl Layer {
    /// The skeleton of the puppet or model the layer is, when it is one.
    pub(crate) fn skeleton(&self) -> Option<&skeleton::Skeleton> {
        match &self.kind {
            LayerKind::Image(image) => image.puppet.as_ref().map(|puppet| &puppet.skeleton),
            LayerKind::Model(model) => Some(&model.skeleton),
            _ => None,
        }
    }

    /// The same, to change.
    pub(crate) fn skeleton_mut(&mut self) -> Option<&mut skeleton::Skeleton> {
        match &mut self.kind {
            LayerKind::Image(image) => image.puppet.as_mut().map(|puppet| &mut puppet.skeleton),
            LayerKind::Model(model) => Some(&mut model.skeleton),
            _ => None,
        }
    }
}

/// The passes of the scene's bloom, in the order they run.
pub(crate) struct Bloom {
    /// Keeps what is brighter than the threshold, at a quarter of the size.
    pub(crate) bright: Shade,
    /// Blurs across, down to an eighth of the size.
    pub(crate) across: Shade,
    /// Blurs down.
    pub(crate) down: Shade,
    /// Adds the result to the frame.
    pub(crate) combine: Shade,
    pub(crate) enabled: bool,
}

/// The scene's camera parallax settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Parallax {
    pub(crate) enabled: bool,
    pub(crate) amount: f32,
    /// Seconds the camera takes to catch up with the pointer.
    pub(crate) delay: f32,
    pub(crate) mouse_influence: f32,
}

/// The scene's camera shake settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Shake {
    pub(crate) enabled: bool,
    pub(crate) amplitude: f32,
    pub(crate) roughness: f32,
    pub(crate) speed: f32,
}

/// What a frame is drawn from.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FrameInput {
    /// Seconds since the wallpaper started.
    pub time: f64,
    /// The pointer over the output, 0 to 1 from the top left.
    pub pointer: [f32; 2],
    /// Whether the pointer's left button is held.
    pub pointer_down: bool,
    /// The time of day, 0 (midnight) to 1.
    pub daytime: f32,
}

/// A user property and its current value.
#[derive(Debug, Clone, PartialEq)]
pub struct PropertyValue {
    /// The property's name.
    pub name: String,
    /// Its current value.
    pub value: Value,
}

/// What wakes a wallpaper to draw again.
///
/// When every flag is false and `next_wake` is `None`, the wallpaper is static and
/// needs no redraws until input, an edit, or a property change arrives.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SceneActivity {
    /// Needs continuous frames (time-driven shaders, spritesheets, running animations,
    /// active skeletons, live particles, camera shake, script `update()`, active audio,
    /// or easing parallax).
    pub continuous: bool,
    /// Responds to pointer movement or clicks.
    pub pointer: bool,
    /// Reads time of day (`g_Daytime`).
    pub daytime: bool,
    /// Plays video (scene video textures or a video wallpaper).
    pub video: bool,
    /// Follows the system media player.
    pub media: bool,
    /// Earliest scheduled script timer wake-up, in the scene's clock (`input.time` seconds).
    pub next_wake: Option<f64>,
}

impl SceneActivity {
    /// Whether nothing wakes this wallpaper on its own timer or video stream.
    pub fn is_idle(&self) -> bool {
        !self.continuous && !self.video && !self.daytime && self.next_wake.is_none()
    }
}

/// One playing copy of a scene.
pub struct SceneInstance {
    project: Project,
    /// Layered filesystem kept alive for lazy texture uploads and static font reloads.
    files: Rc<Files>,
    layers: Vec<Layer>,
    /// Fast `O(1)` lookup by layer name (first layer with that name).
    #[cfg_attr(not(feature = "script"), allow(dead_code))]
    layers_by_name: HashMap<String, usize>,
    /// Fast `O(1)` lookup by layer id.
    layers_by_id: HashMap<i64, usize>,
    /// The order layers are drawn in: the scene's own, until a script sorts them.
    order: Vec<usize>,
    bindings: Bindings,
    /// The scripts attached to the scene's values, when it has any.
    #[cfg(feature = "script")]
    scripts: Option<Box<scripts::Scripts>>,
    /// The scene's own size.
    scene_size: [f32; 2],
    clear: [f32; 3],
    /// How far the camera is zoomed in; 1 shows the whole scene.
    zoom: f32,
    viewport: Viewport,
    fill: Fill,
    /// The part of the scene the output shows, on top of the fill.
    frame: crate::Frame,
    view_projection: Mat4,
    /// Layers that could not be built, with why: for `inspect` and logs.
    skipped: Vec<String>,
    /// The scene's bloom: bright parts of the finished frame, blurred and added back.
    bloom: Option<Bloom>,
    /// Whether the scene is drawn in a high dynamic range (`general.hdr`).
    hdr: bool,
    /// The bloom of such a scene, in place of the other.
    hdr_bloom: Option<hdr::HdrBloom>,
    /// Who reads whose picture: the reading layer, then the layer read, as indices.
    reads: Vec<(usize, usize)>,
    /// Whether any layer in the scene reflects the scene behind it.
    any_reflects: bool,
    /// The videos the scene's layers show, held for as long as it plays.
    videos: Vec<crate::video::VideoHold>,
    /// The camera follows the pointer, shifting layers by their depth.
    parallax: Parallax,
    /// The pointer as the parallax sees it: eased towards where it really is.
    eased_pointer: [f32; 2],
    /// The raw pointer passed to the last `step`.
    last_pointer: [f32; 2],
    /// The camera shakes.
    shake: Shake,
    /// The time of the last frame, for what eases over time.
    last_time: f64,
    /// Last scene time when idle hidden textures were swept.
    last_evict_check: f64,
    /// A shader of the scene reads the audio spectrum.
    wants_audio: bool,
    paused: bool,
    /// Whether sound is on, and how loud (0 to 100), as last told.
    sound: (bool, f32),
    /// The camera of a 3D scene; `None` for a flat one.
    perspective: Option<camera::Perspective>,
    /// Whether a layer hangs from an attachment point of a model.
    attached: bool,
    /// The camera object a 3D scene is seen through, when it has one.
    camera_layer: Option<camera::CameraLayer>,
    /// That camera as it was for the last frame.
    view: Option<camera::View>,
    /// The scene's lights; empty in most scenes.
    lights: lights::Lights,
    /// The light that reaches what faces up, and what faces down.
    ambient: [f32; 3],
    skylight: [f32; 3],
    /// Whether layer transforms/visibility need recomputing.
    transforms_dirty: bool,
    /// Intermediate effect target resolution scale (`1.0` on GPU, lower on software GL).
    effect_scale: f32,
    /// Reusable per-frame scratch buffers (zero steady-state heap allocations).
    scratch_passed: Vec<(usize, String, f32)>,
    scratch_changes: Vec<Change>,
    scratch_pictures: Vec<draw::Picture>,
    scratch_named: Vec<Option<Target>>,
    /// Cached static underlay, per-layer static effect/prefix/provider targets, and mutation epochs.
    cache: SceneCache,
}

/// Consecutive identical-key draws required before baking a cached target.
pub(crate) const CACHE_STABLE_DRAWS: u8 = 2;

/// Maximum GPU memory owned by one scene's static caches on hardware GPUs (16 MiB).
pub(crate) const MAX_CACHE_BYTES_GPU: u64 = 16 << 20;

/// Maximum memory owned by one scene's static caches on software GL (32 MiB).
pub(crate) const MAX_CACHE_BYTES_CPU: u64 = 32 << 20;

/// Hysteresis probe preventing cache thrash during parallax motion, resize, or
/// alternating multi-output draws on one shared scene.
#[derive(Default, Clone, Copy)]
pub(crate) struct StableProbe {
    last_hash: u64,
    stable_draws: u8,
}

impl StableProbe {
    pub(crate) fn observe(&mut self, key_hash: u64) -> bool {
        if self.last_hash == key_hash && self.stable_draws > 0 {
            self.stable_draws = self.stable_draws.saturating_add(1);
        } else {
            self.last_hash = key_hash;
            self.stable_draws = 1;
        }
        self.stable_draws >= CACHE_STABLE_DRAWS
    }

    pub(crate) fn reset(&mut self) {
        self.last_hash = 0;
        self.stable_draws = 0;
    }
}

/// Cache validity key for a baked static underlay `0..split`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct UnderlayKey {
    pub(crate) split: usize,
    pub(crate) size: (u32, u32),
    pub(crate) format: TextureFormat,
    pub(crate) vp_bits: [u32; 16],
    pub(crate) clear_bits: [u32; 3],
    pub(crate) effect_scale_bits: u32,
    pub(crate) global_epoch: u64,
    pub(crate) lights_epoch: u64,
    pub(crate) prefix_epoch_hash: u64,
    pub(crate) values_hash: u64,
    pub(crate) pointer_bits: Option<[u32; 4]>,
    pub(crate) audio_silent: bool,
}

impl UnderlayKey {
    pub(crate) fn hash64(&self) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut mix = |v: u64| {
            h ^= v;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        };
        mix(self.split as u64);
        mix((u64::from(self.size.0) << 32) | u64::from(self.size.1));
        mix(self.format as u64);
        for word in self.vp_bits {
            mix(u64::from(word));
        }
        for word in self.clear_bits {
            mix(u64::from(word));
        }
        mix(u64::from(self.effect_scale_bits));
        mix(self.global_epoch);
        mix(self.lights_epoch);
        mix(self.prefix_epoch_hash);
        mix(self.values_hash);
        if let Some(ptr) = self.pointer_bits {
            mix(1);
            for word in ptr {
                mix(u64::from(word));
            }
        } else {
            mix(0);
        }
        mix(u64::from(self.audio_silent));
        h
    }
}

/// Baked bottom static underlay `0..split`.
pub(crate) struct UnderlayCache {
    pub(crate) key: UnderlayKey,
    pub(crate) target: Target,
}

/// Cache validity key for a per-layer static effect, prefix, or static hidden provider.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct LayerCacheKey {
    pub(crate) cached_steps: usize,
    pub(crate) size: (u32, u32),
    pub(crate) format: TextureFormat,
    pub(crate) effect_scale_bits: u32,
    pub(crate) layer_epoch: u64,
    pub(crate) values_hash: u64,
    pub(crate) pointer_bits: Option<[u32; 4]>,
    pub(crate) audio_silent: bool,
}

impl LayerCacheKey {
    pub(crate) fn hash64(&self) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut mix = |v: u64| {
            h ^= v;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        };
        mix(self.cached_steps as u64);
        mix((u64::from(self.size.0) << 32) | u64::from(self.size.1));
        mix(self.format as u64);
        mix(u64::from(self.effect_scale_bits));
        mix(self.layer_epoch);
        mix(self.values_hash);
        if let Some(ptr) = self.pointer_bits {
            mix(1);
            for word in ptr {
                mix(u64::from(word));
            }
        } else {
            mix(0);
        }
        mix(u64::from(self.audio_silent));
        h
    }
}

/// Cached post-effect (or static-prefix / static-provider) texture for one layer.
pub(crate) struct LayerEffectCache {
    pub(crate) key: LayerCacheKey,
    pub(crate) target: Target,
}

/// Per-layer cache slot with hysteresis probe.
#[derive(Default)]
pub(crate) struct LayerCacheSlot {
    pub(crate) entry: Option<LayerEffectCache>,
    pub(crate) probe: StableProbe,
}

/// Scene-owned static render caches, mutation epochs, and memory budget accounting.
#[derive(Default)]
pub(crate) struct SceneCache {
    pub(crate) global_epoch: u64,
    pub(crate) lights_epoch: u64,
    pub(crate) last_light_colors: Vec<[f32; 4]>,
    pub(crate) last_light_places: Vec<[f32; 4]>,
    pub(crate) value_epochs: Vec<u64>,
    pub(crate) layer_content_epochs: Vec<u64>,
    pub(crate) layer_transform_epochs: Vec<u64>,
    pub(crate) underlay: Option<UnderlayCache>,
    pub(crate) underlay_probe: StableProbe,
    pub(crate) layers: Vec<LayerCacheSlot>,
    pub(crate) bytes: u64,
}

impl SceneCache {
    pub(crate) fn bump_global(&mut self) {
        self.global_epoch = self.global_epoch.wrapping_add(1);
    }

    pub(crate) fn bump_value(&mut self, slot: usize) {
        if self.value_epochs.len() <= slot {
            self.value_epochs.resize(slot + 1, 0);
        }
        self.value_epochs[slot] = self.value_epochs[slot].wrapping_add(1);
    }

    pub(crate) fn bump_layer_content(&mut self, layer: usize) {
        if self.layer_content_epochs.len() <= layer {
            self.layer_content_epochs.resize(layer + 1, 0);
        }
        self.layer_content_epochs[layer] = self.layer_content_epochs[layer].wrapping_add(1);
    }

    pub(crate) fn bump_layer_transform(&mut self, layer: usize) {
        if self.layer_transform_epochs.len() <= layer {
            self.layer_transform_epochs.resize(layer + 1, 0);
        }
        self.layer_transform_epochs[layer] = self.layer_transform_epochs[layer].wrapping_add(1);
    }

    pub(crate) fn layer_content_epoch(&self, layer: usize) -> u64 {
        self.layer_content_epochs.get(layer).copied().unwrap_or(0)
    }

    pub(crate) fn layer_transform_epoch(&self, layer: usize) -> u64 {
        self.layer_transform_epochs.get(layer).copied().unwrap_or(0)
    }

    pub(crate) fn value_epoch(&self, slot: usize) -> u64 {
        self.value_epochs.get(slot).copied().unwrap_or(0)
    }

    pub(crate) fn ensure_layers(&mut self, count: usize) {
        if self.layers.len() < count {
            self.layers.resize_with(count, LayerCacheSlot::default);
        }
    }

    pub(crate) fn drop_underlay(&mut self) {
        if let Some(old) = self.underlay.take() {
            self.bytes = self.bytes.saturating_sub(old.target.bytes());
        }
    }

    pub(crate) fn set_underlay(&mut self, entry: UnderlayCache) {
        self.drop_underlay();
        self.bytes = self.bytes.saturating_add(entry.target.bytes());
        self.underlay = Some(entry);
    }

    pub(crate) fn drop_layer(&mut self, layer: usize) {
        if let Some(slot) = self.layers.get_mut(layer)
            && let Some(old) = slot.entry.take()
        {
            self.bytes = self.bytes.saturating_sub(old.target.bytes());
        }
    }

    pub(crate) fn set_layer(&mut self, layer: usize, entry: LayerEffectCache) {
        self.ensure_layers(layer + 1);
        self.drop_layer(layer);
        self.bytes = self.bytes.saturating_add(entry.target.bytes());
        self.layers[layer].entry = Some(entry);
    }

    pub(crate) fn evict_layer(&mut self, layer: usize) {
        self.drop_layer(layer);
        if let Some(slot) = self.layers.get_mut(layer) {
            slot.probe.reset();
        }
    }

    /// Drops all cached GPU targets (used on Tier-3 deep pause); preserves epochs.
    pub(crate) fn clear_targets(&mut self) {
        self.drop_underlay();
        self.underlay_probe.reset();
        for slot in &mut self.layers {
            slot.entry = None;
            slot.probe.reset();
        }
        self.bytes = 0;
    }

    pub(crate) fn budget(software: bool) -> u64 {
        if software { MAX_CACHE_BYTES_CPU } else { MAX_CACHE_BYTES_GPU }
    }

    pub(crate) fn can_fit(&self, additional: u64, software: bool) -> bool {
        self.bytes.saturating_add(additional) <= Self::budget(software)
    }
}

impl SceneInstance {
    /// The wallpaper's `project.json`.
    pub fn project(&self) -> &Project {
        &self.project
    }

    /// The scene's own size, in its units.
    pub fn scene_size(&self) -> [f32; 2] {
        self.scene_size
    }

    /// What could not be loaded, one line each.
    pub fn skipped(&self) -> &[String] {
        &self.skipped
    }

    /// How many layers there are.
    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }

    /// The current values of the user properties.
    pub fn properties(&self) -> Vec<PropertyValue> {
        self.project
            .properties
            .iter()
            .map(|p| PropertyValue {
                name: p.name.clone(),
                value: self.bindings.properties.get(&p.name).cloned().unwrap_or_else(|| p.default.clone()),
            })
            .collect()
    }

    /// Sets a user property. Everything linked to it changes in place; nothing reloads.
    pub fn set_property(&mut self, name: &str, value: &Value) {
        self.bindings.properties.insert(name.to_owned(), value.clone());
        for change in self.bindings.changes(name, value) {
            self.apply(change);
        }
        for layer in &mut self.layers {
            if let LayerKind::Particles(particles) = &mut layer.kind {
                particles.properties_changed(&self.bindings.properties);
            }
        }
        #[cfg(feature = "script")]
        self.scripts_hear_property(name, value);
    }

    fn apply(&mut self, change: Change) {
        match change {
            Change::Floats(Slot::Value(index), floats) => {
                if let Some(value) = self.bindings.values.get_mut(index)
                    && value.as_slice() != &*floats
                {
                    value.clear();
                    value.extend_from_slice(&floats);
                    self.cache.bump_value(index);
                }
            }
            Change::Floats(slot, floats) => {
                let three = [
                    floats.first().copied().unwrap_or(0.0),
                    floats.get(1).copied().unwrap_or(0.0),
                    floats.get(2).copied().unwrap_or(0.0),
                ];
                match slot {
                    Slot::Scene(field) => {
                        let changed = match field {
                            SceneField::Zoom => {
                                let v = three[0].max(0.01);
                                let c = self.zoom != v;
                                self.zoom = v;
                                c
                            }
                            SceneField::Clear => {
                                let c = self.clear != three;
                                self.clear = three;
                                c
                            }
                            SceneField::ParallaxAmount => {
                                let c = self.parallax.amount != three[0];
                                self.parallax.amount = three[0];
                                c
                            }
                            SceneField::ParallaxDelay => {
                                let v = three[0].max(0.0);
                                let c = self.parallax.delay != v;
                                self.parallax.delay = v;
                                c
                            }
                            SceneField::ParallaxMouse => {
                                let c = self.parallax.mouse_influence != three[0];
                                self.parallax.mouse_influence = three[0];
                                c
                            }
                            SceneField::ShakeAmplitude => {
                                let c = self.shake.amplitude != three[0];
                                self.shake.amplitude = three[0];
                                c
                            }
                            SceneField::ShakeRoughness => {
                                let c = self.shake.roughness != three[0];
                                self.shake.roughness = three[0];
                                c
                            }
                            SceneField::ShakeSpeed => {
                                let c = self.shake.speed != three[0];
                                self.shake.speed = three[0];
                                c
                            }
                            SceneField::Ambient => {
                                let c = self.ambient != three;
                                self.ambient = three;
                                c
                            }
                            SceneField::Skylight => {
                                let c = self.skylight != three;
                                self.skylight = three;
                                c
                            }
                            SceneField::Bloom | SceneField::Parallax | SceneField::Shake => false,
                        };
                        if changed {
                            self.cache.bump_global();
                        }
                    }
                    Slot::LayerOrigin(layer) => {
                        if self.layers[layer].origin != three {
                            self.layers[layer].origin = three;
                            self.transforms_dirty = true;
                            self.cache.bump_layer_transform(layer);
                        }
                    }
                    Slot::LayerScale(layer) => {
                        if self.layers[layer].scale != three {
                            self.layers[layer].scale = three;
                            self.transforms_dirty = true;
                            self.cache.bump_layer_transform(layer);
                        }
                    }
                    Slot::LayerAngles(layer) => {
                        if self.layers[layer].angles != three {
                            self.layers[layer].angles = three;
                            self.transforms_dirty = true;
                            self.cache.bump_layer_transform(layer);
                        }
                    }
                    Slot::LayerAlpha(layer) => {
                        if let LayerKind::Image(image) = &mut self.layers[layer].kind
                            && image.alpha != three[0]
                        {
                            image.alpha = three[0];
                            self.cache.bump_layer_content(layer);
                        }
                    }
                    Slot::LayerColor(layer) => {
                        if let LayerKind::Image(image) = &mut self.layers[layer].kind
                            && image.color != three
                        {
                            image.color = three;
                            self.cache.bump_layer_content(layer);
                        }
                    }
                    Slot::LayerVolume(layer) => {
                        if let LayerKind::Sound(sound) = &mut self.layers[layer].kind {
                            sound.volume = three[0].clamp(0.0, 1.0);
                        }
                    }
                    Slot::Puppet(layer, which, field) => {
                        let changed = if let Some(animation) = self.animation_layer(layer, which) {
                            match field {
                                PuppetField::Rate if animation.rate != three[0] => {
                                    animation.rate = three[0];
                                    true
                                }
                                PuppetField::Blend if animation.blend != three[0] => {
                                    animation.blend = three[0];
                                    true
                                }
                                _ => false,
                            }
                        } else {
                            false
                        };
                        if changed {
                            self.cache.bump_layer_transform(layer);
                        }
                    }
                    _ => {}
                }
            }
            Change::Flag(Slot::LayerVisible(layer), on) => {
                if self.layers[layer].visible != on {
                    self.layers[layer].visible = on;
                    self.transforms_dirty = true;
                    self.cache.bump_layer_transform(layer);
                }
            }
            Change::Flag(Slot::Scene(field), on) => {
                let changed = match field {
                    SceneField::Bloom => {
                        let mut c = false;
                        if let Some(bloom) = &mut self.bloom
                            && bloom.enabled != on
                        {
                            bloom.enabled = on;
                            c = true;
                        }
                        if let Some(bloom) = &mut self.hdr_bloom
                            && bloom.enabled != on
                        {
                            bloom.enabled = on;
                            c = true;
                        }
                        c
                    }
                    SceneField::Parallax => {
                        let c = self.parallax.enabled != on;
                        self.parallax.enabled = on;
                        c
                    }
                    SceneField::Shake => {
                        let c = self.shake.enabled != on;
                        self.shake.enabled = on;
                        c
                    }
                    _ => false,
                };
                if changed {
                    self.cache.bump_global();
                }
            }
            Change::Flag(Slot::Puppet(layer, which, _), on) => {
                let changed = if let Some(animation) = self.animation_layer(layer, which)
                    && animation.visible != on
                {
                    animation.visible = on;
                    true
                } else {
                    false
                };
                if changed {
                    self.cache.bump_layer_transform(layer);
                }
            }
            Change::Flag(Slot::EffectVisible(layer, effect), on) => {
                if let LayerKind::Image(image) = &mut self.layers[layer].kind
                    && let Some(effect) = image.effects.get_mut(effect)
                    && effect.visible != on
                {
                    effect.visible = on;
                    image.effects_dirty = true;
                    self.cache.bump_layer_content(layer);
                }
            }
            Change::Text(Slot::LayerText(layer), new) => {
                if let LayerKind::Image(image) = &mut self.layers[layer].kind
                    && let Some(text) = &mut image.text
                    && text.text != new
                {
                    text.text = new;
                    text.static_text = false;
                    text.dirty = true;
                    self.cache.bump_layer_content(layer);
                }
            }
            Change::Flag(..) | Change::Text(..) => {}
        }
    }

    /// The animation layer `which` of the puppet or model that layer `layer` is.
    fn animation_layer(&mut self, layer: usize, which: usize) -> Option<&mut skeleton::AnimationLayer> {
        self.layers.get_mut(layer)?.skeleton_mut()?.layers.get_mut(which)
    }

    /// Pauses or resumes the scene's videos and sounds. A video shared with another
    /// output stops only when every output showing it is paused.
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        for video in &self.videos {
            video.set_paused(paused);
        }
        for layer in &mut self.layers {
            if let LayerKind::Sound(sound) = &mut layer.kind {
                sound.hold(paused);
            }
        }
        #[cfg(feature = "script")]
        if paused && let Some(scripts) = &self.scripts {
            scripts.run_gc();
        }
    }

    /// Whether the scene reads the audio spectrum, so that somebody has to listen.
    pub fn wants_audio(&self) -> bool {
        #[cfg(feature = "script")]
        if self.scripts.as_ref().is_some_and(|scripts| scripts.wants_audio()) {
            return true;
        }
        self.wants_audio
    }

    /// Whether the scene has scripts that hear of the system's media player.
    pub fn wants_media(&self) -> bool {
        #[cfg(feature = "script")]
        let wanted = self.scripts.as_ref().is_some_and(|scripts| scripts.wants_media());
        #[cfg(not(feature = "script"))]
        let wanted = false;
        wanted
    }

    /// Switches the scene's sound layers on or off and sets their volume (0 to 100).
    /// Off, nothing is decoded: there are no players at all.
    pub fn set_sound(&mut self, on: bool, volume: f32) {
        self.sound = (on, volume);
        self.play_sounds();
    }

    /// Gives every sound layer the player it is to have now, or none: run every frame,
    /// after the scripts, which play and stop layers.
    pub(crate) fn play_sounds(&mut self) {
        let (on, volume) = self.sound;
        for layer in &mut self.layers {
            let audible = on && layer.visible;
            if let LayerKind::Sound(sound) = &mut layer.kind {
                sound.tick(self.last_time, sound::Hearing { audible, volume, paused: self.paused });
            }
        }
    }

    /// Changes how the scene fills an output of another shape.
    pub fn set_fill(&mut self, fill: Fill) {
        if self.fill != fill {
            self.fill = fill;
            self.cache.bump_global();
        }
    }

    /// Changes which part of the scene the output shows.
    pub fn set_frame(&mut self, frame: crate::Frame) {
        if self.frame != frame {
            self.frame = frame;
            self.cache.bump_global();
        }
    }

    /// Sets the resolution scale for intermediate effect buffers (`0.25..=1.0`).
    pub fn set_effect_scale(&mut self, scale: f32) {
        let clamped = scale.clamp(0.25, 1.0);
        if self.effect_scale != clamped {
            self.effect_scale = clamped;
            self.cache.bump_global();
        }
    }

    /// Evicts GPU textures and cached static effect targets of hidden layers unused for >30s.
    pub fn evict_hidden_textures(&mut self, now: f64) {
        const IDLE_EVICT_SECONDS: f64 = 30.0;
        for (index, layer) in self.layers.iter_mut().enumerate() {
            if layer.shown || layer.read {
                continue;
            }
            evict_layer_textures(&mut layer.kind, Some((now, IDLE_EVICT_SECONDS)));
            self.cache.evict_layer(index);
        }
    }

    /// Evicts all GPU texture handles and cached static targets held by this scene (used on
    /// Tier-3 deep pause); textures and caches rebuild transparently on the next visible draw.
    pub fn evict_all_textures(&mut self) {
        self.cache.clear_targets();
        for layer in &mut self.layers {
            evict_layer_textures(&mut layer.kind, None);
        }
    }

    /// Reports what keeps this scene active so the daemon can sleep at 0 FPS when idle.
    pub fn activity(&self, engine: &Engine) -> SceneActivity {
        let mut out = SceneActivity {
            continuous: self.bindings.has_active_animations()
                || (self.shake.enabled && self.shake.amplitude != 0.0 && self.shake.speed != 0.0)
                || (self.parallax.enabled
                    && self.parallax.delay > 0.0
                    && ((self.eased_pointer[0] - self.last_pointer[0]).abs() > 1e-4
                        || (self.eased_pointer[1] - self.last_pointer[1]).abs() > 1e-4))
                || (self.wants_audio() && engine.listening() && !engine.listener.spectrum().is_silent()),
            pointer: self.parallax.enabled
                && self.parallax.amount != 0.0
                && self.parallax.mouse_influence != 0.0,
            daytime: false,
            video: false,
            media: self.wants_media(),
            next_wake: None,
        };
        let note_shade = |out: &mut SceneActivity, shade: &Shade| {
            out.continuous |= shade.uses_time || shade.has_spritesheet;
            out.pointer |= shade.uses_pointer;
            out.daytime |= shade.uses_daytime;
            out.video |= shade.has_video;
        };
        for layer in &self.layers {
            if !layer.shown && !layer.read {
                continue;
            }
            match &layer.kind {
                LayerKind::Image(image) => {
                    note_shade(&mut out, &image.base);
                    for effect in &image.effects {
                        if !effect.visible {
                            continue;
                        }
                        for shade in effect.passes() {
                            note_shade(&mut out, shade);
                        }
                    }
                    if let Some(blend) = &image.blend_pass {
                        note_shade(&mut out, blend);
                    }
                    if let Some(puppet) = &image.puppet {
                        for shade in puppet.passes() {
                            note_shade(&mut out, shade);
                        }
                        out.continuous |= puppet.skeleton.is_animating(&puppet.shared.puppet);
                    }
                }
                LayerKind::Particles(particles) if layer.shown => {
                    out.continuous |= particles.is_active();
                    out.pointer |= particles.uses_pointer();
                    for part in &particles.parts {
                        note_shade(&mut out, &part.shade);
                    }
                }
                LayerKind::Model(model) => {
                    out.continuous |= model.skeleton.is_animating(&model.shared.model);
                    for shade in model.passes() {
                        note_shade(&mut out, shade);
                    }
                }
                _ => {}
            }
        }
        #[cfg(feature = "script")]
        if let Some(scripts) = &self.scripts {
            out.continuous |= scripts.has_updaters();
            out.pointer |= scripts.watches_pointer();
            out.next_wake = scripts.next_wake(self.last_time);
        }
        out
    }
}

fn evict_layer_textures(kind: &mut LayerKind, min_idle: Option<(f64, f64)>) {
    match kind {
        LayerKind::Image(image) => image.evict_textures(min_idle),
        LayerKind::Particles(particles) => {
            for part in &particles.parts {
                part.shade.evict_textures(min_idle);
            }
        }
        LayerKind::Model(model) => {
            for shade in model.passes() {
                shade.evict_textures(min_idle);
            }
        }
        LayerKind::Sound(_) | LayerKind::Group => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_activity_idle_tracks_continuous_video_daytime_and_timers() {
        let idle = SceneActivity::default();
        assert!(idle.is_idle());
        assert!(SceneActivity { pointer: true, media: true, ..SceneActivity::default() }.is_idle());
        assert!(!SceneActivity { continuous: true, ..SceneActivity::default() }.is_idle());
        assert!(!SceneActivity { video: true, ..SceneActivity::default() }.is_idle());
        assert!(!SceneActivity { daytime: true, ..SceneActivity::default() }.is_idle());
        assert!(!SceneActivity { next_wake: Some(1.0), ..SceneActivity::default() }.is_idle());
    }
}
