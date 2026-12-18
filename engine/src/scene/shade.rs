//! One drawable pass: a program with everything that feeds it.

use std::rc::Rc;

use wepaper_json::Value;

use crate::doc::{Dyn, FromDoc, floats};
use crate::glsl::{Combos, Declared, StockShader};
use crate::gpu::{Program, Uniform};
use crate::read::Files;
use crate::share::{Loaded, ShaderPair, Share, SharedTexture};
use crate::video::SharedVideo;

use super::bindings::{Bindings, Slot};

/// Where an effect pass is guaranteed to be an exact identity (`out == in`) outside a
/// local mask texture's active bounding box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MaskRegion {
    /// Identity wherever sampler `u32` has `r == 0`.
    NonZeroR(u32),
    /// Identity wherever sampler `u32` has neutral flow `(127, 127)`.
    NonNeutralRg(u32),
    /// Identity wherever `flow` is neutral `(127, 127)`, or everywhere if `opacity` is
    /// completely zero (`nonzero_r` empty). Non-empty `opacity` bounds must not be intersected
    /// with `flow` because `shake.frag` samples `opacity` at a flow-displaced coordinate.
    NonNeutralRgWithOpacity { flow: u32, opacity: u32 },
}

/// Where a texture slot's picture comes from when the pass is drawn.
pub(crate) enum TextureRef {
    /// A texture from the cache.
    Shared(Rc<SharedTexture>),
    /// What the layer's chain has produced so far.
    Previous,
    /// One of the layer's named buffers.
    Buffer(usize),
    /// A copy of the scene as drawn so far.
    Background,
    /// The current frame of a video.
    Video(SharedVideo),
    /// A text layer's rasterised text.
    Text(Rc<super::text::TextSurface>),
    /// The finished picture of another layer, by its id.
    Layer(i64),
    /// A copy of the scene as drawn so far with every smaller level of it, for
    /// reflections that blur by how rough a surface is.
    Reflection,
}

/// What a texture slot is asked to hold, before it is resolved.
#[derive(Clone)]
pub(crate) enum TextureChoice {
    /// Whatever the shader defaults to.
    Default,
    /// A texture or buffer by name.
    Named(String),
    /// The chain so far.
    Previous,
    /// A named buffer of the layer.
    Buffer(usize),
    /// A text layer's rasterised text.
    Text(Rc<super::text::TextSurface>),
}

/// Where a uniform's value comes from when the pass is drawn.
pub(crate) enum Feed {
    /// A fixed value.
    Const(Vec<f32>),
    /// A value something drives: a slot of the instance's value table.
    Value(usize),
    Time,
    Daytime,
    PointerPosition,
    ParallaxPosition,
    Screen,
    TexelSize,
    TexelSizeHalf,
    Mvp,
    MvpInverse,
    Model,
    ModelInverse,
    /// Where the camera is, in scene space.
    Eye,
    /// The camera's right (0), up (1) and backward (2), in scene space.
    Axis(usize),
    /// The scene's light from above.
    Ambient,
    /// The scene's light from below.
    Skylight,
    /// What turns the model's normals into the scene's.
    NormalModel,
    /// The colour and reach of every light.
    LightColors,
    /// Where every light is.
    LightPlaces,
    /// How many levels the texture of a unit has: what reflections blur by.
    MipLevels(u32),
    /// `g_RenderVar0` and `g_RenderVar1`: what a particle renderer tells its shader.
    RenderVar(usize),
    ViewProjection,
    Identity,
    Resolution(u32),
    SpriteRotation(u32),
    SpriteTranslation(u32),
    Color4,
    Color,
    Alpha,
    Brightness,
    Audio {
        bands: usize,
        right: bool,
    },
}

/// A pass ready to draw.
pub(crate) struct Shade {
    pub(crate) program: Rc<Program>,
    /// `(uniform, unit, source)`: `uniform` is `None` when `Program::reflect` already bound `g_Texture<N>`.
    pub(crate) samplers: Vec<(Option<Uniform>, u32, TextureRef)>,
    pub(crate) feeds: Vec<(Uniform, Feed)>,
    /// The pass's constants by the name materials give them, with the feed each is.
    pub(crate) constants: Vec<(String, usize)>,
    /// The pass reads the scene behind the layer.
    pub(crate) wants_background: bool,
    /// The pass reads the audio spectrum.
    pub(crate) wants_audio: bool,
    /// The pass reads a blurred copy of the scene behind it.
    pub(crate) wants_reflection: bool,
    /// The pass reads `g_Time`.
    pub(crate) uses_time: bool,
    /// The pass reads `g_Daytime`.
    pub(crate) uses_daytime: bool,
    /// The pass reads `g_PointerPosition` or `g_ParallaxPosition`.
    pub(crate) uses_pointer: bool,
    /// The pass samples an animated spritesheet texture.
    pub(crate) has_spritesheet: bool,
    /// The pass samples a video texture.
    pub(crate) has_video: bool,
    /// Verified stock local-mask identity region, when safe to scissor/skip outside mask bounds.
    pub(crate) mask_region: Option<MaskRegion>,
}

impl Shade {
    /// Drops GPU handles for textures sampled by this pass (`min_idle = Some((now, age))`
    /// evicts only textures unused for at least `age` seconds; `None` evicts all).
    pub(crate) fn evict_textures(&self, min_idle: Option<(f64, f64)>) {
        for (_, _, source) in &self.samplers {
            if let TextureRef::Shared(shared) = source {
                match min_idle {
                    Some((now, max_age)) => shared.evict_if_idle(now, max_age),
                    None => shared.evict(),
                }
            }
        }
    }

    /// The current value of the constant `feed` is.
    pub(crate) fn constant<'a>(&'a self, feed: usize, values: &'a [Vec<f32>]) -> &'a [f32] {
        match self.feeds.get(feed) {
            Some((_, Feed::Const(value))) => value,
            Some((_, Feed::Value(slot))) => values.get(*slot).map_or(&[], Vec::as_slice),
            _ => &[],
        }
    }

    /// Sets every constant called `name`; whether there was one.
    pub(crate) fn set_constant(&mut self, name: &str, value: &Value, values: &mut [Vec<f32>]) -> bool {
        self.write_constant(name, values, |count| value_floats(value, count))
    }

    /// The same from numbers: as many as the constant takes are used, and the last
    /// stands for those missing.
    pub(crate) fn set_constant_floats(
        &mut self,
        name: &str,
        floats: &[f32],
        values: &mut [Vec<f32>],
    ) -> bool {
        self.write_constant(name, values, |count| {
            let mut new = floats.to_vec();
            new.resize(count, floats.last().copied().unwrap_or(0.0));
            new
        })
    }

    fn write_constant(
        &mut self,
        name: &str,
        values: &mut [Vec<f32>],
        new: impl Fn(usize) -> Vec<f32>,
    ) -> bool {
        let mut found = false;
        for (_, feed) in self.constants.iter().filter(|(constant, _)| constant == name) {
            let Some((uniform, feed)) = self.feeds.get_mut(*feed) else { continue };
            let count = components(uniform.kind) * uniform.count.max(1) as usize;
            match feed {
                Feed::Const(old) => *old = new(count),
                Feed::Value(slot) => {
                    if let Some(old) = values.get_mut(*slot) {
                        *old = new(count);
                    }
                }
                _ => continue,
            }
            found = true;
        }
        found
    }
}

/// What a pass is compiled from.
pub(crate) struct PassInput<'a> {
    pub(crate) shader: &'a str,
    pub(crate) textures: &'a [TextureChoice],
    pub(crate) combos: &'a Combos,
    pub(crate) constants: &'a [(String, Dyn<Value>)],
    /// The names of the layer's buffers, by slot.
    pub(crate) buffers: &'a [String],
    /// Uniforms fed from slots of the value table that something else fills each
    /// frame (a puppet's bones), by name.
    pub(crate) slots: &'a [(&'static str, usize)],
    /// Defer pixel decode/upload for textures of initially hidden layers.
    pub(crate) lazy: bool,
}

/// How many floats a uniform of this GL type takes per element.
fn components(kind: u32) -> usize {
    match kind {
        glow::FLOAT | glow::INT | glow::BOOL => 1,
        glow::FLOAT_VEC2 => 2,
        glow::FLOAT_VEC3 => 3,
        glow::FLOAT_VEC4 => 4,
        glow::FLOAT_MAT3 => 9,
        glow::FLOAT_MAT4 => 16,
        glow::FLOAT_MAT4x3 => 12,
        _ => 1,
    }
}

/// A document value as the floats a uniform takes.
pub(crate) fn value_floats(value: &Value, count: usize) -> Vec<f32> {
    let mut out = match value {
        Value::Number(n) => vec![*n as f32],
        Value::Bool(b) => vec![f32::from(u8::from(*b))],
        Value::String(s) => floats(s),
        Value::Array(items) => items.iter().filter_map(f32::from_doc).collect(),
        _ => Vec::new(),
    };
    // One number for a vector means that number in every component.
    if out.len() == 1 && count > 1 && count <= 4 {
        out = vec![out[0]; count];
    }
    out.resize(count, 0.0);
    out
}

/// The feed for a uniform the engine itself provides, by its name.
fn builtin(name: &str) -> Option<Feed> {
    if let Some(rest) = name.strip_prefix("g_Texture") {
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        let unit: u32 = rest[..digits].parse().ok()?;
        return match &rest[digits..] {
            "Resolution" => Some(Feed::Resolution(unit)),
            "Rotation" => Some(Feed::SpriteRotation(unit)),
            "Translation" => Some(Feed::SpriteTranslation(unit)),
            "MipMapInfo" => Some(Feed::MipLevels(unit)),
            _ => None,
        };
    }
    if let Some(rest) = name.strip_prefix("g_AudioSpectrum") {
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        return Some(Feed::Audio { bands: rest[..digits].parse().ok()?, right: rest.ends_with("Right") });
    }
    Some(match name {
        "g_ModelViewProjectionMatrix" | "g_EffectModelViewProjectionMatrix" => Feed::Mvp,
        "g_ModelViewProjectionMatrixInverse" => Feed::MvpInverse,
        "g_ModelMatrix" | "g_AltModelMatrix" => Feed::Model,
        "g_ViewProjectionMatrix" | "g_AltViewProjectionMatrix" => Feed::ViewProjection,
        "g_ModelMatrixInverse" => Feed::ModelInverse,
        "g_EffectTextureProjectionMatrix" | "g_EffectTextureProjectionMatrixInverse" => Feed::Identity,
        "g_NormalModelMatrix" => Feed::NormalModel,
        // The camera's axes: a flat scene is seen head on, so they are the scene's.
        "g_OrientationRight" | "g_ViewRight" => Feed::Axis(0),
        "g_OrientationUp" | "g_ViewUp" => Feed::Axis(1),
        "g_OrientationForward" => Feed::Axis(2),
        "g_RenderVar0" => Feed::RenderVar(0),
        "g_RenderVar1" => Feed::RenderVar(1),
        "g_Time" => Feed::Time,
        "g_Daytime" => Feed::Daytime,
        "g_PointerPosition" | "g_PointerPositionLast" => Feed::PointerPosition,
        "g_ParallaxPosition" => Feed::ParallaxPosition,
        "g_Screen" => Feed::Screen,
        "g_TexelSize" => Feed::TexelSize,
        "g_TexelSizeHalf" => Feed::TexelSizeHalf,
        "g_Color4" => Feed::Color4,
        "g_Color" => Feed::Color,
        "g_Alpha" | "g_UserAlpha" => Feed::Alpha,
        "g_Brightness" => Feed::Brightness,
        "g_EyePosition" => Feed::Eye,
        "g_LightAmbientColor" => Feed::Ambient,
        "g_LightSkylightColor" => Feed::Skylight,
        // The lights the lighting of `glsl/lighting.rs` declares.
        "g_LightsColorRadius" | "g_LightsColorRadius[0]" => Feed::LightColors,
        "g_LightsPositionExponent" | "g_LightsPositionExponent[0]" => Feed::LightPlaces,
        _ => return None,
    })
}

impl Shade {
    /// Compiles a pass: picks the combos, gets the program, and decides for every
    /// uniform the driver kept where its value will come from.
    pub(crate) fn compile(
        share: &mut Share,
        files: &Rc<Files>,
        input: &PassInput<'_>,
        bindings: &mut Bindings,
    ) -> Result<Self, String> {
        Self::compile_effect(share, files, input, bindings, false)
    }

    /// Compiles an effect pass with optional software-GL combo caps and verified stock
    /// shader optimizations.
    pub(crate) fn compile_effect(
        share: &mut Share,
        files: &Rc<Files>,
        input: &PassInput<'_>,
        bindings: &mut Bindings,
        software: bool,
    ) -> Result<Self, String> {
        let pair = share
            .shader(files, input.shader)
            .ok_or_else(|| format!("shader {} is not in the wallpaper or the assets", input.shader))?;

        // Resolve the textures first: which are bound decides combos.
        let slots =
            input.textures.len().max(pair.declared.samplers.iter().map(|s| s.slot + 1).max().unwrap_or(0));
        let mut textures: Vec<Option<TextureRef>> = Vec::with_capacity(slots);
        let mut bound = Vec::with_capacity(slots);
        for slot in 0..slots {
            let declared = pair.declared.samplers.iter().find(|s| s.slot == slot);
            let resolve = |share: &mut Share, name: &str| -> Option<TextureRef> {
                if name == "_rt_FullFrameBuffer" {
                    return Some(TextureRef::Background);
                }
                if name == "_rt_MipMappedFrameBuffer" {
                    return Some(TextureRef::Reflection);
                }
                if let Some(rest) = name.strip_prefix("_rt_imageLayerComposite_") {
                    // `<id>_a`: the picture of layer <id> after its effects.
                    return rest.split('_').next().and_then(|id| id.parse().ok()).map(TextureRef::Layer);
                }
                if name.starts_with("_rt_") || name.starts_with("_alias_") {
                    return input.buffers.iter().position(|b| b == name).map(TextureRef::Buffer);
                }
                let loaded =
                    if input.lazy { share.texture_lazy(files, name) } else { share.texture(files, name) };
                match loaded {
                    Ok(Loaded::Picture(texture)) => Some(TextureRef::Shared(texture)),
                    Ok(Loaded::Video(video)) => Some(TextureRef::Video(video)),
                    Err(why) => {
                        log::warn!("{why}");
                        None
                    }
                }
            };
            let chosen = match input.textures.get(slot).unwrap_or(&TextureChoice::Default) {
                TextureChoice::Previous => Some(TextureRef::Previous),
                TextureChoice::Buffer(index) => Some(TextureRef::Buffer(*index)),
                TextureChoice::Text(surface) => Some(TextureRef::Text(surface.clone())),
                TextureChoice::Named(name) => resolve(share, name),
                TextureChoice::Default => None,
            };
            bound.push(chosen.is_some());
            let chosen = chosen.or_else(|| {
                declared.and_then(|d| d.default.as_deref()).and_then(|name| resolve(share, name))
            });
            textures.push(chosen);
        }

        let mut combos = Combos::new();
        for combo in &pair.declared.combos {
            combos.insert(combo.name.clone(), combo.default);
        }
        for sampler in &pair.declared.samplers {
            if let Some(combo) = &sampler.combo
                && bound.get(sampler.slot).copied().unwrap_or(false)
            {
                combos.insert(combo.clone(), 1);
                // A mask brings every channel it holds: the editor paints them all, and
                // what is left unpainted holds the shader's own default.
                for component in &sampler.components {
                    combos.insert(component.clone(), 1);
                }
            }
        }
        for (slot, texture) in textures.iter().enumerate() {
            if let Some(TextureRef::Text(_)) = texture {
                // Rasterised text is one byte a pixel.
                combos.insert(format!("TEX{slot}FORMAT"), 9);
            }
            if let Some(TextureRef::Shared(texture)) = texture {
                combos.insert(format!("TEX{slot}FORMAT"), texture.format_code);
                if slot == 0 && texture.sprites.is_some() {
                    combos.insert("SPRITESHEET".to_owned(), 1);
                }
            }
        }
        for (name, value) in input.combos {
            combos.insert(name.clone(), *value);
        }
        // Shaders written before `g_Color4` take tint and alpha separately; both work.
        combos.entry("VERSION".to_owned()).or_insert(1);
        // A lit pass is written for the lights the scene has; an unlit one, or a scene
        // without lights, gets none.
        if bindings.lights > 0 && combos.get("LIGHTING").is_some_and(|on| *on != 0) {
            combos.insert("WEPAPER_LIGHTS".to_owned(), bindings.lights as i32);
        }
        // In a scene drawn in a high dynamic range, light and brightness may go past one.
        if bindings.hdr {
            combos.insert("HDR".to_owned(), 1);
        }

        apply_stock_optimizations(&pair, input, &mut combos, software);
        let mask_region = detect_mask_region(pair.fragment.stock, &combos, bindings.hdr);

        let program = share.program(&pair, &combos).map_err(|e| format!("shader {}: {e}", input.shader))?;

        let mut samplers = Vec::new();
        let mut feeds = Vec::new();
        let mut constants = Vec::new();
        let mut wants_audio = false;
        for uniform in &program.uniforms {
            if matches!(
                uniform.kind,
                glow::SAMPLER_2D | glow::SAMPLER_3D | glow::SAMPLER_CUBE | glow::SAMPLER_2D_SHADOW
            ) {
                let parsed = uniform.name.strip_prefix("g_Texture").and_then(|n| n.parse::<u32>().ok());
                let unit = parsed.unwrap_or(0);
                let prebound = parsed.is_some_and(|u| u < 16);
                let texture = textures
                    .get_mut(unit as usize)
                    .and_then(Option::take)
                    .unwrap_or_else(|| TextureRef::Shared(share.white()));
                samplers.push(((!prebound).then(|| uniform.clone()), unit, texture));
                continue;
            }
            let count = components(uniform.kind) * uniform.count.max(1) as usize;
            let base_name = uniform.name.strip_suffix("[0]").unwrap_or(&uniform.name);
            let feed = if let Some((_, slot)) = input.slots.iter().find(|(name, _)| *name == base_name) {
                Feed::Value(*slot)
            } else if let Some(feed) = builtin(&uniform.name) {
                wants_audio |= matches!(feed, Feed::Audio { .. });
                feed
            } else {
                let declared = pair.declared.uniforms.iter().find(|u| u.name == uniform.name);
                if let Some(key) = declared.and_then(|d| d.material.as_deref()) {
                    constants.push((key.to_owned(), feeds.len()));
                }
                let constant = declared
                    .and_then(|d| d.material.as_deref())
                    .and_then(|key| input.constants.iter().find(|(name, _)| name == key));
                match (constant, declared) {
                    (Some((_, value)), _) if value.is_driven() => {
                        let slot = bindings.value(value_floats(&value.value, count));
                        bindings.link_named(
                            value,
                            Slot::Value(slot),
                            declared.and_then(|d| d.material.as_deref()),
                        );
                        Feed::Value(slot)
                    }
                    (Some((_, value)), _) => Feed::Const(value_floats(&value.value, count)),
                    (None, Some(declared)) => Feed::Const(value_floats(&declared.default, count)),
                    (None, None) => Feed::Const(vec![0.0; count]),
                }
            };
            feeds.push((uniform.clone(), feed));
        }
        let wants_background = samplers.iter().any(|(_, _, source)| matches!(source, TextureRef::Background));
        let wants_reflection = samplers.iter().any(|(_, _, source)| matches!(source, TextureRef::Reflection));
        let uses_time = feeds.iter().any(|(_, feed)| matches!(feed, Feed::Time));
        let uses_daytime = feeds.iter().any(|(_, feed)| matches!(feed, Feed::Daytime));
        let uses_pointer =
            feeds.iter().any(|(_, feed)| matches!(feed, Feed::PointerPosition | Feed::ParallaxPosition));
        let has_spritesheet = samplers
            .iter()
            .any(|(_, _, source)| matches!(source, TextureRef::Shared(t) if t.sprites.is_some()));
        let has_video = samplers.iter().any(|(_, _, source)| matches!(source, TextureRef::Video(_)));
        Ok(Self {
            program,
            samplers,
            feeds,
            constants,
            wants_background,
            wants_audio,
            wants_reflection,
            uses_time,
            uses_daytime,
            uses_pointer,
            has_spritesheet,
            has_video,
            mask_region,
        })
    }
}

fn combo_on(combos: &Combos, name: &str) -> bool {
    combos.get(name).copied().unwrap_or(0) != 0
}

/// Whether `name` refers to a constant `0.0` (`util/black`) or `1.0` (`util/white`) stock texture.
fn is_unit_or_zero_texture_name(name: &str) -> bool {
    let norm = name.trim().replace('\\', "/");
    let norm = norm.trim_end_matches(".tex").trim_end_matches(".json");
    let norm = norm.strip_prefix("materials/").unwrap_or(norm);
    norm.eq_ignore_ascii_case("util/black") || norm.eq_ignore_ascii_case("util/white")
}

/// Whether texture `slot` resolves to a constant `0.0` or `1.0` phase texture (`0` or `2*PI`),
/// making `TIMEOFFSET` a mathematical identity for `sin`/`cos` phase offsets.
fn trivial_phase_slot(textures: &[TextureChoice], declared: &Declared, slot: usize) -> bool {
    match textures.get(slot).unwrap_or(&TextureChoice::Default) {
        TextureChoice::Named(name) => is_unit_or_zero_texture_name(name),
        TextureChoice::Default => declared
            .samplers
            .iter()
            .find(|s| s.slot == slot)
            .and_then(|s| s.default.as_deref())
            .is_none_or(is_unit_or_zero_texture_name),
        TextureChoice::Previous | TextureChoice::Buffer(_) | TextureChoice::Text(_) => false,
    }
}

/// Applies lossless stock-shader specializations (both CPU and GPU) and safe multi-tap
/// combo caps when running on software GL (`llvmpipe`).
fn apply_stock_optimizations(pair: &ShaderPair, input: &PassInput<'_>, combos: &mut Combos, software: bool) {
    match pair.fragment.stock {
        Some(StockShader::ShakeFrag { hoist, has_timeoffset_combo, .. }) => {
            let trivial_phase = trivial_phase_slot(input.textures, &pair.declared, 2);
            if has_timeoffset_combo && trivial_phase {
                combos.insert("TIMEOFFSET".to_owned(), 0);
            }
            if hoist
                && pair.vertex.stock == Some(StockShader::ShakeVert)
                && trivial_phase
                && !combo_on(combos, "AUDIOPROCESSING")
            {
                combos.insert("WEPAPER_SHAKE_HOIST".to_owned(), 1);
            }
        }
        Some(StockShader::PulseFrag { hoist: Some(variant), .. })
            if pair.vertex.stock == Some(StockShader::PulseVert) && !combo_on(combos, "AUDIOPROCESSING") =>
        {
            combos.insert("WEPAPER_PULSE_HOIST".to_owned(), variant as i32);
        }
        Some(StockShader::WaterWavesFrag { has_timeoffset_combo: true, .. })
            if trivial_phase_slot(input.textures, &pair.declared, 2) =>
        {
            combos.insert("TIMEOFFSET".to_owned(), 0);
        }
        Some(StockShader::BlurGaussianFrag) if pair.vertex.stock == Some(StockShader::BlurGaussianVert) => {
            combos.insert("WEPAPER_BLUR_PAIRED".to_owned(), 1);
        }
        _ => {}
    }

    if software {
        match pair.fragment.stock {
            Some(StockShader::ShineCastFrag) => {
                if let Some(samples) = combos.get_mut("SAMPLES") {
                    *samples = (*samples).min(1);
                }
            }
            Some(StockShader::GodRaysCastFrag) => {
                if let Some(samples) = combos.get_mut("SAMPLES") {
                    *samples = (*samples).min(0);
                }
            }
            Some(
                StockShader::BlurGaussianFrag
                | StockShader::BlurPairedGaussianFrag
                | StockShader::BlurRadialGaussianFrag,
            ) => {
                if let Some(kernel) = combos.get_mut("KERNEL")
                    && *kernel == 0
                {
                    *kernel = 1;
                }
            }
            _ => {}
        }
    }
}

/// Identifies verified local-mask identity shaders safe for no-op skip and scissored ping-pong.
fn detect_mask_region(stock: Option<StockShader>, combos: &Combos, hdr: bool) -> Option<MaskRegion> {
    match stock? {
        StockShader::WaterWavesFrag { mask_combo, .. } => {
            (!mask_combo || combo_on(combos, "MASK")).then_some(MaskRegion::NonZeroR(1))
        }
        StockShader::ShakeFrag { has_mask_combo, .. } => {
            if has_mask_combo && combo_on(combos, "MASK") {
                Some(MaskRegion::NonNeutralRgWithOpacity { flow: 1, opacity: 3 })
            } else {
                Some(MaskRegion::NonNeutralRg(1))
            }
        }
        StockShader::IrisFrag { always_mix } => (combo_on(combos, "MASK")
            && (always_mix || !combo_on(combos, "BACKGROUND")))
        .then_some(MaskRegion::NonZeroR(1)),
        StockShader::PulseFrag { has_mask: true, .. } => {
            (!hdr && combo_on(combos, "MASK")).then_some(MaskRegion::NonZeroR(2))
        }
        StockShader::FoliageSwayFrag => {
            (!combo_on(combos, "MODE") && combo_on(combos, "MASK")).then_some(MaskRegion::NonZeroR(1))
        }
        StockShader::WaterRippleFrag { mask_slot, mask_combo, has_specular } => {
            ((!mask_combo || combo_on(combos, "MASK")) && (!has_specular || !combo_on(combos, "SPECULAR")))
                .then_some(MaskRegion::NonZeroR(mask_slot))
        }
        StockShader::WaterFlowFrag => Some(MaskRegion::NonNeutralRg(1)),
        StockShader::CloudMotionFrag | StockShader::ShimmerFrag => {
            combo_on(combos, "MASK").then_some(MaskRegion::NonZeroR(1))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_trivial_phase_textures() {
        assert!(is_unit_or_zero_texture_name("util/black"));
        assert!(is_unit_or_zero_texture_name("util/white"));
        assert!(is_unit_or_zero_texture_name("materials/util/white.tex"));
        assert!(is_unit_or_zero_texture_name("UTIL\\BLACK.json"));
        assert!(!is_unit_or_zero_texture_name("masks/shake_phase_1234"));
    }

    #[test]
    fn detect_mask_region_respects_combo_and_hdr_guards() {
        let mut c = Combos::new();
        // iris: only identity when MASK=1 && BACKGROUND=0
        assert_eq!(detect_mask_region(Some(StockShader::IrisFrag { always_mix: false }), &c, false), None);
        c.insert("MASK".into(), 1);
        assert_eq!(
            detect_mask_region(Some(StockShader::IrisFrag { always_mix: false }), &c, false),
            Some(MaskRegion::NonZeroR(1))
        );
        c.insert("BACKGROUND".into(), 1);
        assert_eq!(detect_mask_region(Some(StockShader::IrisFrag { always_mix: false }), &c, false), None);

        // pulse: disabled under HDR
        let mut pc = Combos::new();
        pc.insert("MASK".into(), 1);
        assert_eq!(
            detect_mask_region(Some(StockShader::PulseFrag { hoist: None, has_mask: true }), &pc, false),
            Some(MaskRegion::NonZeroR(2))
        );
        assert_eq!(
            detect_mask_region(Some(StockShader::PulseFrag { hoist: None, has_mask: true }), &pc, true),
            None
        );

        // shake: flow alone vs flow + opacity mask
        let empty = Combos::new();
        let shake_stock =
            Some(StockShader::ShakeFrag { hoist: true, has_timeoffset_combo: true, has_mask_combo: true });
        assert_eq!(detect_mask_region(shake_stock, &empty, false), Some(MaskRegion::NonNeutralRg(1)));
        assert_eq!(
            detect_mask_region(shake_stock, &pc, false),
            Some(MaskRegion::NonNeutralRgWithOpacity { flow: 1, opacity: 3 })
        );

        // waterripple: respects SPECULAR=1 and legacy mask slot 2
        let mut wc = Combos::new();
        wc.insert("SPECULAR".into(), 1);
        assert_eq!(
            detect_mask_region(
                Some(StockShader::WaterRippleFrag { mask_slot: 2, mask_combo: false, has_specular: true }),
                &empty,
                false,
            ),
            Some(MaskRegion::NonZeroR(2))
        );
        assert_eq!(
            detect_mask_region(
                Some(StockShader::WaterRippleFrag { mask_slot: 2, mask_combo: false, has_specular: true }),
                &wc,
                false,
            ),
            None
        );
    }
}
