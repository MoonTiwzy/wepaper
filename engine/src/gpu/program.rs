//! Shader programs: compiling, linking, reflection and the on-disk cache.

use std::path::PathBuf;

use glow::HasContext;

use super::{Caps, Gl};
use crate::read::{FNV_SEED, fnv};

/// Bump whenever the on-disk program binary layout or compiler flags change.
const CACHE_VERSION: u32 = 2;

/// Vertex attributes sit at the same location in every program, so one mesh draws
/// with any of them.
pub const ATTRIBUTES: &[(&str, u32)] = &[
    ("a_Position", 0),
    ("a_TexCoord", 1),
    ("a_Color", 2),
    ("a_TexCoordVec4", 3),
    ("a_TexCoordVec4C1", 4),
    ("a_TexCoordVec4C2", 5),
    ("a_TexCoordC2", 6),
    ("a_BlendIndices", 7),
    ("a_BlendWeights", 8),
    ("a_Normal", 9),
    ("a_Tangent4", 10),
    ("a_TexCoordVec3", 11),
    ("a_PositionVec4", 12),
    ("a_TexCoordVec4C3", 13),
    ("a_TexCoordC4", 14),
];

/// A shader that did not compile or link, with what the driver said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramError {
    /// `vertex`, `fragment` or `link`.
    pub stage: &'static str,
    /// The driver's log.
    pub log: String,
}

impl std::fmt::Display for ProgramError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} shader: {}", self.stage, self.log.trim())
    }
}

impl std::error::Error for ProgramError {}

/// One compiled shader stage (vertex or fragment) that can be linked into multiple
/// programs without recompiling. Deleted when dropped.
pub struct CompiledShader {
    gl: Gl,
    raw: glow::Shader,
}

impl Drop for CompiledShader {
    fn drop(&mut self) {
        // SAFETY: the shader belongs to the process's one context, current on this thread.
        unsafe { self.gl.raw().delete_shader(self.raw) };
    }
}

/// One uniform of a linked program.
#[derive(Debug, Clone)]
pub struct Uniform {
    /// Its name, without `[0]`.
    pub name: String,
    /// Its GL type (`glow::FLOAT_VEC4`, `glow::SAMPLER_2D`, ...).
    pub kind: u32,
    /// How many elements it has; 1 unless it is an array.
    pub count: i32,
    location: glow::UniformLocation,
}

/// A linked program. Deleted when dropped.
pub struct Program {
    gl: Gl,
    raw: glow::Program,
    /// Every uniform the driver kept.
    pub uniforms: Vec<Uniform>,
}

impl Program {
    /// Compiles one vertex shader stage for reuse across multiple links.
    pub fn compile_vertex(gl: &Gl, source: &str) -> Result<CompiledShader, ProgramError> {
        Self::compile_stage(gl, glow::VERTEX_SHADER, "vertex", source)
    }

    /// Compiles one fragment shader stage for reuse across multiple links.
    pub fn compile_fragment(gl: &Gl, source: &str) -> Result<CompiledShader, ProgramError> {
        Self::compile_stage(gl, glow::FRAGMENT_SHADER, "fragment", source)
    }

    fn compile_stage(
        gl: &Gl,
        kind: u32,
        stage: &'static str,
        source: &str,
    ) -> Result<CompiledShader, ProgramError> {
        // SAFETY: the context is current; the shader is checked before returning and deleted on failure.
        unsafe {
            let raw = gl.raw().create_shader(kind).map_err(|log| ProgramError { stage, log })?;
            gl.raw().shader_source(raw, source);
            gl.raw().compile_shader(raw);
            if gl.raw().get_shader_compile_status(raw) {
                Ok(CompiledShader { gl: gl.clone(), raw })
            } else {
                let log = gl.raw().get_shader_info_log(raw);
                gl.raw().delete_shader(raw);
                Err(ProgramError { stage, log })
            }
        }
    }

    /// Links previously compiled vertex and fragment stages.
    ///
    /// Pass `cacheable = true` only for programs that will be persisted with [`save`](Self::save);
    /// leaving it `false` avoids telling the driver to keep retrievable binary copies in RAM.
    pub fn link_stages(
        gl: &Gl,
        vertex: &CompiledShader,
        fragment: &CompiledShader,
        cacheable: bool,
    ) -> Result<Self, ProgramError> {
        // SAFETY: the context is current; the program is checked before use and deleted on failure.
        unsafe {
            let raw = gl.raw().create_program().map_err(|log| ProgramError { stage: "link", log })?;
            gl.raw().attach_shader(raw, vertex.raw);
            gl.raw().attach_shader(raw, fragment.raw);
            for &(name, location) in ATTRIBUTES {
                gl.raw().bind_attrib_location(raw, location, name);
            }
            if cacheable && gl.caps().program_binary && gl.cache_dir().is_some() {
                gl.raw().program_binary_retrievable_hint(raw, true);
            }
            gl.raw().link_program(raw);
            gl.raw().detach_shader(raw, vertex.raw);
            gl.raw().detach_shader(raw, fragment.raw);
            if !gl.raw().get_program_link_status(raw) {
                let log = gl.raw().get_program_info_log(raw);
                gl.raw().delete_program(raw);
                return Err(ProgramError { stage: "link", log });
            }
            Ok(Self::reflect(gl, raw))
        }
    }

    /// Compiles and links a program, marking it retrievable when a disk cache directory is configured.
    pub fn link(gl: &Gl, vertex: &str, fragment: &str) -> Result<Self, ProgramError> {
        let vs = Self::compile_vertex(gl, vertex)?;
        let fs = Self::compile_fragment(gl, fragment)?;
        Self::link_stages(gl, &vs, &fs, true)
    }

    /// Compiles and links a program that will not be saved to disk (skips the retrievable-binary hint).
    pub fn link_uncached(gl: &Gl, vertex: &str, fragment: &str) -> Result<Self, ProgramError> {
        let vs = Self::compile_vertex(gl, vertex)?;
        let fs = Self::compile_fragment(gl, fragment)?;
        Self::link_stages(gl, &vs, &fs, false)
    }

    /// The program saved under `key` by an earlier run on this driver, if there is one.
    pub fn restore(gl: &Gl, key: u64) -> Option<Self> {
        let file = cache_file(gl, key)?;
        let bytes = std::fs::read(file).ok()?;
        if bytes.len() < 4 {
            return None;
        }
        let format = u32::from_le_bytes(bytes[..4].try_into().expect("four bytes"));
        // SAFETY: the context is current; a binary the driver does not accept only
        // fails the link, which is checked before the program is used.
        unsafe {
            let raw = gl.raw().create_program().ok()?;
            gl.raw().program_binary(raw, &glow::ProgramBinary { buffer: bytes[4..].to_vec(), format });
            // Drain any GL error raised by a rejected or stale driver binary.
            for _ in 0..16 {
                if gl.raw().get_error() == glow::NO_ERROR {
                    break;
                }
            }
            if !gl.raw().get_program_link_status(raw) {
                gl.raw().delete_program(raw);
                return None;
            }
            Some(Self::reflect(gl, raw))
        }
    }

    /// Saves the linked program under `key` for later runs. Failing to only means
    /// the next run compiles again.
    pub fn save(&self, key: u64) {
        let Some(file) = cache_file(&self.gl, key) else { return };
        // SAFETY: the context is current and the program is linked.
        let Some(binary) = (unsafe { self.gl.raw().get_program_binary(self.raw) }) else { return };
        if binary.buffer.is_empty() {
            return;
        }
        let mut bytes = binary.format.to_le_bytes().to_vec();
        bytes.extend_from_slice(&binary.buffer);
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let part = file.with_extension(format!("{}.part", std::process::id()));
        if std::fs::write(&part, bytes).is_ok() && std::fs::rename(&part, file).is_err() {
            let _ = std::fs::remove_file(&part);
        }
    }

    /// Reads the uniforms of a linked program and binds `g_Texture<N>` samplers to unit `N` once.
    ///
    /// # Safety
    /// The context must be current and `raw` a linked program of it.
    unsafe fn reflect(gl: &Gl, raw: glow::Program) -> Self {
        let mut uniforms = Vec::new();
        let mut bound = false;
        // SAFETY: per this function's contract.
        unsafe {
            for index in 0..gl.raw().get_active_uniforms(raw) {
                let Some(active) = gl.raw().get_active_uniform(raw, index) else { continue };
                let Some(location) = gl.raw().get_uniform_location(raw, &active.name) else { continue };
                let name = active.name.split('[').next().unwrap_or(&active.name).to_owned();
                if let Some(unit) = texture_sampler_unit(&name, active.utype) {
                    if !bound {
                        gl.use_program(raw);
                        bound = true;
                    }
                    gl.raw().uniform_1_i32(Some(&location), unit as i32);
                }
                uniforms.push(Uniform { name, kind: active.utype, count: active.size, location });
            }
        }
        Self { gl: gl.clone(), raw, uniforms }
    }

    /// The uniform called `name`, if the program has it.
    pub fn uniform(&self, name: &str) -> Option<&Uniform> {
        self.uniforms.iter().find(|u| u.name == name)
    }

    /// Makes this the program that draws.
    pub fn bind(&self) {
        self.gl.use_program(self.raw);
    }

    /// Sets a uniform from floats, as many as its type takes. The program must be bound.
    pub fn set(&self, uniform: &Uniform, values: &[f32]) {
        let location = Some(&uniform.location);
        let gl = self.gl.raw();
        let take = |per: usize| &values[..values.len().min(per * uniform.count.max(1) as usize) / per * per];
        // SAFETY: the program is bound and each slice is a whole number of elements of the uniform's type.
        unsafe {
            match uniform.kind {
                glow::FLOAT => gl.uniform_1_f32_slice(location, take(1)),
                glow::FLOAT_VEC2 => gl.uniform_2_f32_slice(location, take(2)),
                glow::FLOAT_VEC3 => gl.uniform_3_f32_slice(location, take(3)),
                glow::FLOAT_VEC4 => gl.uniform_4_f32_slice(location, take(4)),
                glow::FLOAT_MAT3 => gl.uniform_matrix_3_f32_slice(location, false, take(9)),
                glow::FLOAT_MAT4 => gl.uniform_matrix_4_f32_slice(location, false, take(16)),
                glow::FLOAT_MAT4x3 => gl.uniform_matrix_4x3_f32_slice(location, false, take(12)),
                glow::INT
                | glow::BOOL
                | glow::SAMPLER_2D
                | glow::SAMPLER_3D
                | glow::SAMPLER_2D_SHADOW
                | glow::SAMPLER_CUBE => {
                    if let Some(first) = values.first() {
                        gl.uniform_1_i32(location, *first as i32);
                    }
                }
                _ => {}
            }
        }
    }

    /// Points a sampler uniform at a texture unit. The program must be bound.
    pub fn set_sampler(&self, uniform: &Uniform, unit: u32) {
        // SAFETY: the program is bound and the location is one of its own.
        unsafe { self.gl.raw().uniform_1_i32(Some(&uniform.location), unit as i32) };
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        // SAFETY: the program belongs to the process's one context, current on this thread.
        unsafe {
            let current = self.gl.raw().get_parameter_i32(glow::CURRENT_PROGRAM);
            if current > 0 && current as u32 == self.raw.0.get() {
                self.gl.raw().use_program(None);
            }
            self.gl.raw().delete_program(self.raw);
        }
        self.gl.invalidate();
    }
}

/// Returns the fixed texture unit `N` (`0..16`) for a sampler uniform named `g_Texture<N>`.
fn texture_sampler_unit(name: &str, kind: u32) -> Option<u32> {
    if !matches!(kind, glow::SAMPLER_2D | glow::SAMPLER_3D | glow::SAMPLER_2D_SHADOW | glow::SAMPLER_CUBE) {
        return None;
    }
    let suffix = name.strip_prefix("g_Texture")?;
    if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if suffix.len() > 1 && suffix.starts_with('0') {
        return None;
    }
    suffix.parse::<u32>().ok().filter(|&unit| unit < 16)
}

/// Stable hash of the driver identity and shader mode so binaries from one driver
/// or compatibility mode are never loaded by another.
fn driver_key(caps: &Caps) -> u64 {
    let mut hash = fnv(FNV_SEED, caps.vendor.as_bytes());
    hash = fnv(hash, &[0]);
    hash = fnv(hash, caps.renderer.as_bytes());
    hash = fnv(hash, &[0]);
    hash = fnv(hash, caps.version.as_bytes());
    hash = fnv(hash, &[0, u8::from(caps.lenient_shaders)]);
    fnv(hash, &CACHE_VERSION.to_le_bytes())
}

/// Where the program saved under `key` lives for this exact driver.
fn cache_file(gl: &Gl, key: u64) -> Option<PathBuf> {
    if !gl.caps().program_binary {
        return None;
    }
    let driver = driver_key(gl.caps());
    Some(gl.cache_dir()?.join(format!("{driver:016x}-{key:016x}.bin")))
}

#[cfg(test)]
mod tests {
    use super::{Caps, driver_key, texture_sampler_unit};

    #[test]
    fn sampler_unit_parses_g_texture_slots() {
        assert_eq!(texture_sampler_unit("g_Texture0", glow::SAMPLER_2D), Some(0));
        assert_eq!(texture_sampler_unit("g_Texture15", glow::SAMPLER_CUBE), Some(15));
        assert_eq!(texture_sampler_unit("g_Texture16", glow::SAMPLER_2D), None);
        assert_eq!(texture_sampler_unit("g_Texture01", glow::SAMPLER_2D), None);
        assert_eq!(texture_sampler_unit("g_Texture0Resolution", glow::FLOAT_VEC4), None);
        assert_eq!(texture_sampler_unit("g_Texture0", glow::FLOAT), None);
        assert_eq!(texture_sampler_unit("u_Texture", glow::SAMPLER_2D), None);
    }

    #[test]
    fn driver_key_separates_vendor_renderer_version_and_leniency() {
        let base = Caps {
            vendor: "NVIDIA Corporation".into(),
            renderer: "NVIDIA GeForce GTX 1060/PCIe/SSE2".into(),
            version: "4.6.0 NVIDIA 580.00".into(),
            lenient_shaders: true,
            ..Caps::default()
        };
        let strict = Caps { lenient_shaders: false, ..base.clone() };
        let soft = Caps {
            vendor: "Mesa".into(),
            renderer: "llvmpipe (LLVM 20.1.0, 256 bits)".into(),
            version: "4.5 (Core Profile) Mesa 25.0".into(),
            software: true,
            lenient_shaders: false,
            ..Caps::default()
        };
        let bumped = Caps { version: "4.6.0 NVIDIA 580.01".into(), ..base.clone() };
        assert_ne!(driver_key(&base), driver_key(&strict));
        assert_ne!(driver_key(&base), driver_key(&soft));
        assert_ne!(driver_key(&base), driver_key(&bumped));
        assert_eq!(driver_key(&base), driver_key(&base.clone()));
    }
}
