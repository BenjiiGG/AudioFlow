//! Semantic validation of a graph against the devices present on the system:
//! feedback loops through virtual cables, mix-minus violations, etc.

use crate::graph::{BusRole, Graph, InputRole, InputSource, NodeId};
use audioflow_i18n::trf;

/// A pair of endpoints that are the two ends of the same virtual cable:
/// audio played on `render_id` comes out of `capture_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CablePair {
    pub render_id: String,
    pub capture_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq)]
pub enum IssueKind {
    /// The bus graph contains a cycle (should be impossible through the API).
    InternalCycle(Vec<NodeId>),
    /// `bus` plays to an endpoint whose audio comes back into `input`, which in
    /// turn reaches `bus` again: an audible feedback loop.
    FeedbackLoop {
        bus: NodeId,
        input: NodeId,
        endpoint: String,
    },
    /// A voice-chat input reaches a virtual-mic bus: the people in the call
    /// would hear themselves (mix-minus violation).
    MixMinus { input: NodeId, bus: NodeId },
    /// Two inputs capture the same endpoint (duplicated audio).
    DuplicateCapture {
        first: NodeId,
        second: NodeId,
        endpoint: String,
    },
    /// Two inputs capture the same application (duplicated audio).
    DuplicateApplication {
        first: NodeId,
        second: NodeId,
        app: String,
    },
    /// Several buses write to the same endpoint (they will be mixed by Windows,
    /// usually unintended).
    SharedOutput {
        first: NodeId,
        second: NodeId,
        endpoint: String,
    },
    /// A send references a node that no longer exists.
    DanglingSend { from: NodeId, to: NodeId },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Issue {
    pub severity: Severity,
    pub kind: IssueKind,
}

impl Issue {
    pub fn describe(&self, g: &Graph) -> String {
        match &self.kind {
            IssueKind::InternalCycle(ids) => trf!(
                "Ciclo interno entre buses: {}",
                ids.iter().map(|i| g.node_name(*i)).collect::<Vec<_>>().join(", ")
            ),
            IssueKind::FeedbackLoop { bus, input, endpoint } => trf!(
                "Bucle de realimentación: el bus «{}» sale por «{}» y esa señal vuelve a entrar por «{}», que llega de nuevo al bus.",
                g.node_name(*bus),
                endpoint,
                g.node_name(*input)
            ),
            IssueKind::MixMinus { input, bus } => trf!(
                "Mix-minus: «{}» (chat de voz) llega al micrófono virtual «{}»; los participantes se oirían a sí mismos.",
                g.node_name(*input),
                g.node_name(*bus)
            ),
            IssueKind::DuplicateCapture { first, second, endpoint } => trf!(
                "«{}» y «{}» capturan el mismo dispositivo «{}» (audio duplicado).",
                g.node_name(*first),
                g.node_name(*second),
                endpoint
            ),
            IssueKind::DuplicateApplication { first, second, app } => trf!(
                "«{}» y «{}» capturan la misma aplicación «{}» (audio duplicado).",
                g.node_name(*first),
                g.node_name(*second),
                app
            ),
            IssueKind::SharedOutput { first, second, endpoint } => trf!(
                "Los buses «{}» y «{}» envían al mismo dispositivo «{}».",
                g.node_name(*first),
                g.node_name(*second),
                endpoint
            ),
            IssueKind::DanglingSend { from, to } => trf!("Envío huérfano {from} → {to}"),
        }
    }
}

/// Endpoint (render id) a bus currently targets, if any.
fn bus_endpoint(g: &Graph, bus: NodeId) -> Option<&str> {
    let b = g.bus(bus)?;
    if !b.output.enabled {
        return None;
    }
    b.output.endpoint.as_ref().map(|e| e.id.as_str())
}

/// Returns true if audio written to render endpoint `render_id` re-enters through
/// `source`: either loopback of that same endpoint, or the capture end of a cable.
fn source_receives_from(source: &InputSource, render_id: &str, pairs: &[CablePair]) -> bool {
    match source {
        InputSource::Loopback { endpoint } => endpoint.id == render_id,
        InputSource::Capture { endpoint } => pairs
            .iter()
            .any(|p| p.render_id == render_id && p.capture_id == endpoint.id),
        _ => false,
    }
}

pub fn validate(g: &Graph, pairs: &[CablePair]) -> Vec<Issue> {
    let mut issues = Vec::new();

    if let Err(crate::GraphError::Cycle(ids)) = g.bus_order() {
        issues.push(Issue {
            severity: Severity::Error,
            kind: IssueKind::InternalCycle(ids),
        });
    }

    for s in &g.sends {
        if !g.contains(s.from) || g.bus(s.to).is_none() {
            issues.push(Issue {
                severity: Severity::Warning,
                kind: IssueKind::DanglingSend {
                    from: s.from,
                    to: s.to,
                },
            });
        }
    }

    for input in &g.inputs {
        let reach = g.reachable_buses(input.id);
        for bus in &reach {
            if let Some(render_id) = bus_endpoint(g, *bus) {
                if source_receives_from(&input.source, render_id, pairs) {
                    issues.push(Issue {
                        severity: Severity::Error,
                        kind: IssueKind::FeedbackLoop {
                            bus: *bus,
                            input: input.id,
                            endpoint: g
                                .bus(*bus)
                                .and_then(|b| b.output.endpoint.as_ref())
                                .map(|e| e.name.clone())
                                .unwrap_or_default(),
                        },
                    });
                }
            }
            if input.role == InputRole::Chat
                && g.bus(*bus).is_some_and(|b| b.role == BusRole::VirtualMic)
            {
                issues.push(Issue {
                    severity: Severity::Warning,
                    kind: IssueKind::MixMinus {
                        input: input.id,
                        bus: *bus,
                    },
                });
            }
        }
    }

    for (i, a) in g.inputs.iter().enumerate() {
        let Some(ea) = a.source.endpoint() else {
            continue;
        };
        for b in &g.inputs[i + 1..] {
            if b.source == a.source {
                issues.push(Issue {
                    severity: Severity::Warning,
                    kind: IssueKind::DuplicateCapture {
                        first: a.id,
                        second: b.id,
                        endpoint: ea.name.clone(),
                    },
                });
            }
        }
    }

    for (i, a) in g.inputs.iter().enumerate() {
        let Some(app) = a.source.application() else {
            continue;
        };
        for b in &g.inputs[i + 1..] {
            if b.source
                .application()
                .is_some_and(|other| other.eq_ignore_ascii_case(app))
            {
                issues.push(Issue {
                    severity: Severity::Warning,
                    kind: IssueKind::DuplicateApplication {
                        first: a.id,
                        second: b.id,
                        app: app.to_string(),
                    },
                });
            }
        }
    }

    for (i, a) in g.buses.iter().enumerate() {
        let Some(ea) = bus_endpoint(g, a.id) else {
            continue;
        };
        for b in &g.buses[i + 1..] {
            if bus_endpoint(g, b.id) == Some(ea) {
                issues.push(Issue {
                    severity: Severity::Warning,
                    kind: IssueKind::SharedOutput {
                        first: a.id,
                        second: b.id,
                        endpoint: a
                            .output
                            .endpoint
                            .as_ref()
                            .map(|e| e.name.clone())
                            .unwrap_or_default(),
                    },
                });
            }
        }
    }

    issues.sort_by_key(|i| std::cmp::Reverse(i.severity));
    issues
}

/// Would enabling `from → to` create an audible feedback loop through a cable?
/// Used by the UI to refuse such routes before they are made.
pub fn creates_feedback(g: &Graph, from: NodeId, to: NodeId, pairs: &[CablePair]) -> bool {
    let mut probe = g.clone();
    if probe.connect(from, to).is_err() {
        return false;
    }
    validate(&probe, pairs)
        .iter()
        .any(|i| matches!(i.kind, IssueKind::FeedbackLoop { .. }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::*;

    fn ep(id: &str) -> EndpointRef {
        EndpointRef {
            id: id.into(),
            name: id.into(),
        }
    }

    #[test]
    fn detects_loop_through_virtual_cable_pair() {
        let mut g = Graph::default();
        let input = g
            .add_input(Input {
                source: InputSource::Capture {
                    endpoint: ep("cableC-out"),
                },
                ..Input::default()
            })
            .expect("in");
        let bus = g
            .add_bus(Bus {
                output: Output {
                    endpoint: Some(ep("cableC-in")),
                    ..Output::default()
                },
                ..Bus::default()
            })
            .expect("bus");
        let pairs = [CablePair {
            render_id: "cableC-in".into(),
            capture_id: "cableC-out".into(),
        }];
        assert!(creates_feedback(&g, input, bus, &pairs));
        g.connect(input, bus).expect("connect");
        let issues = validate(&g, &pairs);
        assert!(matches!(issues[0].kind, IssueKind::FeedbackLoop { .. }));
        assert_eq!(issues[0].severity, Severity::Error);
    }

    #[test]
    fn detects_loop_through_submix_and_loopback() {
        let mut g = Graph::default();
        let input = g
            .add_input(Input {
                source: InputSource::Loopback {
                    endpoint: ep("spk"),
                },
                ..Input::default()
            })
            .expect("in");
        let sub = g.add_bus(Bus::default()).expect("sub");
        let out = g
            .add_bus(Bus {
                output: Output {
                    endpoint: Some(ep("spk")),
                    ..Output::default()
                },
                ..Bus::default()
            })
            .expect("out");
        g.connect(input, sub).expect("c1");
        g.connect(sub, out).expect("c2");
        assert!(validate(&g, &[])
            .iter()
            .any(|i| matches!(i.kind, IssueKind::FeedbackLoop { .. })));
    }

    #[test]
    fn chat_to_virtual_mic_is_mix_minus_warning() {
        let mut g = Graph::default_layout();
        let chat = g
            .inputs
            .iter()
            .find(|i| i.role == InputRole::Chat)
            .expect("chat")
            .id;
        let vmic = g
            .buses
            .iter()
            .find(|b| b.role == BusRole::VirtualMic)
            .expect("vmic")
            .id;
        assert!(validate(&g, &[]).is_empty(), "default layout must be clean");
        g.connect(chat, vmic).expect("connect");
        assert!(validate(&g, &[])
            .iter()
            .any(|i| matches!(i.kind, IssueKind::MixMinus { .. })));
    }

    #[test]
    fn same_app_on_two_inputs_is_duplicate_warning() {
        let app = |exe: &str| InputSource::Application {
            process_name: exe.into(),
            label: "Discord".into(),
        };
        let mut g = Graph::default();
        g.add_input(Input {
            source: app("Discord.exe"),
            ..Input::default()
        })
        .expect("a");
        g.add_input(Input {
            source: app("discord.EXE"),
            ..Input::default()
        })
        .expect("b");
        g.add_input(Input {
            source: app("Spotify.exe"),
            ..Input::default()
        })
        .expect("c");
        let dups: Vec<_> = validate(&g, &[])
            .into_iter()
            .filter(|i| matches!(i.kind, IssueKind::DuplicateApplication { .. }))
            .collect();
        assert_eq!(dups.len(), 1);
    }
}
