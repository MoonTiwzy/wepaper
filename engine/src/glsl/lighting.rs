//! The lighting a shader asks for with `#require LightingV1`.
//!
//! Wallpaper Engine's lit shaders (`generic4`, `genericimage4`, `genericparticle`, ...)
//! call `PerformLighting_V1` without defining it: the editor writes the function for
//! each scene, from the lights it has. Here it is written once, for any number of
//! lights, and the scene says how many with the combo `WEPAPER_LIGHTS`. A pass that is
//! not lit, or a scene without lights, defines it as 0: the function returns no light,
//! declares no uniforms and the driver drops it.
//!
//! Each light is two `vec4`s, set by the scene every frame:
//!
//! - `g_LightsColorRadius`: the colour times the intensity, then the radius. A radius
//!   of 0 marks light from infinitely far away (a directional light).
//! - `g_LightsPositionExponent`: where the light is in the world, then how its light
//!   falls off; for a directional light, the way to the light instead.
//!
//! The light itself is the stock shaders' own physically based light
//! (`ComputePBRLightShadow` and `ComputePBRLightShadowInfinite` of `common_pbr_2.h`,
//! which every shader that requires the lighting includes first), without shadows.
//!
//! At a roughness of 0 that light divides 0 by 0 where a reflection is exact. The
//! shaders then take `max(light, emission)`: HLSL's `max` passes the number over the
//! NaN, GLSL's need not, and a glowing surface would show a black hole. A light that
//! is not a number is taken as none.

/// The text that stands where a shader says `#require LightingV1`.
pub(super) const LIGHTING_V1: &str = "\
#ifndef WEPAPER_LIGHTS
#define WEPAPER_LIGHTS 0
#endif
#if WEPAPER_LIGHTS
uniform vec4 g_LightsColorRadius[WEPAPER_LIGHTS];
uniform vec4 g_LightsPositionExponent[WEPAPER_LIGHTS];
#endif
vec3 PerformLighting_V1(vec3 worldPos, vec3 albedo, vec3 normal, vec3 viewVector, vec3 specularTint,
	vec3 baseReflectance, float roughness, float metallic)
{
	vec3 light = CAST3(0.0);
#if WEPAPER_LIGHTS
	for (int l = 0; l < WEPAPER_LIGHTS; ++l)
	{
		vec4 colorRadius = g_LightsColorRadius[l];
		if (dot(colorRadius.rgb, colorRadius.rgb) == 0.0)
		{
			continue;
		}
		vec4 positionExponent = g_LightsPositionExponent[l];
		vec3 one;
		if (colorRadius.w > 0.0)
		{
			vec3 delta = positionExponent.xyz - worldPos;
			if (dot(delta, delta) >= colorRadius.w * colorRadius.w)
			{
				continue;
			}
			one = ComputePBRLightShadow(normal, delta, viewVector, albedo,
				colorRadius.rgb, colorRadius.w, positionExponent.w, specularTint, baseReflectance, roughness,
				metallic, 1.0);
		}
		else
		{
			one = ComputePBRLightShadowInfinite(normal, positionExponent.xyz, viewVector, albedo,
				colorRadius.rgb, specularTint, baseReflectance, roughness, metallic, 1.0);
		}
		if (!any(isnan(one)))
		{
			light += one;
		}
	}
#endif
	return light;
}
";

/// What a `#require` line is replaced by: the text for a requirement this module
/// writes, `None` for one it does not know.
pub(super) fn required(name: &str) -> Option<&'static str> {
    (name == "LightingV1").then_some(LIGHTING_V1)
}
