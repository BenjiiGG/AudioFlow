//! Private preview: plays audio straight to the monitor (headphones) endpoint,
//! outside the mixer, so nobody in a call or on stream hears it.
//!
//! The device is opened and fed from its own thread: a slow driver never
//! freezes the window and hours of audio are streamed, not loaded.

use audioflow_i18n::{tr, trf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use audioflow_engine::backend::{RenderSource, StreamInfo, StreamRequest};
use audioflow_routing::BusRole;

use crate::app::AudioFlowApp;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Where the audio comes from. Runs on the preview thread, so it may read files.
pub trait Feed: Send {
    fn rate(&self) -> u32;
    /// Appends up to `frames` stereo frames; nothing appended means the end.
    fn read(&mut self, frames: usize, out: &mut Vec<f32>);
}

struct Memory {
    data: Vec<f32>,
    channels: usize,
    rate: u32,
    pos: usize,
}

impl Feed for Memory {
    fn rate(&self) -> u32 {
        self.rate
    }
    fn read(&mut self, frames: usize, out: &mut Vec<f32>) {
        let ch = self.channels;
        let end = (self.pos + frames * ch).min(self.data.len());
        for f in self.data[self.pos..end].chunks_exact(ch) {
            out.extend_from_slice(&[f[0], f[ch - 1]]);
        }
        self.pos = end;
    }
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    /// Everything was read from the feed.
    fed: AtomicBool,
    /// Everything was heard, or it could not start.
    done: AtomicBool,
    /// Source frames already heard.
    played: AtomicU64,
    error: Mutex<Option<String>>,
}

/// Device side: no locks nor allocations.
struct Player {
    ring: rtrb::Consumer<f32>,
    shared: Arc<Shared>,
    rate: u32,
    channels: usize,
    step: f64,
    frac: f64,
    cur: [f32; 2],
    next: [f32; 2],
    played: u64,
}

impl Player {
    fn pop(&mut self) -> Option<[f32; 2]> {
        if self.ring.slots() < 2 {
            return None;
        }
        Some([self.ring.pop().ok()?, self.ring.pop().ok()?])
    }
}

impl RenderSource for Player {
    fn on_start(&mut self, info: &StreamInfo) {
        self.channels = info.channels.max(1) as usize;
        self.step = f64::from(self.rate) / f64::from(info.sample_rate.max(1));
    }

    fn fill(&mut self, out: &mut [f32]) {
        for frame in out.chunks_exact_mut(self.channels) {
            let mut starved = false;
            while self.frac >= 1.0 {
                match self.pop() {
                    Some(f) => {
                        self.cur = self.next;
                        self.next = f;
                        self.frac -= 1.0;
                        self.played += 1;
                    }
                    None => {
                        starved = true;
                        break;
                    }
                }
            }
            if starved {
                if self.shared.fed.load(Ordering::Acquire) {
                    self.shared.done.store(true, Ordering::Relaxed);
                }
                frame.fill(0.0);
                continue;
            }
            let t = self.frac as f32;
            let v = [0, 1].map(|c| self.cur[c] + (self.next[c] - self.cur[c]) * t);
            match self.channels {
                1 => frame[0] = 0.5 * (v[0] + v[1]),
                _ => {
                    frame[..2].copy_from_slice(&v);
                    frame[2..].fill(0.0);
                }
            }
            self.frac += self.step;
        }
        self.shared.played.store(self.played, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub struct Preview {
    shared: Option<Arc<Shared>>,
    rate: u32,
    id: u64,
}

impl Preview {
    pub fn is_playing(&self) -> bool {
        self.shared
            .as_ref()
            .is_some_and(|s| !s.done.load(Ordering::Relaxed))
    }

    /// Tells what is playing apart from anything played before.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Source frames heard since it started.
    pub fn position(&self) -> u64 {
        self.shared
            .as_ref()
            .map_or(0, |s| s.played.load(Ordering::Relaxed))
    }

    pub fn position_s(&self) -> f32 {
        (self.position() as f64 / f64::from(self.rate.max(1))) as f32
    }

    pub fn stop(&mut self) {
        if let Some(s) = self.shared.take() {
            s.stop.store(true, Ordering::Relaxed);
            s.done.store(true, Ordering::Relaxed);
        }
    }

    /// Forgets a finished preview and returns why it failed, if it did.
    pub fn tick(&mut self) -> Option<String> {
        let s = self.shared.as_ref()?;
        if !s.done.load(Ordering::Relaxed) {
            return None;
        }
        let e = s.error.lock().ok().and_then(|mut e| e.take());
        self.stop();
        e
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run(
    backend: &dyn audioflow_engine::DeviceBackend,
    id: &str,
    mut feed: Box<dyn Feed>,
    shared: &Arc<Shared>,
) -> Result<(), String> {
    let rate = feed.rate().max(1);
    let (mut tx, rx) = rtrb::RingBuffer::new((rate as usize / 2).max(4_096) * 2);
    let mut chunk = Vec::new();
    let mut at = 0;
    // Fills the ring; true when the feed has nothing else.
    let mut pump = |tx: &mut rtrb::Producer<f32>| loop {
        if at == chunk.len() {
            chunk.clear();
            at = 0;
            feed.read(2_048, &mut chunk);
            if chunk.is_empty() {
                return true;
            }
        }
        if tx.slots() < 2 {
            return false;
        }
        while at < chunk.len() && tx.slots() >= 2 {
            let _ = tx.push(chunk[at]);
            let _ = tx.push(chunk[at + 1]);
            at += 2;
        }
    };
    let mut fed = pump(&mut tx);
    shared.fed.store(fed, Ordering::Release);
    let player = Player {
        ring: rx,
        shared: shared.clone(),
        rate,
        channels: 2,
        step: 1.0,
        frac: 1.0,
        cur: [0.0; 2],
        next: [0.0; 2],
        played: 0,
    };
    let handle = backend
        .open_render(id, StreamRequest::default(), Box::new(player))
        .map_err(|e| e.to_string())?;
    while !shared.stop.load(Ordering::Relaxed) && !shared.done.load(Ordering::Relaxed) {
        if !fed {
            fed = pump(&mut tx);
            shared.fed.store(fed, Ordering::Release);
        }
        if let audioflow_engine::backend::StreamStatus::Failed(e) = handle.status() {
            return Err(e);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// Plays `samples` (mono, `rate` Hz) on the endpoint of the first monitor bus.
pub fn play(app: &mut AudioFlowApp, samples: Vec<f32>, rate: u32) {
    play_on(app, samples, rate, None);
}

/// None uses the private monitor; an explicit output is opt-in.
pub fn play_on(app: &mut AudioFlowApp, samples: Vec<f32>, rate: u32, selected: Option<String>) {
    let feed = Memory {
        data: samples,
        channels: 1,
        rate,
        pos: 0,
    };
    play_feed(app, Box::new(feed), selected);
}

/// Streams `feed`. Returns whether there is somewhere to play it.
pub fn play_feed(app: &mut AudioFlowApp, feed: Box<dyn Feed>, selected: Option<String>) -> bool {
    app.preview.stop();
    let endpoint = selected.or_else(|| {
        app.graph()
            .buses
            .iter()
            .filter(|b| b.role == BusRole::Monitor && b.output.enabled)
            .find_map(|b| b.output.endpoint.clone())
            .and_then(|r| crate::pages::present_endpoint(app, &r).map(|e| e.id.clone()))
    });
    let Some(id) = endpoint else {
        app.toast(
            tr!("No hay unos auriculares o altavoces asignados para escuchar en privado: elígelos en Dispositivos."),
            true,
        );
        return false;
    };
    let shared = Arc::new(Shared::default());
    let (s, backend, rate) = (shared.clone(), app.backend.clone(), feed.rate());
    let thread = std::thread::Builder::new()
        .name("audioflow-preview".into())
        .spawn(move || {
            if let Err(e) = run(&*backend, &id, feed, &s) {
                if let Ok(mut slot) = s.error.lock() {
                    *slot = Some(e);
                }
            }
            s.done.store(true, Ordering::Relaxed);
        });
    if let Err(e) = thread {
        app.toast(trf!("No se pudo reproducir la vista previa: {e}"), true);
        return false;
    }
    app.preview = Preview {
        shared: Some(shared),
        rate,
        id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
    };
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use audioflow_engine::sim::SimulatedBackend;
    use std::time::Instant;

    #[test]
    fn slow_devices_do_not_block_and_everything_is_heard() {
        let sim = SimulatedBackend::new();
        sim.set_open_delay("sim-headphones", Duration::from_millis(300));
        let probe = sim.headphones_probe();
        let sim = Arc::new(sim);
        let shared = Arc::new(Shared::default());
        let (s, b) = (shared.clone(), sim.clone());
        let begin = Instant::now();
        // Half a second at another rate, louder at the end.
        let mut data = vec![0.1; 10_000];
        data.extend(vec![0.5; 6_000]);
        let feed = Memory {
            data,
            channels: 1,
            rate: 32_000,
            pos: 0,
        };
        let t = std::thread::spawn(move || run(&*b, "sim-headphones", Box::new(feed), &s));
        assert!(begin.elapsed() < Duration::from_millis(100));
        assert_eq!(t.join().expect("thread"), Ok(()));
        assert!(shared.done.load(Ordering::Relaxed));
        let heard = shared.played.load(Ordering::Relaxed);
        assert!((15_900..=16_001).contains(&heard), "{heard}");
        assert!((probe.take_peak() - 0.5).abs() < 0.02);
        assert_eq!(sim.open_streams("sim-headphones"), 0, "device released");
        let feed = Memory {
            data: vec![0.0; 10],
            channels: 1,
            rate: 48_000,
            pos: 0,
        };
        assert!(run(&*sim, "no existe", Box::new(feed), &shared).is_err());
    }
}
