//! Exact-match identification and lossless rewrites for stock Wallpaper Engine effect shaders.
//!
//! Every match checks strict source anchors so custom workshop shaders that merely reuse a
//! stock filename are never misclassified or rewritten. Every injected rewrite is guarded by a
//! `WEPAPER_*` macro that [`crate::scene::shade`] only enables when both shader stages agree.

use super::Stage;

/// Historical formula variants of stock `pulse.frag` (`AUDIOPROCESSING == 0`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PulseVariant {
    /// Current stock: `g_PulsePhase - 1.57079632679` and `vec2(g_Time * 0.08333333, g_Time * 0.02777777)`.
    V3 = 1,
    /// Intermediate stock: `g_PulsePhase` and `vec2(g_Time * 0.08333333, g_Time * 0.02777777)`.
    V2 = 2,
    /// Legacy stock: `g_PulsePhase` and `vec2(g_Time, g_Time * 0.333)`.
    V1 = 3,
}

/// Verified unmodified stock effect shader recognized during [`super::Source::load`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StockShader {
    /// Stock `shake.vert` with `WEPAPER_SHAKE_HOIST` hook injected.
    ShakeVert,
    /// Stock `shake.frag`.
    ShakeFrag {
        /// Whether the `WEPAPER_SHAKE_HOIST` hook was injected.
        hoist: bool,
        /// Whether `g_Texture2` is gated by `#if TIMEOFFSET`.
        has_timeoffset_combo: bool,
        /// Whether `g_Texture3` opacity masking is present under `#if MASK`.
        has_mask_combo: bool,
    },
    /// Stock `pulse.vert` with `WEPAPER_PULSE_HOIST` hook injected.
    PulseVert,
    /// Stock `pulse.frag`.
    PulseFrag {
        /// Exact pulse formula variant if `WEPAPER_PULSE_HOIST` was injected.
        hoist: Option<PulseVariant>,
        /// Whether `g_Texture2` opacity mask mixes back to original color under `MASK`.
        has_mask: bool,
    },
    /// Stock `waterwaves.frag`.
    WaterWavesFrag {
        /// Whether `g_Texture1` is gated by `#if MASK` (false = always sampled).
        mask_combo: bool,
        /// Whether `g_Texture2` is gated by `#if TIMEOFFSET` with `* M_PI_2`.
        has_timeoffset_combo: bool,
    },
    /// Stock UV-mode `foliagesway.frag` (`MODE == 0` masks displacement by `g_Texture1`).
    FoliageSwayFrag,
    /// Stock evenly-spaced 13/7-tap `blur*_gaussian.vert` compatible with `WEPAPER_BLUR_PAIRED`.
    BlurGaussianVert,
    /// Stock unpaired 13/7-tap `blur*_gaussian.frag` rewritten with `WEPAPER_BLUR_PAIRED`.
    BlurGaussianFrag,
    /// Stock paired `blur13a`/`blur7a`/`blur3a` gaussian (`blurprecise`/`shine`/`godrays`).
    BlurPairedGaussianFrag,
    /// Stock `blur_radial_gaussian.frag` (`blurRadial13a`/`7a`/`3a`).
    BlurRadialGaussianFrag,
    /// Stock `shine_cast.frag` (`SAMPLES` 0..4, energy-conserving).
    ShineCastFrag,
    /// Stock `godrays_cast.frag` (`SAMPLES` 0..1, energy-conserving).
    GodRaysCastFrag,
    /// Stock `iris.frag`.
    IrisFrag {
        /// Legacy variant that always blends with `mask` regardless of `BACKGROUND`.
        always_mix: bool,
    },
    /// Stock `waterripple.frag`.
    WaterRippleFrag {
        /// Sampler slot holding the opacity mask (`1` or `2`).
        mask_slot: u32,
        /// Whether the mask is gated by `#if MASK` (false = always sampled).
        mask_combo: bool,
        /// Whether `#if SPECULAR` adds unmasked specular highlights.
        has_specular: bool,
    },
    /// Stock `waterflow.frag` (neutral RG flow on `g_Texture1` is exact identity).
    WaterFlowFrag,
    /// Stock `cloudmotion.frag` (`MASK` on `g_Texture1` is exact identity).
    CloudMotionFrag,
    /// Stock `shimmer.frag` (`MASK` on `g_Texture1` is exact identity).
    ShimmerFrag,
}

/// Identifies a verified stock effect shader and applies any combo-gated optimization hooks.
pub(super) fn optimize(stage: Stage, text: String) -> (String, Option<StockShader>) {
    match stage {
        Stage::Vertex => optimize_vertex(text),
        Stage::Fragment => optimize_fragment(text),
    }
}

fn optimize_vertex(text: String) -> (String, Option<StockShader>) {
    if let Some(rewritten) = try_rewrite_shake_vert(&text) {
        return (rewritten, Some(StockShader::ShakeVert));
    }
    if let Some(rewritten) = try_rewrite_pulse_vert(&text) {
        return (rewritten, Some(StockShader::PulseVert));
    }
    if is_stock_unpaired_blur_vert(&text) {
        return (text, Some(StockShader::BlurGaussianVert));
    }
    (text, None)
}

fn optimize_fragment(text: String) -> (String, Option<StockShader>) {
    if let Some((rewritten, stock)) = try_optimize_shake_frag(&text) {
        return (rewritten, Some(stock));
    }
    if let Some((rewritten, stock)) = try_optimize_pulse_frag(&text) {
        return (rewritten, Some(stock));
    }
    if let Some((rewritten, stock)) = try_optimize_waterwaves_frag(&text) {
        return (rewritten, Some(stock));
    }
    if let Some((rewritten, stock)) = try_optimize_foliagesway_frag(&text) {
        return (rewritten, Some(stock));
    }
    if let Some(rewritten) = try_rewrite_unpaired_blur_frag(&text) {
        return (rewritten, Some(StockShader::BlurGaussianFrag));
    }
    if is_stock_paired_blur_frag(&text) {
        return (text, Some(StockShader::BlurPairedGaussianFrag));
    }
    if is_stock_radial_blur_frag(&text) {
        return (text, Some(StockShader::BlurRadialGaussianFrag));
    }
    if is_stock_shine_cast_frag(&text) {
        return (text, Some(StockShader::ShineCastFrag));
    }
    if is_stock_godrays_cast_frag(&text) {
        return (text, Some(StockShader::GodRaysCastFrag));
    }
    if let Some(stock) = match_iris_frag(&text) {
        return (text, Some(stock));
    }
    if let Some(stock) = match_waterripple_frag(&text) {
        return (text, Some(stock));
    }
    if is_stock_waterflow_frag(&text) {
        return (text, Some(StockShader::WaterFlowFrag));
    }
    if is_stock_cloudmotion_frag(&text) {
        return (text, Some(StockShader::CloudMotionFrag));
    }
    if is_stock_shimmer_frag(&text) {
        return (text, Some(StockShader::ShimmerFrag));
    }
    (text, None)
}

/// Finds the start of `void main()` and the byte index immediately after its opening `{`.
fn find_main_body_start(text: &str) -> Option<(usize, usize)> {
    let main_at = text.find("void main()")?;
    let brace_rel = text[main_at..].find('{')?;
    let after_brace = main_at + brace_rel + 1;
    Some((main_at, after_brace))
}

fn try_rewrite_shake_vert(text: &str) -> Option<String> {
    if !text.contains("varying vec2 v_Bounds;")
        || !text.contains("uniform vec2 g_Bounds;")
        || text.contains("WEPAPER_SHAKE_HOIST")
        || text.contains("uniform float g_Time")
        || text.contains("uniform float g_Speed")
        || text.contains("uniform float g_Amp")
        || text.contains("uniform vec2 g_Friction")
    {
        return None;
    }
    let anchor = "v_Bounds.y = 1.0 / (g_Bounds.y - g_Bounds.x);";
    let (main_at, _) = find_main_body_start(text)?;
    let anchor_at = text[main_at..].find(anchor).map(|i| main_at + i)?;
    let after_anchor = anchor_at + anchor.len();

    const DECLS: &str = "\n#if WEPAPER_SHAKE_HOIST\n\
uniform float g_Time;\n\
uniform float g_Speed;\n\
uniform float g_Amp;\n\
uniform vec2 g_Friction;\n\
#if __VERSION__ >= 130\n\
flat varying float v_WepaperShakeScale;\n\
#else\n\
varying float v_WepaperShakeScale;\n\
#endif\n\
#endif\n";

    const BODY: &str = "\n#if WEPAPER_SHAKE_HOIST\n\
\t{\n\
\t\tfloat _ws_off = 0.0;\n\
#if NOISE\n\
\t\tvec4 _ws_s = fract(g_Speed * g_Time / 6.28318530718 * vec4(1.0, -0.16161616, 0.0083333, -0.00019841)) * 6.28318530718;\n\
\t\tvec4 _ws_cs = cos(_ws_s);\n\
\t\t_ws_s = sin(_ws_s);\n\
\t\tvec4 _ws_base = step(0.0, _ws_cs);\n\
\t\t_ws_s = _ws_s * 0.498 + 0.5;\n\
\t\t_ws_s = mix(1.0 - pow(1.0 - _ws_s, vec4(g_Friction.x)), pow(_ws_s, vec4(g_Friction.y)), _ws_base);\n\
\t\t_ws_off = dot(vec4(0.5), _ws_s);\n\
#else\n\
\t\tfloat _ws_t = g_Speed * g_Time;\n\
\t\t_ws_off = sin(fract(_ws_t / 6.28318530718) * 6.28318530718);\n\
\t\t_ws_off = _ws_off * 0.498 + 0.5;\n\
\t\tfloat _ws_base = step(0.0, cos(_ws_t));\n\
\t\t_ws_off = mix(1.0 - pow(1.0 - _ws_off, g_Friction.x), pow(_ws_off, g_Friction.y), _ws_base);\n\
#endif\n\
\t\t_ws_off = clamp((_ws_off - v_Bounds.x) * v_Bounds.y, 0.0, 1.0);\n\
#if DIRECTION == 0\n\
\t\t_ws_off = _ws_off * 2.0 - 1.0;\n\
#endif\n\
#if DIRECTION == 2\n\
\t\t_ws_off = _ws_off - 1.0;\n\
#endif\n\
\t\tv_WepaperShakeScale = _ws_off * g_Amp * g_Amp;\n\
\t}\n\
#endif";

    let mut out = String::with_capacity(text.len() + DECLS.len() + BODY.len());
    out.push_str(&text[..main_at]);
    out.push_str(DECLS);
    out.push_str(&text[main_at..after_anchor]);
    out.push_str(BODY);
    out.push_str(&text[after_anchor..]);
    Some(out)
}

fn try_optimize_shake_frag(text: &str) -> Option<(String, StockShader)> {
    let (main_at, body_start) = find_main_body_start(text)?;
    let main_body = &text[body_start..];
    if !main_body.contains("vec2 flowColors = texSample2D(g_Texture1, v_TexCoord.zw).rg;")
        || !main_body.contains("vec2 flowMask = (flowColors.rg - vec2(0.498, 0.498)) * 2.0;")
    {
        return None;
    }
    let has_stock_phase_expr =
        main_body.contains("flowPhase = texSample2D(g_Texture2, v_TexCoord.zw).r * M_PI_2;");
    let has_timeoffset_combo = main_body.contains("#if TIMEOFFSET") && has_stock_phase_expr;
    let has_mask_combo = main_body.contains("texSample2D(g_Texture3,")
        && (main_body.contains("#if MASK") || text.contains("#if MASK"));

    let end_anchor = "vec2 texCoordOffset = offset * g_Amp * g_Amp * flowMask;";
    let can_hoist = !text.contains("WEPAPER_SHAKE_HOIST")
        && has_stock_phase_expr
        && main_body.contains(
            "vec4 sines = flowPhase + frac(g_Speed * g_Time / M_PI_2 * vec4(1, -0.16161616, 0.0083333, -0.00019841)) * M_PI_2;",
        )
        && main_body.contains("vec4 csines = cos(sines);")
        && main_body.contains("sines = sin(sines);")
        && main_body.contains(
            "sines = mix(1.0 - pow(1.0 - sines, CAST4(g_Friction.x)), pow(sines, CAST4(g_Friction.y)), base);",
        )
        && main_body.contains("float time = g_Speed * g_Time + flowPhase;")
        && main_body.contains("offset = sin(frac(time / M_PI_2) * M_PI_2);")
        && main_body.contains("float base = step(0.0, cos(time));")
        && main_body
            .contains("offset = mix(1.0 - pow(1.0 - offset, g_Friction.x), pow(offset, g_Friction.y), base);")
        && main_body.contains("offset = saturate((offset - v_Bounds.x) * v_Bounds.y);")
        && main_body.contains("#if DIRECTION == 0")
        && main_body.contains("#if DIRECTION == 1")
        && main_body.contains("#if DIRECTION == 2")
        && main_body.contains(end_anchor)
        && main_body.contains("gl_FragColor = texSample2D(g_Texture0, texCoordOffset + v_TexCoord.xy);");

    if !can_hoist {
        // Legacy preview shake without `g_Friction`: still flowmap-masked identity on `g_Texture1`.
        let legacy_identity = main_body
            .contains("vec2 texCoord = v_TexCoord.xy + flowMask * offset * g_Amp * g_Amp;")
            && main_body.contains("gl_FragColor = texSample2D(g_Texture0, texCoord);");
        return legacy_identity.then(|| {
            (text.to_owned(), StockShader::ShakeFrag { hoist: false, has_timeoffset_combo, has_mask_combo })
        });
    }

    let end_rel = main_body.find(end_anchor)? + end_anchor.len();
    let end_abs = body_start + end_rel;

    const DECLS: &str = "\n#if WEPAPER_SHAKE_HOIST\n\
#if __VERSION__ >= 130\n\
flat varying float v_WepaperShakeScale;\n\
#else\n\
varying float v_WepaperShakeScale;\n\
#endif\n\
#endif\n";

    const FAST_BRANCH: &str = "\n#if WEPAPER_SHAKE_HOIST\n\
\tvec2 flowColors = texSample2D(g_Texture1, v_TexCoord.zw).rg;\n\
\tvec2 flowMask = (flowColors.rg - vec2(0.498, 0.498)) * 2.0;\n\
\tvec2 texCoordOffset = v_WepaperShakeScale * flowMask;\n\
#else";

    let mut out = String::with_capacity(text.len() + DECLS.len() + FAST_BRANCH.len() + 16);
    out.push_str(&text[..main_at]);
    out.push_str(DECLS);
    out.push_str(&text[main_at..body_start]);
    out.push_str(FAST_BRANCH);
    out.push_str(&text[body_start..end_abs]);
    out.push_str("\n#endif");
    out.push_str(&text[end_abs..]);

    Some((out, StockShader::ShakeFrag { hoist: true, has_timeoffset_combo, has_mask_combo }))
}

fn try_rewrite_pulse_vert(text: &str) -> Option<String> {
    if !text.contains("v_TexCoord = a_TexCoord.xyxy;")
        || !text.contains("#if AUDIOPROCESSING")
        || text.contains("WEPAPER_PULSE_HOIST")
        || text.contains("uniform float g_Time")
        || text.contains("uniform float g_PulseSpeed")
        || text.contains("uniform sampler2D g_Texture1")
    {
        return None;
    }
    let anchor = "v_TexCoord = a_TexCoord.xyxy;";
    let (main_at, _) = find_main_body_start(text)?;
    let anchor_at = text[main_at..].find(anchor).map(|i| main_at + i)?;
    let after_anchor = anchor_at + anchor.len();

    const DECLS: &str = "\n#if WEPAPER_PULSE_HOIST && (__VERSION__ >= 130)\n\
uniform sampler2D g_Texture1;\n\
uniform float g_Time;\n\
uniform float g_PulseSpeed;\n\
uniform float g_PulsePhase;\n\
uniform float g_PulseAmount;\n\
uniform vec2 g_PulseThresholds;\n\
uniform float g_NoiseSpeed;\n\
uniform float g_NoiseAmount;\n\
uniform float g_Power;\n\
flat varying float v_WepaperPulse;\n\
#endif\n";

    const BODY: &str = "\n#if WEPAPER_PULSE_HOIST && (__VERSION__ >= 130)\n\
\t{\n\
#if WEPAPER_PULSE_HOIST == 1\n\
\t\tfloat _wp = smoothstep(g_PulseThresholds.x, g_PulseThresholds.y, sin(g_Time * g_PulseSpeed + (g_PulsePhase - 1.57079632679)) * 0.5 + 0.5) * g_PulseAmount;\n\
\t\tfloat _wn = texSample2DLod(g_Texture1, vec2(g_Time * 0.08333333, g_Time * 0.02777777) * g_NoiseSpeed, 0.0).r * g_NoiseAmount;\n\
#elif WEPAPER_PULSE_HOIST == 2\n\
\t\tfloat _wp = smoothstep(g_PulseThresholds.x, g_PulseThresholds.y, sin(g_Time * g_PulseSpeed + g_PulsePhase) * 0.5 + 0.5) * g_PulseAmount;\n\
\t\tfloat _wn = texSample2DLod(g_Texture1, vec2(g_Time * 0.08333333, g_Time * 0.02777777) * g_NoiseSpeed, 0.0).r * g_NoiseAmount;\n\
#else\n\
\t\tfloat _wp = smoothstep(g_PulseThresholds.x, g_PulseThresholds.y, sin(g_Time * g_PulseSpeed + g_PulsePhase) * 0.5 + 0.5) * g_PulseAmount;\n\
\t\tfloat _wn = texSample2DLod(g_Texture1, vec2(g_Time, g_Time * 0.333) * g_NoiseSpeed, 0.0).r * g_NoiseAmount;\n\
#endif\n\
\t\tv_WepaperPulse = pow(_wp + _wn, g_Power);\n\
\t}\n\
#endif";

    let mut out = String::with_capacity(text.len() + DECLS.len() + BODY.len());
    out.push_str(&text[..main_at]);
    out.push_str(DECLS);
    out.push_str(&text[main_at..after_anchor]);
    out.push_str(BODY);
    out.push_str(&text[after_anchor..]);
    Some(out)
}

fn try_optimize_pulse_frag(text: &str) -> Option<(String, StockShader)> {
    let (main_at, body_start) = find_main_body_start(text)?;
    let main_body = &text[body_start..];
    if !main_body
        .contains("ApplyBlending(BLENDMODE, albedo.rgb * g_TintColor1, albedo.rgb * g_TintColor2, pulse);")
        || !text.contains("uniform float g_PulseSpeed;")
        || !text.contains("uniform float g_Power;")
    {
        return None;
    }
    let has_mask = main_body.contains("float mask = texSample2D(g_Texture2, v_TexCoord.zw).r;")
        && main_body.contains("albedo = mix(sample_w, albedo, mask);");

    // Identify the exact non-audio pulse block and its historical formula variant.
    // Check `float pulse = ...` declarations before bare `pulse = ...` assignments and require
    // only leading whitespace on the matched line so a declaration can never match mid-line.
    let patterns: &[(PulseVariant, bool, &str, &str)] = &[
        (
            PulseVariant::V3,
            true,
            "float pulse = smoothstep(g_PulseThresholds.x, g_PulseThresholds.y, sin(g_Time * g_PulseSpeed + (g_PulsePhase - 1.57079632679)) * 0.5 + 0.5) * g_PulseAmount;",
            "float noise = texSample2D(g_Texture1, vec2(g_Time * 0.08333333, g_Time * 0.02777777) * g_NoiseSpeed).r * g_NoiseAmount;",
        ),
        (
            PulseVariant::V2,
            true,
            "float pulse = smoothstep(g_PulseThresholds.x, g_PulseThresholds.y, sin(g_Time * g_PulseSpeed + g_PulsePhase) * 0.5 + 0.5) * g_PulseAmount;",
            "float noise = texSample2D(g_Texture1, vec2(g_Time * 0.08333333, g_Time * 0.02777777) * g_NoiseSpeed).r * g_NoiseAmount;",
        ),
        (
            PulseVariant::V1,
            true,
            "float pulse = smoothstep(g_PulseThresholds.x, g_PulseThresholds.y, sin(g_Time * g_PulseSpeed + g_PulsePhase) * 0.5 + 0.5) * g_PulseAmount;",
            "float noise = texSample2D(g_Texture1, vec2(g_Time, g_Time * 0.333) * g_NoiseSpeed).r * g_NoiseAmount;",
        ),
        (
            PulseVariant::V3,
            false,
            "pulse = smoothstep(g_PulseThresholds.x, g_PulseThresholds.y, sin(g_Time * g_PulseSpeed + (g_PulsePhase - 1.57079632679)) * 0.5 + 0.5) * g_PulseAmount;",
            "float noise = texSample2D(g_Texture1, vec2(g_Time * 0.08333333, g_Time * 0.02777777) * g_NoiseSpeed).r * g_NoiseAmount;",
        ),
        (
            PulseVariant::V2,
            false,
            "pulse = smoothstep(g_PulseThresholds.x, g_PulseThresholds.y, sin(g_Time * g_PulseSpeed + g_PulsePhase) * 0.5 + 0.5) * g_PulseAmount;",
            "float noise = texSample2D(g_Texture1, vec2(g_Time * 0.08333333, g_Time * 0.02777777) * g_NoiseSpeed).r * g_NoiseAmount;",
        ),
        (
            PulseVariant::V1,
            false,
            "pulse = smoothstep(g_PulseThresholds.x, g_PulseThresholds.y, sin(g_Time * g_PulseSpeed + g_PulsePhase) * 0.5 + 0.5) * g_PulseAmount;",
            "float noise = texSample2D(g_Texture1, vec2(g_Time, g_Time * 0.333) * g_NoiseSpeed).r * g_NoiseAmount;",
        ),
    ];
    let end_anchor = "pulse = pow(pulse, g_Power);";

    let matched = (!text.contains("WEPAPER_PULSE_HOIST")).then(|| {
        patterns.iter().find_map(|&(variant, declares_pulse, start_pat, noise_pat)| {
            let start_rel = main_body.find(start_pat)?;
            let abs_start = body_start + start_rel;
            let line_start = text[..abs_start].rfind('\n').map_or(0, |i| i + 1);
            if !text[line_start..abs_start].trim().is_empty() {
                return None;
            }
            let after_start = &main_body[start_rel..];
            let end_off = after_start.find(end_anchor)?;
            let block = &after_start[..end_off + end_anchor.len()];
            (block.contains(noise_pat) && block.contains("pulse += noise;")).then_some((
                variant,
                declares_pulse,
                line_start,
                abs_start + end_off + end_anchor.len(),
            ))
        })
    })?;

    let Some((variant, declares_pulse, line_start, block_end)) = matched else {
        return has_mask.then(|| (text.to_owned(), StockShader::PulseFrag { hoist: None, has_mask: true }));
    };

    const DECLS: &str = "\n#if WEPAPER_PULSE_HOIST && (__VERSION__ >= 130)\n\
flat varying float v_WepaperPulse;\n\
#endif\n";

    let fast_line = if declares_pulse {
        "#if WEPAPER_PULSE_HOIST && (__VERSION__ >= 130)\n\tfloat pulse = v_WepaperPulse;\n#else\n"
    } else {
        "#if WEPAPER_PULSE_HOIST && (__VERSION__ >= 130)\n\tpulse = v_WepaperPulse;\n#else\n"
    };

    let mut out = String::with_capacity(text.len() + DECLS.len() + fast_line.len() + 16);
    out.push_str(&text[..main_at]);
    out.push_str(DECLS);
    out.push_str(&text[main_at..line_start]);
    out.push_str(fast_line);
    out.push_str(&text[line_start..block_end]);
    out.push_str("\n#endif");
    out.push_str(&text[block_end..]);

    Some((out, StockShader::PulseFrag { hoist: Some(variant), has_mask }))
}

fn try_optimize_waterwaves_frag(text: &str) -> Option<(String, StockShader)> {
    let (_, body_start) = find_main_body_start(text)?;
    let main_body = &text[body_start..];
    if !main_body.contains("float mask = texSample2D(g_Texture1, v_TexCoord.zw).r;")
        || !main_body.contains("vec2 offset = vec2(v_Direction.y, -v_Direction.x);")
        || !main_body.contains("gl_FragColor = texSample2D(g_Texture0, texCoord);")
        || !main_body.contains("* mask;")
    {
        return None;
    }

    let mask_combo = main_body.contains("#if MASK");
    let has_timeoffset_combo = main_body.contains("#if TIMEOFFSET")
        && main_body.contains("texSample2D(g_Texture2, v_TexCoord.zw).r * M_PI_2");

    // Replace the `pow()` + final sample tail with a uniform branch wrapping the texture fetch:
    // keeping `texSample2D` inside both arms prevents Mesa NIR from if-converting the branch back
    // into predicated `pow()` while keeping `g_Exponent`/`g_Exponent2` live in `program.uniforms`.
    let start_pat = "float val1 = sin(distance);";
    let end_pat = "gl_FragColor = texSample2D(g_Texture0, texCoord);";
    let out = if let Some(s_rel) = main_body.find(start_pat)
        && let Some(e_rel) = main_body[s_rel..].find(end_pat)
    {
        let start = body_start + s_rel;
        let end = start + e_rel + end_pat.len();
        let slice = &text[start..end];
        let matches_stock_tail = [
            "float s1 = sign(val1);",
            "val1 = pow(abs(val1), g_Exponent);",
            "#if DUALWAVES == 1",
            "float val2 = sin(distance2);",
            "float s2 = sign(val2);",
            "val2 = pow(abs(val2), g_Exponent2);",
            "texCoord += val1 * s1 * val2 * s2 * offset * strength * mask;",
            "texCoord += val1 * s1 * offset * strength * mask;",
        ]
        .iter()
        .all(|needle| slice.contains(needle));
        if matches_stock_tail {
            const BRANCHED_TAIL: &str = "float val1 = sin(distance);\n\
#if DUALWAVES == 1\n\
\tfloat val2 = sin(distance2);\n\
\tif (abs(g_Exponent - 1.0) > 1e-5 || abs(g_Exponent2 - 1.0) > 1e-5) {\n\
\t\tval1 = pow(abs(val1), g_Exponent) * sign(val1);\n\
\t\tval2 = pow(abs(val2), g_Exponent2) * sign(val2);\n\
\t\ttexCoord += val1 * val2 * offset * strength * mask;\n\
\t\tgl_FragColor = texSample2D(g_Texture0, texCoord);\n\
\t} else {\n\
\t\ttexCoord += val1 * val2 * offset * strength * mask;\n\
\t\tgl_FragColor = texSample2D(g_Texture0, texCoord);\n\
\t}\n\
#else\n\
\tif (abs(g_Exponent - 1.0) > 1e-5) {\n\
\t\tval1 = pow(abs(val1), g_Exponent) * sign(val1);\n\
\t\ttexCoord += val1 * offset * strength * mask;\n\
\t\tgl_FragColor = texSample2D(g_Texture0, texCoord);\n\
\t} else {\n\
\t\ttexCoord += val1 * offset * strength * mask;\n\
\t\tgl_FragColor = texSample2D(g_Texture0, texCoord);\n\
\t}\n\
#endif";
            let mut next = String::with_capacity(text.len() + BRANCHED_TAIL.len());
            next.push_str(&text[..start]);
            next.push_str(BRANCHED_TAIL);
            next.push_str(&text[end..]);
            next
        } else {
            text.to_owned()
        }
    } else {
        text.to_owned()
    };

    Some((out, StockShader::WaterWavesFrag { mask_combo, has_timeoffset_combo }))
}

fn try_optimize_foliagesway_frag(text: &str) -> Option<(String, StockShader)> {
    let (_, body_start) = find_main_body_start(text)?;
    let main_body = &text[body_start..];
    if !main_body.contains("amp *= texSample2D(g_Texture1, v_TexCoord.zw).r;")
        || !main_body.contains("gl_FragColor = texSample2D(g_Texture0, texCoordOffset + v_TexCoord.xy);")
        || !(main_body.contains("#if !MODE") || main_body.contains("#if MODE == 0"))
    {
        return None;
    }

    let pow1 = "sines = pow(abs(sines), CAST4(g_Power)) * sign(sines);";
    let pow2 = "csines = pow(abs(csines), CAST4(g_Power)) * sign(csines);";
    let Some(p1) = text.find(pow1) else {
        return Some((text.to_owned(), StockShader::FoliageSwayFrag));
    };
    let after_p1 = &text[p1 + pow1.len()..];
    let Some(p2_rel) = after_p1.find(pow2) else {
        return Some((text.to_owned(), StockShader::FoliageSwayFrag));
    };
    // Only wrap when the two lines are adjacent (only whitespace between them).
    // Uniform branch skips 8x `pow()` when `g_Power == 1.0` while keeping `g_Power` live.
    if text.contains("abs(g_Power - 1.0)") || !after_p1[..p2_rel].trim().is_empty() {
        return Some((text.to_owned(), StockShader::FoliageSwayFrag));
    }
    let end = p1 + pow1.len() + p2_rel + pow2.len();
    let mut out = String::with_capacity(text.len() + 48);
    out.push_str(&text[..p1]);
    out.push_str("if (abs(g_Power - 1.0) > 1e-5) {\n\t\t");
    out.push_str(&text[p1..end]);
    out.push_str("\n\t}");
    out.push_str(&text[end..]);
    Some((out, StockShader::FoliageSwayFrag))
}

fn is_stock_unpaired_blur_vert(text: &str) -> bool {
    text.contains("v_TexCoord[6] = vec2(a_TexCoord.x, a_TexCoord.y);")
        && text.contains("v_TexCoord[7] = vec2(a_TexCoord.x + offsetX, a_TexCoord.y + offsetY);")
        && text.contains("v_TexCoord[3] = vec2(a_TexCoord.x, a_TexCoord.y);")
        && text.contains("v_TexCoord[4] = vec2(a_TexCoord.x + offsetX, a_TexCoord.y + offsetY);")
}

/// Replaces unpaired 13-tap and 7-tap Gaussian sums in stock `blur*_gaussian.frag`
/// with mathematically equivalent 7-tap and 4-tap bilinear-paired sums gated on `WEPAPER_BLUR_PAIRED`.
fn try_rewrite_unpaired_blur_frag(text: &str) -> Option<String> {
    if text.contains("WEPAPER_BLUR_PAIRED") {
        return None;
    }
    let k0_start_pat = "vec4 albedo = texSample2D(g_Texture0, v_TexCoord[0]) * 0.006299 +";
    let k0_end_pat = "texSample2D(g_Texture0, v_TexCoord[12]) * 0.006299;";
    let k0_start = text.find(k0_start_pat)?;
    let k0_end_rel = text[k0_start..].find(k0_end_pat)?;
    let k0_end = k0_start + k0_end_rel + k0_end_pat.len();
    let k0_slice = &text[k0_start..k0_end];
    for needle in [
        "v_TexCoord[1]) * 0.017298",
        "v_TexCoord[2]) * 0.039533",
        "v_TexCoord[3]) * 0.075189",
        "v_TexCoord[4]) * 0.119007",
        "v_TexCoord[5]) * 0.156756",
        "v_TexCoord[6]) * 0.171834",
        "v_TexCoord[7]) * 0.156756",
        "v_TexCoord[8]) * 0.119007",
        "v_TexCoord[9]) * 0.075189",
        "v_TexCoord[10]) * 0.039533",
        "v_TexCoord[11]) * 0.017298",
    ] {
        if !k0_slice.contains(needle) {
            return None;
        }
    }

    const PAIRED_13: &str = "#if WEPAPER_BLUR_PAIRED\n\
\tvec2 _wbu = v_TexCoord[6];\n\
\tvec2 _wbd = v_TexCoord[7] - _wbu;\n\
\tvec2 _wbo1 = _wbd * 1.4315553573;\n\
\tvec2 _wbo2 = _wbd * 3.3445982462;\n\
\tvec2 _wbo3 = _wbd * 5.2669407128;\n\
\tvec4 albedo = texSample2D(g_Texture0, _wbu) * 0.171834 +\n\
\t\t(texSample2D(g_Texture0, _wbu + _wbo1) + texSample2D(g_Texture0, _wbu - _wbo1)) * 0.275763 +\n\
\t\t(texSample2D(g_Texture0, _wbu + _wbo2) + texSample2D(g_Texture0, _wbu - _wbo2)) * 0.114722 +\n\
\t\t(texSample2D(g_Texture0, _wbu + _wbo3) + texSample2D(g_Texture0, _wbu - _wbo3)) * 0.023597;\n\
#else\n\t";

    let mut out = String::with_capacity(text.len() + 768);
    out.push_str(&text[..k0_start]);
    out.push_str(PAIRED_13);
    out.push_str(k0_slice);
    out.push_str("\n#endif");
    out.push_str(&text[k0_end..]);

    // Also pair `KERNEL == 1` (7 unpaired taps -> 4 bilinear taps, matching `common_blur.h::blur7a`).
    let k1_start_pat = "vec4 albedo = texSample2D(g_Texture0, v_TexCoord[0]) * 0.071303 +";
    let k1_end_pat = "texSample2D(g_Texture0, v_TexCoord[6]) * 0.071303;";
    if let Some(k1_start) = out.find(k1_start_pat)
        && let Some(k1_end_rel) = out[k1_start..].find(k1_end_pat)
    {
        let k1_end = k1_start + k1_end_rel + k1_end_pat.len();
        let k1_slice = &out[k1_start..k1_end];
        let all_match = [
            "v_TexCoord[1]) * 0.131514",
            "v_TexCoord[2]) * 0.189879",
            "v_TexCoord[3]) * 0.214607",
            "v_TexCoord[4]) * 0.189879",
            "v_TexCoord[5]) * 0.131514",
        ]
        .iter()
        .all(|n| k1_slice.contains(n));
        if all_match {
            const PAIRED_7: &str = "#if WEPAPER_BLUR_PAIRED\n\
\tvec2 _wbu = v_TexCoord[3];\n\
\tvec2 _wbd = v_TexCoord[4] - _wbu;\n\
\tvec4 albedo = texSample2D(g_Texture0, _wbu + _wbd * 2.3515644035) * 0.2028175528 +\n\
\t\ttexSample2D(g_Texture0, _wbu + _wbd * 0.4694337797) * 0.4044856615 +\n\
\t\ttexSample2D(g_Texture0, _wbu - _wbd * 1.4091998771) * 0.3213933537 +\n\
\t\ttexSample2D(g_Texture0, _wbu - _wbd * 3.0) * 0.0713034320;\n\
#else\n\t";
            let mut next = String::with_capacity(out.len() + PAIRED_7.len() + 16);
            next.push_str(&out[..k1_start]);
            next.push_str(PAIRED_7);
            next.push_str(k1_slice);
            next.push_str("\n#endif");
            next.push_str(&out[k1_end..]);
            out = next;
        }
    }

    Some(out)
}

fn is_stock_paired_blur_frag(text: &str) -> bool {
    let Some((_, body_start)) = find_main_body_start(text) else { return false };
    let body = &text[body_start..];
    body.contains("#if KERNEL == 0")
        && body.contains("blur13a(")
        && body.contains("#if KERNEL == 1")
        && body.contains("blur7a(")
}

fn is_stock_radial_blur_frag(text: &str) -> bool {
    let Some((_, body_start)) = find_main_body_start(text) else { return false };
    let body = &text[body_start..];
    body.contains("#if KERNEL == 0")
        && body.contains("blurRadial13a(")
        && body.contains("#if KERNEL == 1")
        && body.contains("blurRadial7a(")
}

fn is_stock_shine_cast_frag(text: &str) -> bool {
    text.contains("vec4 GatherDirection(vec2 texCoords, vec2 direction)")
        && text.contains("#if SAMPLES == 0")
        && text.contains("const int sampleCount = 4;")
        && text.contains("#if SAMPLES == 1")
        && text.contains("const int sampleCount = 8;")
        && text.contains("sampleIntensity")
}

fn is_stock_godrays_cast_frag(text: &str) -> bool {
    let Some((_, body_start)) = find_main_body_start(text) else { return false };
    let body = &text[body_start..];
    body.contains("#if CASTER == 0")
        && body.contains("#if SAMPLES == 0")
        && body.contains("const int sampleCount = 30;")
        && body.contains("#if SAMPLES == 1")
        && body.contains("const int sampleCount = 50;")
        && body.contains("sampleIntensity")
}

fn match_iris_frag(text: &str) -> Option<StockShader> {
    let (_, body_start) = find_main_body_start(text)?;
    let body = &text[body_start..];
    if !body.contains("mask *= texSample2D(g_Texture1, v_TexCoord.zw).r;") || !body.contains("v_TexCoordIris")
    {
        return None;
    }
    if body.contains("vec4 iris = texSample2D(g_Texture0, v_TexCoord.xy + v_TexCoordIris.xy * mask);")
        && body.contains("#if BACKGROUND")
        && body.contains("albedo = iris;")
    {
        return Some(StockShader::IrisFrag { always_mix: false });
    }
    if body.contains("albedo = mix(albedo, iris, mask);") && body.contains("gl_FragColor = albedo;") {
        return Some(StockShader::IrisFrag { always_mix: true });
    }
    None
}

fn match_waterripple_frag(text: &str) -> Option<StockShader> {
    let (_, body_start) = find_main_body_start(text)?;
    let body = &text[body_start..];
    if !body.contains("texCoord.xy += normal.xy * g_Strength * g_Strength * mask;")
        || !body.contains("gl_FragColor = texSample2D(g_Texture0, texCoord);")
    {
        return None;
    }
    let mask_slot = if body.contains("float mask = texSample2D(g_Texture1, v_TexCoord.zw).r;") {
        1
    } else if body.contains("float mask = texSample2D(g_Texture2, v_TexCoord.zw).r;") {
        2
    } else {
        return None;
    };
    let mask_combo = body.contains("#if MASK");
    let has_specular = body.contains("#if SPECULAR");
    Some(StockShader::WaterRippleFrag { mask_slot, mask_combo, has_specular })
}

fn is_stock_waterflow_frag(text: &str) -> bool {
    let Some((_, body_start)) = find_main_body_start(text) else { return false };
    let body = &text[body_start..];
    body.contains("vec2 flowColors = texSample2D(g_Texture1, v_TexCoord.zw).rg;")
        && body.contains("vec2 flowMask = (flowColors.rg - vec2(0.498, 0.498)) * 2.0;")
        && body.contains("float flowAmount = length(flowMask);")
        && body.contains("gl_FragColor = mix(albedo, flowAlbedo, flowAmount);")
}

fn is_stock_cloudmotion_frag(text: &str) -> bool {
    let Some((_, body_start)) = find_main_body_start(text) else { return false };
    let body = &text[body_start..];
    body.contains("#if MASK")
        && body.contains("mask *= texSample2D(g_Texture1, v_TexCoord.zw).r;")
        && body.contains("vec2 offset = vec2((noise.x * 2.0 - 1.0) * u_amount * mask, 0.0);")
        && body.contains("uvs = mix(v_TexCoord.xy, uvs, dstMask);")
        && body.contains("gl_FragColor = albedo;")
}

fn is_stock_shimmer_frag(text: &str) -> bool {
    let Some((_, body_start)) = find_main_body_start(text) else { return false };
    let body = &text[body_start..];
    body.contains("#if MASK")
        && body.contains("mask *= texSample2D(g_Texture1, v_TexCoord.zw).r;")
        && body.contains("shimmerCoord")
        && body.contains("albedo.rgb = mix(albedo.rgb, effectAlbedo, mask * shimmerColor * u_amount);")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glsl::{Combos, Source};

    fn no_include(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn rewrites_stock_shake_both_stages_and_rejects_custom() {
        let vert = "\
uniform mat4 g_ModelViewProjectionMatrix;
uniform vec2 g_Bounds;
varying vec4 v_TexCoord;
varying vec2 v_Bounds;
void main() {
\tv_Bounds.x = g_Bounds.x;
\tv_Bounds.y = 1.0 / (g_Bounds.y - g_Bounds.x);
}
";
        let frag = "\
uniform sampler2D g_Texture0;
uniform sampler2D g_Texture1;
uniform sampler2D g_Texture2;
uniform sampler2D g_Texture3;
uniform float g_Time;
uniform float g_Speed;
uniform float g_Amp;
uniform vec2 g_Friction;
varying vec4 v_TexCoord;
varying vec2 v_Bounds;
void main() {
\tfloat flowPhase = 0.0;
#if TIMEOFFSET
\tflowPhase = texSample2D(g_Texture2, v_TexCoord.zw).r * M_PI_2;
#endif
\tvec2 flowColors = texSample2D(g_Texture1, v_TexCoord.zw).rg;
\tvec2 flowMask = (flowColors.rg - vec2(0.498, 0.498)) * 2.0;
\tfloat offset = 0.0;
#if AUDIOPROCESSING == 0
#if NOISE
\tvec4 sines = flowPhase + frac(g_Speed * g_Time / M_PI_2 * vec4(1, -0.16161616, 0.0083333, -0.00019841)) * M_PI_2;
\tvec4 csines = cos(sines);
\tsines = sin(sines);
\tsines = mix(1.0 - pow(1.0 - sines, CAST4(g_Friction.x)), pow(sines, CAST4(g_Friction.y)), base);
#else
\tfloat time = g_Speed * g_Time + flowPhase;
\toffset = sin(frac(time / M_PI_2) * M_PI_2);
\tfloat base = step(0.0, cos(time));
\toffset = mix(1.0 - pow(1.0 - offset, g_Friction.x), pow(offset, g_Friction.y), base);
#endif
\toffset = saturate((offset - v_Bounds.x) * v_Bounds.y);
#endif
#if DIRECTION == 0
\toffset = offset * 2.0 - 1.0;
#endif
#if DIRECTION == 1
#endif
#if DIRECTION == 2
\toffset = offset - 1.0;
#endif
\tvec2 texCoordOffset = offset * g_Amp * g_Amp * flowMask;
\tgl_FragColor = texSample2D(g_Texture0, texCoordOffset + v_TexCoord.xy);
#if MASK
\tfloat mask = texSample2D(g_Texture3, texCoordOffset * v_TexCoordMask.zw + v_TexCoordMask.xy).r;
\tgl_FragColor = mix(texSample2D(g_Texture0, v_TexCoord.xy), gl_FragColor, mask);
#endif
}
";
        let sv = Source::load(Stage::Vertex, vert, &no_include);
        let sf = Source::load(Stage::Fragment, frag, &no_include);
        assert_eq!(sv.stock, Some(StockShader::ShakeVert));
        assert_eq!(
            sf.stock,
            Some(StockShader::ShakeFrag { hoist: true, has_timeoffset_combo: true, has_mask_combo: true })
        );
        assert!(sv.text.contains("v_WepaperShakeScale = _ws_off * g_Amp * g_Amp;"));
        assert!(sf.text.contains("vec2 texCoordOffset = v_WepaperShakeScale * flowMask;"));

        // Custom shader with modified formula or modified trig must NOT be classified/hoisted.
        let custom_frag = frag.replace("0.498, 0.498", "0.5, 0.5");
        let cf = Source::load(Stage::Fragment, &custom_frag, &no_include);
        assert_eq!(cf.stock, None);
        assert!(!cf.text.contains("WEPAPER_SHAKE_HOIST"));

        let custom_trig =
            frag.replace("offset = sin(frac(time / M_PI_2) * M_PI_2);", "offset = sin(time * 2.0);");
        let ct = Source::load(Stage::Fragment, &custom_trig, &no_include);
        assert_eq!(ct.stock, None);
        assert!(!ct.text.contains("WEPAPER_SHAKE_HOIST"));

        let custom_phase = frag.replace("* M_PI_2;", "* 3.14159;");
        let cp = Source::load(Stage::Fragment, &custom_phase, &no_include);
        assert_eq!(cp.stock, None);
        assert!(!cp.text.contains("WEPAPER_SHAKE_HOIST"));
    }

    #[test]
    fn rewrites_pulse_variants_and_skips_predeclared_vert() {
        let vert = "\
attribute vec2 a_TexCoord;
varying vec4 v_TexCoord;
#if AUDIOPROCESSING
varying float v_Pulse;
#endif
void main() {
\tv_TexCoord = a_TexCoord.xyxy;
}
";
        let sv = Source::load(Stage::Vertex, vert, &no_include);
        assert_eq!(sv.stock, Some(StockShader::PulseVert));
        assert!(sv.text.contains("texSample2DLod(g_Texture1,"));

        // Variant that already declares `g_PulseSpeed` in vertex must not be rewritten.
        let vert_predeclared = format!("uniform float g_PulseSpeed;\n{vert}");
        let sv_pre = Source::load(Stage::Vertex, &vert_predeclared, &no_include);
        assert_eq!(sv_pre.stock, None);
        assert!(!sv_pre.text.contains("WEPAPER_PULSE_HOIST"));

        let frag_v1 = "\
uniform sampler2D g_Texture0;
uniform sampler2D g_Texture1;
uniform sampler2D g_Texture2;
uniform float g_PulseSpeed;
uniform float g_Power;
varying vec4 v_TexCoord;
void main() {
\tvec4 sample = texSample2D(g_Texture0, v_TexCoord.xy);
\tvec4 albedo = sample;
\tfloat pulse = 0.0;
#if AUDIOPROCESSING
\tpulse = v_AudioPulse;
#else
\tpulse = smoothstep(g_PulseThresholds.x, g_PulseThresholds.y, sin(g_Time * g_PulseSpeed + g_PulsePhase) * 0.5 + 0.5) * g_PulseAmount;
\tfloat noise = texSample2D(g_Texture1, vec2(g_Time, g_Time * 0.333) * g_NoiseSpeed).r * g_NoiseAmount;
\tpulse += noise;
\tpulse = pow(pulse, g_Power);
#endif
#if PULSECOLOR
\talbedo.rgb = ApplyBlending(BLENDMODE, albedo.rgb * g_TintColor1, albedo.rgb * g_TintColor2, pulse);
#endif
#if MASK == 1
\tfloat mask = texSample2D(g_Texture2, v_TexCoord.zw).r;
\talbedo = mix(sample, albedo, mask);
#endif
\tgl_FragColor = saturate(albedo);
}
";
        let sf1 = Source::load(Stage::Fragment, frag_v1, &no_include);
        assert_eq!(sf1.stock, Some(StockShader::PulseFrag { hoist: Some(PulseVariant::V1), has_mask: true }));
        assert!(sf1.text.contains("\n#if WEPAPER_PULSE_HOIST"));
        assert!(sf1.text.contains("pulse = v_WepaperPulse;"));
        assert!(!sf1.text.contains("float pulse = v_WepaperPulse;"));

        // V1 and V2 declaring `float pulse = ...` inside `#else` must emit `float pulse = ...`
        // at column 0 and never inject `#if` mid-line after `float `.
        let frag_v1_decl = frag_v1
            .replace("\tfloat pulse = 0.0;\n", "")
            .replace("\tpulse = v_AudioPulse;", "\tfloat pulse = v_AudioPulse;")
            .replace("\tpulse = smoothstep(", "\tfloat pulse = smoothstep(");
        let sf1_decl = Source::load(Stage::Fragment, &frag_v1_decl, &no_include);
        assert_eq!(
            sf1_decl.stock,
            Some(StockShader::PulseFrag { hoist: Some(PulseVariant::V1), has_mask: true })
        );
        assert!(sf1_decl.text.contains("\n#if WEPAPER_PULSE_HOIST && (__VERSION__ >= 130)\n\tfloat pulse = v_WepaperPulse;\n#else\n\tfloat pulse = smoothstep("));
        assert!(!sf1_decl.text.contains("float #if"));

        let frag_v2_decl = frag_v1_decl
            .replace("vec2(g_Time, g_Time * 0.333)", "vec2(g_Time * 0.08333333, g_Time * 0.02777777)");
        let sf2_decl = Source::load(Stage::Fragment, &frag_v2_decl, &no_include);
        assert_eq!(
            sf2_decl.stock,
            Some(StockShader::PulseFrag { hoist: Some(PulseVariant::V2), has_mask: true })
        );
        assert!(sf2_decl.text.contains("\n#if WEPAPER_PULSE_HOIST && (__VERSION__ >= 130)\n\tfloat pulse = v_WepaperPulse;\n#else\n\tfloat pulse = smoothstep("));
        assert!(!sf2_decl.text.contains("float #if"));
    }

    #[test]
    fn rewrites_waterwaves_and_foliagesway_pow_one_keeping_uniforms_live() {
        let ww = "\
uniform sampler2D g_Texture0;
uniform sampler2D g_Texture1;
uniform sampler2D g_Texture2;
varying vec4 v_TexCoord;
varying vec2 v_Direction;
void main() {
#if MASK
\tfloat mask = texSample2D(g_Texture1, v_TexCoord.zw).r;
#else
\tfloat mask = 1.0;
#endif
#if TIMEOFFSET
\tfloat timeOffset = texSample2D(g_Texture2, v_TexCoord.zw).r * M_PI_2;
#endif
\tvec2 offset = vec2(v_Direction.y, -v_Direction.x);
\tfloat val1 = sin(distance);
\tfloat s1 = sign(val1);
\tval1 = pow(abs(val1), g_Exponent);
#if DUALWAVES == 1
\tvec2 offset2 = vec2(v_Direction2.y, -v_Direction2.x);
\tfloat val2 = sin(distance2);
\tfloat s2 = sign(val2);
\tval2 = pow(abs(val2), g_Exponent2);
\ttexCoord += val1 * s1 * val2 * s2 * offset * strength * mask;
#else
\ttexCoord += val1 * s1 * offset * strength * mask;
#endif
\tgl_FragColor = texSample2D(g_Texture0, texCoord);
}
";
        let sww = Source::load(Stage::Fragment, ww, &no_include);
        assert_eq!(
            sww.stock,
            Some(StockShader::WaterWavesFrag { mask_combo: true, has_timeoffset_combo: true })
        );
        assert!(sww.text.contains("if (abs(g_Exponent - 1.0) > 1e-5)"));
        assert!(sww.text.contains("if (abs(g_Exponent - 1.0) > 1e-5 || abs(g_Exponent2 - 1.0) > 1e-5)"));
        assert!(sww.text.contains("pow(abs(val1), g_Exponent)"));
        assert!(sww.text.contains("pow(abs(val2), g_Exponent2)"));

        let fs = "\
uniform sampler2D g_Texture0;
uniform sampler2D g_Texture1;
varying vec4 v_TexCoord;
void main() {
#if !MODE
\tfloat amp = v_Params.z;
#if MASK
\tamp *= texSample2D(g_Texture1, v_TexCoord.zw).r;
#endif
\tsines = pow(abs(sines), CAST4(g_Power)) * sign(sines);
\tcsines = pow(abs(csines), CAST4(g_Power)) * sign(csines);
\tgl_FragColor = texSample2D(g_Texture0, texCoordOffset + v_TexCoord.xy);
#endif
}
";
        let sfs = Source::load(Stage::Fragment, fs, &no_include);
        assert_eq!(sfs.stock, Some(StockShader::FoliageSwayFrag));
        assert!(sfs.text.contains("if (abs(g_Power - 1.0) > 1e-5)"));
        assert!(sfs.text.contains("CAST4(g_Power)"));
    }

    #[test]
    fn rewrites_unpaired_gaussian_blur_to_paired_taps() {
        let vert = "\
void main() {
\tv_TexCoord[6] = vec2(a_TexCoord.x, a_TexCoord.y);
\tv_TexCoord[7] = vec2(a_TexCoord.x + offsetX, a_TexCoord.y + offsetY);
\tv_TexCoord[3] = vec2(a_TexCoord.x, a_TexCoord.y);
\tv_TexCoord[4] = vec2(a_TexCoord.x + offsetX, a_TexCoord.y + offsetY);
}
";
        let frag = "\
uniform sampler2D g_Texture0;
void main() {
#if KERNEL == 0
\tvec4 albedo = texSample2D(g_Texture0, v_TexCoord[0]) * 0.006299 +
\t\ttexSample2D(g_Texture0, v_TexCoord[1]) * 0.017298 +
\t\ttexSample2D(g_Texture0, v_TexCoord[2]) * 0.039533 +
\t\ttexSample2D(g_Texture0, v_TexCoord[3]) * 0.075189 +
\t\ttexSample2D(g_Texture0, v_TexCoord[4]) * 0.119007 +
\t\ttexSample2D(g_Texture0, v_TexCoord[5]) * 0.156756 +
\t\ttexSample2D(g_Texture0, v_TexCoord[6]) * 0.171834 +
\t\ttexSample2D(g_Texture0, v_TexCoord[7]) * 0.156756 +
\t\ttexSample2D(g_Texture0, v_TexCoord[8]) * 0.119007 +
\t\ttexSample2D(g_Texture0, v_TexCoord[9]) * 0.075189 +
\t\ttexSample2D(g_Texture0, v_TexCoord[10]) * 0.039533 +
\t\ttexSample2D(g_Texture0, v_TexCoord[11]) * 0.017298 +
\t\ttexSample2D(g_Texture0, v_TexCoord[12]) * 0.006299;
#endif
#if KERNEL == 1
\tvec4 albedo = texSample2D(g_Texture0, v_TexCoord[0]) * 0.071303 +
\t\ttexSample2D(g_Texture0, v_TexCoord[1]) * 0.131514 +
\t\ttexSample2D(g_Texture0, v_TexCoord[2]) * 0.189879 +
\t\ttexSample2D(g_Texture0, v_TexCoord[3]) * 0.214607 +
\t\ttexSample2D(g_Texture0, v_TexCoord[4]) * 0.189879 +
\t\ttexSample2D(g_Texture0, v_TexCoord[5]) * 0.131514 +
\t\ttexSample2D(g_Texture0, v_TexCoord[6]) * 0.071303;
#endif
\tgl_FragColor = albedo;
}
";
        let sv = Source::load(Stage::Vertex, vert, &no_include);
        let sf = Source::load(Stage::Fragment, frag, &no_include);
        assert_eq!(sv.stock, Some(StockShader::BlurGaussianVert));
        assert_eq!(sf.stock, Some(StockShader::BlurGaussianFrag));
        assert_eq!(sf.text.matches("#if WEPAPER_BLUR_PAIRED").count(), 2);

        let mut combos = Combos::new();
        combos.insert("WEPAPER_BLUR_PAIRED".into(), 1);
        combos.insert("KERNEL".into(), 0);
        let assembled = sf.assemble(&combos, false);
        assert!(assembled.contains("#define WEPAPER_BLUR_PAIRED 1"));
    }
}
