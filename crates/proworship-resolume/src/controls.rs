//! Arena's dashboards and video effects, read from the same `GET /composition` the
//! connection already polls, plus saved "looks" (snapshots of their values) and a
//! latest-wins throttle for slider moves.
//!
//! Parameter ids are per Arena session, so a look never stores them: it stores where a
//! parameter lives (composition or layer, effect, slot) and finds the current id again
//! when it is recalled.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Composition, Layer};

/// A value ProWorship writes to an Arena parameter.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ParamWrite {
    Number(f32),
    /// A whole number (Arena's `ParamNumber`), sent as JSON integer.
    Integer(i64),
    Bool(bool),
}

/// One Arena parameter as Arena reported it.
#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    /// Arena's parameter id for this session (`/parameter/by-id/{id}`).
    pub id: i64,
    /// What Arena calls it ("Link 1", "Amount", "Bypassed").
    pub label: String,
    pub address: ParamAddress,
    pub value: ParamValue,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ParamValue {
    /// A number with Arena's own limits: shown as a slider.
    Range { value: f32, min: f32, max: f32 },
    /// A whole number with no limits (Arena's `ParamNumber`).
    Integer(i64),
    /// On/off (bypass).
    Toggle(bool),
    /// Anything else (choices, text, colours, events): listed, not editable.
    ReadOnly { value_type: String, text: String },
}

impl ParamValue {
    /// What a look stores for this value; `None` for read-only parameters.
    pub fn write(&self) -> Option<ParamWrite> {
        match *self {
            ParamValue::Range { value, .. } => Some(ParamWrite::Number(value)),
            ParamValue::Integer(value) => Some(ParamWrite::Integer(value)),
            ParamValue::Toggle(on) => Some(ParamWrite::Bool(on)),
            ParamValue::ReadOnly { .. } => None,
        }
    }
}

/// A video effect on the composition or a layer.
#[derive(Debug, Clone, PartialEq)]
pub struct Effect {
    /// Arena's effect id (kept with the composition file).
    pub id: i64,
    pub name: String,
    /// False for effects the operator can't remove (a layer's built-in Transform):
    /// they are shown, but looks leave them alone.
    pub user_removable: bool,
    /// The effect's bypass switch, when Arena reports one.
    pub bypass: Option<Param>,
    /// Its opacity or mix amount, when it has one.
    pub mix: Option<Param>,
    /// Every other parameter, in Arena's order.
    pub params: Vec<Param>,
}

impl Effect {
    pub fn bypassed(&self) -> bool {
        matches!(
            self.bypass,
            Some(Param {
                value: ParamValue::Toggle(true),
                ..
            })
        )
    }

    fn all_params(&self) -> impl Iterator<Item = &Param> {
        self.bypass.iter().chain(&self.mix).chain(&self.params)
    }
}

/// Where a parameter lives, by stable names and ids: what a look remembers.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParamAddress {
    /// `None` for the composition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<ItemRef>,
    /// `None` for a dashboard link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<ItemRef>,
    pub slot: Slot,
}

/// An Arena layer or effect, by id, with the name it had for when the id is gone.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemRef {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", content = "name")]
pub enum Slot {
    /// A dashboard link ("Link 1"…"Link 8").
    Dashboard(String),
    Bypass,
    Mix,
    /// An effect parameter, by its name.
    Param(String),
}

impl ParamAddress {
    /// "Layer 2 › Blur › Amount", for notes about what a recall skipped.
    pub fn describe(&self) -> String {
        let mut parts = vec![self
            .layer
            .as_ref()
            .map_or("Composition".to_owned(), |layer| layer.name.clone())];
        if let Some(effect) = &self.effect {
            parts.push(effect.name.clone());
        }
        parts.push(match &self.slot {
            Slot::Dashboard(name) | Slot::Param(name) => name.clone(),
            Slot::Bypass => "Bypass".into(),
            Slot::Mix => "Mix".into(),
        });
        parts.join(" › ")
    }
}

/// A saved snapshot of dashboard and effect values.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Look {
    pub id: String,
    pub name: String,
    pub values: Vec<LookValue>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LookValue {
    pub address: ParamAddress,
    pub value: ParamWrite,
}

/// A look matched against the composition Arena has now.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Recall {
    /// Parameter id → value, ready for [`crate::Command::RecallLook`].
    pub values: Vec<(i64, ParamWrite)>,
    /// Saved values with nowhere to go (effect removed, layer deleted, …).
    pub missing: Vec<ParamAddress>,
}

impl Look {
    /// Snapshot every dashboard link and every editable value of the effects the
    /// operator added (built-in effects such as Transform are left out).
    pub fn capture(
        id: impl Into<String>,
        name: impl Into<String>,
        composition: &Composition,
    ) -> Self {
        Look {
            id: id.into(),
            name: name.into(),
            values: composition
                .look_params()
                .filter_map(|param| {
                    Some(LookValue {
                        address: param.address.clone(),
                        value: param.value.write()?,
                    })
                })
                .collect(),
        }
    }

    /// Find each saved value's parameter in `composition`. Layers and effects match by
    /// id, then by name; parameters by name. Values that match nothing, or match a
    /// parameter of another kind, are listed in [`Recall::missing`].
    pub fn resolve(&self, composition: &Composition) -> Recall {
        let mut recall = Recall::default();
        for saved in &self.values {
            // Looks saved before built-in effects were left out: skip those quietly.
            if composition
                .find_effect(&saved.address)
                .is_some_and(|effect| !effect.user_removable)
            {
                continue;
            }
            let found = composition.find_param(&saved.address).and_then(|param| {
                let value = match (&param.value, saved.value) {
                    (ParamValue::Range { min, max, .. }, ParamWrite::Number(value)) => {
                        ParamWrite::Number(value.clamp(*min, *max))
                    }
                    (ParamValue::Integer(_), ParamWrite::Integer(value)) => {
                        ParamWrite::Integer(value)
                    }
                    (ParamValue::Toggle(_), ParamWrite::Bool(on)) => ParamWrite::Bool(on),
                    _ => return None,
                };
                Some((param.id, value))
            });
            match found {
                Some(value) => recall.values.push(value),
                None => recall.missing.push(saved.address.clone()),
            }
        }
        recall
    }
}

/// A short amber note about what a recall skipped, or `None` when nothing was.
pub fn missing_note(look: &str, missing: &[ParamAddress]) -> Option<String> {
    let first = missing.first()?;
    let more = match missing.len() {
        1 => String::new(),
        count => format!(" and {} more", count - 1),
    };
    Some(format!(
        "‘{look}’: skipped {}{more} (not in Arena now)",
        first.describe()
    ))
}

impl Composition {
    /// Every dashboard and effect parameter: composition first, then layers bottom up.
    pub fn all_params(&self) -> impl Iterator<Item = &Param> {
        self.dashboard
            .iter()
            .chain(self.effects.iter().flat_map(Effect::all_params))
            .chain(self.layers.iter().flat_map(|layer| {
                layer
                    .dashboard
                    .iter()
                    .chain(layer.effects.iter().flat_map(Effect::all_params))
            }))
    }

    /// What a look captures: [`Self::all_params`] without built-in effects.
    fn look_params(&self) -> impl Iterator<Item = &Param> {
        let removable = |effect: &&Effect| effect.user_removable;
        self.dashboard
            .iter()
            .chain(
                self.effects
                    .iter()
                    .filter(removable)
                    .flat_map(Effect::all_params),
            )
            .chain(self.layers.iter().flat_map(move |layer| {
                layer.dashboard.iter().chain(
                    layer
                        .effects
                        .iter()
                        .filter(removable)
                        .flat_map(Effect::all_params),
                )
            }))
    }

    /// The effect `address` points into now, or `None` (for a dashboard link too).
    fn find_effect(&self, address: &ParamAddress) -> Option<&Effect> {
        let wanted = address.effect.as_ref()?;
        let effects = match &address.layer {
            None => &self.effects,
            Some(layer) => &by_id_then_name(&self.layers, layer, |l| (l.id, &l.name))?.effects,
        };
        by_id_then_name(effects, wanted, |e| (e.id, &e.name))
    }

    /// True when the composition or any layer has a dashboard link or an effect.
    pub fn has_controls(&self) -> bool {
        self.all_params().next().is_some()
            || !self.effects.is_empty()
            || self.layers.iter().any(|layer| !layer.effects.is_empty())
    }

    /// The parameter at `address` now, or `None`.
    pub fn find_param(&self, address: &ParamAddress) -> Option<&Param> {
        let (dashboard, effects) = match &address.layer {
            None => (&self.dashboard, &self.effects),
            Some(wanted) => {
                let layer: &Layer = by_id_then_name(&self.layers, wanted, |l| (l.id, &l.name))?;
                (&layer.dashboard, &layer.effects)
            }
        };
        match (&address.effect, &address.slot) {
            (None, Slot::Dashboard(_)) => dashboard.iter().find(|p| p.address.slot == address.slot),
            (Some(wanted), slot) => {
                let effect = by_id_then_name(effects, wanted, |e| (e.id, &e.name))?;
                match slot {
                    Slot::Bypass => effect.bypass.as_ref(),
                    Slot::Mix => effect.mix.as_ref(),
                    Slot::Param(_) => effect
                        .params
                        .iter()
                        .find(|p| p.address.slot == address.slot),
                    Slot::Dashboard(_) => None,
                }
            }
            (None, _) => None,
        }
    }
}

fn by_id_then_name<'a, T>(
    items: &'a [T],
    wanted: &ItemRef,
    key: impl Fn(&T) -> (i64, &String),
) -> Option<&'a T> {
    items
        .iter()
        .find(|item| wanted.id > 0 && key(item).0 == wanted.id)
        .or_else(|| items.iter().find(|item| *key(item).1 == wanted.name))
}

// ---- Parsing -------------------------------------------------------------------------

fn integer(field: &Value) -> Option<i64> {
    field.as_i64().or_else(|| field.as_str()?.parse().ok())
}

fn float(field: &Value) -> Option<f32> {
    field
        .as_f64()
        .map(|number| number as f32)
        .or_else(|| field.as_str()?.parse().ok())
        .filter(|number: &f32| number.is_finite())
}

fn text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// One parameter object (`{"id", "valuetype", "value", "min", "max"}`).
pub(crate) fn parse_param(label: &str, data: &Value, address: ParamAddress) -> Option<Param> {
    let id = integer(&data["id"])?;
    let value_type = data["valuetype"].as_str().unwrap_or_default();
    let value = &data["value"];
    let value = match value_type {
        "ParamBoolean" => ParamValue::Toggle(
            value
                .as_bool()
                .or_else(|| Some(value.as_f64()? != 0.0))
                .unwrap_or_default(),
        ),
        // An IntegerParameter: a whole number, no limits.
        "ParamNumber" => match integer(value).or_else(|| {
            value
                .as_f64()
                .filter(|number| number.is_finite() && number.fract() == 0.0)
                .map(|number| number as i64)
        }) {
            Some(number) => ParamValue::Integer(number),
            None => ParamValue::ReadOnly {
                value_type: value_type.to_owned(),
                text: text(value),
            },
        },
        "ParamRange" => {
            let min = float(&data["min"]).unwrap_or(0.0);
            let max = float(&data["max"]).unwrap_or(1.0);
            match float(value) {
                Some(number) if min < max => ParamValue::Range {
                    value: number.clamp(min, max),
                    min,
                    max,
                },
                _ => ParamValue::ReadOnly {
                    value_type: value_type.to_owned(),
                    text: text(value),
                },
            }
        }
        _ => ParamValue::ReadOnly {
            value_type: value_type.to_owned(),
            text: text(value),
        },
    };
    Some(Param {
        id,
        label: label.to_owned(),
        address,
        value,
    })
}

/// A `dashboard` object: `{"Link 1": {param}, …}`.
pub(crate) fn parse_dashboard(data: &Value, layer: Option<&ItemRef>) -> Vec<Param> {
    let Some(links) = data.as_object() else {
        return Vec::new();
    };
    let mut links: Vec<(&String, &Value)> = links.iter().collect();
    // "Link 2" before "Link 10", whatever order the JSON map kept.
    links.sort_by_key(|(key, _)| natural_key(key));
    links
        .into_iter()
        .filter_map(|(key, param)| {
            // A renamed link reports its label as `name`; otherwise the key is the label.
            let label = param["name"].as_str().filter(|name| !name.is_empty());
            let label = label.unwrap_or(key);
            parse_param(
                label,
                param,
                ParamAddress {
                    layer: layer.cloned(),
                    effect: None,
                    // The key ("Link 1") stays put when the operator renames the link.
                    slot: Slot::Dashboard(key.clone()),
                },
            )
        })
        .collect()
}

fn natural_key(label: &str) -> (String, u32) {
    let digits = label.len() - label.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let (stem, number) = label.split_at(label.len() - digits);
    (stem.to_owned(), number.parse().unwrap_or(0))
}

fn is_mix_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name == "opacity" || name == "mix" || name == "dry/wet"
}

/// A `video.effects` array.
pub(crate) fn parse_effects(data: &Value, layer: Option<&ItemRef>) -> Vec<Effect> {
    let Some(effects) = data.as_array() else {
        return Vec::new();
    };
    effects
        .iter()
        .filter_map(|effect| {
            let id = integer(&effect["id"])?;
            let name = effect["display_name"]
                .as_str()
                .or_else(|| effect["name"].as_str())
                .or_else(|| effect["name"]["value"].as_str())
                .unwrap_or("Effect")
                .to_owned();
            let item = ItemRef {
                id,
                name: name.clone(),
            };
            let address = |slot| ParamAddress {
                layer: layer.cloned(),
                effect: Some(item.clone()),
                slot,
            };
            let bypass = parse_param("Bypass", &effect["bypassed"], address(Slot::Bypass))
                .filter(|param| matches!(param.value, ParamValue::Toggle(_)));
            let mut mix = None;
            let mut params = Vec::new();
            // The mixer holds the effect's blend and opacity; `params` the rest.
            for group in ["mixer", "params"] {
                let Some(map) = effect[group].as_object() else {
                    continue;
                };
                for (key, data) in map {
                    let is_range = |param: &Param| matches!(param.value, ParamValue::Range { .. });
                    if mix.is_none() && is_mix_name(key) {
                        if let Some(param) = parse_param(key, data, address(Slot::Mix)) {
                            if is_range(&param) {
                                mix = Some(param);
                                continue;
                            }
                        }
                    }
                    if let Some(param) = parse_param(key, data, address(Slot::Param(key.clone()))) {
                        params.push(param);
                    }
                }
            }
            Some(Effect {
                id,
                name,
                user_removable: effect["is_user_removable"].as_bool().unwrap_or(true),
                bypass,
                mix,
                params,
            })
        })
        .collect()
}

// ---- Latest-wins throttle ------------------------------------------------------------

/// Paces continuous slider moves: at most one write per parameter every `interval`, and
/// the last value of a drag is always sent (by [`ParamThrottle::flush`]). Values in
/// between are replaced, never queued.
#[derive(Debug)]
pub struct ParamThrottle {
    interval: Duration,
    last_sent: HashMap<i64, Instant>,
    pending: HashMap<i64, ParamWrite>,
}

impl ParamThrottle {
    /// Arena on this Mac.
    pub const LOCAL: Duration = Duration::from_millis(33);
    /// Arena on another computer: a little slower, so a drag never outruns the network.
    pub const REMOTE: Duration = Duration::from_millis(80);

    pub fn new(interval: Duration) -> Self {
        Self {
            interval,
            last_sent: HashMap::new(),
            pending: HashMap::new(),
        }
    }

    pub fn set_interval(&mut self, interval: Duration) {
        self.interval = interval;
    }

    /// A slider moved. Returns the value to send now, or `None` when it was held back
    /// (it replaces any value already held for that parameter).
    pub fn offer(&mut self, id: i64, value: ParamWrite, now: Instant) -> Option<ParamWrite> {
        let ready = self
            .last_sent
            .get(&id)
            .is_none_or(|sent| now.saturating_duration_since(*sent) >= self.interval);
        if ready {
            self.pending.remove(&id);
            self.last_sent.insert(id, now);
            Some(value)
        } else {
            self.pending.insert(id, value);
            None
        }
    }

    /// Held values whose interval has passed, to send now.
    pub fn flush(&mut self, now: Instant) -> Vec<(i64, ParamWrite)> {
        let due: Vec<i64> = self
            .pending
            .keys()
            .copied()
            .filter(|id| {
                self.last_sent
                    .get(id)
                    .is_none_or(|sent| now.saturating_duration_since(*sent) >= self.interval)
            })
            .collect();
        let mut out = Vec::with_capacity(due.len());
        for id in due {
            if let Some(value) = self.pending.remove(&id) {
                self.last_sent.insert(id, now);
                out.push((id, value));
            }
        }
        out.sort_by_key(|(id, _)| *id);
        out
    }

    /// True while a value is held back: keep repainting so `flush` runs.
    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Drop values held for `ids` (a look recall just set them: a late slider value
    /// must not undo it).
    pub fn forget(&mut self, ids: impl IntoIterator<Item = i64>) {
        for id in ids {
            self.pending.remove(&id);
        }
    }

    /// Forget held values (the connection changed).
    pub fn clear(&mut self) {
        self.pending.clear();
        self.last_sent.clear();
    }
}
