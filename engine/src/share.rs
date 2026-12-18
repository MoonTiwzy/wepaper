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

/// Minimum texture side (in pixels) for online GPU S3TC compression of decoded color textures.
const S3TC_MIN_SIDE: u32 = 256;

/// Swizzle for grayscale stored in `R8`: `(r, r, r, 1)`.
const SWIZZLE_GRAY: [u32; 4] = [glow::RED, glow::RED, glow::RED, glow::ONE];
/// Swizzle for white+alpha masks stored in `R8`: `(1, 1, 1, r)`.
const SWIZZLE_WHITE_ALPHA: [u32; 4] = [glow::ONE, glow::ONE, glow::ONE, glow::RED];
/// Swizzle for grayscale+alpha stored in `RG8`: `(r, r, r, g)`.
const SWIZZLE_GRAY_ALPHA: [u32; 4] = [glow::RED, glow::RED, glow::RED, glow::GREEN];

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
            Some(TextureSource::UserFile(path)) => upload_user_file(gl, path, budget).map(|(tex, _)| tex),
            None => return white.raw(),
        };
        match uploaded {
            Ok(tex) => {
                let raw = tex.raw();
                *self.texture.borrow_mut() = Some(tex);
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
        let (texture, resolution) =
            upload_user_file(&self.gl, path, budget).map_err(|e| format!("{name}: {e}"))?;
        let shared = Rc::new(SharedTexture {
            texture: RefCell::new(Some(texture)),
            resolution,
            sprites: None,
            format_code: 0,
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
                && let Ok(tex) = upload_from_files(&self.gl, files, &path, budget)
            {
                *shared.texture.borrow_mut() = Some(tex);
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
        let uploaded = if lazy {
            None
        } else {
            Some(
                upload_from_handle(&self.gl, &file, &handle, budget)
                    .map_err(|e| format!("texture {name}: {e}"))?,
            )
        };
        let shared = Rc::new(SharedTexture {
            texture: RefCell::new(uploaded),
            resolution,
            sprites: file.sprites,
            format_code,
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

fn can_s3tc_compress(
    gl: &Gl,
    width: u32,
    height: u32,
    sampling: Sampling,
    depth: u32,
    compress: bool,
) -> bool {
    compress
        && gl.caps().s3tc
        && !gl.caps().software
        && !sampling.nearest
        && depth <= 1
        && width >= S3TC_MIN_SIDE
        && height >= S3TC_MIN_SIDE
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
    /// Color pixels, all `a == 255` (eligible for DXT1).
    ColorOpaque,
    /// Color pixels with transparency (eligible for DXT5).
    ColorAlpha,
}

fn analyze_rgba(rgba: &[u8]) -> RgbaKind {
    let mut all_gray = true;
    let mut all_white = true;
    let mut all_opaque = true;
    for px in rgba.as_chunks::<4>().0 {
        let (r, g, b, a) = (px[0], px[1], px[2], px[3]);
        if r != g || g != b {
            all_gray = false;
            all_white = false;
        } else if r != 255 {
            all_white = false;
        }
        if a != 255 {
            all_opaque = false;
        }
        if !all_gray && !all_opaque {
            return RgbaKind::ColorAlpha;
        }
    }
    if all_gray && all_opaque {
        RgbaKind::GrayOpaque
    } else if all_white {
        RgbaKind::WhiteAlpha
    } else if all_gray {
        RgbaKind::GrayAlpha
    } else if all_opaque {
        RgbaKind::ColorOpaque
    } else {
        RgbaKind::ColorAlpha
    }
}

/// Compacts RGBA8 in place to `R8` (taking byte `channel` of each pixel).
fn compact_rgba_to_r8(data: &mut Vec<u8>, channel: usize) {
    let pixels = data.len() / 4;
    for i in 0..pixels {
        data[i] = data[i * 4 + channel];
    }
    data.truncate(pixels);
}

/// Compacts RGBA8 in place to `RG8` (`[r, a]` per pixel).
fn compact_rgba_to_rg8(data: &mut Vec<u8>) {
    let pixels = data.len() / 4;
    for i in 0..pixels {
        let r = data[i * 4];
        let a = data[i * 4 + 3];
        data[i * 2] = r;
        data[i * 2 + 1] = a;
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

fn upload_rgba_compact(
    gl: &Gl,
    width: u32,
    height: u32,
    mut data: Vec<u8>,
    sampling: Sampling,
    depth: u32,
    compress_textures: bool,
) -> Result<Texture, String> {
    if depth <= 1 {
        match analyze_rgba(&data) {
            RgbaKind::GrayOpaque => {
                compact_rgba_to_r8(&mut data, 0);
                return Texture::from_levels_swizzled(
                    gl,
                    TextureFormat::R8,
                    &[(width, height, &data)],
                    sampling,
                    Some(SWIZZLE_GRAY),
                )
                .map_err(|e| e.to_string());
            }
            RgbaKind::WhiteAlpha => {
                compact_rgba_to_r8(&mut data, 3);
                return Texture::from_levels_swizzled(
                    gl,
                    TextureFormat::R8,
                    &[(width, height, &data)],
                    sampling,
                    Some(SWIZZLE_WHITE_ALPHA),
                )
                .map_err(|e| e.to_string());
            }
            RgbaKind::GrayAlpha => {
                compact_rgba_to_rg8(&mut data);
                return Texture::from_levels_swizzled(
                    gl,
                    TextureFormat::Rg8,
                    &[(width, height, &data)],
                    sampling,
                    Some(SWIZZLE_GRAY_ALPHA),
                )
                .map_err(|e| e.to_string());
            }
            RgbaKind::ColorOpaque
                if can_s3tc_compress(gl, width, height, sampling, depth, compress_textures) =>
            {
                return Texture::from_rgba_compressed(gl, &[(width, height, &data)], sampling, true)
                    .map_err(|e| e.to_string());
            }
            RgbaKind::ColorAlpha
                if can_s3tc_compress(gl, width, height, sampling, depth, compress_textures) =>
            {
                return Texture::from_rgba_compressed(gl, &[(width, height, &data)], sampling, false)
                    .map_err(|e| e.to_string());
            }
            _ => {}
        }
    }
    Texture::from_levels_swizzled(gl, TextureFormat::Rgba8, &[(width, height, &data)], sampling, None)
        .map_err(|e| e.to_string())
}

fn upload_decoded_picture(
    gl: &Gl,
    mut pic: DecodedPicture,
    sampling: Sampling,
    depth: u32,
    max_side: u32,
    allow_downsample: bool,
    compress_textures: bool,
) -> Result<Texture, String> {
    if allow_downsample {
        downsample_until(&mut pic.width, &mut pic.height, pic.format, &mut pic.data, max_side);
    }
    match (pic.format, pic.swizzle) {
        (PictureFormat::R8, PictureSwizzle::Gray) => Texture::from_levels_swizzled(
            gl,
            TextureFormat::R8,
            &[(pic.width, pic.height, &pic.data)],
            sampling,
            Some(SWIZZLE_GRAY),
        )
        .map_err(|e| e.to_string()),
        (PictureFormat::Rg8, PictureSwizzle::GrayAlpha) => Texture::from_levels_swizzled(
            gl,
            TextureFormat::Rg8,
            &[(pic.width, pic.height, &pic.data)],
            sampling,
            Some(SWIZZLE_GRAY_ALPHA),
        )
        .map_err(|e| e.to_string()),
        _ => upload_rgba_compact(gl, pic.width, pic.height, pic.data, sampling, depth, compress_textures),
    }
}

fn upload_user_file(gl: &Gl, path: &Path, budget: TextureBudget) -> Result<(Texture, [f32; 4]), String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let pic = picture::decode_compact(&bytes).map_err(|e| e.to_string())?;
    let (orig_w, orig_h) = (pic.width as f32, pic.height as f32);
    let sampling = Sampling { clamp: true, nearest: false };
    let texture =
        upload_decoded_picture(gl, pic, sampling, 1, budget.max_side, true, budget.compress_textures)?;
    Ok((texture, [orig_w, orig_h, orig_w, orig_h]))
}

fn upload_from_files(gl: &Gl, files: &Files, path: &str, budget: TextureBudget) -> Result<Texture, String> {
    let handle = files.open(path).map_err(|e| e.to_string())?;
    let file = TextureFile::parse_handle(&handle).map_err(|e| e.to_string())?;
    upload_from_handle(gl, &file, &handle, budget)
}

/// Streams a parsed `.tex` container onto the GPU one mip level at a time using
/// reusable scratch buffers so skipped mips are never read and peak RAM stays minimal.
fn upload_from_handle(
    gl: &Gl,
    file: &TextureFile,
    handle: &FileHandle<'_>,
    budget: TextureBudget,
) -> Result<Texture, String> {
    let image = file.images.first().filter(|i| !i.mips.is_empty()).ok_or("the texture has no picture")?;
    let sampling = Sampling { clamp: file.clamp, nearest: file.nearest };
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
        return upload_decoded_picture(
            gl,
            pic,
            sampling,
            file.depth,
            budget.max_side,
            can_downsample(file),
            budget.compress_textures,
        );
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
        if pixel_format == PixelFormat::Rgba8 && file.depth <= 1 && !file.nearest {
            return upload_rgba_compact(gl, w, h, out, sampling, file.depth, budget.compress_textures);
        }
        return Texture::from_levels(gl, pixel_to_gl_format(pixel_format), &[(w, h, &out)], sampling)
            .map_err(|e| e.to_string());
    }

    // Multi-mip raw texture: stream one level at a time directly into GL.
    let first_mip = &image.mips[first];
    let MipData::Raw(first_fmt) =
        file.read_mip_into(handle, 0, first, &mut scratch, &mut out).map_err(|e| e.to_string())?
    else {
        return Err("video textures are not loaded as pictures".to_owned());
    };
    let use_s3tc = first_fmt == PixelFormat::Rgba8
        && can_s3tc_compress(
            gl,
            first_mip.width,
            first_mip.height,
            sampling,
            file.depth,
            budget.compress_textures,
        );
    let mut upload = if use_s3tc {
        let opaque = matches!(analyze_rgba(&out), RgbaKind::GrayOpaque | RgbaKind::ColorOpaque);
        Texture::begin_compressed_rgba_upload(gl, first_mip.width, first_mip.height, opaque)
            .map_err(|e| e.to_string())?
    } else {
        Texture::begin_upload(gl, pixel_to_gl_format(first_fmt), first_mip.width, first_mip.height)
            .map_err(|e| e.to_string())?
    };
    upload.level(0, first_mip.width, first_mip.height, &out).map_err(|e| e.to_string())?;
    for (dst, level) in (first + 1..end_level).enumerate() {
        let mip = &image.mips[level];
        let MipData::Raw(_) =
            file.read_mip_into(handle, 0, level, &mut scratch, &mut out).map_err(|e| e.to_string())?
        else {
            return Err("video textures are not loaded as pictures".to_owned());
        };
        upload.level((dst + 1) as u32, mip.width, mip.height, &out).map_err(|e| e.to_string())?;
    }
    upload.finish(sampling, None).map_err(|e| e.to_string())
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
        let mut gray = vec![10, 10, 10, 255, 200, 200, 200, 255];
        assert_eq!(analyze_rgba(&gray), RgbaKind::GrayOpaque);
        compact_rgba_to_r8(&mut gray, 0);
        assert_eq!(gray, [10, 200]);

        let mut white_alpha = vec![255, 255, 255, 0, 255, 255, 255, 128];
        assert_eq!(analyze_rgba(&white_alpha), RgbaKind::WhiteAlpha);
        compact_rgba_to_r8(&mut white_alpha, 3);
        assert_eq!(white_alpha, [0, 128]);

        let mut gray_alpha = vec![40, 40, 40, 100, 90, 90, 90, 255];
        assert_eq!(analyze_rgba(&gray_alpha), RgbaKind::GrayAlpha);
        compact_rgba_to_rg8(&mut gray_alpha);
        assert_eq!(gray_alpha, [40, 100, 90, 255]);

        assert_eq!(analyze_rgba(&[10, 20, 30, 255]), RgbaKind::ColorOpaque);
        assert_eq!(analyze_rgba(&[10, 20, 30, 128]), RgbaKind::ColorAlpha);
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
