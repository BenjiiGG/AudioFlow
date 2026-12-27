//! Device classification and virtual-cable pairing (no hardcoded device lists:
//! everything is derived from what Windows reports, plus user overrides).

use audioflow_config::DeviceSettings;
use audioflow_routing::CablePair;

use crate::backend::{DeviceKind, Direction, EndpointInfo};

/// Substrings that identify virtual audio drivers. Matched case-insensitively on
/// the interface (adapter) name and the endpoint name. Used only as a hint: the
/// user can always override pairing manually.
const VIRTUAL_HINTS: &[(&str, &str)] = &[
    ("vb-audio", "VB-Audio"),
    ("voicemeeter", "VB-Audio"),
    ("vb-cable", "VB-Audio"),
    ("voicemod", "Voicemod"),
    ("oculus virtual", "Meta"),
    ("audioflow", "AudioFlow"),
    ("virtual audio", ""),
    ("virtual cable", ""),
    ("steam streaming", "Valve"),
    ("nvidia broadcast", "NVIDIA"),
    ("elgato", "Elgato"),
    ("sonar", "SteelSeries"),
];

/// Returns `(kind, vendor)` for an endpoint from its names.
pub fn classify(interface_name: &str, name: &str) -> (DeviceKind, Option<String>) {
    let hay = format!("{} {}", interface_name, name).to_lowercase();
    for (needle, vendor) in VIRTUAL_HINTS {
        if hay.contains(needle) {
            let v = if vendor.is_empty() {
                None
            } else {
                Some((*vendor).to_string())
            };
            return (DeviceKind::Virtual, v);
        }
    }
    (DeviceKind::Physical, None)
}

/// Pairs the render and capture ends of virtual cables.
///
/// Automatic rule: a render endpoint and a capture endpoint pair when they are both
/// virtual, share the same interface (adapter) name, and that adapter has exactly
/// one capture endpoint — e.g. "CABLE-C Input" and "CABLE-C Output" both live on
/// the adapter "VB-Audio Cable C". Ambiguous adapters (Voicemeeter exposes several
/// capture endpoints) are left unpaired unless the user pairs them manually.
pub fn cable_pairs(endpoints: &[EndpointInfo], settings: &DeviceSettings) -> Vec<CablePair> {
    let mut pairs: Vec<CablePair> = settings
        .manual_pairs
        .iter()
        .map(|p| CablePair {
            render_id: p.render_id.clone(),
            capture_id: p.capture_id.clone(),
        })
        .collect();
    let manual_ids: Vec<&str> = pairs
        .iter()
        .flat_map(|p| [p.render_id.as_str(), p.capture_id.as_str()])
        .collect();
    let virt = |e: &&EndpointInfo| {
        e.kind == DeviceKind::Virtual
            && !manual_ids.contains(&e.id.as_str())
            && !e.interface_name.is_empty()
    };
    let renders: Vec<&EndpointInfo> = endpoints
        .iter()
        .filter(|e| e.direction == Direction::Render)
        .filter(virt)
        .collect();
    let captures: Vec<&EndpointInfo> = endpoints
        .iter()
        .filter(|e| e.direction == Direction::Capture)
        .filter(virt)
        .collect();
    for r in &renders {
        // Several render endpoints may feed one capture end (VB-CABLE exposes both
        // "CABLE Input" and "CABLE In 16ch" into the single "CABLE Output").
        let caps: Vec<&&EndpointInfo> = captures
            .iter()
            .filter(|c| c.interface_name == r.interface_name)
            .collect();
        if caps.len() == 1 {
            pairs.push(CablePair {
                render_id: r.id.clone(),
                capture_id: caps[0].id.clone(),
            });
        }
    }
    pairs
}

/// Re-matches a stored endpoint reference whose ID disappeared (Windows can
/// re-create endpoints with new IDs after driver reinstalls) by exact name.
pub fn rematch_by_name<'a>(
    endpoints: &'a [EndpointInfo],
    name: &str,
    dir: Direction,
) -> Option<&'a EndpointInfo> {
    let mut it = endpoints
        .iter()
        .filter(|e| e.direction == dir && e.name == name && e.is_active());
    let first = it.next()?;
    // Only accept an unambiguous match.
    if it.next().is_some() {
        None
    } else {
        Some(first)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::EndpointState;

    fn ep(id: &str, name: &str, iface: &str, dir: Direction) -> EndpointInfo {
        let (kind, vendor) = classify(iface, name);
        EndpointInfo {
            id: id.into(),
            name: format!("{name} ({iface})"),
            description: name.into(),
            interface_name: iface.into(),
            direction: dir,
            state: EndpointState::Active,
            kind,
            vendor,
            is_default: false,
            is_default_communications: false,
            mix_format: None,
        }
    }

    #[test]
    fn classifies_known_virtual_devices() {
        assert_eq!(
            classify("VB-Audio Cable C", "CABLE-C Input").0,
            DeviceKind::Virtual
        );
        assert_eq!(
            classify("VB-Audio Voicemeeter VAIO", "Voicemeeter Input")
                .1
                .as_deref(),
            Some("VB-Audio")
        );
        assert_eq!(
            classify("Realtek(R) Audio", "Altavoces").0,
            DeviceKind::Physical
        );
    }

    #[test]
    fn pairs_vb_cables_a_to_d_and_skips_ambiguous_voicemeeter() {
        let mut eps = Vec::new();
        for l in ["A", "B", "C", "D"] {
            let iface = format!("VB-Audio Cable {l}");
            eps.push(ep(
                &format!("r{l}"),
                &format!("CABLE-{l} Input"),
                &iface,
                Direction::Render,
            ));
            eps.push(ep(
                &format!("c{l}"),
                &format!("CABLE-{l} Output"),
                &iface,
                Direction::Capture,
            ));
        }
        eps.push(ep(
            "vm-r1",
            "Voicemeeter Input",
            "VB-Audio Voicemeeter VAIO",
            Direction::Render,
        ));
        eps.push(ep(
            "vm-c1",
            "Voicemeeter Out B1",
            "VB-Audio Voicemeeter VAIO",
            Direction::Capture,
        ));
        eps.push(ep(
            "vm-c2",
            "Voicemeeter Out B2",
            "VB-Audio Voicemeeter VAIO",
            Direction::Capture,
        ));
        let pairs = cable_pairs(&eps, &DeviceSettings::default());
        assert_eq!(pairs.len(), 4);
        assert!(pairs.contains(&CablePair {
            render_id: "rC".into(),
            capture_id: "cC".into()
        }));
        assert!(!pairs.iter().any(|p| p.render_id == "vm-r1"));
    }

    #[test]
    fn manual_pairs_take_precedence() {
        let eps = vec![
            ep(
                "vm-r1",
                "Voicemeeter Input",
                "VB-Audio Voicemeeter VAIO",
                Direction::Render,
            ),
            ep(
                "vm-c1",
                "Voicemeeter Out B1",
                "VB-Audio Voicemeeter VAIO",
                Direction::Capture,
            ),
        ];
        let settings = DeviceSettings {
            manual_pairs: vec![audioflow_config::ManualPair {
                render_id: "vm-r1".into(),
                capture_id: "vm-c1".into(),
            }],
            ..DeviceSettings::default()
        };
        assert_eq!(cable_pairs(&eps, &settings).len(), 1);
    }
}
