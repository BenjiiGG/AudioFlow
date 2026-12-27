//! Profiles to give to other people.
//!
//! A shared file holds channels, buses, routes, levels and filters. It never
//! holds devices (their names often carry somebody's name), folders, sounds,
//! recordings or hotkeys: whoever imports it picks their own devices, so
//! nothing starts sounding anywhere by itself.

use audioflow_i18n::{tr, trf};
use std::collections::HashMap;

use audioflow_routing::{Bus, Graph, Input, InputSource, NodeId, Output};
use serde::{Deserialize, Serialize};

use crate::model::Profile;

pub const SHARE_EXTENSION: &str = "audioflow-profile";
const FORMAT: &str = "audioflow-profile";
const VERSION: u32 = 1;
/// Far more than any real profile needs.
const MAX_BYTES: usize = 1 << 20;
const MAX_FILTERS: usize = 32;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ShareError {
    #[error("{}", tr!("el archivo es demasiado grande para ser un perfil"))]
    TooBig,
    #[error("{}", tr!("no es un perfil de AudioFlow"))]
    NotAProfile,
    #[error("{}", tr!("el perfil se hizo con una versión más nueva de AudioFlow"))]
    TooNew,
    #[error("{}", trf!("el perfil está dañado: {0}", .0))]
    Broken(String),
}

#[derive(Serialize, Deserialize)]
struct File {
    format: String,
    version: u32,
    name: String,
    graph: Graph,
    /// What had a device assigned, so the importer is asked for it.
    #[serde(default)]
    devices: Vec<Wanted>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WantedKind {
    /// A microphone or the end of a cable.
    Capture,
    /// What sounds on a device.
    Loopback,
    /// Where a bus plays.
    Output,
}

/// A place in an imported profile that needs one of your devices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wanted {
    pub node: NodeId,
    pub kind: WantedKind,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Imported {
    pub profile: Profile,
    pub devices: Vec<Wanted>,
}

/// Sources inside AudioFlow (soundboard, player): the same in every computer.
fn internal(id: &str) -> bool {
    id.starts_with("audioflow:")
}

/// The profile without anything of this computer. Applications are kept by
/// their program name only if `apps`.
pub fn shareable(p: &Profile, apps: bool) -> Imported {
    let mut profile = p.clone();
    let mut devices = Vec::new();
    for i in &mut profile.graph.inputs {
        let want = match &mut i.source {
            InputSource::Capture { endpoint } if internal(&endpoint.id) => continue,
            InputSource::Capture { .. } => Some(WantedKind::Capture),
            InputSource::Loopback { .. } => Some(WantedKind::Loopback),
            InputSource::Application {
                process_name,
                label,
            } if apps => {
                // Never a path, whatever the configuration says.
                let file = process_name.rsplit(['\\', '/']).next().unwrap_or("");
                *label = file.trim_end_matches(".exe").to_owned();
                *process_name = file.to_owned();
                continue;
            }
            InputSource::Application { .. } => None,
            InputSource::None | InputSource::TestTone { .. } => continue,
        };
        i.source = InputSource::None;
        devices.extend(want.map(|kind| Wanted { node: i.id, kind }));
    }
    for b in &mut profile.graph.buses {
        if b.output.endpoint.is_some() {
            devices.push(Wanted {
                node: b.id,
                kind: WantedKind::Output,
            });
        }
        b.output = Output {
            enabled: b.output.enabled,
            ..Output::default()
        };
    }
    Imported { profile, devices }
}

pub fn to_bytes(s: &Imported) -> Vec<u8> {
    let file = File {
        format: FORMAT.into(),
        version: VERSION,
        name: s.profile.name.clone(),
        graph: s.profile.graph.clone(),
        devices: s.devices.clone(),
    };
    serde_json::to_vec_pretty(&file).unwrap_or_default()
}

/// Reads somebody else's file. Whatever it says, the result has no devices and
/// is a graph AudioFlow could have made itself.
pub fn from_bytes(bytes: &[u8]) -> Result<Imported, ShareError> {
    if bytes.len() > MAX_BYTES {
        return Err(ShareError::TooBig);
    }
    let v: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| ShareError::NotAProfile)?;
    if v.get("format").and_then(|f| f.as_str()) != Some(FORMAT) {
        return Err(ShareError::NotAProfile);
    }
    let version = v.get("version").and_then(serde_json::Value::as_u64);
    if version.is_none_or(|v| v > u64::from(VERSION)) {
        return Err(ShareError::TooNew);
    }
    let file: File = serde_json::from_value(v).map_err(|e| ShareError::Broken(e.to_string()))?;
    let broken = |e: &dyn std::fmt::Display| ShareError::Broken(e.to_string());

    // Rebuilt through the graph's own checks: limits, unknown ids and cycles.
    let mut graph = Graph::default();
    let mut ids: HashMap<NodeId, NodeId> = HashMap::new();
    for i in file.graph.inputs {
        let old = i.id;
        let clean = Input {
            name: short(&i.name),
            group: i.group.as_deref().map(short),
            fader_db: level(i.fader_db),
            pan: fin(i.pan, -1.0, 1.0),
            solo: false,
            filters: i.filters.into_iter().take(MAX_FILTERS).collect(),
            ..i
        };
        ids.insert(old, graph.add_input(clean).map_err(|e| broken(&e))?);
    }
    for b in file.graph.buses {
        let old = b.id;
        // The last protection of somebody's ears is not up to the file.
        let mut limiter = b.safety_limiter.unwrap_or_default();
        limiter.ceiling_db = fin(limiter.ceiling_db, -60.0, -0.1);
        let clean = Bus {
            safety_limiter: Some(limiter),
            name: short(&b.name),
            short: b.short.chars().take(2).collect(),
            fader_db: level(b.fader_db),
            filters: b.filters.into_iter().take(MAX_FILTERS).collect(),
            ..b
        };
        if ids
            .insert(old, graph.add_bus(clean).map_err(|e| broken(&e))?)
            .is_some()
        {
            return Err(ShareError::Broken(tr!("identificadores repetidos").into()));
        }
    }
    let max_delay = graph.limits.max_delay_ms;
    for s in file.graph.sends {
        let (Some(from), Some(to)) = (ids.get(&s.from), ids.get(&s.to)) else {
            return Err(ShareError::Broken(
                tr!("ruta a un canal que no existe").into(),
            ));
        };
        graph.connect(*from, *to).map_err(|e| broken(&e))?;
        if let Some(new) = graph.send_mut(*from, *to) {
            *new = audioflow_routing::Send {
                from: *from,
                to: *to,
                gain_db: level(s.gain_db),
                pan: fin(s.pan, -1.0, 1.0),
                delay_ms: fin(s.delay_ms, 0.0, max_delay),
                ..s
            };
        }
    }
    for mut d in file.graph.ducking {
        if let (Some(a), Some(b)) = (ids.get(&d.trigger), ids.get(&d.target)) {
            (d.trigger, d.target) = (*a, *b);
            d.threshold_db = fin(d.threshold_db, -90.0, 0.0);
            d.depth_db = fin(d.depth_db, 0.0, 60.0);
            d.attack_ms = fin(d.attack_ms, 1.0, 5_000.0);
            d.hold_ms = fin(d.hold_ms, 0.0, 10_000.0);
            d.release_ms = fin(d.release_ms, 1.0, 10_000.0);
            graph.ducking.push(d);
        }
    }
    let profile = Profile {
        name: short(&file.name),
        graph,
    };
    // Applied to what comes in too: a file made by hand could carry devices.
    let mut out = shareable(&profile, true);
    for w in file.devices {
        if let Some(node) = ids.get(&w.node) {
            let w = Wanted { node: *node, ..w };
            let exists = match w.kind {
                WantedKind::Output => out.profile.graph.bus(*node).is_some(),
                _ => out.profile.graph.input(*node).is_some(),
            };
            if exists && !out.devices.contains(&w) {
                out.devices.push(w);
            }
        }
    }
    Ok(out)
}

fn short(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(60).collect()
}

fn fin(v: f32, lo: f32, hi: f32) -> f32 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        0f32.clamp(lo, hi)
    }
}

fn level(db: f32) -> f32 {
    fin(db, -120.0, 24.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use audioflow_routing::EndpointRef;

    fn device(name: &str) -> EndpointRef {
        EndpointRef {
            id: "{0.0.1.00000000}.{11111111-2222}".into(),
            name: name.into(),
        }
    }

    fn mine() -> Profile {
        let mut p = Profile::default();
        let g = &mut p.graph;
        g.inputs[0].source = InputSource::Capture {
            endpoint: device("Micrófono de Persona Ejemplo"),
        };
        g.inputs[1].source = InputSource::Loopback {
            endpoint: device("Altavoces del salón"),
        };
        g.inputs[3].source = InputSource::Application {
            process_name: "C:\\Users\\ejemplo\\Apps\\Chat.exe".into(),
            label: "Chat de Persona".into(),
        };
        g.inputs[7].source = InputSource::Capture {
            endpoint: EndpointRef {
                id: "audioflow:soundboard".into(),
                name: "AudioFlow Soundboard".into(),
            },
        };
        g.buses[0].output.endpoint = Some(device("Auriculares de Persona Ejemplo"));
        g.buses[1].output.fallback = Some(device("Televisor"));
        p
    }

    #[test]
    fn a_shared_profile_has_nothing_personal() {
        let p = mine();
        let bytes = to_bytes(&shareable(&p, true));
        let text = String::from_utf8(bytes.clone()).expect("text");
        for private in ["Persona", "ejemplo", "salón", "Televisor", "0.0.1", "Users"] {
            assert!(!text.contains(private), "{private} is in the file");
        }
        assert!(text.contains("Chat.exe") && text.contains("audioflow:soundboard"));
        let hidden = to_bytes(&shareable(&p, false));
        assert!(!String::from_utf8(hidden)
            .expect("text")
            .contains("Chat.exe"));

        let back = from_bytes(&bytes).expect("import");
        let g = &back.profile.graph;
        assert_eq!(g.inputs.len(), 8);
        assert_eq!(g.sends.len(), p.graph.sends.len());
        assert!(g.buses.iter().all(|b| b.output.endpoint.is_none()));
        let kinds: Vec<_> = back.devices.iter().map(|w| w.kind).collect();
        assert_eq!(
            kinds,
            [
                WantedKind::Capture,
                WantedKind::Loopback,
                WantedKind::Output
            ]
        );
        assert_eq!(g.node_name(back.devices[0].node), "Micrófono");
        assert_eq!(g.node_name(back.devices[2].node), "Auriculares");
    }

    #[test]
    fn hostile_files_are_refused_or_cleaned() {
        assert_eq!(from_bytes(b"{}"), Err(ShareError::NotAProfile));
        assert_eq!(from_bytes(b"MZ\x90"), Err(ShareError::NotAProfile));
        assert_eq!(
            from_bytes(&vec![b' '; MAX_BYTES + 1]),
            Err(ShareError::TooBig)
        );
        let mut file: serde_json::Value =
            serde_json::from_slice(&to_bytes(&shareable(&mine(), true))).expect("json");
        let bytes = |v: &serde_json::Value| serde_json::to_vec(v).expect("json");

        let mut newer = file.clone();
        newer["version"] = 99.into();
        assert_eq!(from_bytes(&bytes(&newer)), Err(ShareError::TooNew));

        // A loop between buses, or a route to nowhere.
        let bus = |i: usize| file["graph"]["buses"][i]["id"].clone();
        let mut cycle = file.clone();
        let sends = cycle["graph"]["sends"].as_array_mut().expect("sends");
        sends.push(serde_json::json!({ "from": bus(0), "to": bus(1) }));
        sends.push(serde_json::json!({ "from": bus(1), "to": bus(0) }));
        assert!(matches!(
            from_bytes(&bytes(&cycle)),
            Err(ShareError::Broken(_))
        ));
        let mut lost = file.clone();
        lost["graph"]["sends"][0]["to"] = 9_999.into();
        assert!(matches!(
            from_bytes(&bytes(&lost)),
            Err(ShareError::Broken(_))
        ));

        // Devices slipped in by hand, silly levels and endless names.
        file["graph"]["buses"][0]["output"]["endpoint"] =
            serde_json::json!({ "id": "x", "name": "Altavoces de otro" });
        file["graph"]["inputs"][0]["fader_db"] = 9_000.into();
        file["graph"]["inputs"][0]["name"] = "a\u{0}".repeat(500).into();
        let ok = from_bytes(&bytes(&file)).expect("import");
        assert!(ok.profile.graph.buses[0].output.endpoint.is_none());
        assert_eq!(ok.profile.graph.inputs[0].fader_db, 24.0);
        assert_eq!(ok.profile.graph.inputs[0].name.len(), 60);
    }
}
