//! Serializable filter descriptions and the runtime filter chain.
//!
//! [`FilterSpec`] is `Copy` (no heap data) so parameter updates can be sent to the
//! audio thread through a lock-free queue and applied in place without allocating.

use audioflow_i18n::tr;
use serde::{Deserialize, Serialize};

use crate::biquad::{Biquad, BiquadType, Coefficients};
use crate::dynamics::{
    Compressor, CompressorParams, DeEsser, DeEsserParams, GateParams, Limiter, LimiterParams,
    NoiseGate,
};
use crate::gain::db_to_gain;

pub const MAX_EQ_BANDS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum EqBandKind {
    #[default]
    Peaking,
    LowShelf,
    HighShelf,
    LowPass,
    HighPass,
    BandPass,
    Notch,
}

impl EqBandKind {
    pub const ALL: [EqBandKind; 7] = [
        EqBandKind::Peaking,
        EqBandKind::LowShelf,
        EqBandKind::HighShelf,
        EqBandKind::LowPass,
        EqBandKind::HighPass,
        EqBandKind::BandPass,
        EqBandKind::Notch,
    ];

    fn biquad(self) -> BiquadType {
        match self {
            EqBandKind::Peaking => BiquadType::Peaking,
            EqBandKind::LowShelf => BiquadType::LowShelf,
            EqBandKind::HighShelf => BiquadType::HighShelf,
            EqBandKind::LowPass => BiquadType::LowPass,
            EqBandKind::HighPass => BiquadType::HighPass,
            EqBandKind::BandPass => BiquadType::BandPass,
            EqBandKind::Notch => BiquadType::Notch,
        }
    }

    pub fn uses_gain(self) -> bool {
        matches!(
            self,
            EqBandKind::Peaking | EqBandKind::LowShelf | EqBandKind::HighShelf
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EqBand {
    pub enabled: bool,
    pub kind: EqBandKind,
    pub freq: f32,
    pub q: f32,
    pub gain_db: f32,
}

impl Default for EqBand {
    fn default() -> Self {
        Self {
            enabled: false,
            kind: EqBandKind::Peaking,
            freq: 1000.0,
            q: 0.707,
            gain_db: 0.0,
        }
    }
}

impl EqBand {
    pub fn coefficients(&self, sample_rate: f32) -> Coefficients {
        if !self.enabled {
            return Coefficients::IDENTITY;
        }
        Coefficients::new(
            self.kind.biquad(),
            sample_rate,
            self.freq,
            self.q,
            self.gain_db,
        )
    }
}

/// Default 5-band layout for a freshly added parametric EQ (all bands flat).
pub fn default_eq_bands() -> [EqBand; MAX_EQ_BANDS] {
    let mut b = [EqBand::default(); MAX_EQ_BANDS];
    let layout = [
        (EqBandKind::HighPass, 80.0),
        (EqBandKind::LowShelf, 150.0),
        (EqBandKind::Peaking, 1000.0),
        (EqBandKind::Peaking, 3500.0),
        (EqBandKind::HighShelf, 8000.0),
    ];
    for (i, (kind, freq)) in layout.into_iter().enumerate() {
        b[i] = EqBand {
            enabled: i != 0,
            kind,
            freq,
            q: 0.707,
            gain_db: 0.0,
        };
    }
    b
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum FilterKind {
    Gain {
        db: f32,
    },
    ParametricEq {
        bands: [EqBand; MAX_EQ_BANDS],
    },
    HighPass {
        freq: f32,
        q: f32,
    },
    LowPass {
        freq: f32,
        q: f32,
    },
    NoiseGate(GateParams),
    Compressor(CompressorParams),
    Limiter(LimiterParams),
    /// RNNoise suppression; `amount` 0..1 mixes dry/denoised. 48 kHz only.
    NoiseSuppression {
        amount: f32,
    },
    /// Voice changer: pitch shift and robot effect (adds ~40 ms of latency).
    VoiceChanger(crate::voice::VoiceParams),
    /// Softens the "s" sounds of a voice.
    DeEsser(DeEsserParams),
}

impl FilterKind {
    pub fn label(&self) -> &'static str {
        match self {
            FilterKind::Gain { .. } => tr!("Ganancia"),
            FilterKind::ParametricEq { .. } => tr!("Ecualizador paramétrico"),
            FilterKind::HighPass { .. } => tr!("Paso alto"),
            FilterKind::LowPass { .. } => tr!("Paso bajo"),
            FilterKind::NoiseGate(_) => tr!("Puerta de ruido"),
            FilterKind::Compressor(_) => tr!("Compresor"),
            FilterKind::DeEsser(_) => tr!("De-esser (suaviza las eses)"),
            FilterKind::Limiter(_) => tr!("Limitador"),
            FilterKind::NoiseSuppression { .. } => tr!("Supresión de ruido (RNNoise)"),
            FilterKind::VoiceChanger(_) => tr!("Cambiador de voz"),
        }
    }

    /// Templates offered by the "add filter" menu, with conservative defaults.
    pub fn templates() -> [FilterKind; 10] {
        [
            FilterKind::NoiseSuppression { amount: 1.0 },
            FilterKind::Gain { db: 0.0 },
            FilterKind::ParametricEq {
                bands: default_eq_bands(),
            },
            FilterKind::HighPass {
                freq: 80.0,
                q: 0.707,
            },
            FilterKind::LowPass {
                freq: 16_000.0,
                q: 0.707,
            },
            FilterKind::NoiseGate(GateParams::default()),
            FilterKind::Compressor(CompressorParams::default()),
            FilterKind::DeEsser(DeEsserParams::default()),
            FilterKind::Limiter(LimiterParams::default()),
            FilterKind::VoiceChanger(crate::voice::VoiceParams::default()),
        ]
    }

    fn same_variant(&self, other: &FilterKind) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }
}

fn eq(bands: &[(EqBandKind, f32, f32, f32)]) -> FilterKind {
    let mut b = [EqBand::default(); MAX_EQ_BANDS];
    for (i, (kind, freq, gain_db, q)) in bands.iter().enumerate().take(MAX_EQ_BANDS) {
        b[i] = EqBand {
            enabled: true,
            kind: *kind,
            freq: *freq,
            q: *q,
            gain_db: *gain_db,
        };
    }
    FilterKind::ParametricEq { bands: b }
}

fn comp(threshold_db: f32, ratio: f32, makeup_db: f32) -> FilterKind {
    FilterKind::Compressor(CompressorParams {
        threshold_db,
        ratio,
        makeup_db,
        ..CompressorParams::default()
    })
}

fn gate(threshold_db: f32, range_db: f32) -> FilterKind {
    FilterKind::NoiseGate(GateParams {
        threshold_db,
        range_db,
        ..GateParams::default()
    })
}

/// Editable starting points for a microphone channel. Deliberately moderate:
/// no aggressive gain, compression or suppression.
pub fn mic_presets() -> Vec<(&'static str, Vec<FilterSpec>)> {
    use EqBandKind::*;
    let hp = |f: f32| FilterKind::HighPass { freq: f, q: 0.707 };
    let lim = FilterKind::Limiter(LimiterParams {
        ceiling_db: -1.0,
        release_ms: 80.0,
    });
    let ns = |a: f32| FilterKind::NoiseSuppression { amount: a };
    let presets: Vec<(&'static str, Vec<FilterKind>)> = vec![
        (
            tr!("Voz natural"),
            vec![hp(80.0), gate(-55.0, 15.0), comp(-20.0, 2.0, 1.0), lim],
        ),
        (
            "Gaming",
            vec![ns(0.8), hp(100.0), comp(-20.0, 2.5, 2.0), lim],
        ),
        (
            "Podcast",
            vec![
                hp(80.0),
                eq(&[(LowShelf, 150.0, 2.0, 0.707), (Peaking, 3500.0, 2.0, 1.0)]),
                comp(-22.0, 3.0, 3.0),
                FilterKind::DeEsser(DeEsserParams::default()),
                lim,
            ],
        ),
        (
            "Streaming",
            vec![
                ns(0.7),
                hp(90.0),
                eq(&[(Peaking, 3500.0, 2.0, 1.0)]),
                comp(-18.0, 3.0, 2.0),
                lim,
            ],
        ),
        (
            tr!("Radio"),
            vec![
                hp(300.0),
                FilterKind::LowPass {
                    freq: 3400.0,
                    q: 0.707,
                },
                comp(-24.0, 4.0, 4.0),
                lim,
            ],
        ),
        (
            tr!("Voz cálida"),
            vec![
                hp(70.0),
                eq(&[
                    (LowShelf, 180.0, 3.0, 0.707),
                    (HighShelf, 8000.0, -2.0, 0.707),
                ]),
                comp(-20.0, 2.0, 1.0),
                lim,
            ],
        ),
        (
            tr!("Voz clara"),
            vec![
                hp(100.0),
                eq(&[
                    (Peaking, 250.0, -2.0, 1.0),
                    (Peaking, 3500.0, 3.0, 1.0),
                    (HighShelf, 10_000.0, 2.0, 0.707),
                ]),
                comp(-20.0, 2.0, 1.0),
                lim,
            ],
        ),
        (
            tr!("Reducción de ruido intensa"),
            vec![ns(1.0), hp(100.0), gate(-45.0, 30.0), lim],
        ),
        (
            tr!("Entorno ruidoso"),
            vec![ns(1.0), hp(120.0), comp(-20.0, 3.0, 2.0), lim],
        ),
        (
            tr!("Voz grave"),
            vec![
                hp(60.0),
                eq(&[
                    (LowShelf, 120.0, 4.0, 0.707),
                    (HighShelf, 6000.0, -3.0, 0.707),
                ]),
                lim,
            ],
        ),
    ];
    presets
        .into_iter()
        .map(|(n, ks)| (n, ks.into_iter().map(FilterSpec::new).collect()))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FilterSpec {
    pub enabled: bool,
    pub kind: FilterKind,
}

impl FilterSpec {
    pub fn new(kind: FilterKind) -> Self {
        Self {
            enabled: true,
            kind,
        }
    }
}

#[derive(Debug, Clone)]
enum Proc {
    Gain(f32),
    Eq(Box<[Biquad; MAX_EQ_BANDS]>, [bool; MAX_EQ_BANDS]),
    Single(Biquad),
    Gate(NoiseGate),
    Comp(Compressor),
    DeEss(DeEsser),
    Lim(Limiter),
    Denoise(crate::denoise::Denoiser),
    Voice(Box<crate::voice::VoiceChanger>),
}

#[derive(Debug, Clone)]
struct Slot {
    spec: FilterSpec,
    proc: Proc,
}

/// Runtime chain. Build with [`FilterChain::new`] off the audio thread.
#[derive(Debug, Clone)]
pub struct FilterChain {
    slots: Vec<Slot>,
    sr: u32,
}

fn build(kind: &FilterKind, sr: u32) -> Proc {
    let srf = sr as f32;
    match *kind {
        FilterKind::Gain { db } => Proc::Gain(db_to_gain(db)),
        FilterKind::ParametricEq { bands } => {
            let mut arr: Box<[Biquad; MAX_EQ_BANDS]> = Box::default();
            let mut on = [false; MAX_EQ_BANDS];
            for (i, b) in bands.iter().enumerate() {
                arr[i].set_coefficients(b.coefficients(srf));
                on[i] = b.enabled;
            }
            Proc::Eq(arr, on)
        }
        FilterKind::HighPass { freq, q } => Proc::Single(Biquad::new(Coefficients::new(
            BiquadType::HighPass,
            srf,
            freq,
            q,
            0.0,
        ))),
        FilterKind::LowPass { freq, q } => Proc::Single(Biquad::new(Coefficients::new(
            BiquadType::LowPass,
            srf,
            freq,
            q,
            0.0,
        ))),
        FilterKind::NoiseGate(p) => Proc::Gate(NoiseGate::new(p, sr)),
        FilterKind::Compressor(p) => Proc::Comp(Compressor::new(p, sr)),
        FilterKind::DeEsser(p) => Proc::DeEss(DeEsser::new(p, sr)),
        FilterKind::Limiter(p) => Proc::Lim(Limiter::new(p, sr)),
        FilterKind::NoiseSuppression { amount } => {
            let mut d = crate::denoise::Denoiser::new(sr);
            d.set_amount(amount);
            Proc::Denoise(d)
        }
        FilterKind::VoiceChanger(p) => {
            Proc::Voice(Box::new(crate::voice::VoiceChanger::new(p, sr)))
        }
    }
}

impl FilterChain {
    pub fn new(specs: &[FilterSpec], sample_rate: u32) -> Self {
        Self {
            slots: specs
                .iter()
                .map(|s| Slot {
                    spec: *s,
                    proc: build(&s.kind, sample_rate),
                })
                .collect(),
            sr: sample_rate,
        }
    }

    pub fn empty() -> Self {
        Self {
            slots: Vec::new(),
            sr: 48_000,
        }
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Updates parameters of filter `index` in place, keeping its state.
    /// Returns `false` (and changes nothing) if the index is out of range or the
    /// variant differs — the caller must then rebuild the chain off-thread.
    pub fn update(&mut self, index: usize, spec: FilterSpec) -> bool {
        let sr = self.sr;
        let Some(slot) = self.slots.get_mut(index) else {
            return false;
        };
        if !slot.spec.kind.same_variant(&spec.kind) {
            return false;
        }
        slot.spec = spec;
        let srf = sr as f32;
        match (&mut slot.proc, spec.kind) {
            (Proc::Gain(g), FilterKind::Gain { db }) => *g = db_to_gain(db),
            (Proc::Eq(arr, on), FilterKind::ParametricEq { bands }) => {
                for (i, b) in bands.iter().enumerate() {
                    if b.enabled && !on[i] {
                        arr[i].reset();
                    }
                    arr[i].set_coefficients(b.coefficients(srf));
                    on[i] = b.enabled;
                }
            }
            (Proc::Single(bq), FilterKind::HighPass { freq, q }) => {
                bq.set_coefficients(Coefficients::new(BiquadType::HighPass, srf, freq, q, 0.0))
            }
            (Proc::Single(bq), FilterKind::LowPass { freq, q }) => {
                bq.set_coefficients(Coefficients::new(BiquadType::LowPass, srf, freq, q, 0.0))
            }
            (Proc::Gate(g), FilterKind::NoiseGate(p)) => g.set_params(p),
            (Proc::Comp(c), FilterKind::Compressor(p)) => c.set_params(p),
            (Proc::DeEss(d), FilterKind::DeEsser(p)) => d.set_params(p),
            (Proc::Lim(l), FilterKind::Limiter(p)) => l.set_params(p),
            (Proc::Denoise(d), FilterKind::NoiseSuppression { amount }) => d.set_amount(amount),
            (Proc::Voice(v), FilterKind::VoiceChanger(p)) => v.set_params(p),
            _ => return false,
        }
        true
    }

    /// Largest gain reduction (dB) currently applied by any dynamics processor.
    pub fn gain_reduction_db(&self) -> f32 {
        self.slots
            .iter()
            .filter(|s| s.spec.enabled)
            .map(|s| match &s.proc {
                Proc::Gate(g) => g.gain_reduction_db(),
                Proc::Comp(c) => c.gain_reduction_db(),
                Proc::DeEss(d) => d.gain_reduction_db(),
                Proc::Lim(l) => l.gain_reduction_db(),
                _ => 0.0,
            })
            .fold(0.0, f32::max)
    }

    pub fn process(&mut self, buf: &mut [f32]) {
        for slot in self.slots.iter_mut() {
            if !slot.spec.enabled {
                continue;
            }
            match &mut slot.proc {
                Proc::Gain(g) => {
                    let g = *g;
                    buf.iter_mut().for_each(|s| *s *= g);
                }
                Proc::Eq(arr, on) => {
                    for (bq, enabled) in arr.iter_mut().zip(on.iter()) {
                        if *enabled {
                            bq.process_stereo(buf);
                        }
                    }
                }
                Proc::Single(bq) => bq.process_stereo(buf),
                Proc::Gate(g) => g.process(buf),
                Proc::Comp(c) => c.process(buf),
                Proc::DeEss(d) => d.process(buf),
                Proc::Lim(l) => l.process(buf),
                Proc::Denoise(d) => d.process(buf),
                Proc::Voice(v) => v.process(buf),
            }
        }
    }
}

/// Combined magnitude response (dB) of an EQ band set, for UI curve drawing.
pub fn eq_response_db(bands: &[EqBand], sample_rate: f32, freq: f32) -> f32 {
    bands
        .iter()
        .filter(|b| b.enabled)
        .map(|b| b.coefficients(sample_rate).magnitude_db(sample_rate, freq))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chain_applies_gain_and_skips_disabled() {
        let specs = [
            FilterSpec::new(FilterKind::Gain { db: -6.0206 }),
            FilterSpec {
                enabled: false,
                kind: FilterKind::Gain { db: -40.0 },
            },
        ];
        let mut c = FilterChain::new(&specs, 48_000);
        let mut b = [1.0f32, 1.0];
        c.process(&mut b);
        assert!((b[0] - 0.5).abs() < 1e-3);
    }

    #[test]
    fn update_in_place_requires_same_variant() {
        let mut c = FilterChain::new(&[FilterSpec::new(FilterKind::Gain { db: 0.0 })], 48_000);
        assert!(c.update(0, FilterSpec::new(FilterKind::Gain { db: -6.0 })));
        assert!(!c.update(
            0,
            FilterSpec::new(FilterKind::HighPass {
                freq: 100.0,
                q: 0.7
            })
        ));
        assert!(!c.update(3, FilterSpec::new(FilterKind::Gain { db: 0.0 })));
    }

    #[test]
    fn flat_default_eq_is_transparent_in_passband() {
        let bands = default_eq_bands();
        for f in [200.0, 1000.0, 5000.0] {
            assert!(eq_response_db(&bands, 48_000.0, f).abs() < 0.01);
        }
    }

    #[test]
    fn presets_build_and_stay_finite() {
        for (name, specs) in mic_presets() {
            let mut c = FilterChain::new(&specs, 48_000);
            let mut b: Vec<f32> = (0..9600).map(|i| (i as f32 * 0.01).sin() * 0.3).collect();
            c.process(&mut b);
            assert!(b.iter().all(|s| s.is_finite() && s.abs() <= 1.0), "{name}");
        }
    }

    /// A profile made by somebody else can carry any number.
    #[test]
    fn absurd_parameters_neither_panic_nor_poison_the_sound() {
        const V: [f32; 7] = [f32::MIN, -1e9, -1.0, 0.0, 1e-30, 1e9, f32::MAX];
        let mut kinds = Vec::new();
        for a in V {
            for b in V {
                kinds.extend([
                    FilterKind::Gain { db: a },
                    FilterKind::HighPass { freq: a, q: b },
                    FilterKind::LowPass { freq: a, q: b },
                    FilterKind::NoiseGate(GateParams {
                        threshold_db: a,
                        range_db: b,
                        attack_ms: b,
                        hold_ms: a,
                        release_ms: b,
                    }),
                    FilterKind::Compressor(CompressorParams {
                        threshold_db: a,
                        ratio: b,
                        knee_db: a,
                        attack_ms: b,
                        release_ms: a,
                        makeup_db: b,
                    }),
                    FilterKind::Limiter(LimiterParams {
                        ceiling_db: a,
                        release_ms: b,
                    }),
                    FilterKind::NoiseSuppression { amount: a },
                    FilterKind::VoiceChanger(crate::voice::VoiceParams {
                        pitch_semitones: a,
                        robot_hz: b,
                        mix: a,
                    }),
                    FilterKind::ParametricEq {
                        bands: [EqBand {
                            enabled: true,
                            freq: a,
                            q: b,
                            gain_db: a,
                            ..EqBand::default()
                        }; MAX_EQ_BANDS],
                    },
                ]);
            }
        }
        for kind in kinds {
            let mut c = FilterChain::new(&[FilterSpec::new(kind)], 48_000);
            for _ in 0..4 {
                let mut buf: Vec<f32> = (0..512).map(|i| (i as f32 * 0.1).sin()).collect();
                c.process(&mut buf);
                crate::sanitize(&mut buf);
                assert!(buf.iter().all(|x| x.is_finite()), "{kind:?}");
            }
        }
    }
}
