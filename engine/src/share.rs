//! The resource cache every wallpaper instance draws from.
//!
//! Textures, compiled programs and shader sources are loaded once per process and
//! handed out by reference. An instance holds what it uses; when the last holder
//! goes, the resource goes. A wallpaper shown on three outputs is three instances
//! over one set of textures.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use crate::glsl::{Combos, Declared, Source, Stage};
use crate::gpu::{CompiledShader, Gl, Mesh, Program, ProgramError, Sampling, Texture, TextureFormat};
use crate::read::picture::{DecodedPicture, PictureFormat, PictureSwizzle};
use crate::read::puppet::Puppet;
use crate::read::{
    FNV_SEED, FileHandle, Files, MipData, PixelFormat, SpriteSheet, TextureFile, fnv, picture,
};
use crate::video::{SharedVideo, VideoHub};

/// Minimum texture side (in pixels) for online GPU S3TC/RGTC compression.
const COMPRESS_MIN_SIDE: u32 = 256;

/// Swizzle for grayscale stored in `R8`: `(r, r, r, 1)`.
const SWIZZLE_GRAY: [u32; 4] = [glow::RED, glow::RED, glow::RED, glow::ONE];
/// Swizzle for white+alpha masks stored in `R8`: `(1, 1, 1, r)`.
const SWIZZLE_WHITE_ALPHA: [u32; 4] = [glow::ONE, glow::ONE, glow::ONE, glow::RED];
/// Swizzle for grayscale+alpha stored in `RG8`: `(r, r, r, g)`.
const SWIZZLE_GRAY_ALPHA: [u32; 4] = [glow::RED, glow::RED, glow::RED, glow::GREEN];
/// Swizzle for opaque two-channel flow/direction maps stored in `RG8`: `(r, g, 0, 1)`.
const SWIZZLE_RG_OPAQUE: [u32; 4] = [glow::RED, glow::GREEN, glow::ZERO, glow::ONE];

/// Empty normalized rect (`u0 >= u1 || v0 >= v1`) signaling an all-neutral / all-zero no-op mask.
const EMPTY_MASK_RECT: [f32; 4] = [1.0, 1.0, 0.0, 0.0];

/// Active normalized picture-space `[u0, v0, u1, v1]` regions of a mask texture,
/// padded by `+2` texels and clamped to `[0.0, 1.0]`.
///
/// - `Some([1.0, 1.0, 0.0, 0.0])` (empty rect, `u0 >= u1 || v0 >= v1`) means every texel in
///   the valid picture region is zero / neutral (the effect pass is a no-op).
/// - `None` means the active region is unknown (pre-compressed `.tex`, spritesheet, volume
///   texture, or a deferred lazy texture not yet uploaded).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MaskBounds {
    /// Bounding rect of texels with sampled `R != 0`.
    pub nonzero_r: Option<[f32; 4]>,
    /// Bounding rect of texels with sampled `|R - 127| > 1 || |G - 127| > 1`.
    pub non_neutral_rg: Option<[f32; 4]>,
}

/// Active upload parameters passed to on-demand lazy texture loading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextureBudget {
    /// Maximum side in pixels (`u32::MAX` for uncapped).
    pub max_side: u32,
    /// Additional mip levels to skip on top of `max_side` (0 = full selected mip).
    pub mip_bias: usize,
    /// Whether to ask hardware GPUs to S3TC-compress large decoded color textures.
    pub compress_textures: bool,
}

/// Where a deferred or evicted texture reloads its pixels from on first visible use.
enum TextureSource {
    Container { files: Rc<Files>, path: String },
    UserFile(PathBuf),
}

/// A texture with what shaders and layers need to know about it.
///
/// For initially hidden layers, only the container header is read at scene build time
/// and pixel decode/upload happens on first visible draw. On Tier-3 deep pause, GPU
/// texture handles can be evicted back to `None` and re-uploaded transparently on resume.
pub struct SharedTexture {
    /// The uploaded GPU texture, or `None` while deferred or evicted.
    texture: RefCell<Option<Texture>>,
    /// The stored size and the size of the picture inside it (mip 0).
    pub resolution: [f32; 4],
    /// Its frames, when it is animated.
    pub sprites: Option<SpriteSheet>,
    /// The format's number in the shaders' `TEXnFORMAT` combos.
    pub format_code: i32,
    /// Normalized picture-space bounds of active mask texels (populated upon pixel upload).
    pub mask_bounds: Cell<MaskBounds>,
    /// Backing source for lazy upload and post-eviction reload (`None` for built-in white).
    source: Option<TextureSource>,
    /// Last scene time (`input.time`) when this texture was bound for drawing.
    last_used: Cell<f64>,
    /// Set if an on-demand upload failed so we do not retry and spam logs every frame.
    failed: Cell<bool>,
}

impl SharedTexture {
    /// Whether the texture currently holds a live GPU object.
    pub fn is_uploaded(&self) -> bool {
        self.texture.borrow().is_some()
    }

    /// Drops the GPU texture handle (preserving metadata & backing source for reload).
    pub fn evict(&self) {
        if self.source.is_some() {
            *self.texture.borrow_mut() = None;
        }
    }

    /// Drops the GPU texture handle if it has not been drawn for at least `max_age` seconds.
    pub fn evict_if_idle(&self, now: f64, max_age: f64) {
        if self.source.is_none() || self.texture.borrow().is_none() {
            return;
        }
        let last = self.last_used.get();
        if last > 0.0 && now - last > max_age {
            *self.texture.borrow_mut() = None;
        }
    }

    /// Returns the live GL texture handle, uploading on demand if deferred or evicted.
    pub(crate) fn raw_or_upload(
        &self,
        gl: &Gl,
        budget: TextureBudget,
        now: f64,
        white: &Texture,
    ) -> glow::Texture {
        if let Some(tex) = self.texture.borrow().as_ref() {
            self.last_used.set(now);
            return tex.raw();
        }
        if self.failed.get() {
            return white.raw();
        }
        let uploaded = match &self.source {
            Some(TextureSource::Container { files, path }) => upload_from_files(gl, files, path, budget),
            Some(TextureSource::UserFile(path)) => {
                upload_user_file(gl, path, budget).map(|(tex, _, bounds)| (tex, bounds))
            }
            None => return white.raw(),
        };
        match uploaded {
            Ok((tex, bounds)) => {
                let raw = tex.raw();
                *self.texture.borrow_mut() = Some(tex);
                self.mask_bounds.set(bounds);
                self.last_used.set(now);
                raw
            }
            Err(why) => {
                self.failed.set(true);
                log::warn!("lazy texture upload failed: {why}");
                white.raw()
            }
        }
    }
}

/// A puppet and its mesh on the GPU, shared by every layer that is warped with it.
pub struct SharedPuppet {
    /// The puppet as read: its bones and animations (CPU mesh geometry dropped after GPU upload).
    pub puppet: Puppet,
    /// Its mesh, in place of an image's quad: texture coordinates across the picture,
    /// as a layer's own buffers are laid out.
    pub mesh: Mesh,
    /// The same mesh for drawing straight from the layer's texture, when that is
    /// padded to a power of two and so is larger than its picture.
    pub padded: Option<Mesh>,
}

impl SharedPuppet {
    /// The mesh that draws the picture straight from its texture.
    pub fn texture_mesh(&self) -> &Mesh {
        self.padded.as_ref().unwrap_or(&self.mesh)
    }
}

/// A 3D model, read once and on the GPU once however many objects show it.
pub struct SharedModel {
    /// The model as read: its surfaces, bones and animations (CPU mesh geometry dropped after GPU upload).
    pub model: Puppet,
    /// All its meshes in one, drawn a surface at a time.
    pub mesh: Mesh,
}

/// What a texture name leads to.
pub enum Loaded {
    /// A picture on the GPU (or deferred until first visible draw).
    Picture(Rc<SharedTexture>),
    /// A video, playing.
    Video(SharedVideo),
}

/// A shader's two stages with their merged declarations.
pub struct ShaderPair {
    /// The vertex stage.
    pub vertex: Source,
    /// The fragment stage.
    pub fragment: Source,
    /// What both stages declare.
    pub declared: Declared,
}

/// The cache. One per engine.
pub struct Share {
    gl: Gl,
    textures: HashMap<u64, Weak<SharedTexture>>,
    programs: HashMap<u64, Weak<Program>>,
    puppets: HashMap<u64, Weak<SharedPuppet>>,
    /// The shaders read while a wallpaper loads, by the two files each is made of: a
    /// name is not enough, every wallpaper carries its own copies of the effects it
    /// uses and an author may have changed his. Emptied once the wallpaper is loaded.
    shaders: HashMap<(u64, u64), Option<Rc<ShaderPair>>>,
    models: HashMap<u64, Weak<SharedModel>>,
    white: Option<Rc<SharedTexture>>,
    /// Explicit max texture side in pixels; `0` selects [`auto_max_texture_side`](Self::auto_max_texture_side).
    pub max_texture_side: u32,
    /// Auto max texture side derived from active output render size when `max_texture_side == 0`.
    pub auto_max_texture_side: u32,
    /// Extra mip levels skipped above the budget (`0` = full selected mip).
    pub mip_bias: usize,
    /// Compress large decoded color textures to S3TC DXT1/DXT5 on hardware GPUs.
    pub compress_textures: bool,
    /// The fonts text layers hold, by file (a system font by its name).
    fonts: HashMap<u64, Option<Rc<ab_glyph::FontVec>>>,
    /// The videos being played.
    pub videos: VideoHub,
    /// Where videos packed inside textures are unpacked to.
    pub video_dir: PathBuf,
}

impl Share {
    /// An empty cache.
    pub fn new(gl: &Gl) -> Self {
        Self {
            gl: gl.clone(),
            textures: HashMap::new(),
            programs: HashMap::new(),
            puppets: HashMap::new(),
            models: HashMap::new(),
            shaders: HashMap::new(),
            white: None,
            fonts: HashMap::new(),
            max_texture_side: 0,
            auto_max_texture_side: 0,
            mip_bias: 0,
            compress_textures: true,
            videos: VideoHub::new(gl),
            video_dir: std::env::temp_dir().join("wepaper-video"),
        }
    }

    /// The active max texture side in pixels (`u32::MAX` when both explicit and auto limits are 0).
    pub fn effective_max_texture_side(&self) -> u32 {
        if self.max_texture_side > 0 {
            self.max_texture_side
        } else if self.auto_max_texture_side > 0 {
            self.auto_max_texture_side
        } else {
            u32::MAX
        }
    }

    /// Snapshot of the current texture upload budget.
    pub fn texture_budget(&self) -> TextureBudget {
        TextureBudget {
            max_side: self.effective_max_texture_side(),
            mip_bias: self.mip_bias,
            compress_textures: self.compress_textures,
        }
    }

    /// A 1x1 white texture: what a slot samples when its texture is missing.
    pub fn white(&mut self) -> Rc<SharedTexture> {
        if let Some(white) = &self.white {
            return white.clone();
        }
        let texture = Texture::from_levels(
            &self.gl,
            TextureFormat::Rgba8,
            &[(1, 1, &[255, 255, 255, 255])],
            Sampling::default(),
        )
        .expect("a 1x1 texture always uploads");
        let white = Rc::new(SharedTexture {
            texture: RefCell::new(Some(texture)),
            resolution: [1.0; 4],
            sprites: None,
            format_code: 0,
            mask_bounds: Cell::new(MaskBounds {
                nonzero_r: Some([0.0, 0.0, 1.0, 1.0]),
                non_neutral_rg: Some([0.0, 0.0, 1.0, 1.0]),
            }),
            source: None,
            last_used: Cell::new(0.0),
            failed: Cell::new(false),
        });
        self.white = Some(white.clone());
        white
    }

    /// A picture or a video of the user's own, by its place on the disk: what a
    /// wallpaper shows where it lets the user put a picture in.
    fn user_texture(&mut self, path: &Path) -> Result<Loaded, String> {
        let name = path.display();
        let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if matches!(extension.as_str(), "mp4" | "webm" | "mkv" | "mov" | "avi" | "m4v" | "gif") {
            return self.videos.open(path, false).map(Loaded::Video).map_err(|e| format!("{name}: {e}"));
        }
        let budget = self.texture_budget();
        let key = texture_cache_key(fnv(fnv(FNV_SEED, path.to_string_lossy().as_bytes()), b"user"), budget);
        if let Some(texture) = self.textures.get(&key).and_then(Weak::upgrade) {
            return Ok(Loaded::Picture(texture));
        }
        let (texture, resolution, bounds) =
            upload_user_file(&self.gl, path, budget).map_err(|e| format!("{name}: {e}"))?;
        let shared = Rc::new(SharedTexture {
            texture: RefCell::new(Some(texture)),
            resolution,
            sprites: None,
            format_code: 0,
            mask_bounds: Cell::new(bounds),
            source: Some(TextureSource::UserFile(path.to_path_buf())),
            last_used: Cell::new(0.0),
            failed: Cell::new(false),
        });
        self.textures.insert(key, Rc::downgrade(&shared));
        Ok(Loaded::Picture(shared))
    }

    /// The texture a material calls `name`, loaded once however many ask. A name
    /// that is a file's whole path is the user's own picture.
    pub fn texture(&mut self, files: &Rc<Files>, name: &str) -> Result<Loaded, String> {
        self.load_texture(files, name, false)
    }

    /// Like [`texture`](Self::texture), but reads only the `.tex` header for initially
    /// hidden layers and defers pixel decode/upload until the first visible draw.
    pub fn texture_lazy(&mut self, files: &Rc<Files>, name: &str) -> Result<Loaded, String> {
        self.load_texture(files, name, true)
    }

    fn load_texture(&mut self, files: &Rc<Files>, name: &str, lazy: bool) -> Result<Loaded, String> {
        if Path::new(name).is_absolute() {
            return self.user_texture(Path::new(name));
        }
        let path = texture_path(files, name)
            .ok_or_else(|| format!("texture {name} is not in the wallpaper or the assets"))?;
        let located = files.locate(&path).expect("just found");
        let budget = self.texture_budget();
        let key = texture_cache_key(located.key, budget);
        if let Some(shared) = self.textures.get(&key).and_then(Weak::upgrade) {
            if !lazy
                && !shared.is_uploaded()
                && !shared.failed.get()
                && let Ok((tex, bounds)) = upload_from_files(&self.gl, files, &path, budget)
            {
                *shared.texture.borrow_mut() = Some(tex);
                shared.mask_bounds.set(bounds);
            }
            return Ok(Loaded::Picture(shared));
        }
        let handle = files.open(&path).map_err(|e| e.to_string())?;
        let file = TextureFile::parse_handle(&handle).map_err(|e| format!("texture {name}: {e}"))?;
        if file.video {
            return self
                .video(&file, &handle, located.key)
                .map(Loaded::Video)
                .map_err(|e| format!("texture {name}: {e}"));
        }
        let resolution = texture_resolution(&file);
        let format_code = texture_format_code(&file);
        let (uploaded, bounds) = if lazy {
            (None, MaskBounds::default())
        } else {
            let (tex, bounds) = upload_from_handle(&self.gl, &file, &handle, budget)
                .map_err(|e| format!("texture {name}: {e}"))?;
            (Some(tex), bounds)
        };
        let shared = Rc::new(SharedTexture {
            texture: RefCell::new(uploaded),
            resolution,
            sprites: file.sprites,
            format_code,
            mask_bounds: Cell::new(bounds),
            source: Some(TextureSource::Container { files: Rc::clone(files), path }),
            last_used: Cell::new(0.0),
            failed: Cell::new(false),
        });
        self.textures.insert(key, Rc::downgrade(&shared));
        Ok(Loaded::Picture(shared))
    }

    /// The puppet at `path`, read and put on the GPU once however many layers use it.
    ///
    /// `extent` is how much of its texture the layer's picture fills: a puppet's
    /// texture coordinates count across the picture, and a texture padded to a power
    /// of two is larger than its picture.
    pub fn puppet(
        &mut self,
        files: &Files,
        path: &str,
        extent: [f32; 2],
    ) -> Result<Rc<SharedPuppet>, String> {
        let located = files.locate(path).ok_or_else(|| format!("puppet {path} is not in the wallpaper"))?;
        let key = fnv(fnv(located.key, &extent[0].to_le_bytes()), &extent[1].to_le_bytes());
        if let Some(puppet) = self.puppets.get(&key).and_then(Weak::upgrade) {
            return Ok(puppet);
        }
        let bytes = files.read(path).map_err(|e| e.to_string())?;
        let mut puppet = Puppet::parse(&bytes).map_err(|e| format!("{path}: {e}"))?;
        // The file's indices are 16 bits wide; anything larger was refused on reading.
        let indices: Vec<u16> = puppet.indices.iter().map(|&index| index as u16).collect();
        let bones: Vec<[u32; 4]> = puppet.vertices.iter().map(|v| v.bones).collect();
        let mesh = |across: [f32; 2]| {
            let mut vertices = Vec::with_capacity(puppet.vertices.len() * 9);
            for v in &puppet.vertices {
                let ([x, y, z], [u, t], [a, b, c, d]) = (v.position, v.uv, v.weights);
                vertices.extend_from_slice(&[x, y, z, u * across[0], t * across[1], a, b, c, d]);
            }
            Mesh::new(&self.gl, &[(0, 3), (1, 2), (8, 4)], &vertices, Some(&indices), false)
                .and_then(|mesh| mesh.with_integers(7, &bones))
                .map_err(|e| format!("{path}: {e}"))
        };
        let padded = if extent == [1.0, 1.0] { None } else { Some(mesh(extent)?) };
        let mesh = mesh([1.0, 1.0])?;
        puppet.drop_geometry();
        let puppet = Rc::new(SharedPuppet { puppet, mesh, padded });
        self.puppets.insert(key, Rc::downgrade(&puppet));
        Ok(puppet)
    }

    /// The 3D model at `path`, read and put on the GPU once however many objects show it.
    ///
    /// Its vertices go up as they are: position, texture coordinate, normal and tangent
    /// for every model, the bones and their weights only for one that is skinned.
    pub fn model(&mut self, files: &Files, path: &str) -> Result<Rc<SharedModel>, String> {
        let located = files.locate(path).ok_or_else(|| format!("model {path} is not in the wallpaper"))?;
        if let Some(model) = self.models.get(&located.key).and_then(Weak::upgrade) {
            return Ok(model);
        }
        let bytes = files.read(path).map_err(|e| e.to_string())?;
        let mut model = Puppet::parse(&bytes).map_err(|e| format!("{path}: {e}"))?;
        let skinned = model.is_skinned();
        let stride = if skinned { 16 } else { 12 };
        let mut vertices = Vec::with_capacity(model.vertices.len() * stride);
        for v in &model.vertices {
            vertices.extend_from_slice(&v.position);
            vertices.extend_from_slice(&v.uv);
            vertices.extend_from_slice(&v.normal);
            vertices.extend_from_slice(&v.tangent);
            if skinned {
                vertices.extend_from_slice(&v.weights);
            }
        }
        let layout: &[(u32, i32)] = if skinned {
            &[(0, 3), (1, 2), (9, 3), (10, 4), (8, 4)]
        } else {
            &[(0, 3), (1, 2), (9, 3), (10, 4)]
        };
        let mut mesh = Mesh::new_indexed(&self.gl, layout, &vertices, &model.indices)
            .map_err(|e| format!("{path}: {e}"))?;
        if skinned {
            let bones: Vec<[u32; 4]> = model.vertices.iter().map(|v| v.bones).collect();
            mesh = mesh.with_integers(7, &bones).map_err(|e| format!("{path}: {e}"))?;
        }
        model.drop_geometry();
        let model = Rc::new(SharedModel { model, mesh });
        self.models.insert(located.key, Rc::downgrade(&model));
        Ok(model)
    }

    /// Plays the video packed in a texture: unpacked once into the cache, then
    /// played from there by the one decoder everybody shares.
    fn video(
        &mut self,
        file: &TextureFile,
        handle: &FileHandle<'_>,
        key: u64,
    ) -> Result<SharedVideo, String> {
        let unpacked = self.video_dir.join(format!("{key:016x}.mp4"));
        if !unpacked.is_file() {
            let (mut scratch, mut out) = (Vec::new(), Vec::new());
            let MipData::Video =
                file.read_mip_into(handle, 0, 0, &mut scratch, &mut out).map_err(|e| e.to_string())?
            else {
                return Err("no video data".to_owned());
            };
            std::fs::create_dir_all(&self.video_dir).map_err(|e| e.to_string())?;
            let part = unpacked.with_extension(format!("{}.part", std::process::id()));
            std::fs::write(&part, &out)
                .and_then(|()| std::fs::rename(&part, &unpacked))
                .map_err(|e| e.to_string())?;
        }
        // A picture, not something to listen to.
        self.videos.open(&unpacked, false).map_err(|e| e.to_string())
    }

    /// A path on disk for a file of the wallpaper: the file itself when it is one,
    /// else a copy unpacked from the archive into the cache. Players that take a
    /// file name (libmpv) need one.
    pub fn on_disk(&self, files: &Files, path: &str) -> Result<PathBuf, String> {
        let located = files.locate(path).ok_or_else(|| format!("{path} is not in the wallpaper"))?;
        if let Some(disk) = located.disk {
            return Ok(disk);
        }
        let extension = Path::new(path).extension().and_then(|e| e.to_str()).unwrap_or("bin");
        let unpacked = self.video_dir.join(format!("{:016x}.{extension}", located.key));
        if !unpacked.is_file() {
            let data = files.read(path).map_err(|e| e.to_string())?;
            std::fs::create_dir_all(&self.video_dir).map_err(|e| e.to_string())?;
            let part = unpacked.with_extension(format!("{}.part", std::process::id()));
            std::fs::write(&part, data)
                .and_then(|()| std::fs::rename(&part, &unpacked))
                .map_err(|e| e.to_string())?;
        }
        Ok(unpacked)
    }

    /// The font a text layer names: a file of the wallpaper or the assets, or a
    /// system font (`systemfont_arial`). Loaded once; `None` when there is no such font.
    pub fn font(&mut self, files: &Files, name: &str) -> Option<Rc<ab_glyph::FontVec>> {
        let key = files.locate(name).map_or_else(|| fnv(FNV_SEED, name.as_bytes()), |file| file.key);
        if let Some(font) = self.fonts.get(&key) {
            return font.clone();
        }
        let bytes = files.read(name).ok().or_else(|| std::fs::read(crate::scene::system_font(name)?).ok());
        // Only the file is kept: glyphs are read out of it as text needs them, so a
        // font of thirty thousand glyphs costs its eight megabytes and no more.
        let font = bytes.and_then(|bytes| match ab_glyph::FontVec::try_from_vec(bytes) {
            Ok(font) => Some(Rc::new(font)),
            Err(error) => {
                log::warn!("font {name}: {error}");
                None
            }
        });
        self.fonts.insert(key, font.clone());
        font
    }

    /// The shader called `name` (`shaders/<name>.vert` and `.frag`), read once for
    /// all the layers of a wallpaper that use it.
    pub fn shader(&mut self, files: &Files, name: &str) -> Option<Rc<ShaderPair>> {
        let file =
            |extension: &str| files.locate(&format!("shaders/{name}.{extension}")).map_or(0, |f| f.key);
        let key = (file("vert"), file("frag"));
        if let Some(pair) = self.shaders.get(&key) {
            return pair.clone();
        }
        let include = |file: &str| files.read_text(&format!("shaders/{file}")).ok();
        let load = |stage: Stage, extension: &str| {
            let text = files.read_text(&format!("shaders/{name}.{extension}")).ok()?;
            Some(Source::load(stage, &text, &include))
        };
        let pair =
            load(Stage::Vertex, "vert").zip(load(Stage::Fragment, "frag")).map(|(vertex, fragment)| {
                // HLSL lets the stages disagree on a varying's type; GLSL does not.
                let fragment = fragment.matching(&vertex);
                let mut declared = fragment.declared.clone();
                declared.merge(vertex.declared.clone());
                Rc::new(ShaderPair { vertex, fragment, declared })
            });
        self.shaders.insert(key, pair.clone());
        pair
    }

    /// The program of `pair` with `combos`, compiled once per distinct source.
    ///
    /// A program linked by an earlier run is restored from disk. Otherwise the
    /// shader is compiled as standard GLSL; what the driver refuses is repaired by
    /// its own message where that is possible, and where the driver has a lenient
    /// mode the shader gets a second chance in it.
    pub fn program(&mut self, pair: &ShaderPair, combos: &Combos) -> Result<Rc<Program>, String> {
        let (vertex, fragment) = (pair.vertex.assemble(combos, false), pair.fragment.assemble(combos, false));
        let key = fnv(fnv(fnv(FNV_SEED, vertex.as_bytes()), &[0]), fragment.as_bytes());
        if let Some(program) = self.programs.get(&key).and_then(Weak::upgrade) {
            return Ok(program);
        }
        let program = match Program::restore(&self.gl, key) {
            Some(program) => program,
            None => {
                let program = self.compile(pair, combos, vertex, fragment, key)?;
                program.save(key);
                program
            }
        };
        let program = Rc::new(program);
        self.programs.insert(key, Rc::downgrade(&program));
        Ok(program)
    }

    /// Compiles and repairs vertex and fragment stages independently before linking,
    /// avoiding redundant recompilation of an already-valid stage under strict drivers.
    fn compile(
        &self,
        pair: &ShaderPair,
        combos: &Combos,
        vertex: String,
        fragment: String,
        key: u64,
    ) -> Result<Program, String> {
        /// How many repairs one shader gets before it is given up on. A strict driver
        /// names one mistake at a time, and a shader written for a lenient compiler
        /// has one on every other line.
        const REPAIRS: usize = 48;
        let mut error: Option<ProgramError> = None;
        let lenient = self.gl.caps().lenient_shaders;
        for mode in [false, true] {
            if mode && !lenient {
                break;
            }
            let (mut vertex, mut fragment) = if mode {
                (pair.vertex.assemble(combos, true), pair.fragment.assemble(combos, true))
            } else {
                (vertex.clone(), fragment.clone())
            };
            let mut vs: Option<CompiledShader> = None;
            let mut fs: Option<CompiledShader> = None;
            let mut repairs_left = REPAIRS;
            loop {
                if vs.is_none() {
                    match Program::compile_vertex(&self.gl, &vertex) {
                        Ok(compiled) => vs = Some(compiled),
                        Err(refused) => {
                            if repairs_left > 0 && crate::glsl::repair(&mut vertex, &refused.log) {
                                repairs_left -= 1;
                                continue;
                            }
                            log_refused(key, mode, &vertex, &fragment, &refused);
                            error = Some(refused);
                            break;
                        }
                    }
                }
                if fs.is_none() {
                    match Program::compile_fragment(&self.gl, &fragment) {
                        Ok(compiled) => fs = Some(compiled),
                        Err(refused) => {
                            if repairs_left > 0 && crate::glsl::repair(&mut fragment, &refused.log) {
                                repairs_left -= 1;
                                continue;
                            }
                            log_refused(key, mode, &vertex, &fragment, &refused);
                            error = Some(refused);
                            break;
                        }
                    }
                }
                match Program::link_stages(
                    &self.gl,
                    vs.as_ref().expect("vertex compiled"),
                    fs.as_ref().expect("fragment compiled"),
                    true,
                ) {
                    Ok(program) => return Ok(program),
                    Err(refused) => {
                        if repairs_left > 0
                            && crate::glsl::repair_link(&mut vertex, &mut fragment, &refused.log)
                        {
                            repairs_left -= 1;
                            vs = None;
                            fs = None;
                            continue;
                        }
                        log_refused(key, mode, &vertex, &fragment, &refused);
                        error = Some(refused);
                        break;
                    }
                }
            }
        }
        Err(error.map_or_else(|| "the shader did not compile".to_owned(), |e| e.to_string()))
    }

    /// Drops font files that no live text layer holds (called immediately when static
    /// text releases its font after first rasterisation).
    pub fn sweep_fonts(&mut self) {
        self.fonts.retain(|_, font| font.as_ref().is_some_and(|font| Rc::strong_count(font) > 1));
        self.fonts.shrink_to_fit();
    }

    /// Drops the entries nobody holds any more.
    pub fn sweep(&mut self) {
        self.textures.retain(|_, texture| texture.strong_count() > 0);
        self.programs.retain(|_, program| program.strong_count() > 0);
        self.puppets.retain(|_, puppet| puppet.strong_count() > 0);
        self.models.retain(|_, model| model.strong_count() > 0);
        // Shader sources are for compiling; what is compiled does not need them.
        self.shaders = HashMap::new();
        // A font nobody writes with is megabytes of file.
        self.sweep_fonts();
        // Stop abandoned video streams and ffmpeg transcode jobs immediately.
        self.videos.sweep();
    }

    /// How many textures are alive.
    pub fn live_textures(&self) -> usize {
        self.textures.values().filter(|t| t.strong_count() > 0).count()
    }
}

fn log_refused(key: u64, lenient: bool, vertex: &str, fragment: &str, refused: &ProgramError) {
    if log::log_enabled!(log::Level::Debug) {
        let dir = std::env::temp_dir().join("wepaper-shaders");
        let _ = std::fs::create_dir_all(&dir);
        let name = format!("{key:016x}{}", if lenient { "-lenient" } else { "" });
        let _ = std::fs::write(dir.join(format!("{name}.vert")), vertex);
        let _ = std::fs::write(dir.join(format!("{name}.frag")), fragment);
        log::debug!("refused shader kept as {}/{name}.{{vert,frag}}: {refused}", dir.display());
    }
}

fn texture_cache_key(base_key: u64, budget: TextureBudget) -> u64 {
    let mut key = fnv(base_key, &budget.max_side.to_le_bytes());
    key = fnv(key, &(budget.mip_bias as u64).to_le_bytes());
    fnv(key, &[u8::from(budget.compress_textures)])
}

/// Where the texture a material calls `name` is.
fn texture_path(files: &Files, name: &str) -> Option<String> {
    [format!("materials/{name}.tex"), format!("{name}.tex"), name.to_owned()]
        .into_iter()
        .find(|path| files.exists(path))
}

/// Authored mip-0 `[stored_w, stored_h, picture_w, picture_h]` resolution invariant across mip skipping.
fn texture_resolution(file: &TextureFile) -> [f32; 4] {
    // Encoded textures store their picture unpadded; always read mip-0 dimensions so
    // skipping large mips never shrinks authored layer geometry or shader UV math.
    let stored = if file.is_encoded() {
        file.images
            .first()
            .and_then(|img| img.mips.first())
            .filter(|mip| mip.width > 0 && mip.height > 0)
            .map_or((file.image_width.max(1), file.image_height.max(1)), |mip| (mip.width, mip.height))
    } else {
        (file.width.max(1), file.height.max(1))
    };
    let picture = (file.image_width.min(stored.0), file.image_height.min(stored.1));
    [stored.0 as f32, stored.1 as f32, picture.0 as f32, picture.1 as f32]
}

/// Shader `TEXnFORMAT` combo number. Encoded textures (even after R8/RG8 swizzle
/// compaction or online S3TC compression) MUST keep `0` so shaders sample standard RGBA.
fn texture_format_code(file: &TextureFile) -> i32 {
    if file.is_encoded() {
        return 0;
    }
    match file.format {
        PixelFormat::Dxt5 => 4,
        PixelFormat::Dxt3 => 6,
        PixelFormat::Dxt1 => 7,
        PixelFormat::Rg8 => 8,
        PixelFormat::R8 => 9,
        PixelFormat::Rgba8 => 0,
    }
}

/// Selects the first mip level to read for `file` given `budget`.
fn select_first_mip(file: &TextureFile, budget: TextureBudget) -> usize {
    let Some(image) = file.images.first().filter(|i| !i.mips.is_empty()) else {
        return 0;
    };
    let last = image.mips.len() - 1;
    let mut first = file.mip_for_max_side(0, budget.max_side);
    if budget.mip_bias > 0 && !file.nearest && file.depth <= 1 {
        first = first.saturating_add(budget.mip_bias).min(last);
    }
    first
}

fn can_downsample(file: &TextureFile) -> bool {
    !file.nearest && file.sprites.is_none() && file.depth <= 1
}

/// Upload eligibility parameters shared across texture paths.
#[derive(Clone, Copy)]
struct UploadSpec {
    sampling: Sampling,
    depth: u32,
    compress_textures: bool,
}

impl UploadSpec {
    fn can_s3tc(self, gl: &Gl, width: u32, height: u32) -> bool {
        self.compress_textures
            && gl.caps().s3tc
            && !gl.caps().software
            && !self.sampling.nearest
            && self.depth <= 1
            && width >= COMPRESS_MIN_SIDE
            && height >= COMPRESS_MIN_SIDE
    }

    fn can_rgtc(self, gl: &Gl, width: u32, height: u32) -> bool {
        self.compress_textures
            && !gl.caps().software
            && !self.sampling.nearest
            && self.depth <= 1
            && width >= COMPRESS_MIN_SIDE
            && height >= COMPRESS_MIN_SIDE
    }
}

/// Valid picture sub-region inside an uploaded mip of stored size `(width, height)`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PictureRegion {
    width: u32,
    height: u32,
    pic_w: u32,
    pic_h: u32,
    exact_pw: f32,
    exact_ph: f32,
}

impl PictureRegion {
    fn full(width: u32, height: u32) -> Self {
        Self { width, height, pic_w: width, pic_h: height, exact_pw: width as f32, exact_ph: height as f32 }
    }

    fn for_file(file: &TextureFile, width: u32, height: u32) -> Self {
        if file.is_encoded()
            || file.width == 0
            || file.height == 0
            || file.image_width == 0
            || file.image_height == 0
            || width == 0
            || height == 0
        {
            return Self::full(width, height);
        }
        let base_pw = file.image_width.min(file.width);
        let base_ph = file.image_height.min(file.height);
        if width == file.width && height == file.height {
            return Self {
                width,
                height,
                pic_w: base_pw,
                pic_h: base_ph,
                exact_pw: base_pw as f32,
                exact_ph: base_ph as f32,
            };
        }
        let exact_pw = ((f64::from(base_pw) * f64::from(width)) / f64::from(file.width)) as f32;
        let exact_ph = ((f64::from(base_ph) * f64::from(height)) / f64::from(file.height)) as f32;
        let pic_w =
            ((u64::from(base_pw) * u64::from(width)).div_ceil(u64::from(file.width)) as u32).clamp(1, width);
        let pic_h = ((u64::from(base_ph) * u64::from(height)).div_ceil(u64::from(file.height)) as u32)
            .clamp(1, height);
        Self {
            width,
            height,
            pic_w,
            pic_h,
            exact_pw: exact_pw.clamp(1.0, width as f32),
            exact_ph: exact_ph.clamp(1.0, height as f32),
        }
    }
}

fn pixel_to_gl_format(format: PixelFormat) -> TextureFormat {
    match format {
        PixelFormat::Rgba8 => TextureFormat::Rgba8,
        PixelFormat::Rg8 => TextureFormat::Rg8,
        PixelFormat::R8 => TextureFormat::R8,
        PixelFormat::Dxt1 => TextureFormat::Dxt1,
        PixelFormat::Dxt3 => TextureFormat::Dxt3,
        PixelFormat::Dxt5 => TextureFormat::Dxt5,
    }
}

/// Classification of RGBA8 pixels for lossless `R8`/`RG8` swizzle compaction or DXT1/DXT5 choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RgbaKind {
    /// Every pixel has `r == g == b` and `a == 255`: compact to `R8` + `(R, R, R, 1)`.
    GrayOpaque,
    /// Every pixel has `r == g == b == 255` with varying alpha: compact to `R8` + `(1, 1, 1, R)`.
    WhiteAlpha,
    /// Every pixel has `r == g == b` with varying alpha: compact to `RG8` + `(R, R, R, G)`.
    GrayAlpha,
    /// Every pixel has `b == 0` and `a == 255`: compact to `RG8` + `(R, G, 0, 1)`.
    RgOpaque,
    /// Color pixels, all `a == 255` (eligible for DXT1).
    ColorOpaque,
    /// Color pixels with transparency (eligible for DXT5).
    ColorAlpha,
}

#[inline]
fn is_non_neutral_rg(r: u8, g: u8) -> bool {
    r.abs_diff(127) > 1 || g.abs_diff(127) > 1
}

struct BoundsAcc {
    min_x: u32,
    min_y: u32,
    max_x: u32,
    max_y: u32,
}

impl BoundsAcc {
    fn new() -> Self {
        Self { min_x: u32::MAX, min_y: u32::MAX, max_x: 0, max_y: 0 }
    }

    #[inline]
    fn add_row(&mut self, y: u32, row_min: u32, row_max: u32) {
        if row_min != u32::MAX {
            self.min_x = self.min_x.min(row_min);
            self.max_x = self.max_x.max(row_max);
            if self.min_y == u32::MAX {
                self.min_y = y;
            }
            self.max_y = y;
        }
    }

    fn finish(self, exact_pw: f32, exact_ph: f32) -> [f32; 4] {
        if self.min_x == u32::MAX {
            return EMPTY_MASK_RECT;
        }
        let pw = exact_pw.max(1.0);
        let ph = exact_ph.max(1.0);
        [
            (self.min_x.saturating_sub(2) as f32 / pw).clamp(0.0, 1.0),
            (self.min_y.saturating_sub(2) as f32 / ph).clamp(0.0, 1.0),
            (self.max_x.saturating_add(3) as f32 / pw).clamp(0.0, 1.0),
            (self.max_y.saturating_add(3) as f32 / ph).clamp(0.0, 1.0),
        ]
    }
}

fn has_region_bytes(data: &[u8], region: PictureRegion, bpp: u64) -> bool {
    region.width > 0
        && region.height > 0
        && region.pic_w > 0
        && region.pic_h > 0
        && region.pic_w <= region.width
        && region.pic_h <= region.height
        && u64::from(region.width)
            .checked_mul(u64::from(region.height))
            .and_then(|px| px.checked_mul(bpp))
            .is_some_and(|need| (data.len() as u64) >= need)
}

/// Computes `MaskBounds` for an `R8` texture over its valid picture region.
///
/// When `gray_swizzle` is false (raw GL `R8` sampling `(R, 0, 0, 1)`), sampled `G` is always `0`
/// (non-neutral) so `non_neutral_rg` stays `None`. When `gray_swizzle` is true (`(R, R, R, 1)`),
/// both `nonzero_r` and `non_neutral_rg` are computed.
fn mask_bounds_r8(data: &[u8], region: PictureRegion, gray_swizzle: bool) -> MaskBounds {
    if !has_region_bytes(data, region, 1) {
        return MaskBounds::default();
    }
    let stride = region.width as usize;
    let pw = region.pic_w as usize;
    let (mut nz, mut nn) = (BoundsAcc::new(), BoundsAcc::new());
    for y in 0..region.pic_h {
        let row_start = (y as usize) * stride;
        let row = &data[row_start..row_start + pw];
        let (mut r_nz_min, mut r_nz_max) = (u32::MAX, 0u32);
        let (mut r_nn_min, mut r_nn_max) = (u32::MAX, 0u32);
        for (x, &r) in row.iter().enumerate() {
            if r != 0 {
                let xu = x as u32;
                if r_nz_min == u32::MAX {
                    r_nz_min = xu;
                }
                r_nz_max = xu;
            }
            if gray_swizzle && r.abs_diff(127) > 1 {
                let xu = x as u32;
                if r_nn_min == u32::MAX {
                    r_nn_min = xu;
                }
                r_nn_max = xu;
            }
        }
        nz.add_row(y, r_nz_min, r_nz_max);
        nn.add_row(y, r_nn_min, r_nn_max);
    }
    MaskBounds {
        nonzero_r: Some(nz.finish(region.exact_pw, region.exact_ph)),
        non_neutral_rg: gray_swizzle.then(|| nn.finish(region.exact_pw, region.exact_ph)),
    }
}

/// Computes `MaskBounds` for an `RG8` texture over its valid picture region.
///
/// When `gray_alpha_swizzle` is true (`(R, R, R, G)`), sampled `G` equals `R`; otherwise (raw GL
/// `RG8` sampling `(R, G, 0, 1)`), sampled `R` and `G` are the two stored channels.
fn mask_bounds_rg8(data: &[u8], region: PictureRegion, gray_alpha_swizzle: bool) -> MaskBounds {
    if !has_region_bytes(data, region, 2) {
        return MaskBounds::default();
    }
    let stride = (region.width as usize) * 2;
    let pw_bytes = (region.pic_w as usize) * 2;
    let (mut nz, mut nn) = (BoundsAcc::new(), BoundsAcc::new());
    for y in 0..region.pic_h {
        let row_start = (y as usize) * stride;
        let row = &data[row_start..row_start + pw_bytes];
        let (mut r_nz_min, mut r_nz_max) = (u32::MAX, 0u32);
        let (mut r_nn_min, mut r_nn_max) = (u32::MAX, 0u32);
        for (x, px) in row.as_chunks::<2>().0.iter().enumerate() {
            let r = px[0];
            let g = if gray_alpha_swizzle { r } else { px[1] };
            if r != 0 {
                let xu = x as u32;
                if r_nz_min == u32::MAX {
                    r_nz_min = xu;
                }
                r_nz_max = xu;
            }
            if is_non_neutral_rg(r, g) {
                let xu = x as u32;
                if r_nn_min == u32::MAX {
                    r_nn_min = xu;
                }
                r_nn_max = xu;
            }
        }
        nz.add_row(y, r_nz_min, r_nz_max);
        nn.add_row(y, r_nn_min, r_nn_max);
    }
    MaskBounds {
        nonzero_r: Some(nz.finish(region.exact_pw, region.exact_ph)),
        non_neutral_rg: Some(nn.finish(region.exact_pw, region.exact_ph)),
    }
}

/// Single-pass NPOT-aware analysis of an RGBA8 buffer: classifies channel layout for lossless
/// `R8`/`RG8` swizzle compaction (ignoring all-zero NPOT padding strictly for `GrayOpaque` and
/// `RgOpaque`) and computes `MaskBounds` over `0..pic_w x 0..pic_h` simultaneously.
fn analyze_rgba_region(rgba: &[u8], region: PictureRegion, compute_bounds: bool) -> (RgbaKind, MaskBounds) {
    if !has_region_bytes(rgba, region, 4) {
        return (RgbaKind::ColorAlpha, MaskBounds::default());
    }
    let stride = (region.width as usize) * 4;
    let pw_bytes = (region.pic_w as usize) * 4;
    let mut diff_rg_gb = 0u8;
    let mut not_white = 0u8;
    let mut any_b = 0u8;
    let mut not_opaque = 0u8;
    let (mut nz, mut nn) = (BoundsAcc::new(), BoundsAcc::new());

    for y in 0..region.pic_h {
        let row_start = (y as usize) * stride;
        let row = &rgba[row_start..row_start + pw_bytes];
        let (mut r_nz_min, mut r_nz_max) = (u32::MAX, 0u32);
        let (mut r_nn_min, mut r_nn_max) = (u32::MAX, 0u32);
        for (x, px) in row.as_chunks::<4>().0.iter().enumerate() {
            let (r, g, b, a) = (px[0], px[1], px[2], px[3]);
            diff_rg_gb |= (r ^ g) | (g ^ b);
            not_white |= (r & g & b) ^ 255;
            any_b |= b;
            not_opaque |= a ^ 255;
            if compute_bounds {
                if r != 0 {
                    let xu = x as u32;
                    if r_nz_min == u32::MAX {
                        r_nz_min = xu;
                    }
                    r_nz_max = xu;
                }
                if is_non_neutral_rg(r, g) {
                    let xu = x as u32;
                    if r_nn_min == u32::MAX {
                        r_nn_min = xu;
                    }
                    r_nn_max = xu;
                }
            }
        }
        if compute_bounds {
            nz.add_row(y, r_nz_min, r_nz_max);
            nn.add_row(y, r_nn_min, r_nn_max);
        }
    }

    let bounds = if compute_bounds {
        MaskBounds {
            nonzero_r: Some(nz.finish(region.exact_pw, region.exact_ph)),
            non_neutral_rg: Some(nn.finish(region.exact_pw, region.exact_ph)),
        }
    } else {
        MaskBounds::default()
    };

    let has_padding = region.pic_w < region.width || region.pic_h < region.height;
    let (pad_all_zero, pad_all_gray, pad_all_white, pad_all_rg_opaque, pad_all_opaque) = if has_padding {
        let mut pad_any = 0u8;
        let mut pad_diff_rg_gb = 0u8;
        let mut pad_not_white = 0u8;
        let mut pad_any_b = 0u8;
        let mut pad_not_opaque = 0u8;
        let mut scan_pad = |slice: &[u8]| {
            for px in slice.as_chunks::<4>().0 {
                let (r, g, b, a) = (px[0], px[1], px[2], px[3]);
                pad_any |= r | g | b | a;
                pad_diff_rg_gb |= (r ^ g) | (g ^ b);
                pad_not_white |= (r & g & b) ^ 255;
                pad_any_b |= b;
                pad_not_opaque |= a ^ 255;
            }
        };
        if region.pic_w < region.width {
            for y in 0..region.pic_h {
                let row_start = (y as usize) * stride;
                scan_pad(&rgba[row_start + pw_bytes..row_start + stride]);
            }
        }
        if region.pic_h < region.height {
            let tail_start = (region.pic_h as usize) * stride;
            let tail_end = (region.height as usize) * stride;
            scan_pad(&rgba[tail_start..tail_end]);
        }
        (
            pad_any == 0,
            pad_diff_rg_gb == 0,
            pad_not_white == 0,
            pad_any_b == 0 && pad_not_opaque == 0,
            pad_not_opaque == 0,
        )
    } else {
        (false, true, true, true, true)
    };

    let all_gray = diff_rg_gb == 0;
    let all_white = not_white == 0;
    let all_rg_opaque = any_b == 0 && not_opaque == 0;
    let all_opaque = not_opaque == 0;

    let kind = if all_gray && all_opaque && (pad_all_zero || (pad_all_gray && pad_all_opaque)) {
        RgbaKind::GrayOpaque
    } else if all_white && pad_all_white {
        RgbaKind::WhiteAlpha
    } else if all_gray && pad_all_gray {
        RgbaKind::GrayAlpha
    } else if all_rg_opaque && (pad_all_zero || pad_all_rg_opaque) {
        RgbaKind::RgOpaque
    } else if all_opaque && pad_all_opaque {
        RgbaKind::ColorOpaque
    } else {
        RgbaKind::ColorAlpha
    };
    (kind, bounds)
}

/// Compacts RGBA8 in place to `R8` (taking byte `channel` of each pixel).
fn compact_rgba_to_r8(data: &mut Vec<u8>, channel: usize) {
    let pixels = data.len() / 4;
    for i in 0..pixels {
        data[i] = data[i * 4 + channel];
    }
    data.truncate(pixels);
}

/// Compacts RGBA8 in place to `RG8` (taking channels `[c0, c1]` of each pixel).
fn compact_rgba_to_rg8_channels(data: &mut Vec<u8>, c0: usize, c1: usize) {
    let pixels = data.len() / 4;
    for i in 0..pixels {
        let first = data[i * 4 + c0];
        let second = data[i * 4 + c1];
        data[i * 2] = first;
        data[i * 2 + 1] = second;
    }
    data.truncate(pixels * 2);
}

fn downsample_until(
    width: &mut u32,
    height: &mut u32,
    format: PictureFormat,
    data: &mut Vec<u8>,
    max_side: u32,
) {
    while (*width).max(*height) > max_side && (*width > 1 || *height > 1) {
        let (nw, nh) = picture::downsample_2x(*width, *height, format, data);
        *width = nw;
        *height = nh;
    }
}

/// Single unified `R8`/`RG8` upload path: uses OpenGL 3.0 Core `RGTC1`/`RGTC2` compression on
/// hardware GPUs when eligible, falling back to uncompressed `R8`/`RG8` on software GL or small/nearest textures.
fn upload_r8_or_rg8(
    gl: &Gl,
    format: TextureFormat,
    size: (u32, u32),
    data: &[u8],
    spec: UploadSpec,
    swizzle: Option<[u32; 4]>,
) -> Result<Texture, String> {
    if spec.can_rgtc(gl, size.0, size.1) {
        match format {
            TextureFormat::R8 => {
                return Texture::from_r8_compressed(gl, &[(size.0, size.1, data)], spec.sampling, swizzle)
                    .map_err(|e| e.to_string());
            }
            TextureFormat::Rg8 => {
                return Texture::from_rg8_compressed(gl, &[(size.0, size.1, data)], spec.sampling, swizzle)
                    .map_err(|e| e.to_string());
            }
            _ => {}
        }
    }
    Texture::from_levels_swizzled(gl, format, &[(size.0, size.1, data)], spec.sampling, swizzle)
        .map_err(|e| e.to_string())
}

fn upload_rgba_compact(
    gl: &Gl,
    region: PictureRegion,
    mut data: Vec<u8>,
    spec: UploadSpec,
    compute_bounds: bool,
) -> Result<(Texture, MaskBounds), String> {
    let size = (region.width, region.height);
    let (kind, bounds) = if spec.depth <= 1 {
        analyze_rgba_region(&data, region, compute_bounds)
    } else {
        (RgbaKind::ColorAlpha, MaskBounds::default())
    };
    if spec.depth <= 1 {
        match kind {
            RgbaKind::GrayOpaque => {
                compact_rgba_to_r8(&mut data, 0);
                let tex = upload_r8_or_rg8(gl, TextureFormat::R8, size, &data, spec, Some(SWIZZLE_GRAY))?;
                return Ok((tex, bounds));
            }
            RgbaKind::WhiteAlpha => {
                compact_rgba_to_r8(&mut data, 3);
                let tex =
                    upload_r8_or_rg8(gl, TextureFormat::R8, size, &data, spec, Some(SWIZZLE_WHITE_ALPHA))?;
                return Ok((tex, bounds));
            }
            RgbaKind::GrayAlpha => {
                compact_rgba_to_rg8_channels(&mut data, 0, 3);
                let tex =
                    upload_r8_or_rg8(gl, TextureFormat::Rg8, size, &data, spec, Some(SWIZZLE_GRAY_ALPHA))?;
                return Ok((tex, bounds));
            }
            RgbaKind::RgOpaque => {
                compact_rgba_to_rg8_channels(&mut data, 0, 1);
                let tex =
                    upload_r8_or_rg8(gl, TextureFormat::Rg8, size, &data, spec, Some(SWIZZLE_RG_OPAQUE))?;
                return Ok((tex, bounds));
            }
            RgbaKind::ColorOpaque if spec.can_s3tc(gl, size.0, size.1) => {
                let tex = Texture::from_rgba_compressed(gl, &[(size.0, size.1, &data)], spec.sampling, true)
                    .map_err(|e| e.to_string())?;
                return Ok((tex, bounds));
            }
            RgbaKind::ColorAlpha if spec.can_s3tc(gl, size.0, size.1) => {
                let tex = Texture::from_rgba_compressed(gl, &[(size.0, size.1, &data)], spec.sampling, false)
                    .map_err(|e| e.to_string())?;
                return Ok((tex, bounds));
            }
            _ => {}
        }
    }
    let tex = Texture::from_levels_swizzled(
        gl,
        TextureFormat::Rgba8,
        &[(size.0, size.1, &data)],
        spec.sampling,
        None,
    )
    .map_err(|e| e.to_string())?;
    Ok((tex, bounds))
}

fn upload_decoded_picture(
    gl: &Gl,
    mut pic: DecodedPicture,
    spec: UploadSpec,
    max_side: u32,
    allow_downsample: bool,
    compute_bounds: bool,
) -> Result<(Texture, MaskBounds), String> {
    if allow_downsample {
        downsample_until(&mut pic.width, &mut pic.height, pic.format, &mut pic.data, max_side);
    }
    let region = PictureRegion::full(pic.width, pic.height);
    let size = (pic.width, pic.height);
    match (pic.format, pic.swizzle) {
        (PictureFormat::R8, PictureSwizzle::Gray) => {
            let bounds = if compute_bounds && spec.depth <= 1 {
                mask_bounds_r8(&pic.data, region, true)
            } else {
                MaskBounds::default()
            };
            let tex = upload_r8_or_rg8(gl, TextureFormat::R8, size, &pic.data, spec, Some(SWIZZLE_GRAY))?;
            Ok((tex, bounds))
        }
        (PictureFormat::Rg8, PictureSwizzle::GrayAlpha) => {
            let bounds = if compute_bounds && spec.depth <= 1 {
                mask_bounds_rg8(&pic.data, region, true)
            } else {
                MaskBounds::default()
            };
            let tex =
                upload_r8_or_rg8(gl, TextureFormat::Rg8, size, &pic.data, spec, Some(SWIZZLE_GRAY_ALPHA))?;
            Ok((tex, bounds))
        }
        _ => upload_rgba_compact(gl, region, pic.data, spec, compute_bounds),
    }
}

fn upload_user_file(
    gl: &Gl,
    path: &Path,
    budget: TextureBudget,
) -> Result<(Texture, [f32; 4], MaskBounds), String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let pic = picture::decode_compact(&bytes).map_err(|e| e.to_string())?;
    let (orig_w, orig_h) = (pic.width as f32, pic.height as f32);
    let spec = UploadSpec {
        sampling: Sampling { clamp: true, nearest: false },
        depth: 1,
        compress_textures: budget.compress_textures,
    };
    let (texture, bounds) = upload_decoded_picture(gl, pic, spec, budget.max_side, true, true)?;
    Ok((texture, [orig_w, orig_h, orig_w, orig_h], bounds))
}

fn upload_from_files(
    gl: &Gl,
    files: &Files,
    path: &str,
    budget: TextureBudget,
) -> Result<(Texture, MaskBounds), String> {
    let handle = files.open(path).map_err(|e| e.to_string())?;
    let file = TextureFile::parse_handle(&handle).map_err(|e| e.to_string())?;
    upload_from_handle(gl, &file, &handle, budget)
}

#[derive(Clone, Copy)]
enum StreamCompact {
    None,
    R8(usize),
    Rg8(usize, usize),
}

impl StreamCompact {
    fn apply(self, out: &mut Vec<u8>) {
        match self {
            StreamCompact::None => {}
            StreamCompact::R8(ch) => compact_rgba_to_r8(out, ch),
            StreamCompact::Rg8(c0, c1) => compact_rgba_to_rg8_channels(out, c0, c1),
        }
    }
}

/// Streams a parsed `.tex` container onto the GPU one mip level at a time using
/// reusable scratch buffers so skipped mips are never read and peak RAM stays minimal.
fn upload_from_handle(
    gl: &Gl,
    file: &TextureFile,
    handle: &FileHandle<'_>,
    budget: TextureBudget,
) -> Result<(Texture, MaskBounds), String> {
    let image = file.images.first().filter(|i| !i.mips.is_empty()).ok_or("the texture has no picture")?;
    let sampling = Sampling { clamp: file.clamp, nearest: file.nearest };
    let spec = UploadSpec { sampling, depth: file.depth, compress_textures: budget.compress_textures };
    let compute_bounds = file.sprites.is_none() && file.depth <= 1;
    let first = select_first_mip(file, budget);
    let mut scratch = Vec::new();
    let mut out = Vec::new();

    if file.is_encoded() {
        let MipData::Encoded =
            file.read_mip_into(handle, 0, first, &mut scratch, &mut out).map_err(|e| e.to_string())?
        else {
            return Err("expected encoded picture data".to_owned());
        };
        let pic = picture::decode_compact(&out).map_err(|e| e.to_string())?;
        return upload_decoded_picture(gl, pic, spec, budget.max_side, can_downsample(file), compute_bounds);
    }

    // Software GL uploads only the selected mip for 2D textures (saves ~25% RAM and LOD math).
    let end_level = if gl.caps().software && file.depth <= 1 { first + 1 } else { image.mips.len() };
    let level_count = end_level - first;

    if level_count == 1 {
        let mip = &image.mips[first];
        let MipData::Raw(pixel_format) =
            file.read_mip_into(handle, 0, first, &mut scratch, &mut out).map_err(|e| e.to_string())?
        else {
            return Err("video textures are not loaded as pictures".to_owned());
        };
        let (mut w, mut h) = (mip.width, mip.height);
        if can_downsample(file)
            && w.max(h) > budget.max_side
            && let Some(pic_fmt) = match pixel_format {
                PixelFormat::Rgba8 => Some(PictureFormat::Rgba8),
                PixelFormat::Rg8 => Some(PictureFormat::Rg8),
                PixelFormat::R8 => Some(PictureFormat::R8),
                _ => None,
            }
        {
            downsample_until(&mut w, &mut h, pic_fmt, &mut out, budget.max_side);
        }
        let region = PictureRegion::for_file(file, w, h);
        return match pixel_format {
            PixelFormat::Rgba8 if file.depth <= 1 => {
                upload_rgba_compact(gl, region, out, spec, compute_bounds)
            }
            PixelFormat::R8 => {
                let bounds =
                    if compute_bounds { mask_bounds_r8(&out, region, false) } else { MaskBounds::default() };
                let tex = upload_r8_or_rg8(gl, TextureFormat::R8, (w, h), &out, spec, None)?;
                Ok((tex, bounds))
            }
            PixelFormat::Rg8 => {
                let bounds =
                    if compute_bounds { mask_bounds_rg8(&out, region, false) } else { MaskBounds::default() };
                let tex = upload_r8_or_rg8(gl, TextureFormat::Rg8, (w, h), &out, spec, None)?;
                Ok((tex, bounds))
            }
            _ => {
                let tex =
                    Texture::from_levels(gl, pixel_to_gl_format(pixel_format), &[(w, h, &out)], sampling)
                        .map_err(|e| e.to_string())?;
                Ok((tex, MaskBounds::default()))
            }
        };
    }

    // Multi-mip raw texture: stream one level at a time directly into GL.
    let first_mip = &image.mips[first];
    let MipData::Raw(first_fmt) =
        file.read_mip_into(handle, 0, first, &mut scratch, &mut out).map_err(|e| e.to_string())?
    else {
        return Err("video textures are not loaded as pictures".to_owned());
    };
    let (w, h) = (first_mip.width, first_mip.height);
    let region = PictureRegion::for_file(file, w, h);
    let begin_r8 = || {
        if spec.can_rgtc(gl, w, h) {
            Texture::begin_compressed_r8_upload(gl, w, h)
        } else {
            Texture::begin_upload(gl, TextureFormat::R8, w, h)
        }
        .map_err(|e| e.to_string())
    };
    let begin_rg8 = || {
        if spec.can_rgtc(gl, w, h) {
            Texture::begin_compressed_rg8_upload(gl, w, h)
        } else {
            Texture::begin_upload(gl, TextureFormat::Rg8, w, h)
        }
        .map_err(|e| e.to_string())
    };

    let (mut upload, swizzle, compact, bounds) = match first_fmt {
        PixelFormat::R8 => {
            let bounds =
                if compute_bounds { mask_bounds_r8(&out, region, false) } else { MaskBounds::default() };
            (begin_r8()?, None, StreamCompact::None, bounds)
        }
        PixelFormat::Rg8 => {
            let bounds =
                if compute_bounds { mask_bounds_rg8(&out, region, false) } else { MaskBounds::default() };
            (begin_rg8()?, None, StreamCompact::None, bounds)
        }
        PixelFormat::Rgba8 if file.depth <= 1 => {
            let (kind, bounds) = analyze_rgba_region(&out, region, compute_bounds);
            match kind {
                RgbaKind::GrayOpaque => (begin_r8()?, Some(SWIZZLE_GRAY), StreamCompact::R8(0), bounds),
                RgbaKind::WhiteAlpha => {
                    (begin_r8()?, Some(SWIZZLE_WHITE_ALPHA), StreamCompact::R8(3), bounds)
                }
                RgbaKind::GrayAlpha => {
                    (begin_rg8()?, Some(SWIZZLE_GRAY_ALPHA), StreamCompact::Rg8(0, 3), bounds)
                }
                RgbaKind::RgOpaque => {
                    (begin_rg8()?, Some(SWIZZLE_RG_OPAQUE), StreamCompact::Rg8(0, 1), bounds)
                }
                RgbaKind::ColorOpaque if spec.can_s3tc(gl, w, h) => (
                    Texture::begin_compressed_rgba_upload(gl, w, h, true).map_err(|e| e.to_string())?,
                    None,
                    StreamCompact::None,
                    bounds,
                ),
                RgbaKind::ColorAlpha if spec.can_s3tc(gl, w, h) => (
                    Texture::begin_compressed_rgba_upload(gl, w, h, false).map_err(|e| e.to_string())?,
                    None,
                    StreamCompact::None,
                    bounds,
                ),
                _ => (
                    Texture::begin_upload(gl, TextureFormat::Rgba8, w, h).map_err(|e| e.to_string())?,
                    None,
                    StreamCompact::None,
                    bounds,
                ),
            }
        }
        _ => (
            Texture::begin_upload(gl, pixel_to_gl_format(first_fmt), w, h).map_err(|e| e.to_string())?,
            None,
            StreamCompact::None,
            MaskBounds::default(),
        ),
    };

    compact.apply(&mut out);
    upload.level(0, w, h, &out).map_err(|e| e.to_string())?;
    for (dst, level) in (first + 1..end_level).enumerate() {
        let mip = &image.mips[level];
        let MipData::Raw(_) =
            file.read_mip_into(handle, 0, level, &mut scratch, &mut out).map_err(|e| e.to_string())?
        else {
            return Err("video textures are not loaded as pictures".to_owned());
        };
        compact.apply(&mut out);
        upload.level((dst + 1) as u32, mip.width, mip.height, &out).map_err(|e| e.to_string())?;
    }
    let tex = upload.finish(sampling, swizzle).map_err(|e| e.to_string())?;
    Ok((tex, bounds))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_encoded_tex(mips: &[(u32, u32)], img_w: u32, img_h: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"TEXV0001\0");
        bytes.extend_from_slice(b"TEXI0001\0");
        bytes.extend_from_slice(&0u32.to_le_bytes()); // Rgba8
        bytes.extend_from_slice(&0u32.to_le_bytes()); // flags
        bytes.extend_from_slice(&img_w.to_le_bytes());
        bytes.extend_from_slice(&img_h.to_le_bytes());
        bytes.extend_from_slice(&img_w.to_le_bytes());
        bytes.extend_from_slice(&img_h.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes()); // avg color
        bytes.extend_from_slice(b"TEXB0003\0");
        bytes.extend_from_slice(&1u32.to_le_bytes()); // 1 image
        bytes.extend_from_slice(&13i32.to_le_bytes()); // PNG kind (encoded)
        bytes.extend_from_slice(&(mips.len() as u32).to_le_bytes());
        for &(w, h) in mips {
            bytes.extend_from_slice(&w.to_le_bytes());
            bytes.extend_from_slice(&h.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes()); // not lz4
            bytes.extend_from_slice(&0u32.to_le_bytes()); // unpacked
            bytes.extend_from_slice(&4u32.to_le_bytes()); // 4 dummy bytes
            bytes.extend_from_slice(&[0u8; 4]);
        }
        bytes
    }

    #[test]
    fn encoded_mip_skip_preserves_mip0_resolution_and_format_code() {
        let raw = synthetic_encoded_tex(&[(3840, 2160), (1920, 1080), (960, 540)], 3840, 2160);
        let file = TextureFile::parse(&raw).unwrap();
        assert!(file.is_encoded());
        assert_eq!(texture_format_code(&file), 0);
        assert_eq!(texture_resolution(&file), [3840.0, 2160.0, 3840.0, 2160.0]);
        assert_eq!(
            select_first_mip(&file, TextureBudget { max_side: 2560, mip_bias: 0, compress_textures: true }),
            1
        );
        assert_eq!(
            select_first_mip(&file, TextureBudget { max_side: 2560, mip_bias: 1, compress_textures: true }),
            2
        );
        assert_eq!(
            select_first_mip(&file, TextureBudget { max_side: 1280, mip_bias: 0, compress_textures: true }),
            2
        );
    }

    #[test]
    fn rgba_analysis_and_in_place_compaction_keep_exact_channels() {
        let full_2x1 = PictureRegion::full(2, 1);

        let mut gray = vec![10, 10, 10, 255, 200, 200, 200, 255];
        assert_eq!(analyze_rgba_region(&gray, full_2x1, false).0, RgbaKind::GrayOpaque);
        compact_rgba_to_r8(&mut gray, 0);
        assert_eq!(gray, [10, 200]);

        let mut white_alpha = vec![255, 255, 255, 0, 255, 255, 255, 128];
        assert_eq!(analyze_rgba_region(&white_alpha, full_2x1, false).0, RgbaKind::WhiteAlpha);
        compact_rgba_to_r8(&mut white_alpha, 3);
        assert_eq!(white_alpha, [0, 128]);

        let mut gray_alpha = vec![40, 40, 40, 100, 90, 90, 90, 255];
        assert_eq!(analyze_rgba_region(&gray_alpha, full_2x1, false).0, RgbaKind::GrayAlpha);
        compact_rgba_to_rg8_channels(&mut gray_alpha, 0, 3);
        assert_eq!(gray_alpha, [40, 100, 90, 255]);

        let mut rg_opaque = vec![127, 127, 0, 255, 90, 210, 0, 255];
        assert_eq!(analyze_rgba_region(&rg_opaque, full_2x1, false).0, RgbaKind::RgOpaque);
        compact_rgba_to_rg8_channels(&mut rg_opaque, 0, 1);
        assert_eq!(rg_opaque, [127, 127, 90, 210]);

        assert_eq!(
            analyze_rgba_region(&[10, 20, 30, 255], PictureRegion::full(1, 1), false).0,
            RgbaKind::ColorOpaque
        );
        assert_eq!(
            analyze_rgba_region(&[10, 20, 30, 128], PictureRegion::full(1, 1), false).0,
            RgbaKind::ColorAlpha
        );
    }

    #[test]
    fn npot_zero_padding_rules_and_mask_bounds() {
        // 4x4 stored with 3x2 valid picture region and all-zero NPOT padding.
        let region = PictureRegion { width: 4, height: 4, pic_w: 3, pic_h: 2, exact_pw: 3.0, exact_ph: 2.0 };
        let make_padded = |fill: [u8; 4], pad: [u8; 4]| -> Vec<u8> {
            let mut buf = vec![0u8; 4 * 4 * 4];
            for y in 0..4usize {
                for x in 0..4usize {
                    let px = if x < 3 && y < 2 { fill } else { pad };
                    let off = (y * 4 + x) * 4;
                    buf[off..off + 4].copy_from_slice(&px);
                }
            }
            buf
        };

        // GrayOpaque ignores all-zero NPOT padding.
        let gray_padded = make_padded([80, 80, 80, 255], [0, 0, 0, 0]);
        assert_eq!(analyze_rgba_region(&gray_padded, region, false).0, RgbaKind::GrayOpaque);

        // RgOpaque ignores all-zero NPOT padding.
        let rg_padded = make_padded([127, 127, 0, 255], [0, 0, 0, 0]);
        let (kind, bounds) = analyze_rgba_region(&rg_padded, region, true);
        assert_eq!(kind, RgbaKind::RgOpaque);
        assert_eq!(bounds.non_neutral_rg, Some(EMPTY_MASK_RECT));
        assert_eq!(bounds.nonzero_r, Some([0.0, 0.0, 1.0, 1.0]));

        // ColorOpaque must NOT ignore all-zero NPOT padding (falls back to ColorAlpha).
        let color_padded = make_padded([10, 20, 30, 255], [0, 0, 0, 0]);
        assert_eq!(analyze_rgba_region(&color_padded, region, false).0, RgbaKind::ColorAlpha);

        // WhiteAlpha with all-zero padding falls back to GrayAlpha (preserving black transparent border).
        let white_alpha_padded = make_padded([255, 255, 255, 128], [0, 0, 0, 0]);
        assert_eq!(analyze_rgba_region(&white_alpha_padded, region, false).0, RgbaKind::GrayAlpha);

        // Non-zero colored padding is never ignored for GrayOpaque or RgOpaque.
        let bad_pad_gray = make_padded([80, 80, 80, 255], [5, 10, 15, 255]);
        assert_eq!(analyze_rgba_region(&bad_pad_gray, region, false).0, RgbaKind::ColorOpaque);
        let bad_pad_rg = make_padded([127, 127, 0, 255], [5, 10, 15, 255]);
        assert_eq!(analyze_rgba_region(&bad_pad_rg, region, false).0, RgbaKind::ColorOpaque);
    }

    #[test]
    fn mask_bounds_padding_clamping_and_noop_across_formats() {
        // 100x50 valid region inside 128x64 NPOT buffer; active pixel at (50, 25) and garbage in padding.
        let region =
            PictureRegion { width: 128, height: 64, pic_w: 100, pic_h: 50, exact_pw: 100.0, exact_ph: 50.0 };

        // RGBA8: all-zero valid region with garbage in padding -> nonzero_r is EMPTY_MASK_RECT.
        let mut rgba = vec![0u8; 128 * 64 * 4];
        // Put non-zero pixel strictly in NPOT padding (must be ignored by MaskBounds).
        let pad_off = (10 * 128 + 110) * 4;
        rgba[pad_off..pad_off + 4].copy_from_slice(&[255, 255, 0, 255]);
        let (_, b_empty) = analyze_rgba_region(&rgba, region, true);
        assert_eq!(b_empty.nonzero_r, Some(EMPTY_MASK_RECT));

        // Now paint neutral flow (127,127,0,255) & (128,126,0,255) across valid region and one active pixel at (50,25).
        for y in 0..50usize {
            for x in 0..100usize {
                let off = (y * 128 + x) * 4;
                let px = if (x + y) % 2 == 0 { [127, 127, 0, 255] } else { [128, 126, 0, 255] };
                rgba[off..off + 4].copy_from_slice(&px);
            }
        }
        let (_, b_neutral) = analyze_rgba_region(&rgba, region, true);
        assert_eq!(b_neutral.non_neutral_rg, Some(EMPTY_MASK_RECT));

        let act_off = (25 * 128 + 50) * 4;
        rgba[act_off..act_off + 4].copy_from_slice(&[200, 127, 0, 255]);
        let (_, b_one) = analyze_rgba_region(&rgba, region, true);
        assert_eq!(b_one.non_neutral_rg, Some([48.0 / 100.0, 23.0 / 50.0, 53.0 / 100.0, 28.0 / 50.0]));

        // R8 native (no swizzle) -> non_neutral_rg is None; gray_swizzle -> computes both.
        let mut r8 = vec![0u8; 128 * 64];
        r8[25 * 128 + 50] = 42;
        let b_r8_raw = mask_bounds_r8(&r8, region, false);
        assert_eq!(b_r8_raw.nonzero_r, Some([48.0 / 100.0, 23.0 / 50.0, 53.0 / 100.0, 28.0 / 50.0]));
        assert_eq!(b_r8_raw.non_neutral_rg, None);

        let r8_neutral = vec![127u8; 128 * 64];
        let b_r8_gray = mask_bounds_r8(&r8_neutral, region, true);
        assert_eq!(b_r8_gray.nonzero_r, Some([0.0, 0.0, 1.0, 1.0]));
        assert_eq!(b_r8_gray.non_neutral_rg, Some(EMPTY_MASK_RECT));

        // RG8 native vs gray-alpha swizzle.
        let mut rg8 = vec![127u8; 128 * 64 * 2];
        rg8[(25 * 128 + 50) * 2 + 1] = 200; // G active, R neutral
        let b_rg8_raw = mask_bounds_rg8(&rg8, region, false);
        assert_eq!(b_rg8_raw.non_neutral_rg, Some([48.0 / 100.0, 23.0 / 50.0, 53.0 / 100.0, 28.0 / 50.0]));
        // With GrayAlpha swizzle, stored G is alpha, sampled G == R == 127 -> neutral no-op!
        let b_rg8_ga = mask_bounds_rg8(&rg8, region, true);
        assert_eq!(b_rg8_ga.non_neutral_rg, Some(EMPTY_MASK_RECT));

        // Truncated data safely returns default without panicking.
        assert_eq!(
            analyze_rgba_region(&[0u8; 4], region, true),
            (RgbaKind::ColorAlpha, MaskBounds::default())
        );
        assert_eq!(mask_bounds_r8(&[0u8; 4], region, false), MaskBounds::default());
        assert_eq!(mask_bounds_rg8(&[0u8; 4], region, false), MaskBounds::default());
    }

    #[test]
    fn picture_region_scales_raw_npot_mips_and_keeps_encoded_full() {
        let mut raw = Vec::new();
        raw.extend_from_slice(b"TEXV0001\0");
        raw.extend_from_slice(b"TEXI0001\0");
        raw.extend_from_slice(&0u32.to_le_bytes()); // Rgba8
        raw.extend_from_slice(&0u32.to_le_bytes()); // flags
        raw.extend_from_slice(&1024u32.to_le_bytes()); // stored w
        raw.extend_from_slice(&1024u32.to_le_bytes()); // stored h
        raw.extend_from_slice(&960u32.to_le_bytes()); // image w
        raw.extend_from_slice(&540u32.to_le_bytes()); // image h
        raw.extend_from_slice(&0u32.to_le_bytes()); // avg color
        raw.extend_from_slice(b"TEXB0001\0");
        raw.extend_from_slice(&1u32.to_le_bytes()); // 1 image
        raw.extend_from_slice(&1u32.to_le_bytes()); // 1 mip
        raw.extend_from_slice(&1024u32.to_le_bytes());
        raw.extend_from_slice(&1024u32.to_le_bytes());
        raw.extend_from_slice(&4u32.to_le_bytes()); // dummy len
        raw.extend_from_slice(&[0u8; 4]);
        let file = TextureFile::parse(&raw).unwrap();
        assert!(!file.is_encoded());

        let mip0 = PictureRegion::for_file(&file, 1024, 1024);
        assert_eq!(mip0.pic_w, 960);
        assert_eq!(mip0.pic_h, 540);
        assert_eq!(mip0.exact_pw, 960.0);
        assert_eq!(mip0.exact_ph, 540.0);

        let mip1 = PictureRegion::for_file(&file, 512, 512);
        assert_eq!(mip1.pic_w, 480);
        assert_eq!(mip1.pic_h, 270);
        assert_eq!(mip1.exact_pw, 480.0);
        assert_eq!(mip1.exact_ph, 270.0);

        let enc_bytes = synthetic_encoded_tex(&[(1920, 1080)], 1920, 1080);
        let enc_file = TextureFile::parse(&enc_bytes).unwrap();
        let enc_reg = PictureRegion::for_file(&enc_file, 960, 540);
        assert_eq!(enc_reg, PictureRegion::full(960, 540));
    }

    #[test]
    fn downsample_until_caps_single_mip_dimensions() {
        let mut data = vec![128u8; 8 * 4 * 4];
        let (mut w, mut h) = (8, 4);
        downsample_until(&mut w, &mut h, PictureFormat::Rgba8, &mut data, 2);
        assert_eq!((w, h), (2, 1));
        assert_eq!(data.len(), 2 * 4);
        assert!(data.iter().all(|&b| b == 128));
    }

    #[test]
    fn mip_bias_respects_nearest_and_volume_flags() {
        let mut raw = synthetic_encoded_tex(&[(1024, 1024), (512, 512), (256, 256)], 1024, 1024);
        // Set FLAG_NEAREST (bit 0) at byte offset 22..26 (after TEXV\0 + TEXI\0 + format u32).
        raw[22..26].copy_from_slice(&1u32.to_le_bytes());
        let file = TextureFile::parse(&raw).unwrap();
        assert!(file.nearest);
        assert!(!can_downsample(&file));
        assert_eq!(
            select_first_mip(&file, TextureBudget { max_side: 1024, mip_bias: 2, compress_textures: true }),
            0,
            "nearest textures ignore mip_bias"
        );
    }
}
