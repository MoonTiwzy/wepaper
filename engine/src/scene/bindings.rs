//! What drives the values of a scene: user properties now, scripts and animations
//! through the same table.

use std::collections::HashMap;

use wepaper_json::Value;

use crate::doc::{Animation, AsFloats, Dyn, FromDoc, Repeat, Script, UserLink};

use super::shade::value_floats;

/// Something a binding writes to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Slot {
    /// A slot of the value table (a shader constant).
    Value(usize),
    /// A layer's visibility.
    LayerVisible(usize),
    /// A layer's opacity.
    LayerAlpha(usize),
    /// A layer's tint.
    LayerColor(usize),
    /// A layer's position.
    LayerOrigin(usize),
    /// A layer's scale.
    LayerScale(usize),
    /// A layer's rotation.
    LayerAngles(usize),
    /// Whether one of a layer's effects runs.
    EffectVisible(usize, usize),
    /// A text layer's text.
    LayerText(usize),
    /// A sound layer's volume.
    LayerVolume(usize),
    /// One of the scene's own values: its camera, its bloom, its background.
    Scene(SceneField),
    /// A value of one animation layer of a puppet: the scene layer, then which of its layers.
    Puppet(usize, usize, PuppetField),
    /// A value of a particle layer's instance override: the scene layer, then which
    /// of the override's scripted values.
    Instance(usize, usize),
}

/// A value of a puppet's animation layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PuppetField {
    Rate,
    Blend,
    Visible,
}

/// A value of the scene itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SceneField {
    Zoom,
    Clear,
    Bloom,
    Parallax,
    ParallaxAmount,
    ParallaxDelay,
    ParallaxMouse,
    Shake,
    ShakeAmplitude,
    ShakeRoughness,
    ShakeSpeed,
    Ambient,
    Skylight,
}

impl SceneField {
    /// Every field with its name in the control tree.
    pub(crate) const ALL: [(&'static str, Self); 13] = [
        ("zoom", Self::Zoom),
        ("clear", Self::Clear),
        ("bloom", Self::Bloom),
        ("parallax", Self::Parallax),
        ("parallax_amount", Self::ParallaxAmount),
        ("parallax_delay", Self::ParallaxDelay),
        ("parallax_mouse", Self::ParallaxMouse),
        ("shake", Self::Shake),
        ("shake_amplitude", Self::ShakeAmplitude),
        ("shake_roughness", Self::ShakeRoughness),
        ("shake_speed", Self::ShakeSpeed),
        ("ambient", Self::Ambient),
        ("skylight", Self::Skylight),
    ];

    /// Whether the field is a switch and not a number.
    pub(crate) fn is_flag(self) -> bool {
        matches!(self, Self::Bloom | Self::Parallax | Self::Shake)
    }
}

impl Slot {
    /// What a document calls the field the slot is, among its object's.
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::LayerVisible(_) => "visible",
            Self::LayerAlpha(_) => "alpha",
            Self::LayerColor(_) => "color",
            Self::LayerOrigin(_) => "origin",
            Self::LayerScale(_) => "scale",
            Self::LayerAngles(_) => "angles",
            Self::LayerText(_) => "text",
            Self::LayerVolume(_) => "volume",
            _ => "",
        }
    }

    /// Whether the slot holds a switch and not numbers.
    pub(crate) fn is_flag(self) -> bool {
        match self {
            Self::LayerVisible(_) | Self::EffectVisible(..) | Self::Puppet(_, _, PuppetField::Visible) => {
                true
            }
            Self::Scene(field) => field.is_flag(),
            _ => false,
        }
    }
}

/// A link from a user property to a slot.
#[derive(Debug, Clone)]
pub(crate) struct Binding {
    pub(crate) link: UserLink,
    pub(crate) slot: Slot,
}

/// Up to four floats inline, spilling to the heap only for wider shader constants.
#[derive(Debug, Clone)]
pub(crate) enum SmallFloats {
    Inline([f32; 4], u8),
    Heap(Vec<f32>),
}

impl SmallFloats {
    pub(crate) fn from_slice(slice: &[f32]) -> Self {
        if slice.len() <= 4 {
            let mut data = [0.0; 4];
            data[..slice.len()].copy_from_slice(slice);
            Self::Inline(data, slice.len() as u8)
        } else {
            Self::Heap(slice.to_vec())
        }
    }

    pub(crate) fn from_vec(vec: Vec<f32>) -> Self {
        if vec.len() <= 4 { Self::from_slice(&vec) } else { Self::Heap(vec) }
    }

    pub(crate) fn as_slice(&self) -> &[f32] {
        match self {
            Self::Inline(data, len) => &data[..usize::from(*len)],
            Self::Heap(vec) => vec.as_slice(),
        }
    }

    pub(crate) fn as_mut_slice(&mut self) -> &mut [f32] {
        match self {
            Self::Inline(data, len) => &mut data[..usize::from(*len)],
            Self::Heap(vec) => vec.as_mut_slice(),
        }
    }

    pub(crate) fn resize(&mut self, new_len: usize, fill: f32) {
        match self {
            Self::Inline(data, len) if new_len <= 4 => {
                let old = usize::from(*len);
                if new_len > old {
                    data[old..new_len].fill(fill);
                }
                *len = new_len as u8;
            }
            Self::Inline(data, len) => {
                let mut vec = Vec::with_capacity(new_len);
                vec.extend_from_slice(&data[..usize::from(*len)]);
                vec.resize(new_len, fill);
                *self = Self::Heap(vec);
            }
            Self::Heap(vec) => vec.resize(new_len, fill),
        }
    }
}

impl std::ops::Deref for SmallFloats {
    type Target = [f32];

    fn deref(&self) -> &Self::Target {
        self.as_slice()
    }
}

impl std::ops::DerefMut for SmallFloats {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.as_mut_slice()
    }
}

impl PartialEq for SmallFloats {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

/// A keyframe animation playing on a slot.
#[derive(Debug, Clone)]
pub(crate) struct Playing {
    pub(crate) animation: Animation,
    pub(crate) slot: Slot,
    /// The value written in the document: what the curves offset when they are
    /// relative, and what the components without a curve keep.
    pub(crate) base: SmallFloats,
    /// The layer the value belongs to.
    pub(crate) layer: usize,
    /// The effect of that layer it belongs to, when it is an effect's.
    pub(crate) effect: Option<usize>,
    /// The value's name, when it is a shader constant.
    pub(crate) name: Option<String>,
    /// What the value is called among its object's: `origin`, `scale`, a constant's
    /// name. Animations that follow another name it by this.
    pub(crate) key: String,
    /// How many frames it has played.
    pub(crate) played: f32,
    /// How fast it plays: 1 is the animation's own speed.
    pub(crate) rate: f32,
    pub(crate) running: bool,
    /// Its value has to reach the slot even though it is not running.
    pub(crate) stale: bool,
}

/// A script attached to a value.
#[derive(Debug, Clone)]
pub(crate) struct Scripted {
    pub(crate) slot: Slot,
    pub(crate) script: Script,
    /// The layer the value belongs to: the script's `thisLayer`.
    pub(crate) layer: usize,
    /// The effect of that layer it belongs to, when it is an effect's.
    pub(crate) effect: Option<usize>,
    /// The value's name, when it is a shader constant or an instance override.
    pub(crate) name: Option<String>,
}

/// The table of driven values and what drives them.
#[derive(Default)]
pub(crate) struct Bindings {
    /// The scripts attached to values, in the order the scene was read.
    pub(crate) scripted: Vec<Scripted>,
    /// The layer, and its effect, whose values are being linked.
    pub(crate) owner: (usize, Option<usize>),
    /// The keyframe animations.
    pub(crate) animations: Vec<Playing>,
    /// The driven shader constants.
    pub(crate) values: Vec<Vec<f32>>,
    /// The links from user properties.
    pub(crate) links: Vec<Binding>,
    /// The current value of every user property.
    pub(crate) properties: HashMap<String, Value>,
    /// How many lights the scene has: its lit passes are compiled for that many.
    pub(crate) lights: usize,
    /// Whether the scene is drawn in a high dynamic range: every pass is compiled for it.
    pub(crate) hdr: bool,
    /// Reusable buffer for sampling animation curves each frame.
    sample: Vec<f32>,
}

/// A change a property made, for the scene to apply.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Change {
    Floats(Slot, SmallFloats),
    Flag(Slot, bool),
    Text(Slot, String),
}

impl Bindings {
    /// A new slot in the value table, holding `initial`.
    pub(crate) fn value(&mut self, initial: Vec<f32>) -> usize {
        self.values.push(initial);
        self.values.len() - 1
    }

    /// Registers whatever drives `value` as a writer of `slot`.
    pub(crate) fn link<T: AsFloats>(&mut self, value: &Dyn<T>, slot: Slot) {
        self.link_named(value, slot, None);
    }

    /// The same for a value scripts know by `name`: a shader constant.
    pub(crate) fn link_named<T: AsFloats>(&mut self, value: &Dyn<T>, slot: Slot, name: Option<&str>) {
        if let Some(link) = &value.user {
            self.links.push(Binding { link: link.clone(), slot });
        }
        if let Some(script) = &value.script {
            let (layer, effect) = self.owner;
            self.scripted.push(Scripted {
                slot,
                script: script.clone(),
                layer,
                effect,
                name: name.map(str::to_owned),
            });
        }
        if let Some(animation) = &value.animation {
            let base = match slot {
                Slot::Value(index) => self
                    .values
                    .get(index)
                    .map_or_else(|| SmallFloats::from_slice(&[]), |v| SmallFloats::from_slice(v)),
                _ => SmallFloats::from_vec(value.value.as_floats()),
            };
            let running = !animation.start_paused;
            self.animations.push(Playing {
                animation: (**animation).clone(),
                slot,
                base,
                layer: self.owner.0,
                effect: self.owner.1,
                name: name.map(str::to_owned),
                key: name.map_or_else(|| slot.key().to_owned(), str::to_owned),
                played: 0.0,
                rate: 1.0,
                running,
                stale: true,
            });
        }
    }

    /// Gives every animation that follows another the start its leader has: one that
    /// waits for a script waits with it. Run once, when everything is linked.
    pub(crate) fn settle_followers(&mut self) {
        for index in 0..self.animations.len() {
            if let Some(leader) = self.leader(index) {
                self.animations[index].running = self.animations[leader].running;
            }
        }
    }

    /// The animation that animation `index` follows: of the same layer and effect,
    /// on the value it names.
    fn leader(&self, index: usize) -> Option<usize> {
        let follower = &self.animations[index];
        let key = follower.animation.follows.as_deref()?;
        self.animations.iter().position(|leader| {
            leader.layer == follower.layer && leader.effect == follower.effect && leader.key == key
        })
    }

    /// Does `action` to animation `index` and to every animation that follows it, and
    /// every one that follows those: what a script tells one of them, it tells all.
    pub(crate) fn control(&mut self, index: usize, action: &mut dyn FnMut(&mut Playing)) {
        let mut group = vec![index];
        let mut at = 0;
        while let Some(&leader) = group.get(at) {
            for follower in 0..self.animations.len() {
                if !group.contains(&follower) && self.leader(follower) == Some(leader) {
                    group.push(follower);
                }
            }
            at += 1;
        }
        for index in group {
            if let Some(playing) = self.animations.get_mut(index) {
                action(playing);
            }
        }
    }

    /// Whether any keyframe animation is running or waiting to flush its value.
    pub(crate) fn has_active_animations(&self) -> bool {
        self.animations.iter().any(|playing| playing.running || playing.stale)
    }

    /// Plays the animations on by `seconds`: what they changed goes to `changes`, and
    /// the events their timelines passed to `events`, as the animation's place in
    /// the table, the event's name and its frame.
    pub(crate) fn animate(
        &mut self,
        seconds: f32,
        changes: &mut Vec<Change>,
        events: &mut Vec<(usize, String, f32)>,
    ) {
        let sample = &mut self.sample;
        for (index, playing) in self.animations.iter_mut().enumerate() {
            if !playing.running && !playing.stale {
                continue;
            }
            let before = playing.played;
            if playing.running && !playing.stale {
                playing.played += seconds * playing.animation.fps * playing.rate;
            }
            playing.stale = false;
            let animation = &playing.animation;
            if animation.repeat == Repeat::Once {
                // A timeline that plays once stops at whichever end it runs into.
                let ended = (playing.rate >= 0.0 && playing.played >= animation.length)
                    || (playing.rate < 0.0 && playing.played <= 0.0);
                playing.played = playing.played.clamp(0.0, animation.length);
                if ended {
                    playing.running = false;
                }
            } else {
                playing.played = playing.played.max(0.0);
            }
            events.extend(
                animation
                    .events_between(before, playing.played)
                    .map(|(frame, name)| (index, name.clone(), *frame)),
            );
            animation.sample(animation.frame_at(playing.played), sample);
            let mut value = playing.base.clone();
            value.resize(value.len().max(sample.len()), 0.0);
            for (component, curve) in value.iter_mut().zip(sample.iter()) {
                *component = if animation.relative { *component + curve } else { *curve };
            }
            changes.push(match playing.slot {
                slot if slot.is_flag() => Change::Flag(slot, value.first().is_some_and(|v| *v > 0.5)),
                slot => Change::Floats(slot, value),
            });
        }
    }

    /// The changes that setting `property` to `value` makes.
    pub(crate) fn changes(&self, property: &str, value: &Value) -> Vec<Change> {
        self.links
            .iter()
            .filter(|binding| binding.link.name == property)
            .filter_map(|binding| {
                Some(match binding.slot {
                    slot if slot.is_flag() => {
                        Change::Flag(slot, holds(value, binding.link.condition.as_deref()))
                    }
                    // A switch as text is nothing when off, as scenes are saved with it.
                    Slot::LayerText(_) => Change::Text(
                        binding.slot,
                        match value {
                            Value::Bool(on) => if *on { "1" } else { "" }.to_owned(),
                            other => String::from_doc(other)?,
                        },
                    ),
                    Slot::Value(index) => Change::Floats(
                        binding.slot,
                        SmallFloats::from_vec(value_floats(value, self.values.get(index)?.len())),
                    ),
                    Slot::LayerAlpha(_) | Slot::LayerVolume(_) | Slot::Puppet(..) => {
                        Change::Floats(binding.slot, SmallFloats::from_vec(value_floats(value, 1)))
                    }
                    _ => Change::Floats(binding.slot, SmallFloats::from_vec(value_floats(value, 3))),
                })
            })
            .collect()
    }
}

/// Whether a property's value makes a linked flag true: equal to the link's
/// condition when it has one, truthy otherwise.
pub(crate) fn holds(value: &Value, condition: Option<&str>) -> bool {
    match condition {
        Some(condition) => {
            let text = match value {
                Value::String(s) => s.clone(),
                Value::Bool(b) => u8::from(*b).to_string(),
                other => other.to_json(),
            };
            text == condition
                || (matches!(value, Value::Bool(true)) && condition == "true")
                || (matches!(value, Value::Bool(false)) && condition == "false")
        }
        None => bool::from_doc(value).unwrap_or(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(name: &str, condition: Option<&str>) -> Dyn<bool> {
        Dyn {
            value: true,
            user: Some(UserLink { name: name.to_owned(), condition: condition.map(str::to_owned) }),
            script: None,
            animation: None,
        }
    }

    #[test]
    fn property_reaches_every_slot_linked_to_it() {
        let mut bindings = Bindings::default();
        let slot = bindings.value(vec![0.0; 3]);
        bindings.link(&link("tint", None), Slot::Value(slot));
        bindings.link(&link("tint", None), Slot::LayerColor(4));
        bindings.link(&link("other", None), Slot::LayerAlpha(1));
        let changes = bindings.changes("tint", &Value::from("1 0.5 0"));
        assert_eq!(
            changes,
            [
                Change::Floats(Slot::Value(slot), SmallFloats::from_slice(&[1.0, 0.5, 0.0])),
                Change::Floats(Slot::LayerColor(4), SmallFloats::from_slice(&[1.0, 0.5, 0.0]))
            ]
        );
        assert!(bindings.changes("unknown", &Value::from(1)).is_empty());
    }

    #[test]
    fn animation_drives_its_slot_and_stops_at_the_end() {
        let doc = wepaper_json::parse(
            r#"{"value":"10 20 0","animation":{"relative":true,"options":{"fps":10,"length":10,"mode":"single"},
                "c0":[{"frame":0,"value":0},{"frame":10,"value":5}],"c1":[{"frame":0,"value":1},{"frame":10,"value":1}]}}"#,
        )
        .unwrap();
        let origin: Dyn<[f32; 3]> = Dyn::read(&doc, [0.0; 3]);
        let mut bindings = Bindings::default();
        bindings.link(&origin, Slot::LayerOrigin(2));
        let mut changes = Vec::new();
        // The first frame shows where the animation starts, whatever time has passed.
        let mut events = Vec::new();
        bindings.animate(0.3, &mut changes, &mut events);
        assert_eq!(
            changes,
            [Change::Floats(Slot::LayerOrigin(2), SmallFloats::from_slice(&[10.0, 21.0, 0.0]))]
        );
        changes.clear();
        bindings.animate(0.5, &mut changes, &mut events);
        assert_eq!(
            changes,
            [Change::Floats(Slot::LayerOrigin(2), SmallFloats::from_slice(&[12.5, 21.0, 0.0]))]
        );
        changes.clear();
        bindings.animate(5.0, &mut changes, &mut events);
        assert_eq!(
            changes,
            [Change::Floats(Slot::LayerOrigin(2), SmallFloats::from_slice(&[15.0, 21.0, 0.0]))]
        );
        changes.clear();
        bindings.animate(1.0, &mut changes, &mut events);
        assert!(changes.is_empty(), "a finished animation changes nothing more");
    }

    #[test]
    fn paused_animation_holds_its_first_frame() {
        let doc = wepaper_json::parse(
            r#"{"value":1,"animation":{"options":{"fps":60,"length":60,"mode":"single","startpaused":true,"name":"show"},
                "c0":[{"frame":0,"value":0},{"frame":60,"value":1}]}}"#,
        )
        .unwrap();
        let alpha: Dyn<f32> = Dyn::read(&doc, 1.0);
        let mut bindings = Bindings::default();
        bindings.link(&alpha, Slot::LayerAlpha(0));
        let (mut changes, mut events) = (Vec::new(), Vec::new());
        bindings.animate(0.5, &mut changes, &mut events);
        bindings.animate(0.5, &mut changes, &mut events);
        assert_eq!(changes, [Change::Floats(Slot::LayerAlpha(0), SmallFloats::from_slice(&[0.0]))]);
    }

    #[test]
    fn an_animation_that_follows_another_waits_for_it_and_does_what_it_does() {
        let read = |options: &str| {
            let doc = wepaper_json::parse(&format!(
                r#"{{"value":"1 1 1","animation":{{"options":{{"fps":10,"length":10,"mode":"single"{options}}},
                    "c0":[{{"frame":0,"value":0}},{{"frame":10,"value":5}}]}}}}"#
            ))
            .unwrap();
            Dyn::<[f32; 3]>::read(&doc, [1.0; 3])
        };
        // The child is linked first, as an object's scale comes before its angles.
        let mut bindings = Bindings { owner: (4, None), ..Bindings::default() };
        bindings.link(&read(r#","parent":{"key":"angles"}"#), Slot::LayerScale(4));
        bindings.link(
            &read(r#","name":"twirl","startpaused":true,"children":[{"key":"scale"}]"#),
            Slot::LayerAngles(4),
        );
        bindings.owner = (5, None);
        bindings.link(&read(r#","parent":{"key":"angles"}"#), Slot::LayerScale(5));
        bindings.settle_followers();
        assert!(!bindings.animations[0].running, "a child starts as its parent does: paused");
        assert!(bindings.animations[2].running, "another layer's animation follows nothing here");
        bindings.control(1, &mut |playing| playing.running = true);
        assert!(
            bindings.animations[0].running && bindings.animations[1].running,
            "playing the parent plays the child"
        );
        bindings.control(1, &mut |playing| playing.played = 7.0);
        assert_eq!(bindings.animations[0].played, 7.0);
        assert_eq!(bindings.animations[2].played, 0.0);
    }

    #[test]
    fn condition_toggles_visibility() {
        let mut bindings = Bindings::default();
        bindings.link(&link("mode", Some("2")), Slot::LayerVisible(0));
        bindings.link(&link("mode", None), Slot::EffectVisible(1, 0));
        assert_eq!(
            bindings.changes("mode", &Value::from(2)),
            [Change::Flag(Slot::LayerVisible(0), true), Change::Flag(Slot::EffectVisible(1, 0), true)]
        );
        assert_eq!(bindings.changes("mode", &Value::from(1))[0], Change::Flag(Slot::LayerVisible(0), false));
        assert_eq!(
            bindings.changes("mode", &Value::from(0))[1],
            Change::Flag(Slot::EffectVisible(1, 0), false)
        );
        assert!(holds(&Value::from("b"), Some("b")) && !holds(&Value::from("a"), Some("b")));
        assert!(holds(&Value::from(true), Some("1")) && holds(&Value::from(false), Some("0")));
    }

    #[test]
    fn small_floats_stay_inline_up_to_four_and_spill_for_wider() {
        let mut s = SmallFloats::from_slice(&[1.0, 2.0]);
        assert!(matches!(s, SmallFloats::Inline(_, 2)));
        assert_eq!(&*s, &[1.0, 2.0]);
        s.resize(4, 9.0);
        assert!(matches!(s, SmallFloats::Inline(_, 4)));
        assert_eq!(&*s, &[1.0, 2.0, 9.0, 9.0]);
        s.resize(6, 0.5);
        assert!(matches!(s, SmallFloats::Heap(_)));
        assert_eq!(&*s, &[1.0, 2.0, 9.0, 9.0, 0.5, 0.5]);
        assert_eq!(s, SmallFloats::from_vec(vec![1.0, 2.0, 9.0, 9.0, 0.5, 0.5]));
    }
}
