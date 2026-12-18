//! Output shaders: fragment shaders run over the finished frame.
//!
//! This is the hook shader plugins use. A pass is plain GLSL 330 with a small,
//! fixed interface:
//!
//! ```glsl
//! uniform sampler2D u_Frame;      // the frame so far
//! uniform vec2 u_Resolution;      // its size in pixels
//! uniform float u_Time;           // seconds the wallpaper has played
//! in vec2 v_TexCoord;             // 0..1, y up
//! out vec4 color;
//! ```
//!
//! Every other `uniform float` in the shader is a parameter that can be set by name.

use crate::gpu::{Blend, Gl, Program, Target, TextureFormat};
use crate::{Engine, LoadError};

const VERTEX: &str = "#version 330 core\nin vec3 a_Position;\nin vec2 a_TexCoord;\nout vec2 v_TexCoord;\n\
                      void main() { v_TexCoord = a_TexCoord; gl_Position = vec4(a_Position, 1.0); }\n";

/// One fragment shader of the chain.
pub struct PostPass {
    program: Program,
    /// The shader's parameters and their current values.
    pub params: Vec<(String, f32)>,
    /// Indices into `program.uniforms` matching each entry in [`params`](Self::params).
    param_uniforms: Vec<usize>,
    frame_uniform: Option<usize>,
    resolution_uniform: Option<usize>,
    time_uniform: Option<usize>,
    /// Whether the pass runs.
    pub enabled: bool,
}

impl PostPass {
    /// Compiles `fragment`, a GLSL 330 fragment shader with the interface above.
    pub fn compile(gl: &Gl, fragment: &str) -> Result<Self, LoadError> {
        let program = Program::link_uncached(gl, VERTEX, fragment).map_err(|e| LoadError(e.to_string()))?;
        let mut frame_uniform = None;
        let mut resolution_uniform = None;
        let mut time_uniform = None;
        let mut params = Vec::new();
        let mut param_uniforms = Vec::new();
        for (index, uniform) in program.uniforms.iter().enumerate() {
            match uniform.name.as_str() {
                "u_Frame" => frame_uniform = Some(index),
                "u_Resolution" => resolution_uniform = Some(index),
                "u_Time" => time_uniform = Some(index),
                _ if uniform.kind == glow::FLOAT && uniform.count == 1 => {
                    params.push((uniform.name.clone(), 0.0));
                    param_uniforms.push(index);
                }
                _ => {}
            }
        }
        Ok(Self {
            program,
            params,
            param_uniforms,
            frame_uniform,
            resolution_uniform,
            time_uniform,
            enabled: true,
        })
    }

    /// Whether this shader declares `u_Time` (animates over time).
    pub fn uses_time(&self) -> bool {
        self.time_uniform.is_some()
    }

    /// Sets a parameter; false when the shader has none of that name.
    pub fn set(&mut self, name: &str, value: f32) -> bool {
        match self.params.iter_mut().find(|(param, _)| param == name) {
            Some(param) => {
                param.1 = value;
                true
            }
            None => false,
        }
    }
}

impl Engine {
    /// Runs the enabled passes of `chain` over `frame` and puts the result into `to`
    /// (`None`: the current surface) of `size`.
    pub fn post(
        &mut self,
        chain: &[&PostPass],
        frame: &Target,
        to: Option<glow::Framebuffer>,
        size: (u32, u32),
        time: f32,
    ) {
        let enabled = chain.iter().filter(|pass| pass.enabled).count();
        if enabled == 0 {
            frame.blit(to, size);
            return;
        }
        let (width, height) = (frame.width(), frame.height());
        // At most two intermediate buffers ping-pong across any chain length.
        let mut ping: [Option<Target>; 2] = [None, None];
        let mut prev_slot: Option<usize> = None;
        for (drawn, &pass) in chain.iter().filter(|pass| pass.enabled).enumerate() {
            let last = drawn + 1 == enabled;
            let write_slot = if last {
                self.gl.bind_framebuffer(to, size);
                None
            } else {
                let slot = match prev_slot {
                    Some(0) => 1,
                    _ => 0,
                };
                if ping[slot].is_none() {
                    match self.pool.take(width, height, TextureFormat::Rgba8) {
                        Ok(target) => ping[slot] = Some(target),
                        Err(error) => {
                            log::warn!("output shader: {error}");
                            break;
                        }
                    }
                }
                ping[slot].as_ref().expect("allocated above").bind();
                Some(slot)
            };
            let input =
                prev_slot.and_then(|slot| ping[slot].as_ref()).map_or(&frame.texture, |t| &t.texture).raw();
            self.gl.set_blend(Blend::None);
            self.run(pass, input, (width, height), time);
            prev_slot = write_slot;
        }
        for target in ping.into_iter().flatten() {
            self.pool.give(target);
        }
    }

    /// Draws `picture` with `pass` over what `to` (`None`: the current surface) of
    /// `size` holds: as much of it as the alpha the pass gives its pixels, the rest
    /// what was there. One picture laid over another: a wallpaper fading into the next.
    pub fn lay_over(
        &mut self,
        pass: &PostPass,
        picture: &Target,
        to: Option<glow::Framebuffer>,
        size: (u32, u32),
    ) {
        self.gl.bind_framebuffer(to, size);
        self.gl.set_blend(Blend::Alpha);
        self.run(pass, picture.texture.raw(), (picture.width(), picture.height()), 0.0);
        self.gl.set_blend(Blend::None);
    }

    /// One pass over `input`, into whatever is bound, blended as is set.
    fn run(&mut self, pass: &PostPass, input: glow::Texture, resolution: (u32, u32), time: f32) {
        pass.program.bind();
        self.gl.bind_texture(0, input);
        if let Some(index) = pass.frame_uniform {
            pass.program.set_sampler(&pass.program.uniforms[index], 0);
        }
        if let Some(index) = pass.resolution_uniform {
            pass.program.set(&pass.program.uniforms[index], &[resolution.0 as f32, resolution.1 as f32]);
        }
        if let Some(index) = pass.time_uniform {
            pass.program.set(&pass.program.uniforms[index], &[time]);
        }
        for (&index, &(_, value)) in pass.param_uniforms.iter().zip(&pass.params) {
            pass.program.set(&pass.program.uniforms[index], &[value]);
        }
        self.fullscreen.draw();
    }
}
