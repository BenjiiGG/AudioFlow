//! Real-time graph runtime. Built on the control thread from a [`Graph`]
//! (allocations happen there), then moved into the engine thread which only
//! calls [`GraphRt::process`] and in-place parameter setters.

use std::collections::HashMap;
use std::sync::Arc;

use audioflow_dsp::dynamics::Limiter;
use audioflow_dsp::meter::RmsState;
use audioflow_dsp::{
    balance_gains, db_to_gain, sanitize, FilterChain, FilterSpec, MeterSlot, SmoothedGain,
};
use audioflow_routing::{BusRole, Graph, InputSource, NodeId};

use crate::adapter::{CaptureIo, RenderIo};

pub const MAX_SLOTS: usize = 64;
const RAMP_MS: f32 = 8.0;

/// Parameter changes that can be applied without rebuilding the graph.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ParamChange {
    InputFader(NodeId, f32),
    InputMute(NodeId, bool),
    InputSolo(NodeId, bool),
    InputPan(NodeId, f32),
    InputMono(NodeId, bool),
    InputInvert(NodeId, bool),
    BusFader(NodeId, f32),
    BusMute(NodeId, bool),
    SendGain {
        from: NodeId,
        to: NodeId,
        db: f32,
    },
    SendEnabled {
        from: NodeId,
        to: NodeId,
        enabled: bool,
    },
    SendPan {
        from: NodeId,
        to: NodeId,
        pan: f32,
    },
    Filter {
        node: NodeId,
        index: usize,
        spec: FilterSpec,
    },
}

#[derive(Debug, Clone, Copy)]
enum Source {
    None,
    Capture(usize),
    Tone { phase: f32, inc: f32, amp: f32 },
}

struct InputRt {
    id: NodeId,
    source: Source,
    chain: FilterChain,
    fader_db: f32,
    mute: bool,
    solo: bool,
    pan: f32,
    mono: bool,
    invert: bool,
    gain: SmoothedGain,
    solo_gain: SmoothedGain,
    /// Solo gain at the start / end of the current block (monitor buses only).
    solo_span: (f32, f32),
    pre: Vec<f32>,
    post: Vec<f32>,
    meter: Arc<MeterSlot>,
    rms: RmsState,
    /// Post-fader recording tap (inputs routed to a recording bus).
    tap: Option<Arc<crate::tap::TapSlot>>,
}

impl InputRt {
    fn target_gain(&self) -> f32 {
        if self.mute {
            0.0
        } else {
            db_to_gain(self.fader_db)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum From {
    Input(usize),
    Bus(usize),
}

struct SendRt {
    from_id: NodeId,
    to_id: NodeId,
    from: From,
    pre_fader: bool,
    mono: bool,
    pan: f32,
    gain_db: f32,
    enabled: bool,
    gain: SmoothedGain,
    delay: audioflow_dsp::delay::DelayLine,
}

impl SendRt {
    fn target(&self) -> f32 {
        if self.enabled {
            db_to_gain(self.gain_db)
        } else {
            0.0
        }
    }
}

struct BusRt {
    id: NodeId,
    monitor: bool,
    /// Muted by the emergency "stop virtual transmissions" switch.
    virtual_out: bool,
    chain: FilterChain,
    fader_db: f32,
    mute: bool,
    gain: SmoothedGain,
    limiter: Option<Limiter>,
    render_slot: Option<usize>,
    /// Indices into `sends` that target this bus.
    sends: Vec<usize>,
    pre: Vec<f32>,
    post: Vec<f32>,
    meter: Arc<MeterSlot>,
    rms: RmsState,
}

impl BusRt {
    fn target_gain(&self, emergency: bool) -> f32 {
        if self.mute || (emergency && self.virtual_out) {
            0.0
        } else {
            db_to_gain(self.fader_db)
        }
    }
}

/// Everything the graph needs to know about I/O placement, resolved on the
/// control thread.
pub struct BuildContext<'a> {
    pub sample_rate: u32,
    pub block: usize,
    pub capture_slot: &'a dyn Fn(NodeId) -> Option<usize>,
    pub render_slot: &'a dyn Fn(NodeId) -> Option<usize>,
    pub is_virtual_output: &'a dyn Fn(NodeId) -> bool,
    pub meters: &'a mut HashMap<NodeId, Arc<MeterSlot>>,
    /// Recording taps, kept across rebuilds like the meters. Inputs that reach
    /// a bus with role `Record` get one; the others are removed.
    pub taps: &'a mut HashMap<NodeId, Arc<crate::tap::TapSlot>>,
    /// Inputs that get a tap even if they do not reach a recording bus.
    pub extra_taps: &'a std::collections::BTreeSet<NodeId>,
}

/// Runtime state of a ducking rule (block-rate envelope).
struct DuckRt {
    trigger: usize,
    target: usize,
    ids: (NodeId, NodeId),
    threshold: f32,
    floor: f32,
    att: f32,
    rel: f32,
    hold_blocks: u32,
    hold_left: u32,
    gain: f32,
}

pub struct GraphRt {
    block: usize,
    inputs: Vec<InputRt>,
    buses: Vec<BusRt>,
    sends: Vec<SendRt>,
    ducks: Vec<DuckRt>,
    scratch: Vec<f32>,
    any_solo: bool,
    /// Frames processed since the engine started (kept across graph swaps).
    clock: u64,
}

impl GraphRt {
    pub fn empty(block: usize) -> Self {
        Self {
            block,
            inputs: Vec::new(),
            buses: Vec::new(),
            sends: Vec::new(),
            ducks: Vec::new(),
            scratch: vec![0.0; block * 2],
            any_solo: false,
            clock: 0,
        }
    }

    /// Builds the runtime graph. Buses are stored in topological order.
    pub fn build(g: &Graph, ctx: BuildContext<'_>) -> Result<Self, audioflow_routing::GraphError> {
        let order = g.bus_order()?;
        let n = ctx.block * 2;
        let sr = ctx.sample_rate;
        let mut meter_for = |id: NodeId| {
            ctx.meters
                .entry(id)
                .or_insert_with(|| Arc::new(MeterSlot::new()))
                .clone()
        };

        // Inputs that reach a recording bus, or that the recorder asked for
        // (rule triggers, replay buffer), get a recording tap.
        let record_inputs: std::collections::HashSet<NodeId> = g
            .inputs
            .iter()
            .filter(|i| {
                g.reachable_buses(i.id)
                    .iter()
                    .any(|b| g.bus(*b).is_some_and(|b| b.role == BusRole::Record))
                    || ctx.extra_taps.contains(&i.id)
            })
            .map(|i| i.id)
            .collect();
        ctx.taps.retain(|id, _| record_inputs.contains(id));

        let inputs: Vec<InputRt> = g
            .inputs
            .iter()
            .map(|i| {
                let source = match &i.source {
                    InputSource::None => Source::None,
                    InputSource::Capture { .. }
                    | InputSource::Loopback { .. }
                    | InputSource::Application { .. } => (ctx.capture_slot)(i.id)
                        .map(Source::Capture)
                        .unwrap_or(Source::None),
                    InputSource::TestTone { freq_hz, level_db } => Source::Tone {
                        phase: 0.0,
                        inc: freq_hz.clamp(1.0, sr as f32 * 0.45) / sr as f32,
                        amp: db_to_gain(level_db.min(0.0)),
                    },
                };
                let mut rt = InputRt {
                    id: i.id,
                    source,
                    chain: FilterChain::new(&i.filters, sr),
                    fader_db: i.fader_db,
                    mute: i.mute,
                    solo: i.solo,
                    pan: i.pan,
                    mono: i.mono,
                    invert: i.invert_polarity,
                    gain: SmoothedGain::new(0.0, sr, RAMP_MS),
                    solo_gain: SmoothedGain::new(1.0, sr, RAMP_MS),
                    solo_span: (1.0, 1.0),
                    pre: vec![0.0; n],
                    post: vec![0.0; n],
                    meter: meter_for(i.id),
                    rms: RmsState::new(sr, ctx.block),
                    tap: record_inputs.contains(&i.id).then(|| {
                        ctx.taps
                            .entry(i.id)
                            .or_insert_with(|| Arc::new(crate::tap::TapSlot::new(sr)))
                            .clone()
                    }),
                };
                // Start silent and ramp in: avoids a click when a node appears.
                rt.gain.set_target(rt.target_gain());
                rt
            })
            .collect();

        let mut buses: Vec<BusRt> = order
            .iter()
            .filter_map(|id| g.bus(*id))
            .map(|b| {
                let mut rt = BusRt {
                    id: b.id,
                    monitor: b.role == BusRole::Monitor,
                    virtual_out: b.role == BusRole::VirtualMic || (ctx.is_virtual_output)(b.id),
                    chain: FilterChain::new(&b.filters, sr),
                    fader_db: b.fader_db,
                    mute: b.mute,
                    gain: SmoothedGain::new(0.0, sr, RAMP_MS),
                    limiter: b.safety_limiter.map(|p| Limiter::new(p, sr)),
                    render_slot: (ctx.render_slot)(b.id),
                    sends: Vec::new(),
                    pre: vec![0.0; n],
                    post: vec![0.0; n],
                    meter: meter_for(b.id),
                    rms: RmsState::new(sr, ctx.block),
                };
                rt.gain.set_target(rt.target_gain(false));
                rt
            })
            .collect();

        let max_delay_frames = (g.limits.max_delay_ms.max(0.0) * 0.001 * sr as f32) as usize;
        let mut sends = Vec::new();
        for s in &g.sends {
            let Some(to_idx) = buses.iter().position(|b| b.id == s.to) else {
                continue;
            };
            let from = if let Some(i) = inputs.iter().position(|x| x.id == s.from) {
                From::Input(i)
            } else if let Some(b) = buses.iter().position(|x| x.id == s.from) {
                if b >= to_idx {
                    // Cannot happen for a DAG in topological order; skip defensively.
                    continue;
                }
                From::Bus(b)
            } else {
                continue;
            };
            let delay_frames =
                ((s.delay_ms.max(0.0) * 0.001 * sr as f32) as usize).min(max_delay_frames);
            let mut rt = SendRt {
                from_id: s.from,
                to_id: s.to,
                from,
                pre_fader: s.pre_fader,
                mono: s.mono,
                pan: s.pan,
                gain_db: s.gain_db,
                enabled: s.enabled,
                gain: SmoothedGain::new(0.0, sr, RAMP_MS),
                delay: audioflow_dsp::delay::DelayLine::new(delay_frames),
            };
            rt.gain.set_target(rt.target());
            buses[to_idx].sends.push(sends.len());
            sends.push(rt);
        }

        let block_secs = ctx.block as f32 / sr as f32;
        let coeff = |ms: f32| (-block_secs / (ms.max(1.0) * 0.001)).exp();
        let ducks = g
            .ducking
            .iter()
            .filter(|d| d.enabled && d.trigger != d.target)
            .filter_map(|d| {
                let trigger = inputs.iter().position(|i| i.id == d.trigger)?;
                let target = inputs.iter().position(|i| i.id == d.target)?;
                Some(DuckRt {
                    trigger,
                    target,
                    ids: (d.trigger, d.target),
                    threshold: db_to_gain(d.threshold_db),
                    floor: db_to_gain(-d.depth_db.abs()),
                    att: coeff(d.attack_ms),
                    rel: coeff(d.release_ms),
                    hold_blocks: (d.hold_ms.max(0.0) * 0.001 / block_secs) as u32,
                    hold_left: 0,
                    gain: 1.0,
                })
            })
            .collect();
        let any_solo = inputs.iter().any(|i| i.solo);
        let mut rt = Self {
            block: ctx.block,
            inputs,
            buses,
            sends,
            ducks,
            scratch: vec![0.0; n],
            any_solo,
            clock: 0,
        };
        rt.update_solo();
        Ok(rt)
    }

    /// Carries smoothing state over from the previous graph so structural edits
    /// (adding a route, a channel…) do not click on nodes that did not change.
    /// Runs on the engine thread: no allocation, only scalar copies.
    pub fn inherit(&mut self, old: &GraphRt) {
        self.clock = old.clock;
        for i in self.inputs.iter_mut() {
            if let Some(o) = old.inputs.iter().find(|o| o.id == i.id) {
                i.gain = o.gain.clone();
                i.gain.set_target(i.target_gain());
                i.solo_gain = o.solo_gain.clone();
                if let (Source::Tone { phase, .. }, Source::Tone { phase: op, .. }) =
                    (&mut i.source, &o.source)
                {
                    *phase = *op;
                }
            }
        }
        for b in self.buses.iter_mut() {
            if let Some(o) = old.buses.iter().find(|o| o.id == b.id) {
                b.gain = o.gain.clone();
                b.gain.set_target(b.target_gain(false));
            }
        }
        for s in self.sends.iter_mut() {
            if let Some(o) = old
                .sends
                .iter()
                .find(|o| o.from_id == s.from_id && o.to_id == s.to_id)
            {
                s.gain = o.gain.clone();
                s.gain.set_target(s.target());
            }
        }
        for d in self.ducks.iter_mut() {
            if let Some(o) = old.ducks.iter().find(|o| o.ids == d.ids) {
                d.gain = o.gain;
                d.hold_left = o.hold_left;
            }
        }
        self.update_solo();
    }

    /// Applies ducking to target channels (after all inputs are processed).
    fn process_ducking(&mut self, n: usize) {
        for d in self.ducks.iter_mut() {
            let peak = self.inputs[d.trigger].post[..n]
                .iter()
                .fold(0f32, |m, s| m.max(s.abs()));
            let active = if peak >= d.threshold {
                d.hold_left = d.hold_blocks;
                true
            } else if d.hold_left > 0 {
                d.hold_left -= 1;
                true
            } else {
                false
            };
            let target = if active { d.floor } else { 1.0 };
            let c = if target < d.gain { d.att } else { d.rel };
            let g0 = d.gain;
            d.gain = target + c * (d.gain - target);
            if g0 == 1.0 && d.gain > 0.9999 {
                d.gain = 1.0;
                continue;
            }
            let t = &mut self.inputs[d.target];
            let frames = (n / 2) as f32;
            for (k, f) in t.post[..n].chunks_exact_mut(2).enumerate() {
                let g = g0 + (d.gain - g0) * (k as f32 / frames);
                f[0] *= g;
                f[1] *= g;
            }
            let gr = -20.0 * d.gain.max(1e-6).log10();
            t.meter
                .set_gain_reduction(gr.max(t.chain.gain_reduction_db()));
        }
    }

    fn update_solo(&mut self) {
        self.any_solo = self.inputs.iter().any(|i| i.solo);
        let any = self.any_solo;
        for i in self.inputs.iter_mut() {
            i.solo_gain
                .set_target(if !any || i.solo { 1.0 } else { 0.0 });
        }
    }

    /// Applies a parameter change in place. Returns `false` if it needs a rebuild
    /// (e.g. filter variant changed) or the target was not found.
    pub fn apply(&mut self, change: ParamChange, emergency: bool) -> bool {
        match change {
            ParamChange::InputFader(id, db) => self.with_input(id, |i| i.fader_db = db),
            ParamChange::InputMute(id, m) => self.with_input(id, |i| i.mute = m),
            ParamChange::InputPan(id, p) => self.with_input(id, |i| i.pan = p),
            ParamChange::InputMono(id, m) => self.with_input(id, |i| i.mono = m),
            ParamChange::InputInvert(id, v) => self.with_input(id, |i| i.invert = v),
            ParamChange::InputSolo(id, s) => {
                let ok = self.with_input(id, |i| i.solo = s);
                self.update_solo();
                ok
            }
            ParamChange::BusFader(id, db) => self.with_bus(id, emergency, |b| b.fader_db = db),
            ParamChange::BusMute(id, m) => self.with_bus(id, emergency, |b| b.mute = m),
            ParamChange::SendGain { from, to, db } => self.with_send(from, to, |s| s.gain_db = db),
            ParamChange::SendEnabled { from, to, enabled } => {
                self.with_send(from, to, |s| s.enabled = enabled)
            }
            ParamChange::SendPan { from, to, pan } => self.with_send(from, to, |s| s.pan = pan),
            ParamChange::Filter { node, index, spec } => {
                if let Some(i) = self.inputs.iter_mut().find(|i| i.id == node) {
                    i.chain.update(index, spec)
                } else if let Some(b) = self.buses.iter_mut().find(|b| b.id == node) {
                    b.chain.update(index, spec)
                } else {
                    false
                }
            }
        }
    }

    fn with_input(&mut self, id: NodeId, f: impl FnOnce(&mut InputRt)) -> bool {
        match self.inputs.iter_mut().find(|i| i.id == id) {
            Some(i) => {
                f(i);
                let t = i.target_gain();
                i.gain.set_target(t);
                true
            }
            None => false,
        }
    }

    fn with_bus(&mut self, id: NodeId, emergency: bool, f: impl FnOnce(&mut BusRt)) -> bool {
        match self.buses.iter_mut().find(|b| b.id == id) {
            Some(b) => {
                f(b);
                let t = b.target_gain(emergency);
                b.gain.set_target(t);
                true
            }
            None => false,
        }
    }

    fn with_send(&mut self, from: NodeId, to: NodeId, f: impl FnOnce(&mut SendRt)) -> bool {
        match self
            .sends
            .iter_mut()
            .find(|s| s.from_id == from && s.to_id == to)
        {
            Some(s) => {
                f(s);
                let t = s.target();
                s.gain.set_target(t);
                true
            }
            None => false,
        }
    }

    pub fn set_emergency(&mut self, on: bool) {
        for b in self.buses.iter_mut() {
            let t = b.target_gain(on);
            b.gain.set_target(t);
        }
    }

    /// Processes one block. `capture_bufs[slot]` hold this block's captured audio;
    /// buses add their output into `render_bufs[slot]` (zeroed by the caller).
    pub fn process(&mut self, capture_bufs: &[Vec<f32>], render_bufs: &mut [Vec<f32>]) {
        let n = self.block * 2;

        for inp in self.inputs.iter_mut() {
            let pre = &mut inp.pre[..n];
            match &mut inp.source {
                Source::None => pre.fill(0.0),
                Source::Capture(slot) => match capture_bufs.get(*slot) {
                    Some(b) if b.len() >= n => pre.copy_from_slice(&b[..n]),
                    _ => pre.fill(0.0),
                },
                Source::Tone { phase, inc, amp } => {
                    for f in pre.chunks_exact_mut(2) {
                        let v = *amp * (std::f32::consts::TAU * *phase).sin();
                        f[0] = v;
                        f[1] = v;
                        *phase += *inc;
                        if *phase >= 1.0 {
                            *phase -= 1.0;
                        }
                    }
                }
            }
            sanitize(pre);
            if inp.invert {
                pre.iter_mut().for_each(|s| *s = -*s);
            }
            if inp.mono {
                for f in pre.chunks_exact_mut(2) {
                    let m = 0.5 * (f[0] + f[1]);
                    f[0] = m;
                    f[1] = m;
                }
            }
            inp.chain.process(pre);
            sanitize(pre);
            inp.meter.record(pre, &mut inp.rms);
            inp.meter.set_gain_reduction(inp.chain.gain_reduction_db());

            let s0 = inp.solo_gain.current();
            for _ in 0..self.block {
                inp.solo_gain.next_gain();
            }
            inp.solo_span = (s0, inp.solo_gain.current());

            let post = &mut inp.post[..n];
            post.copy_from_slice(pre);
            inp.gain.apply_stereo(post);
            if inp.pan != 0.0 {
                let (gl, gr) = balance_gains(inp.pan);
                for f in post.chunks_exact_mut(2) {
                    f[0] *= gl;
                    f[1] *= gr;
                }
            }
            if let Some(t) = &inp.tap {
                t.push(self.clock, post);
            }
        }

        self.clock += self.block as u64;

        self.process_ducking(n);

        for bi in 0..self.buses.len() {
            let (done, rest) = self.buses.split_at_mut(bi);
            let bus = &mut rest[0];
            let mix = &mut bus.pre[..n];
            mix.fill(0.0);
            for &si in &bus.sends {
                let s = &mut self.sends[si];
                if s.gain.is_silent() {
                    continue;
                }
                let tmp = &mut self.scratch[..n];
                let solo = match s.from {
                    From::Input(i) if bus.monitor => self.inputs[i].solo_span,
                    _ => (1.0, 1.0),
                };
                if solo == (0.0, 0.0) {
                    continue;
                }
                match s.from {
                    From::Input(i) => {
                        let src = &self.inputs[i];
                        tmp.copy_from_slice(if s.pre_fader {
                            &src.pre[..n]
                        } else {
                            &src.post[..n]
                        });
                    }
                    From::Bus(b) => {
                        let src = &done[b];
                        tmp.copy_from_slice(if s.pre_fader {
                            &src.pre[..n]
                        } else {
                            &src.post[..n]
                        });
                    }
                }
                if s.mono {
                    for f in tmp.chunks_exact_mut(2) {
                        let m = 0.5 * (f[0] + f[1]);
                        f[0] = m;
                        f[1] = m;
                    }
                }
                s.gain.apply_stereo(tmp);
                if s.pan != 0.0 {
                    let (gl, gr) = balance_gains(s.pan);
                    for f in tmp.chunks_exact_mut(2) {
                        f[0] *= gl;
                        f[1] *= gr;
                    }
                }
                s.delay.process(tmp);
                if solo != (1.0, 1.0) {
                    let frames = self.block as f32;
                    for (k, f) in tmp.chunks_exact_mut(2).enumerate() {
                        let g = solo.0 + (solo.1 - solo.0) * (k as f32 / frames);
                        f[0] *= g;
                        f[1] *= g;
                    }
                }
                for (m, t) in mix.iter_mut().zip(tmp.iter()) {
                    *m += *t;
                }
            }
            bus.chain.process(mix);
            sanitize(mix);
            let post = &mut bus.post[..n];
            post.copy_from_slice(mix);
            bus.gain.apply_stereo(post);
            if let Some(l) = bus.limiter.as_mut() {
                l.process(post);
                bus.meter
                    .set_gain_reduction(l.gain_reduction_db().max(bus.chain.gain_reduction_db()));
            } else {
                bus.meter.set_gain_reduction(bus.chain.gain_reduction_db());
            }
            sanitize(post);
            bus.meter.record(post, &mut bus.rms);
            if let Some(slot) = bus.render_slot {
                if let Some(out) = render_bufs.get_mut(slot) {
                    for (o, p) in out[..n].iter_mut().zip(post.iter()) {
                        *o += *p;
                    }
                }
            }
        }
    }
}

/// Engine-thread I/O table: device ring ends indexed by slot.
pub struct IoTable {
    pub captures: Vec<Option<Box<CaptureIo>>>,
    pub renders: Vec<Option<Box<RenderIo>>>,
    pub capture_bufs: Vec<Vec<f32>>,
    pub render_bufs: Vec<Vec<f32>>,
}

impl IoTable {
    pub fn new(block: usize) -> Self {
        Self {
            captures: (0..MAX_SLOTS).map(|_| None).collect(),
            renders: (0..MAX_SLOTS).map(|_| None).collect(),
            capture_bufs: (0..MAX_SLOTS).map(|_| vec![0.0; block * 2]).collect(),
            render_bufs: (0..MAX_SLOTS).map(|_| vec![0.0; block * 2]).collect(),
        }
    }

    pub fn read_captures(&mut self) {
        for (io, buf) in self.captures.iter_mut().zip(self.capture_bufs.iter_mut()) {
            match io {
                Some(io) => io.read_block(buf),
                None => buf.fill(0.0),
            }
        }
    }

    pub fn clear_renders(&mut self) {
        for b in self.render_bufs.iter_mut() {
            b.fill(0.0);
        }
    }

    pub fn write_renders(&mut self) {
        for (io, buf) in self.renders.iter_mut().zip(self.render_bufs.iter()) {
            if let Some(io) = io {
                io.write_block(buf);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use audioflow_routing::{Bus, EndpointRef, Input, Output};

    fn build(
        g: &Graph,
        block: usize,
        meters: &mut HashMap<NodeId, Arc<MeterSlot>>,
        render: Option<NodeId>,
    ) -> GraphRt {
        let cap = |_id: NodeId| Some(0usize);
        let ren = move |id: NodeId| {
            if Some(id) == render {
                Some(0usize)
            } else {
                None
            }
        };
        let virt = |_id: NodeId| false;
        GraphRt::build(
            g,
            BuildContext {
                sample_rate: 48_000,
                block,
                capture_slot: &cap,
                render_slot: &ren,
                is_virtual_output: &virt,
                meters,
                taps: &mut HashMap::new(),
                extra_taps: &Default::default(),
            },
        )
        .expect("build")
    }

    fn run(rt: &mut GraphRt, cap: &[Vec<f32>], blocks: usize) -> Vec<Vec<f32>> {
        let mut renders = vec![vec![0.0; rt.block * 2]];
        for _ in 0..blocks {
            renders[0].fill(0.0);
            rt.process(cap, &mut renders);
        }
        renders
    }

    fn simple_graph() -> (Graph, NodeId, NodeId) {
        let mut g = Graph::default();
        let i = g
            .add_input(Input {
                source: InputSource::Capture {
                    endpoint: EndpointRef {
                        id: "mic".into(),
                        name: "mic".into(),
                    },
                },
                ..Input::default()
            })
            .expect("in");
        let b = g
            .add_bus(Bus {
                output: Output {
                    endpoint: Some(EndpointRef {
                        id: "hp".into(),
                        name: "hp".into(),
                    }),
                    ..Output::default()
                },
                safety_limiter: None,
                ..Bus::default()
            })
            .expect("bus");
        g.connect(i, b).expect("route");
        (g, i, b)
    }

    #[test]
    fn signal_flows_input_to_bus_to_render_slot() {
        let (g, _, _) = simple_graph();
        let mut meters = HashMap::new();
        let mut rt = build(&g, 128, &mut meters, Some(g.buses[0].id));
        let cap = vec![vec![0.5f32; 256]];
        let out = run(&mut rt, &cap, 20);
        assert!(
            out[0].iter().all(|s| (s - 0.5).abs() < 1e-5),
            "{:?}",
            &out[0][..4]
        );
    }

    #[test]
    fn mute_ramps_to_silence_and_mixes_sum() {
        let (mut g, i, b) = simple_graph();
        let i2 = g
            .add_input(Input {
                source: InputSource::TestTone {
                    freq_hz: 1000.0,
                    level_db: -6.0,
                },
                ..Input::default()
            })
            .expect("i2");
        g.connect(i2, b).expect("route2");
        let mut meters = HashMap::new();
        let mut rt = build(&g, 128, &mut meters, Some(b));
        let cap = vec![vec![0.25f32; 256]];
        run(&mut rt, &cap, 10);
        assert!(rt.apply(ParamChange::InputMute(i2, true), false));
        let out = run(&mut rt, &cap, 10);
        assert!(out[0].iter().all(|s| (s - 0.25).abs() < 1e-5));
        assert!(rt.apply(ParamChange::InputMute(i, true), false));
        let out = run(&mut rt, &cap, 10);
        assert!(out[0].iter().all(|s| s.abs() < 1e-6));
        assert!(meters[&i].take().peak[0] > 0.2, "input meter is pre-fader");
    }

    #[test]
    fn per_send_gain_is_independent_per_destination() {
        let (mut g, i, b) = simple_graph();
        let b2 = g
            .add_bus(Bus {
                safety_limiter: None,
                ..Bus::default()
            })
            .expect("b2");
        g.connect(i, b2).expect("r");
        g.send_mut(i, b2).expect("send").gain_db = -6.0206;
        let mut meters = HashMap::new();
        let mut rt = build(&g, 128, &mut meters, Some(b));
        let cap = vec![vec![1.0f32; 256]];
        run(&mut rt, &cap, 20);
        let _ = meters[&b2].take();
        run(&mut rt, &cap, 2);
        assert!((meters[&b].take().peak[0] - 1.0).abs() < 1e-4);
        assert!((meters[&b2].take().peak[0] - 0.5).abs() < 1e-3);
    }

    #[test]
    fn emergency_mutes_virtual_buses_only() {
        let (mut g, i, a) = simple_graph();
        let m = g
            .add_bus(Bus {
                role: BusRole::VirtualMic,
                safety_limiter: None,
                ..Bus::default()
            })
            .expect("m");
        g.connect(i, m).expect("r");
        let mut meters = HashMap::new();
        let mut rt = build(&g, 128, &mut meters, None);
        let cap = vec![vec![0.5f32; 256]];
        rt.set_emergency(true);
        run(&mut rt, &cap, 20);
        let _ = (meters[&a].take(), meters[&m].take());
        run(&mut rt, &cap, 2);
        assert!(meters[&a].take().peak[0] > 0.49);
        assert_eq!(meters[&m].take().peak[0], 0.0);
    }

    #[test]
    fn solo_affects_monitor_buses_only() {
        let (mut g, i, a) = simple_graph();
        let i2 = g
            .add_input(Input {
                source: InputSource::Capture {
                    endpoint: EndpointRef {
                        id: "x".into(),
                        name: "x".into(),
                    },
                },
                ..Input::default()
            })
            .expect("i2");
        g.connect(i2, a).expect("r");
        let rec = g
            .add_bus(Bus {
                role: BusRole::Record,
                safety_limiter: None,
                ..Bus::default()
            })
            .expect("rec");
        g.connect(i, rec).expect("r2");
        let mut meters = HashMap::new();
        let mut rt = build(&g, 128, &mut meters, Some(a));
        let cap = vec![vec![0.25f32; 256]];
        rt.apply(ParamChange::InputSolo(i2, true), false);
        let out = run(&mut rt, &cap, 20);
        // Only i2 remains on the monitor bus; record bus still gets i.
        assert!(
            out[0].iter().all(|s| (s - 0.25).abs() < 1e-5),
            "{}",
            out[0][0]
        );
        let _ = meters[&rec].take();
        run(&mut rt, &cap, 1);
        assert!(meters[&rec].take().peak[0] > 0.24);
    }

    #[test]
    fn ducking_lowers_target_while_trigger_is_active() {
        // Input 1 (capture slot 0 = "mic") ducks input 2 (test tone = "music").
        let (mut g, mic, bus) = simple_graph();
        let music = g
            .add_input(Input {
                source: InputSource::TestTone {
                    freq_hz: 1000.0,
                    level_db: 0.0,
                },
                ..Input::default()
            })
            .expect("music");
        g.connect(music, bus).expect("route");
        g.disconnect(mic, bus);
        g.ducking.push(audioflow_routing::DuckRule {
            trigger: mic,
            target: music,
            depth_db: 20.0,
            attack_ms: 1.0,
            hold_ms: 0.0,
            release_ms: 1.0,
            ..Default::default()
        });
        let mut meters = HashMap::new();
        let mut rt = build(&g, 128, &mut meters, Some(bus));
        let silent = vec![vec![0.0f32; 256]];
        let talking = vec![vec![0.5f32; 256]];
        run(&mut rt, &silent, 40);
        let _ = meters[&bus].take();
        run(&mut rt, &silent, 4);
        let open = meters[&bus].take().peak[0];
        run(&mut rt, &talking, 40);
        let _ = meters[&bus].take();
        run(&mut rt, &talking, 4);
        let ducked = meters[&bus].take().peak[0];
        assert!(open > 0.9, "music at full level when nobody talks: {open}");
        assert!(
            (ducked - 0.1).abs() < 0.02,
            "music ducked by 20 dB while talking: {ducked}"
        );
        run(&mut rt, &silent, 40);
        let _ = meters[&bus].take();
        run(&mut rt, &silent, 4);
        assert!(meters[&bus].take().peak[0] > 0.9, "music recovers");
    }

    #[test]
    fn nan_input_is_sanitized() {
        let (g, _, b) = simple_graph();
        let mut meters = HashMap::new();
        let mut rt = build(&g, 64, &mut meters, Some(b));
        let cap = vec![vec![f32::NAN; 128]];
        let out = run(&mut rt, &cap, 4);
        assert!(out[0].iter().all(|s| s.is_finite()));
    }
}
