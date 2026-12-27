use audioflow_dsp::dynamics::LimiterParams;
use audioflow_dsp::FilterSpec;
use audioflow_i18n::{tr, trf};
use serde::{Deserialize, Serialize};

/// Identifier shared by inputs and buses. Stable across saves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct NodeId(pub u32);

impl std::fmt::Display for NodeId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{}", self.0)
    }
}

/// Reference to a Windows audio endpoint by its persistent endpoint ID string
/// (`{0.0.1.00000000}.{guid}`), plus the last known friendly name, used only for
/// display and for re-matching if Windows re-creates the endpoint with a new ID.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EndpointRef {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub enum InputSource {
    /// Not assigned yet; produces silence.
    #[default]
    None,
    /// A capture endpoint: physical microphone, line in, or the capture side of a
    /// virtual cable (e.g. "CABLE-C Output").
    Capture { endpoint: EndpointRef },
    /// Loopback of a render endpoint: whatever Windows plays on it.
    Loopback { endpoint: EndpointRef },
    /// Internally generated sine, for testing routes and outputs.
    TestTone { freq_hz: f32, level_db: f32 },
    /// Audio of one application (and its child processes), captured with WASAPI
    /// process loopback (Windows 10 2004+). The process is looked up by
    /// executable name every time the stream (re)opens, so the channel survives
    /// app restarts. The app keeps playing on its own output too.
    Application {
        /// Executable file name, e.g. "Discord.exe" (matched case-insensitively).
        process_name: String,
        /// Friendly name for display, e.g. "Discord".
        label: String,
    },
}

impl InputSource {
    pub fn endpoint(&self) -> Option<&EndpointRef> {
        match self {
            InputSource::Capture { endpoint } | InputSource::Loopback { endpoint } => {
                Some(endpoint)
            }
            _ => None,
        }
    }

    /// Executable name for [`InputSource::Application`].
    pub fn application(&self) -> Option<&str> {
        match self {
            InputSource::Application { process_name, .. } => Some(process_name),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum InputRole {
    Microphone,
    System,
    Game,
    Chat,
    Music,
    Browser,
    Media,
    Soundboard,
    #[default]
    Other,
}

impl InputRole {
    pub const ALL: [InputRole; 9] = [
        InputRole::Microphone,
        InputRole::System,
        InputRole::Game,
        InputRole::Chat,
        InputRole::Music,
        InputRole::Browser,
        InputRole::Media,
        InputRole::Soundboard,
        InputRole::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            InputRole::Microphone => tr!("Micrófono"),
            InputRole::System => tr!("Sistema"),
            InputRole::Game => tr!("Juegos"),
            InputRole::Chat => tr!("Chat de voz"),
            InputRole::Music => tr!("Música"),
            InputRole::Browser => tr!("Navegador"),
            InputRole::Media => tr!("Multimedia"),
            InputRole::Soundboard => "Soundboard",
            InputRole::Other => tr!("Otro"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Input {
    pub id: NodeId,
    pub name: String,
    pub icon: String,
    pub color: [u8; 3],
    pub role: InputRole,
    pub source: InputSource,
    pub fader_db: f32,
    pub mute: bool,
    pub solo: bool,
    /// Balance, -1 (left) .. 1 (right).
    pub pan: f32,
    pub mono: bool,
    pub invert_polarity: bool,
    pub locked: bool,
    pub hidden: bool,
    pub group: Option<String>,
    pub filters: Vec<FilterSpec>,
}

impl Default for Input {
    fn default() -> Self {
        Self {
            id: NodeId(0),
            name: String::new(),
            icon: "🎵".into(),
            color: [90, 140, 255],
            role: InputRole::Other,
            source: InputSource::None,
            fader_db: 0.0,
            mute: false,
            solo: false,
            pan: 0.0,
            mono: false,
            invert_polarity: false,
            locked: false,
            hidden: false,
            group: None,
            filters: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum BusRole {
    /// What the user hears (headphones / speakers). Solo applies here.
    #[default]
    Monitor,
    /// Feeds a virtual cable used as microphone by other apps (Discord, Zoom…).
    VirtualMic,
    Stream,
    Record,
    Aux,
}

impl BusRole {
    pub const ALL: [BusRole; 5] = [
        BusRole::Monitor,
        BusRole::VirtualMic,
        BusRole::Stream,
        BusRole::Record,
        BusRole::Aux,
    ];

    pub fn label(self) -> &'static str {
        match self {
            BusRole::Monitor => tr!("Monitorización"),
            BusRole::VirtualMic => tr!("Micrófono virtual"),
            BusRole::Stream => "Streaming",
            BusRole::Record => tr!("Grabación"),
            BusRole::Aux => tr!("Auxiliar"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Output {
    pub endpoint: Option<EndpointRef>,
    /// Used only when the primary endpoint is missing. Never chosen automatically:
    /// the user must configure it explicitly (privacy: no surprise speakers).
    pub fallback: Option<EndpointRef>,
    pub enabled: bool,
}

impl Default for Output {
    fn default() -> Self {
        Self {
            endpoint: None,
            fallback: None,
            enabled: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bus {
    pub id: NodeId,
    pub name: String,
    /// One or two letters shown on the quick-send buttons (A, S, M, T, R…).
    pub short: String,
    pub color: [u8; 3],
    pub role: BusRole,
    pub fader_db: f32,
    pub mute: bool,
    pub filters: Vec<FilterSpec>,
    /// Safety limiter applied last, after the fader. `None` disables it.
    pub safety_limiter: Option<LimiterParams>,
    pub output: Output,
    pub hidden: bool,
    pub locked: bool,
}

impl Default for Bus {
    fn default() -> Self {
        Self {
            id: NodeId(0),
            name: String::new(),
            short: String::new(),
            color: [120, 200, 140],
            role: BusRole::Monitor,
            fader_db: 0.0,
            mute: false,
            filters: Vec::new(),
            safety_limiter: Some(LimiterParams::default()),
            output: Output::default(),
            hidden: false,
            locked: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Send {
    pub from: NodeId,
    pub to: NodeId,
    pub enabled: bool,
    pub gain_db: f32,
    pub pan: f32,
    /// Take the signal before the source fader/mute (true) or after (false).
    pub pre_fader: bool,
    pub mono: bool,
    pub delay_ms: f32,
}

impl Default for Send {
    fn default() -> Self {
        Self {
            from: NodeId(0),
            to: NodeId(0),
            enabled: true,
            gain_db: 0.0,
            pan: 0.0,
            pre_fader: false,
            mono: false,
            delay_ms: 0.0,
        }
    }
}

/// Safety limits. The architecture has no fixed counts; these exist only to stop a
/// runaway configuration from exhausting memory or CPU.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Limits {
    pub max_inputs: usize,
    pub max_buses: usize,
    pub max_sends: usize,
    pub max_delay_ms: f32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_inputs: 128,
            max_buses: 64,
            max_sends: 2048,
            max_delay_ms: 2000.0,
        }
    }
}

/// Sidechain ducking: while `trigger` (post-fader) is above `threshold_db`,
/// `target` is attenuated by `depth_db`. E.g. music ducks while you speak.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DuckRule {
    pub enabled: bool,
    pub trigger: NodeId,
    pub target: NodeId,
    pub threshold_db: f32,
    pub depth_db: f32,
    pub attack_ms: f32,
    pub hold_ms: f32,
    pub release_ms: f32,
}

impl Default for DuckRule {
    fn default() -> Self {
        Self {
            enabled: true,
            trigger: NodeId(0),
            target: NodeId(0),
            threshold_db: -40.0,
            depth_db: 12.0,
            attack_ms: 20.0,
            hold_ms: 300.0,
            release_ms: 600.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Graph {
    pub next_id: u32,
    pub inputs: Vec<Input>,
    pub buses: Vec<Bus>,
    pub sends: Vec<Send>,
    pub ducking: Vec<DuckRule>,
    pub limits: Limits,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphError {
    LimitReached(&'static str),
    UnknownNode(NodeId),
    TargetNotBus(NodeId),
    SelfLoop,
    Cycle(Vec<NodeId>),
    Locked(NodeId),
}

impl std::fmt::Display for GraphError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GraphError::LimitReached(what) => {
                f.write_str(&trf!("límite de seguridad alcanzado: {what}"))
            }
            GraphError::UnknownNode(id) => f.write_str(&trf!("nodo desconocido {id}")),
            GraphError::TargetNotBus(id) => f.write_str(&trf!("el destino {id} no es un bus")),
            GraphError::SelfLoop => f.write_str(tr!("un bus no puede enviarse a sí mismo")),
            GraphError::Cycle(path) => {
                f.write_str(tr!("la ruta crearía un ciclo: "))?;
                for (i, n) in path.iter().enumerate() {
                    if i > 0 {
                        write!(f, " → ")?;
                    }
                    write!(f, "{n}")?;
                }
                Ok(())
            }
            GraphError::Locked(id) => f.write_str(&trf!("el nodo {id} está bloqueado")),
        }
    }
}

impl std::error::Error for GraphError {}

impl Graph {
    fn alloc_id(&mut self) -> NodeId {
        // Skip ids already in use (e.g. hand-edited configs).
        loop {
            self.next_id = self.next_id.wrapping_add(1).max(1);
            let id = NodeId(self.next_id);
            if !self.contains(id) {
                return id;
            }
        }
    }

    pub fn contains(&self, id: NodeId) -> bool {
        self.input(id).is_some() || self.bus(id).is_some()
    }

    pub fn input(&self, id: NodeId) -> Option<&Input> {
        self.inputs.iter().find(|i| i.id == id)
    }

    pub fn input_mut(&mut self, id: NodeId) -> Option<&mut Input> {
        self.inputs.iter_mut().find(|i| i.id == id)
    }

    pub fn bus(&self, id: NodeId) -> Option<&Bus> {
        self.buses.iter().find(|b| b.id == id)
    }

    pub fn bus_mut(&mut self, id: NodeId) -> Option<&mut Bus> {
        self.buses.iter_mut().find(|b| b.id == id)
    }

    pub fn node_name(&self, id: NodeId) -> &str {
        self.input(id)
            .map(|i| i.name.as_str())
            .or_else(|| self.bus(id).map(|b| b.name.as_str()))
            .unwrap_or("?")
    }

    pub fn add_input(&mut self, mut input: Input) -> Result<NodeId, GraphError> {
        if self.inputs.len() >= self.limits.max_inputs {
            return Err(GraphError::LimitReached(tr!("entradas")));
        }
        input.id = self.alloc_id();
        let id = input.id;
        self.inputs.push(input);
        Ok(id)
    }

    pub fn add_bus(&mut self, mut bus: Bus) -> Result<NodeId, GraphError> {
        if self.buses.len() >= self.limits.max_buses {
            return Err(GraphError::LimitReached("buses"));
        }
        bus.id = self.alloc_id();
        let id = bus.id;
        self.buses.push(bus);
        Ok(id)
    }

    /// Duplicates an input including its sends. Returns the new id.
    pub fn duplicate_input(&mut self, id: NodeId) -> Result<NodeId, GraphError> {
        let mut copy = self.input(id).cloned().ok_or(GraphError::UnknownNode(id))?;
        copy.name = trf!("{} (copia)", copy.name);
        copy.solo = false;
        let new_id = self.add_input(copy)?;
        let sends: Vec<Send> = self
            .sends
            .iter()
            .filter(|s| s.from == id)
            .cloned()
            .collect();
        for mut s in sends {
            if self.sends.len() >= self.limits.max_sends {
                break;
            }
            s.from = new_id;
            self.sends.push(s);
        }
        Ok(new_id)
    }

    /// Removes a node and every send touching it.
    pub fn remove_node(&mut self, id: NodeId) -> Result<(), GraphError> {
        let locked = self
            .input(id)
            .map(|i| i.locked)
            .or_else(|| self.bus(id).map(|b| b.locked));
        match locked {
            None => return Err(GraphError::UnknownNode(id)),
            Some(true) => return Err(GraphError::Locked(id)),
            Some(false) => {}
        }
        self.inputs.retain(|i| i.id != id);
        self.buses.retain(|b| b.id != id);
        self.sends.retain(|s| s.from != id && s.to != id);
        self.ducking.retain(|d| d.trigger != id && d.target != id);
        Ok(())
    }

    /// Moves an input to a new position (drag & drop reordering).
    pub fn move_input(&mut self, from_index: usize, to_index: usize) {
        if from_index < self.inputs.len() && to_index < self.inputs.len() {
            let item = self.inputs.remove(from_index);
            self.inputs.insert(to_index, item);
        }
    }

    pub fn move_bus(&mut self, from_index: usize, to_index: usize) {
        if from_index < self.buses.len() && to_index < self.buses.len() {
            let item = self.buses.remove(from_index);
            self.buses.insert(to_index, item);
        }
    }

    pub fn send(&self, from: NodeId, to: NodeId) -> Option<&Send> {
        self.sends.iter().find(|s| s.from == from && s.to == to)
    }

    pub fn send_mut(&mut self, from: NodeId, to: NodeId) -> Option<&mut Send> {
        self.sends.iter_mut().find(|s| s.from == from && s.to == to)
    }

    /// Whether `from` currently feeds bus `to` with an enabled send.
    pub fn is_routed(&self, from: NodeId, to: NodeId) -> bool {
        self.send(from, to).is_some_and(|s| s.enabled)
    }

    /// Checks that a send `from → to` is structurally valid and would not create
    /// an internal cycle between buses.
    pub fn can_connect(&self, from: NodeId, to: NodeId) -> Result<(), GraphError> {
        if !self.contains(from) {
            return Err(GraphError::UnknownNode(from));
        }
        if self.bus(to).is_none() {
            return Err(if self.contains(to) {
                GraphError::TargetNotBus(to)
            } else {
                GraphError::UnknownNode(to)
            });
        }
        if from == to {
            return Err(GraphError::SelfLoop);
        }
        if self.bus(from).is_some() {
            // Adding from→to creates a cycle iff `from` is reachable from `to`.
            if let Some(path) = self.bus_path(to, from) {
                let mut cycle = vec![from];
                cycle.extend(path);
                return Err(GraphError::Cycle(cycle));
            }
        }
        Ok(())
    }

    /// Creates or enables the send `from → to`. Existing send settings are kept.
    pub fn connect(&mut self, from: NodeId, to: NodeId) -> Result<(), GraphError> {
        self.can_connect(from, to)?;
        if let Some(s) = self.send_mut(from, to) {
            s.enabled = true;
            return Ok(());
        }
        if self.sends.len() >= self.limits.max_sends {
            return Err(GraphError::LimitReached(tr!("envíos")));
        }
        self.sends.push(Send {
            from,
            to,
            ..Send::default()
        });
        Ok(())
    }

    /// Disables (keeps settings) the send `from → to`.
    pub fn disconnect(&mut self, from: NodeId, to: NodeId) {
        if let Some(s) = self.send_mut(from, to) {
            s.enabled = false;
        }
    }

    /// Path of buses from `start` to `goal` following enabled-or-not bus→bus sends
    /// (disabled sends still count: enabling them later must not create a cycle).
    fn bus_path(&self, start: NodeId, goal: NodeId) -> Option<Vec<NodeId>> {
        let mut stack = vec![(start, vec![start])];
        let mut seen = std::collections::HashSet::new();
        while let Some((node, path)) = stack.pop() {
            if node == goal {
                return Some(path);
            }
            if !seen.insert(node) {
                continue;
            }
            for s in self
                .sends
                .iter()
                .filter(|s| s.from == node && self.bus(s.to).is_some())
            {
                let mut p = path.clone();
                p.push(s.to);
                stack.push((s.to, p));
            }
        }
        None
    }

    /// Topological processing order of buses (sources before destinations).
    /// Fails with the offending cycle if the bus graph is not a DAG.
    pub fn bus_order(&self) -> Result<Vec<NodeId>, GraphError> {
        use std::collections::HashMap;
        let mut indeg: HashMap<NodeId, usize> = self.buses.iter().map(|b| (b.id, 0)).collect();
        for s in &self.sends {
            if self.bus(s.from).is_some() {
                if let Some(d) = indeg.get_mut(&s.to) {
                    *d += 1;
                }
            }
        }
        // Keep user ordering for ties so processing order is deterministic.
        let mut ready: Vec<NodeId> = self
            .buses
            .iter()
            .map(|b| b.id)
            .filter(|id| indeg[id] == 0)
            .collect();
        ready.reverse();
        let mut order = Vec::with_capacity(self.buses.len());
        while let Some(n) = ready.pop() {
            order.push(n);
            for s in self.sends.iter().filter(|s| s.from == n) {
                if let Some(d) = indeg.get_mut(&s.to) {
                    *d -= 1;
                    if *d == 0 {
                        ready.push(s.to);
                    }
                }
            }
        }
        if order.len() != self.buses.len() {
            let stuck: Vec<NodeId> = self
                .buses
                .iter()
                .map(|b| b.id)
                .filter(|id| !order.contains(id))
                .collect();
            return Err(GraphError::Cycle(stuck));
        }
        Ok(order)
    }

    /// Buses reachable from `node` through enabled sends.
    pub fn reachable_buses(&self, node: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![node];
        while let Some(n) = stack.pop() {
            for s in self.sends.iter().filter(|s| s.from == n && s.enabled) {
                if self.bus(s.to).is_some() && !out.contains(&s.to) {
                    out.push(s.to);
                    stack.push(s.to);
                }
            }
        }
        out
    }

    /// Default layout: the channels and destinations described in the product spec.
    /// No endpoint is pre-assigned (the setup wizard / user picks them) and the
    /// microphone is NOT routed to the monitor bus (no monitoring by default).
    pub fn default_layout() -> Self {
        let mut g = Graph::default();
        let mk_in = |name: &str, role: InputRole, icon: &str, color: [u8; 3]| Input {
            name: name.into(),
            role,
            icon: icon.into(),
            color,
            ..Input::default()
        };
        let inputs = [
            mk_in(
                tr!("Micrófono"),
                InputRole::Microphone,
                "🎤",
                [255, 120, 90],
            ),
            mk_in(tr!("Sistema"), InputRole::System, "🖥", [120, 160, 255]),
            mk_in(tr!("Juegos"), InputRole::Game, "🎮", [140, 220, 120]),
            mk_in(tr!("Chat de voz"), InputRole::Chat, "💬", [150, 120, 255]),
            mk_in(tr!("Música"), InputRole::Music, "🎵", [255, 190, 80]),
            mk_in(tr!("Navegador"), InputRole::Browser, "🌐", [90, 200, 220]),
            mk_in(tr!("Multimedia"), InputRole::Media, "🎬", [230, 120, 200]),
            mk_in("Soundboard", InputRole::Soundboard, "🔊", [255, 220, 100]),
        ];
        let mut ids = Vec::new();
        for i in inputs {
            if let Ok(id) = g.add_input(i) {
                ids.push(id);
            }
        }
        let mk_bus = |name: &str, short: &str, role: BusRole, color: [u8; 3]| Bus {
            name: name.into(),
            short: short.into(),
            role,
            color,
            ..Bus::default()
        };
        let buses = [
            mk_bus(tr!("Auriculares"), "A", BusRole::Monitor, [90, 170, 255]),
            mk_bus(tr!("Altavoces"), "S", BusRole::Monitor, [90, 220, 200]),
            mk_bus(
                tr!("Micrófono virtual"),
                "M",
                BusRole::VirtualMic,
                [255, 110, 110],
            ),
            mk_bus("Streaming", "T", BusRole::Stream, [200, 120, 255]),
            mk_bus(tr!("Grabación"), "R", BusRole::Record, [255, 170, 90]),
        ];
        let mut bus_ids = Vec::new();
        for b in buses {
            if let Ok(id) = g.add_bus(b) {
                bus_ids.push(id);
            }
        }
        if ids.len() == 8 && bus_ids.len() == 5 {
            let (a, m, t) = (bus_ids[0], bus_ids[2], bus_ids[3]);
            let routes: [(usize, &[NodeId]); 8] = [
                (0, &[m, t]),    // mic → virtual mic, stream
                (1, &[a, t]),    // system
                (2, &[a, t]),    // games
                (3, &[a, t]),    // chat (never to virtual mic: mix-minus)
                (4, &[a, t]),    // music
                (5, &[a, t]),    // browser
                (6, &[a, t]),    // media
                (7, &[a, m, t]), // soundboard
            ];
            for (idx, dests) in routes {
                for d in dests {
                    let _ = g.connect(ids[idx], *d);
                }
            }
        }
        g
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_layout_is_valid_dag_with_expected_counts() {
        let g = Graph::default_layout();
        assert_eq!(g.inputs.len(), 8);
        assert_eq!(g.buses.len(), 5);
        assert_eq!(g.bus_order().map(|o| o.len()), Ok(5));
        let mic = g.inputs[0].id;
        let monitor = g.buses[0].id;
        assert!(
            !g.is_routed(mic, monitor),
            "mic must not be monitored by default"
        );
    }

    #[test]
    fn bus_cycles_are_rejected() {
        let mut g = Graph::default();
        let a = g.add_bus(Bus::default()).expect("bus");
        let b = g.add_bus(Bus::default()).expect("bus");
        let c = g.add_bus(Bus::default()).expect("bus");
        g.connect(a, b).expect("a->b");
        g.connect(b, c).expect("b->c");
        assert!(matches!(g.connect(c, a), Err(GraphError::Cycle(_))));
        assert_eq!(g.connect(a, a), Err(GraphError::SelfLoop));
        assert_eq!(g.bus_order().expect("dag"), vec![a, b, c]);
    }

    #[test]
    fn disabled_send_still_blocks_cycle() {
        let mut g = Graph::default();
        let a = g.add_bus(Bus::default()).expect("bus");
        let b = g.add_bus(Bus::default()).expect("bus");
        g.connect(a, b).expect("a->b");
        g.disconnect(a, b);
        assert!(g.connect(b, a).is_err());
    }

    #[test]
    fn remove_node_drops_its_sends_and_respects_lock() {
        let mut g = Graph::default_layout();
        let mic = g.inputs[0].id;
        g.input_mut(mic).expect("mic").locked = true;
        assert_eq!(g.remove_node(mic), Err(GraphError::Locked(mic)));
        g.input_mut(mic).expect("mic").locked = false;
        g.remove_node(mic).expect("remove");
        assert!(g.sends.iter().all(|s| s.from != mic));
    }

    #[test]
    fn duplicate_copies_sends() {
        let mut g = Graph::default_layout();
        let sb = g.inputs[7].id;
        let n = g.duplicate_input(sb).expect("dup");
        assert_eq!(g.reachable_buses(n).len(), g.reachable_buses(sb).len());
    }

    #[test]
    fn limits_are_enforced() {
        let mut g = Graph {
            limits: Limits {
                max_inputs: 1,
                ..Limits::default()
            },
            ..Graph::default()
        };
        g.add_input(Input::default()).expect("first");
        assert_eq!(
            g.add_input(Input::default()),
            Err(GraphError::LimitReached("entradas"))
        );
    }

    #[test]
    fn graph_roundtrips_through_json() {
        let g = Graph::default_layout();
        let s = serde_json::to_string(&g).expect("ser");
        let back: Graph = serde_json::from_str(&s).expect("de");
        assert_eq!(g, back);
    }
}
