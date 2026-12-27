//! Starting points for common uses of a PC's audio.
//!
//! A template only decides which channels exist and where they may go. It never
//! assigns devices, and it leaves out every route that could surprise somebody:
//! your microphone is not played back to you, and only your microphone is
//! offered to other applications.

use audioflow_dsp::{FilterKind, FilterSpec};
use audioflow_i18n::{lookup, tr};
use audioflow_routing::{Bus, BusRole, Graph, Input, InputRole, NodeId};

use crate::model::Profile;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Template {
    #[default]
    Voice,
    Games,
    Streaming,
    Content,
    Podcast,
    Meetings,
    Everyday,
    /// Every channel and destination.
    Full,
}

/// One channel: role, name, icon, colour and destinations.
type Channel = (
    InputRole,
    &'static str,
    &'static str,
    [u8; 3],
    &'static [BusRole],
);

use BusRole::{Monitor, Record, Stream, VirtualMic};

const MIC: (InputRole, &str, &str, [u8; 3]) =
    (InputRole::Microphone, "Micrófono", "🎤", [255, 120, 90]);

const fn mic(to: &'static [BusRole]) -> Channel {
    (MIC.0, MIC.1, MIC.2, MIC.3, to)
}
const fn games(to: &'static [BusRole]) -> Channel {
    (InputRole::Game, "Juegos", "🎮", [140, 220, 120], to)
}
const fn chat(name: &'static str, to: &'static [BusRole]) -> Channel {
    (InputRole::Chat, name, "💬", [150, 120, 255], to)
}
const fn music(to: &'static [BusRole]) -> Channel {
    (InputRole::Music, "Música", "🎵", [255, 190, 80], to)
}
const fn system(to: &'static [BusRole]) -> Channel {
    (InputRole::System, "Sistema", "🖥", [120, 160, 255], to)
}
const fn browser(to: &'static [BusRole]) -> Channel {
    (InputRole::Browser, "Navegador", "🌐", [90, 200, 220], to)
}
const fn sounds(to: &'static [BusRole]) -> Channel {
    (
        InputRole::Soundboard,
        "Soundboard",
        "🔊",
        [255, 220, 100],
        to,
    )
}

impl Template {
    pub const ALL: [Template; 8] = [
        Template::Voice,
        Template::Games,
        Template::Streaming,
        Template::Content,
        Template::Podcast,
        Template::Meetings,
        Template::Everyday,
        Template::Full,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Template::Voice => tr!("Discord y chat de voz"),
            Template::Games => tr!("Juegos"),
            Template::Streaming => "Streaming",
            Template::Content => tr!("Creación de contenido"),
            Template::Podcast => tr!("Pódcast"),
            Template::Meetings => tr!("Reuniones"),
            Template::Everyday => tr!("Audio diario de Windows"),
            Template::Full => tr!("Todo"),
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Template::Voice => "💬",
            Template::Games => "🎮",
            Template::Streaming => "📢",
            Template::Content => "🎬",
            Template::Podcast => "🎤",
            Template::Meetings => "👥",
            Template::Everyday => "🖥",
            Template::Full => "☰",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Template::Voice => {
                tr!("Tu micrófono, tu música y tus sonidos mientras hablas con otras personas.")
            }
            Template::Games => tr!("Juego, chat de voz y música con volúmenes separados."),
            Template::Streaming => tr!("Una mezcla para tus auriculares y otra para el directo."),
            Template::Content => tr!("Graba tu voz, el sistema y la música en pistas separadas."),
            Template::Podcast => tr!("Tu voz y la de quien invites, cada una en su pista."),
            Template::Meetings => {
                tr!("Micrófono sin ruido de fondo y la reunión aparte del resto.")
            }
            Template::Everyday => {
                tr!("Volúmenes por separado para música, navegador y sistema. Sin micrófono.")
            }
            Template::Full => tr!("Todos los canales y destinos, para montarlo a tu gusto."),
        }
    }

    fn channels(self) -> Vec<Channel> {
        match self {
            Template::Voice => vec![
                mic(&[VirtualMic]),
                chat(tr!("Chat de voz"), &[Monitor]),
                music(&[Monitor]),
                sounds(&[Monitor]),
            ],
            Template::Games => vec![
                mic(&[VirtualMic]),
                games(&[Monitor]),
                chat(tr!("Chat de voz"), &[Monitor]),
                music(&[Monitor]),
                sounds(&[Monitor]),
            ],
            Template::Streaming => vec![
                mic(&[VirtualMic, Stream]),
                games(&[Monitor, Stream]),
                chat(tr!("Chat de voz"), &[Monitor]),
                music(&[Monitor]),
                browser(&[Monitor]),
                sounds(&[Monitor, Stream]),
            ],
            Template::Content => vec![
                mic(&[Record]),
                system(&[Monitor, Record]),
                browser(&[Monitor]),
                music(&[Monitor, Record]),
                sounds(&[Monitor, Record]),
            ],
            Template::Podcast => vec![
                mic(&[VirtualMic, Record]),
                chat(tr!("Persona invitada"), &[Monitor, Record]),
                sounds(&[Monitor, Record]),
            ],
            Template::Meetings => vec![
                mic(&[VirtualMic]),
                chat(tr!("Reunión"), &[Monitor]),
                system(&[Monitor]),
            ],
            Template::Everyday => vec![system(&[Monitor]), music(&[Monitor]), browser(&[Monitor])],
            Template::Full => Vec::new(),
        }
    }

    /// The profile, with its names in the current language.
    pub fn profile(self) -> Profile {
        let mut graph = Graph::default();
        if self == Template::Full {
            graph = Graph::default_layout();
            for i in &mut graph.inputs {
                i.name = i.role.label().into();
            }
            for b in &mut graph.buses {
                b.name = match b.short.as_str() {
                    "A" => tr!("Auriculares"),
                    "S" => tr!("Altavoces"),
                    _ => b.role.label(),
                }
                .into();
            }
            // Only the microphone is offered to other applications.
            let to: Vec<NodeId> = of(&graph, VirtualMic).collect();
            for i in graph.inputs.clone() {
                if i.role != InputRole::Microphone {
                    for b in &to {
                        graph.disconnect(i.id, *b);
                    }
                }
            }
        }
        let channels = self.channels();
        let buses: [(BusRole, &'static str, &str, [u8; 3]); 4] = [
            (Monitor, tr!("Auriculares"), "A", [90, 170, 255]),
            (VirtualMic, tr!("Micrófono virtual"), "M", [255, 110, 110]),
            (Stream, "Streaming", "T", [200, 120, 255]),
            (Record, tr!("Grabación"), "R", [255, 170, 90]),
        ];
        let mut ids = Vec::new();
        for (role, title, short, color) in buses {
            let used = channels.iter().any(|c| c.4.contains(&role));
            // Recording is always at hand; nothing goes there unless chosen.
            if !channels.is_empty() && (used || role == Record) {
                let bus = Bus {
                    name: title.into(),
                    short: short.into(),
                    role,
                    color,
                    ..Bus::default()
                };
                if let Ok(id) = graph.add_bus(bus) {
                    ids.push((role, id));
                }
            }
        }
        for (role, title, icon, color, to) in channels {
            let input = Input {
                name: lookup(title).into(),
                role,
                icon: icon.into(),
                color,
                filters: if self == Template::Meetings && role == InputRole::Microphone {
                    vec![
                        FilterSpec::new(FilterKind::HighPass {
                            freq: 90.0,
                            q: 0.707,
                        }),
                        FilterSpec::new(FilterKind::NoiseSuppression { amount: 0.8 }),
                    ]
                } else {
                    Vec::new()
                },
                ..Input::default()
            };
            let Ok(id) = graph.add_input(input) else {
                continue;
            };
            for (r, bus) in &ids {
                if to.contains(r) {
                    let _ = graph.connect(id, *bus);
                }
            }
        }
        Profile {
            name: self.label().into(),
            graph,
        }
    }
}

fn of(g: &Graph, role: BusRole) -> impl Iterator<Item = NodeId> + '_ {
    g.buses.iter().filter(move |b| b.role == role).map(|b| b.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use audioflow_routing::InputSource;

    #[test]
    fn templates_are_valid_and_hold_no_surprises() {
        for t in Template::ALL {
            let p = t.profile();
            let g = &p.graph;
            assert!(g.bus_order().is_ok(), "{t:?}");
            assert!(!g.inputs.is_empty() && !g.buses.is_empty(), "{t:?}");
            assert!(g.buses.iter().any(|b| b.role == Record), "{t:?}");
            for i in &g.inputs {
                assert_eq!(i.source, InputSource::None, "{t:?} assigns a device");
                for b in g.buses.iter().filter(|b| g.is_routed(i.id, b.id)) {
                    let mic = i.role == InputRole::Microphone;
                    assert!(!(mic && b.role == Monitor), "{t:?} plays the mic back");
                    assert!(mic || b.role != VirtualMic, "{t:?} sends {}", i.name);
                }
            }
            assert!(g.buses.iter().all(|b| b.output.endpoint.is_none()));
        }
    }
}
