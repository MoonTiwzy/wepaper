//! The wepaper engine: a wallpaper folder in, frames out.
//!
//! The crate is laid out along the path a wallpaper takes:
//!
//! - [`read`]: bytes on disk become data (archives, layered files, textures).
//! - [`doc`]: JSON documents become typed values (project, scene, material, effect).
//! - [`glsl`]: the shader dialect becomes GLSL 330.
//! - [`gpu`]: OpenGL: the context, textures, programs, pooled render targets.
//! - [`share`]: the cache every playing wallpaper draws its resources from.
//! - [`scene`]: a scene becomes layers and passes, and a frame is drawn.
//! - [`video`]: libmpv decodes video straight into our textures.
//! - [`audio`]: sound layers, and the spectrum of what the system plays.
//! - [`particles`]: particle systems, simulated on the CPU.
//! - [`post`]: output shaders run over the finished frame.
//! - `script`: SceneScript, behind the `script` feature.
//!
//! Nothing here knows about Wayland or the control protocol; the `wepaper` binary
//! brings those.
//!
//! ```no_run
//! use wepaper_engine::gpu::{Context, Target, TextureFormat};
//! use wepaper_engine::{Engine, Options, Viewport, scene::FrameInput};
//!
//! let context = Context::headless(None)?;
//! let mut engine = Engine::new(context.gl(), Options::default())?;
//! let mut wallpaper = engine.load("3566329932".as_ref(), Viewport { width: 1920, height: 1080 }, &[])?;
//! let frame = Target::new(context.gl(), 1920, 1080, TextureFormat::Rgba8)?;
//! wallpaper.draw(&mut engine, &FrameInput { time: 2.0, ..Default::default() }, Some(frame.framebuffer()), (1920, 1080), true);
//! let rgba = frame.read_rgba();
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

pub mod audio;
pub mod doc;
pub mod glsl;
pub mod gpu;
pub mod locate;
pub mod math;
pub mod particles;
pub mod post;
pub mod read;
pub mod scene;
#[cfg(feature = "script")]
pub mod script;
pub mod share;
pub mod video;

use std::path::{Path, PathBuf};
use std::rc::Rc;

use wepaper_json::Value;

use doc::{Kind, Project};
use gpu::{Gl, GpuError, Mesh, Program, Sampling, TargetPool, Texture, TextureFormat, Uniform};
use read::{Archive, Files};
pub use scene::SceneActivity;
use scene::{FrameInput, PropertyValue, SceneInstance};
use share::Share;
pub use video::DirectDmaBuf;
use video::VideoInstance;

/// Why a wallpaper did not load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadError(pub String);

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LoadError {}

impl From<GpuError> for LoadError {
    fn from(error: GpuError) -> Self {
        Self(error.to_string())
    }
}

/// The size, in pixels, a wallpaper is drawn at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Viewport {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// How a wallpaper fills an output of another shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Fill {
    /// Fill the output, cropping what does not fit.
    #[default]
    Cover,
    /// Show all of it, with bars.
    Contain,
    /// Fill the output, distorting.
    Stretch,
}

impl Fill {
    /// The fill a name stands for: `cover`, `contain`, `stretch`.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "cover" | "crop" | "fill" => Some(Fill::Cover),
            "contain" | "fit" => Some(Fill::Contain),
            "stretch" => Some(Fill::Stretch),
            _ => None,
        }
    }

    /// The name used in the config and the protocol.
    pub fn name(self) -> &'static str {
        match self {
            Fill::Cover => "cover",
            Fill::Contain => "contain",
            Fill::Stretch => "stretch",
        }
    }
}

/// Which part of a wallpaper an output shows, on top of its [`Fill`]: the picture
/// enlarged about the output's middle and moved. It is the wallpaper that is framed,
/// not its finished frame: what the fill cropped away comes into view, at the
/// output's own sharpness, and past the wallpaper's edge there is its background.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    /// 1 as the fill has it, 2 twice as large, 0.5 half as large.
    pub zoom: f32,
    /// Moved right and up, in widths and heights of the output.
    pub shift: [f32; 2],
}

impl Default for Frame {
    fn default() -> Self {
        Self { zoom: 1.0, shift: [0.0, 0.0] }
    }
}

impl Frame {
    /// The framing as a transform of what a projection made: it goes in front of the
    /// projection, flat or in perspective, and what is moved into view is not clipped.
    pub fn matrix(&self) -> math::Mat4 {
        let mut m = math::Mat4::IDENTITY;
        m.0[0] = self.zoom;
        m.0[5] = self.zoom;
        m.0[12] = self.shift[0] * 2.0;
        m.0[13] = self.shift[1] * 2.0;
        m
    }
}

/// A playing wallpaper of any kind the engine draws itself.
pub enum Wallpaper {
    /// A scene.
    Scene(Box<SceneInstance>),
    /// A video.
    Video(Box<VideoInstance>),
}

impl Wallpaper {
    /// The wallpaper's `project.json`.
    pub fn project(&self) -> &Project {
        match self {
            Wallpaper::Scene(scene) => scene.project(),
            Wallpaper::Video(video) => video.project(),
        }
    }

    /// Advances the wallpaper simulation once for `input` (for scenes; returns `0.0` for videos).
    ///
    /// Multiple outputs sharing one scene call [`step`](Self::step) once and then
    /// [`draw_stepped`](Self::draw_stepped) per output.
    pub fn step(&mut self, engine: &mut Engine, input: &FrameInput) -> f32 {
        match self {
            Wallpaper::Scene(scene) => scene.step(engine, input),
            Wallpaper::Video(_) => 0.0,
        }
    }

    /// Draws an already-stepped wallpaper into `to` (`None`: the current surface) of `size`.
    /// Does not call `engine.end_frame()`; the caller calls [`Engine::end_frame`] once per round.
    pub fn draw_stepped(
        &mut self,
        engine: &mut Engine,
        input: &FrameInput,
        to: Option<glow::Framebuffer>,
        size: (u32, u32),
        force: bool,
    ) -> bool {
        match self {
            Wallpaper::Scene(scene) => {
                scene.draw(engine, input, to, size);
                true
            }
            Wallpaper::Video(video) => video.draw(engine, to, size, force),
        }
    }

    /// Draws the frame for `input` into `to` (`None`: the current surface) of `size`.
    ///
    /// Returns whether anything was drawn: a video draws only when it has a new
    /// frame, unless `force` says the destination's contents are gone.
    pub fn draw(
        &mut self,
        engine: &mut Engine,
        input: &FrameInput,
        to: Option<glow::Framebuffer>,
        size: (u32, u32),
        force: bool,
    ) -> bool {
        match self {
            Wallpaper::Scene(scene) => {
                scene.render(engine, input, to, size);
                true
            }
            Wallpaper::Video(video) => video.draw(engine, to, size, force),
        }
    }

    /// What keeps this wallpaper drawing so outputs can idle at 0 FPS when static.
    pub fn activity(&self, engine: &Engine) -> SceneActivity {
        match self {
            Wallpaper::Scene(scene) => scene.activity(engine),
            Wallpaper::Video(_) => SceneActivity { video: true, ..SceneActivity::default() },
        }
    }

    /// Evicts GPU textures held by this wallpaper (Tier-3 deep pause); textures
    /// re-upload transparently on the next visible draw.
    pub fn evict_textures(&mut self) {
        match self {
            Wallpaper::Scene(scene) => scene.evict_all_textures(),
            Wallpaper::Video(video) => {
                video.stream().borrow_mut().trim_paused();
            }
        }
    }

    /// The video's announced native size, when this is a video wallpaper.
    pub fn native_size(&self) -> Option<(u32, u32)> {
        match self {
            Wallpaper::Video(video) => video.native_size(),
            Wallpaper::Scene(_) => None,
        }
    }

    /// The video's rendered size (after `max_width` capping), when this is a video wallpaper.
    pub fn video_size(&self) -> Option<(u32, u32)> {
        match self {
            Wallpaper::Video(video) => video.video_size(),
            Wallpaper::Scene(_) => None,
        }
    }

    /// Whether this wallpaper is backed by an active Vulkan Video stream supporting
    /// zero-GL direct `zwp_linux_dmabuf_v1` presentation.
    pub fn has_vulkan_dmabuf(&self) -> bool {
        match self {
            Wallpaper::Video(video) => video.has_vulkan_dmabuf(),
            Wallpaper::Scene(_) => false,
        }
    }

    /// Polls a Vulkan Video wallpaper for a zero-GL direct DMA-BUF frame.
    ///
    /// Each `Some(buf)` must be paired with [`release_direct_token`](Self::release_direct_token).
    pub fn poll_direct_dmabuf(&mut self, force_redraw: bool) -> Option<DirectDmaBuf> {
        match self {
            Wallpaper::Video(video) => video.poll_direct_dmabuf(force_redraw),
            Wallpaper::Scene(_) => None,
        }
    }

    /// Releases a previously acquired direct DMA-BUF lease token once Wayland finishes
    /// scanning out its `wl_buffer`.
    pub fn release_direct_token(&mut self, token: u64) {
        if let Wallpaper::Video(video) = self {
            video.release_direct_token(token);
        }
    }

    /// Transitions a Vulkan Video wallpaper from direct Wayland DMA-BUF presentation back
    /// to OpenGL rendering so the next [`draw`](Self::draw) imports cleanly into GL.
    pub fn flush_direct_to_gl(&mut self) {
        if let Wallpaper::Video(video) = self {
            video.flush_direct_to_gl();
        }
    }

    /// Drains destroyed Vulkan `OutputRing` DMA-BUF `buffer_id`s so Wayland's
    /// `DmabufBufferCache` can promptly destroy orphaned `wl_buffer`s.
    pub fn take_evicted_dmabuf_ids(&mut self) -> Vec<u64> {
        match self {
            Wallpaper::Video(video) => video.take_evicted_dmabuf_ids(),
            Wallpaper::Scene(_) => Vec::new(),
        }
    }

    /// Stable identity of the underlying shared video stream (`Rc::as_ptr` as `usize`)
    /// for `Wallpaper::Video`, or `None` for scenes.
    pub fn video_stream_id(&self) -> Option<usize> {
        match self {
            Wallpaper::Video(video) => Some(Rc::as_ptr(video.stream()) as usize),
            Wallpaper::Scene(_) => None,
        }
    }

    /// Whether the wallpaper needs a frame every display refresh (a scene), or only
    /// when its source has a new one (a video).
    pub fn animates(&self) -> bool {
        matches!(self, Wallpaper::Scene(_))
    }

    /// Changes how the wallpaper fills an output of another shape.
    pub fn set_fill(&mut self, fill: Fill) {
        match self {
            Wallpaper::Scene(scene) => scene.set_fill(fill),
            Wallpaper::Video(video) => video.set_fill(fill),
        }
    }

    /// Changes which part of the wallpaper the output shows, on top of its fill.
    pub fn set_frame(&mut self, frame: Frame) {
        match self {
            Wallpaper::Scene(scene) => scene.set_frame(frame),
            Wallpaper::Video(video) => video.set_frame(frame),
        }
    }

    /// Sets how fast what plays on its own clock plays: a video. A scene plays at the
    /// speed of the time it is drawn for.
    pub fn set_rate(&mut self, rate: f32) {
        if let Wallpaper::Video(video) = self {
            video.set_rate(rate);
        }
    }

    /// Pauses or resumes what plays on its own clock (videos, sound).
    pub fn set_paused(&mut self, paused: bool) {
        match self {
            Wallpaper::Scene(scene) => scene.set_paused(paused),
            Wallpaper::Video(video) => video.set_paused(paused),
        }
    }

    /// Whether the wallpaper reads the audio spectrum.
    pub fn wants_audio(&self) -> bool {
        matches!(self, Wallpaper::Scene(scene) if scene.wants_audio())
    }

    /// Why the wallpaper stopped showing anything, when it did: a video that cannot be
    /// played. `None` while it plays.
    pub fn failure(&self) -> Option<&'static str> {
        match self {
            Wallpaper::Video(video) if video.failed() => Some("the video cannot be played"),
            _ => None,
        }
    }

    /// Whether the wallpaper has scripts that show what the system's media player
    /// is on, so that somebody has to follow it.
    pub fn wants_media(&self) -> bool {
        matches!(self, Wallpaper::Scene(scene) if scene.wants_media())
    }

    /// Switches the wallpaper's own sound on or off and sets its volume (0 to 100).
    /// When `on` is `false` or `volume <= 0.0`, audio decoding on a video stream is also
    /// switched off so muted or zero-volume outputs do not keep an audio decoder alive.
    pub fn set_sound(&mut self, on: bool, volume: f32) {
        match self {
            Wallpaper::Scene(scene) => scene.set_sound(on, volume),
            Wallpaper::Video(video) => {
                let audible = on && volume.is_finite() && volume > 0.0;
                if audible {
                    video.set_volume(volume);
                    video.set_audio(true);
                } else {
                    video.set_audio(false);
                    video.set_volume(0.0);
                }
            }
        }
    }

    /// The current values of the user properties.
    pub fn properties(&self) -> Vec<PropertyValue> {
        match self {
            Wallpaper::Scene(scene) => scene.properties(),
            Wallpaper::Video(_) => Vec::new(),
        }
    }

    /// Sets a user property.
    pub fn set_property(&mut self, name: &str, value: &Value) {
        if let Wallpaper::Scene(scene) = self {
            scene.set_property(name, value);
        }
    }

    /// A snapshot of everything about the playing wallpaper that can be read by path.
    pub fn tree(&self) -> Value {
        match self {
            Wallpaper::Scene(scene) => scene.tree(),
            Wallpaper::Video(_) => wepaper_json::obj! {},
        }
    }

    /// Changes the value at `path`, relative to the wallpaper.
    pub fn edit(&mut self, path: &[&str], value: &Value) -> Result<(), String> {
        match self {
            Wallpaper::Scene(scene) => scene.edit(path, value),
            Wallpaper::Video(_) => Err("a video wallpaper has nothing to set".to_owned()),
        }
    }
}

/// What an engine is set up with.
#[derive(Debug, Clone)]
pub struct Options {
    /// Wallpaper Engine's `assets` folder; found in Steam when not given.
    pub assets: Option<PathBuf>,
    /// Where compiled programs and prepared videos are kept between runs.
    pub cache_dir: Option<PathBuf>,
    /// Textures larger than this on a side are loaded from a smaller level; 0 selects auto.
    pub max_texture_side: u32,
    /// Allow HDR (`R11F_G11F_B10F` / `RGBA16F`) scene pipelines (`None`: `!gl.caps().software`).
    pub allow_hdr: Option<bool>,
    /// Allow scene bloom and HDR bloom (`None`: `!gl.caps().software`).
    pub allow_bloom: Option<bool>,
    /// Intermediate effect target resolution scale (`None`: `0.5` on software GL, `1.0` on GPU).
    pub effect_scale: Option<f32>,
    /// Compress large decoded color textures to S3TC DXT1/DXT5 on hardware GPUs (default `true`).
    pub compress_textures: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            assets: None,
            cache_dir: None,
            max_texture_side: 0,
            allow_hdr: None,
            allow_bloom: None,
            effect_scale: None,
            compress_textures: true,
        }
    }
}

/// The engine: the GPU handle with everything shared between playing wallpapers.
pub struct Engine {
    pub(crate) gl: Gl,
    pub(crate) share: Share,
    pub(crate) pool: TargetPool,
    pub(crate) fullscreen: Mesh,
    pub(crate) white_tex: Texture,
    pub(crate) blit: Program,
    pub(crate) blit_transform: Option<Uniform>,
    pub(crate) blit_alpha: Option<Uniform>,
    pub(crate) listener: audio::Listener,
    pub(crate) media: audio::Media,
    pub(crate) allow_hdr: bool,
    pub(crate) allow_bloom: bool,
    pub(crate) effect_scale: f32,
    assets: Option<PathBuf>,
}

const BLIT_VERTEX: &str = "#version 330 core\nin vec3 a_Position;\nin vec2 a_TexCoord;\nout vec2 v_TexCoord;\nuniform mat4 u_Transform;\n\
                           void main() { v_TexCoord = a_TexCoord; gl_Position = u_Transform * vec4(a_Position, 1.0); }\n";
const BLIT_FRAGMENT: &str = "#version 330 core\nin vec2 v_TexCoord;\nout vec4 color;\nuniform sampler2D u_Texture;\nuniform float u_Alpha;\n\
                             void main() { color = texture(u_Texture, v_TexCoord); color.a *= u_Alpha; }\n";

impl Engine {
    /// An engine on the context `gl` belongs to.
    pub fn new(gl: &Gl, options: Options) -> Result<Self, LoadError> {
        gl.set_cache_dir(options.cache_dir.as_ref().map(|dir| dir.join("programs")));
        let software = gl.caps().software;
        let mut share = Share::new(gl);
        share.max_texture_side = options.max_texture_side;
        share.compress_textures = options.compress_textures;
        if let Some(dir) = &options.cache_dir {
            share.video_dir = dir.join("video");
            share.videos.cache = Some(dir.join("video"));
        }
        let _ = share.white();
        let white_tex = Texture::from_levels(
            gl,
            TextureFormat::Rgba8,
            &[(1, 1, &[255, 255, 255, 255])],
            Sampling::default(),
        )?;
        let blit =
            Program::link_uncached(gl, BLIT_VERTEX, BLIT_FRAGMENT).map_err(|e| LoadError(e.to_string()))?;
        let mut blit_transform = None;
        let mut blit_alpha = None;
        blit.bind();
        for uniform in &blit.uniforms {
            match uniform.name.as_str() {
                "u_Transform" => blit_transform = Some(uniform.clone()),
                "u_Alpha" => blit_alpha = Some(uniform.clone()),
                "u_Texture" => blit.set_sampler(uniform, 0),
                _ => {}
            }
        }
        let allow_hdr = options.allow_hdr.unwrap_or(!software);
        let allow_bloom = options.allow_bloom.unwrap_or(!software);
        let effect_scale = options.effect_scale.unwrap_or(if software { 0.5 } else { 1.0 }).clamp(0.25, 1.0);
        Ok(Self {
            gl: gl.clone(),
            pool: TargetPool::new(gl),
            fullscreen: Mesh::fullscreen(gl)?,
            blit,
            blit_transform,
            blit_alpha,
            white_tex,
            share,
            listener: audio::Listener::new(),
            media: audio::Media::default(),
            allow_hdr,
            allow_bloom,
            effect_scale,
            assets: options.assets.or_else(locate::assets),
        })
    }

    /// The GPU handle.
    pub fn gl(&self) -> &Gl {
        &self.gl
    }

    /// The shared resource cache (textures, shaders, videos, fonts).
    pub fn share(&self) -> &Share {
        &self.share
    }

    /// Mutable access to the shared resource cache.
    pub fn share_mut(&mut self) -> &mut Share {
        &mut self.share
    }

    /// Mutable access to the shared render-target pool (for daemon staging / ghost targets).
    pub fn pool(&mut self) -> &mut TargetPool {
        &mut self.pool
    }

    /// Updates the explicit maximum texture side live (`0` selects automatic output-based capping).
    pub fn set_max_texture_side(&mut self, max_side: u32) {
        self.share.max_texture_side = max_side;
    }

    /// Updates the automatic maximum texture side used when `max_texture_side == 0`.
    pub fn set_auto_max_texture_side(&mut self, max_side: u32) {
        self.share.auto_max_texture_side = max_side;
    }

    /// Updates whether decoded color textures use S3TC GPU compression on hardware GPUs.
    pub fn set_compress_textures(&mut self, compress: bool) {
        self.share.compress_textures = compress;
    }

    /// Advances `wallpaper` simulation once for `input` (shared across multi-output draws).
    pub fn step_wallpaper(&mut self, wallpaper: &mut Wallpaper, input: &FrameInput) -> f32 {
        wallpaper.step(self, input)
    }

    /// Draws an already-stepped `wallpaper` into `to` (`None`: the current surface) of `size`.
    /// Call [`end_frame`](Self::end_frame) once per render round after all outputs are drawn.
    pub fn draw_wallpaper(
        &mut self,
        wallpaper: &mut Wallpaper,
        input: &FrameInput,
        to: Option<glow::Framebuffer>,
        size: (u32, u32),
        force: bool,
    ) -> bool {
        wallpaper.draw_stepped(self, input, to, size, force)
    }

    /// Advances the render-target pool's frame counter and evicts stale/over-budget idle buffers.
    /// Call once per daemon render round rather than once per output.
    pub fn end_frame(&mut self) {
        self.pool.end_frame();
    }

    /// The white 1x1 texture as a plain texture.
    pub(crate) fn white(&self) -> &Texture {
        &self.white_tex
    }

    /// Opens a wallpaper folder: its project and its files stacked on the stock assets.
    pub fn open(&self, wallpaper: &Path) -> Result<(Files, Project), LoadError> {
        let dir = locate::wallpaper(&wallpaper.to_string_lossy())
            .ok_or_else(|| LoadError(format!("no such wallpaper: {}", wallpaper.display())))?;
        let text = std::fs::read(dir.join("project.json"))
            .map_err(|e| LoadError(format!("{}: {e}", dir.join("project.json").display())))?;
        let document = wepaper_json::parse(&String::from_utf8_lossy(&text))
            .map_err(|e| LoadError(format!("project.json: {e}")))?;
        let project = Project::parse(&document);
        let mut files = Files::new();
        match &self.assets {
            Some(assets) => files.mount_dir(assets.clone()),
            None if project.kind == Kind::Scene => {
                return Err(LoadError("Wallpaper Engine's assets were not found: install it in Steam, or name the folder with --assets".to_owned()));
            }
            None => {}
        }
        files.mount_dir(dir.clone());
        let package = dir.join("scene.pkg");
        if package.is_file() {
            files.mount_archive(
                Archive::open(&package).map_err(|e| LoadError(format!("{}: {e}", package.display())))?,
            );
        }
        Ok((files, project))
    }

    /// Loads a scene wallpaper for an output of `viewport`, with the user's property `values`.
    pub fn load_scene(
        &mut self,
        wallpaper: &Path,
        viewport: Viewport,
        values: &[(String, Value)],
    ) -> Result<SceneInstance, LoadError> {
        let (files, project) = self.open(wallpaper)?;
        if project.kind != Kind::Scene {
            return Err(LoadError(format!(
                "{} is a {} wallpaper, not a scene",
                wallpaper.display(),
                project.kind.name()
            )));
        }
        if self.share.auto_max_texture_side == 0 {
            self.share.auto_max_texture_side = viewport.width.max(viewport.height).max(1024);
        }
        let scene = SceneInstance::build(self, Rc::new(files), project, viewport, values)?;
        self.share.sweep();
        Ok(scene)
    }

    /// Loads a wallpaper of any kind the engine draws: a scene or a video. A preset
    /// (property values for another wallpaper) plays that wallpaper with its values
    /// under the user's.
    pub fn load(
        &mut self,
        wallpaper: &Path,
        viewport: Viewport,
        values: &[(String, Value)],
    ) -> Result<Wallpaper, LoadError> {
        let (files, project) = self.open(wallpaper)?;
        match project.kind {
            Kind::Preset => {
                let dependency = project.dependency.as_deref().ok_or_else(|| {
                    LoadError("the preset does not say which wallpaper it is for".to_owned())
                })?;
                let target = locate::wallpaper(dependency).ok_or_else(|| {
                    LoadError(format!("the preset is for wallpaper {dependency}, which is not installed"))
                })?;
                if self.open(&target)?.1.kind == Kind::Preset {
                    return Err(LoadError("a preset of a preset".to_owned()));
                }
                // A file a preset names is the preset's own, beside it.
                let own = |value: &Value| {
                    value
                        .as_str()
                        .map(|file| wallpaper.join(file))
                        .filter(|file| file.is_file())
                        .map(|file| Value::from(file.to_string_lossy().into_owned()))
                };
                let mut merged: Vec<(String, Value)> = project
                    .preset
                    .members()
                    .map(|(name, value)| (name.to_owned(), own(value).unwrap_or_else(|| value.clone())))
                    .collect();
                merged.extend(values.iter().cloned());
                self.load(&target, viewport, &merged)
            }
            Kind::Scene => {
                if self.share.auto_max_texture_side == 0 {
                    self.share.auto_max_texture_side = viewport.width.max(viewport.height).max(1024);
                }
                let scene = SceneInstance::build(self, Rc::new(files), project, viewport, values)?;
                self.share.sweep();
                Ok(Wallpaper::Scene(Box::new(scene)))
            }
            Kind::Video => {
                let dir = locate::wallpaper(&wallpaper.to_string_lossy())
                    .ok_or_else(|| LoadError(format!("no such wallpaper: {}", wallpaper.display())))?;
                let stream = self
                    .share
                    .videos
                    .open(&dir.join(&project.file), true)
                    .map_err(|e| LoadError(e.to_string()))?;
                Ok(Wallpaper::Video(Box::new(VideoInstance::new(project, stream))))
            }
            other => Err(LoadError(format!("{} wallpapers are not drawn by the engine", other.name()))),
        }
    }

    /// Brings the audio spectrum up to date, once per round of drawing. `wanted` is
    /// whether anything shown reads it; while nothing does, nothing listens.
    pub fn listen(&mut self, wanted: bool, dt: f32) {
        self.listener.update(wanted, dt);
    }

    /// Brings what the system's media players are on up to date, once per round of
    /// drawing. `wanted` is whether anything shown has scripts that hear of it; while
    /// nothing does, the players are not followed.
    pub fn follow_media(&mut self, wanted: bool) {
        self.media.update(wanted);
    }

    /// Whether the system's sound is being recorded for the spectrum right now.
    pub fn listening(&self) -> bool {
        self.listener.listening()
    }

    /// The videos being played, and how new ones are.
    pub fn videos(&mut self) -> &mut video::VideoHub {
        &mut self.share.videos
    }

    /// Frees what is held only for reuse: idle buffers and dead cache entries.
    pub fn trim(&mut self) {
        self.pool.trim();
        self.share.sweep();
    }

    /// The most effect buffers that were in use at once.
    pub fn peak_buffers(&self) -> usize {
        self.pool.peak_lent
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_goes_in_front_of_any_projection() {
        assert_eq!(Frame::default().matrix(), math::Mat4::IDENTITY);
        // A flat scene 1920x1080 on a square output, covering it: the sides are cropped.
        let cover = math::Mat4::orthographic(420.0, 1500.0, 0.0, 1080.0, -1.0, 1.0);
        let left_edge = [0.0, 540.0, 0.0];
        assert!(cover.transform_point(left_edge)[0] < -1.0, "cropped away");
        // Moved right by 0.4 of the output, the scene's left edge is inside it.
        let framed = Frame { zoom: 1.0, shift: [0.4, 0.0] }.matrix().mul(&cover);
        let at = framed.transform_point(left_edge);
        assert!((at[0] - (cover.transform_point(left_edge)[0] + 0.8)).abs() < 1e-5 && at[0] > -1.0);
        // Half as large about the middle: the whole width fits.
        let small = Frame { zoom: 0.5, shift: [0.0, 0.0] }.matrix().mul(&cover);
        assert!(small.transform_point(left_edge)[0] > -1.0);
        assert!((small.transform_point([960.0, 540.0, 0.0])[0]).abs() < 1e-5, "the middle stays");
        // In perspective the move is the same on the screen at every depth.
        let lens = math::Mat4::perspective(1.0, 1.0, 0.1, 100.0);
        let moved = Frame { zoom: 1.0, shift: [0.25, -0.25] }.matrix().mul(&lens);
        for depth in [-1.0, -50.0] {
            let (before, after) =
                (lens.transform_point([0.3, 0.2, depth]), moved.transform_point([0.3, 0.2, depth]));
            assert!((after[0] - before[0] - 0.5).abs() < 1e-5 && (after[1] - before[1] + 0.5).abs() < 1e-5);
        }
    }
}
