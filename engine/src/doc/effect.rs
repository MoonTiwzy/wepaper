//! Effect documents: a chain of passes over a layer's picture.

use wepaper_json::Value;

use super::FromDoc;

/// A texture slot bound to a buffer instead of a file.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectBind {
    /// `previous` (the chain so far) or a buffer's name.
    pub name: String,
    /// The texture slot.
    pub slot: usize,
}

/// One step of an effect.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EffectPass {
    /// The material that draws the step; empty for a command.
    pub material: String,
    /// The buffer the step draws into, when not the chain's next buffer.
    pub target: Option<String>,
    /// Slots bound to buffers.
    pub binds: Vec<EffectBind>,
    /// `copy`: copy `source` into `target` without drawing.
    pub command: Option<String>,
    /// The buffer a command reads.
    pub source: Option<String>,
}

/// A buffer an effect declares for itself.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectFbo {
    /// The name passes refer to it by.
    pub name: String,
    /// How many times smaller than the layer it is.
    pub scale: f32,
    /// Its pixel format's name.
    pub format: String,
    /// Explicit pixel width (`"width"`), when fixed-size.
    pub width: Option<u32>,
    /// Explicit pixel height (`"height"`), when fixed-size.
    pub height: Option<u32>,
    /// Maximum side fit (`"fit"`), scaling proportionally within `fit x fit`.
    pub fit: Option<u32>,
    /// Sampling wrap mode (`"uvs"`), e.g. `"repeat"`.
    pub uvs: String,
}

/// An effect.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EffectDoc {
    /// The effect's display name.
    pub name: String,
    /// The steps, in order.
    pub passes: Vec<EffectPass>,
    /// The buffers the effect declares.
    pub fbos: Vec<EffectFbo>,
}

impl EffectDoc {
    /// Reads an effect document.
    pub fn parse(doc: &Value) -> Self {
        let text =
            |doc: &Value, key: &str| doc.get(key).as_str().filter(|s| !s.is_empty()).map(str::to_owned);
        let passes = doc
            .get("passes")
            .items()
            .map(|pass| EffectPass {
                material: text(pass, "material").unwrap_or_default(),
                target: text(pass, "target"),
                binds: pass
                    .get("bind")
                    .items()
                    .filter_map(|bind| {
                        Some(EffectBind {
                            name: text(bind, "name")?,
                            // A slot beyond the texture slots there are is no bind at all.
                            slot: i32::from_doc(bind.get("index"))
                                .map(|slot| slot.max(0) as usize)
                                .filter(|slot| *slot < crate::glsl::TEXTURE_SLOTS)?,
                        })
                    })
                    .collect(),
                command: text(pass, "command"),
                source: text(pass, "source"),
            })
            .collect();
        let positive_u32 =
            |doc: &Value, key: &str| i32::from_doc(doc.get(key)).filter(|&v| v > 0).map(|v| v as u32);
        let fbos = doc
            .get("fbos")
            .items()
            .filter_map(|fbo| {
                Some(EffectFbo {
                    name: text(fbo, "name")?,
                    scale: f32::from_doc(fbo.get("scale")).filter(|s| *s > 0.0).unwrap_or(1.0),
                    format: text(fbo, "format").unwrap_or_default(),
                    width: positive_u32(fbo, "width"),
                    height: positive_u32(fbo, "height"),
                    fit: positive_u32(fbo, "fit"),
                    uvs: text(fbo, "uvs").unwrap_or_default(),
                })
            })
            .collect();
        Self { name: text(doc, "name").unwrap_or_default(), passes, fbos }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fbo_dimensions_fit_format_and_uvs() {
        let doc = wepaper_json::parse(
            r#"{
                "name": "glitter",
                "fbos": [
                    { "name": "_rt_GlitterTiles", "width": 256, "height": 256, "format": "r8", "uvs": "repeat" },
                    { "name": "_rt_EightBuffer1", "fit": 512, "format": "rgba8888" },
                    { "name": "_rt_HalfCompoBuffer1", "scale": 2, "format": "rgba_backbuffer" },
                    { "name": "_rt_BadDims", "width": 0, "height": -4, "fit": 0, "scale": -2 }
                ]
            }"#,
        )
        .unwrap();
        let parsed = EffectDoc::parse(&doc);
        assert_eq!(parsed.fbos.len(), 4);
        assert_eq!(parsed.fbos[0].width, Some(256));
        assert_eq!(parsed.fbos[0].height, Some(256));
        assert_eq!(parsed.fbos[0].fit, None);
        assert_eq!(parsed.fbos[0].format, "r8");
        assert_eq!(parsed.fbos[0].uvs, "repeat");

        assert_eq!(parsed.fbos[1].width, None);
        assert_eq!(parsed.fbos[1].height, None);
        assert_eq!(parsed.fbos[1].fit, Some(512));
        assert_eq!(parsed.fbos[1].format, "rgba8888");
        assert_eq!(parsed.fbos[1].uvs, "");

        assert_eq!(parsed.fbos[2].scale, 2.0);
        assert_eq!(parsed.fbos[2].format, "rgba_backbuffer");

        assert_eq!(parsed.fbos[3].width, None);
        assert_eq!(parsed.fbos[3].height, None);
        assert_eq!(parsed.fbos[3].fit, None);
        assert_eq!(parsed.fbos[3].scale, 1.0);
    }
}
