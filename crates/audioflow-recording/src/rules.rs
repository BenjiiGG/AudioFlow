//! Decides when an automatic rule starts, pauses and ends. No audio, files or
//! clocks here: time is the recorder's timeline in frames, so everything can be
//! tested without waiting.

use audioflow_config::{Condition, Detection, Logic, RecordingRule};

/// After the user stops a session, silence needed before the rule may start
/// another one (if its own silence time is not shorter).
const REARM_S: f32 = 30.0;
/// How long ago a channel may have been active to count as active together with
/// the other conditions of a rule that has not started yet.
const RECENT_S: f32 = 5.0;

/// One analysed slice of a channel.
#[derive(Debug, Clone, Copy)]
pub struct Slice {
    /// End of the slice.
    pub to: u64,
    pub frames: u64,
    /// Peak level in dBFS.
    pub db: f32,
    /// Probability of speech, 0..1.
    pub voice: f32,
}

/// Activity of one channel for one condition.
#[derive(Debug, Clone)]
pub struct Detector {
    cfg: Detection,
    voice: bool,
    /// Seconds of activity counted so far.
    counted: f32,
    start: u64,
    active: bool,
    last_loud: u64,
}

impl Detector {
    pub fn new(cfg: Detection, voice: bool) -> Self {
        Self {
            cfg,
            voice,
            counted: 0.0,
            start: 0,
            active: false,
            last_loud: 0,
        }
    }

    pub fn feed(&mut self, s: Slice, rate: u32) {
        let dt = s.frames as f32 / rate as f32;
        let sure = 0.95 - 0.55 * self.cfg.sensitivity;
        let speaks = |k: f32| !self.voice || s.voice >= sure * k;
        if self.active {
            if s.db >= self.cfg.exit_db && speaks(0.6) {
                self.last_loud = s.to;
            }
            return;
        }
        if s.db >= self.cfg.threshold_db && speaks(1.0) {
            if self.counted <= 0.0 {
                self.start = s.to - s.frames;
            }
            self.counted += dt;
            // Strictly more than the time asked for.
            if self.counted > self.cfg.min_active_s + 1e-3 {
                self.active = true;
                self.last_loud = s.to;
            }
        } else if self.counted > 0.0 {
            // Pauses between words take time away; a lone notification fades out.
            let loss = if self.voice {
                0.5
            } else {
                4.0 * (1.0 / 16.0_f32).powf(self.cfg.sensitivity)
            };
            self.counted = (self.counted - dt * loss).max(0.0);
        }
    }

    fn is_on(&self, now: u64, hold: u64) -> bool {
        self.active && now.saturating_sub(self.last_loud) < hold
    }

    fn reset(&mut self) {
        self.active = false;
        self.counted = 0.0;
    }

    /// 0..1 of the activity needed to start.
    pub fn progress(&self) -> f32 {
        if self.active {
            1.0
        } else {
            (self.counted / self.cfg.min_active_s.max(0.02)).min(1.0)
        }
    }
}

#[derive(Debug, Clone)]
enum Cond {
    Flag { on: bool, since: u64 },
    Activity(Detector),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RuleEvent {
    /// Start a session with the audio from this frame on.
    Start {
        from: u64,
    },
    Pause,
    /// Continue with the audio from this frame on.
    Resume {
        from: u64,
    },
    Finish,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum RuleState {
    #[default]
    Off,
    Suspended,
    /// A channel the rule needs does not exist in this profile.
    Incomplete,
    Waiting,
    /// Activity is being counted (0..1).
    Detecting(f32),
    Recording,
    Paused,
    /// The rule no longer applies; recording the final margin.
    Ending,
    /// Stopped by the user: waits until the activity ends to be ready again.
    Stopped,
    /// Not enough disk space.
    NoSpace,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Phase {
    Idle,
    Recording { off_at: Option<u64>, paused: bool },
}

#[derive(Debug, Clone)]
pub struct RuleMachine {
    pub rule: RecordingRule,
    conds: Vec<Cond>,
    phase: Phase,
    blocked: bool,
}

impl RuleMachine {
    pub fn new(rule: RecordingRule) -> Self {
        let conds = rule
            .conditions
            .iter()
            .map(|c| match c {
                Condition::AppRunning { .. } | Condition::Device { .. } => Cond::Flag {
                    on: false,
                    since: 0,
                },
                Condition::Audio { detect, .. } => Cond::Activity(Detector::new(*detect, false)),
                Condition::Voice { detect, .. } => Cond::Activity(Detector::new(*detect, true)),
            })
            .collect();
        Self {
            rule,
            conds,
            phase: Phase::Idle,
            blocked: false,
        }
    }

    pub fn set_flag(&mut self, cond: usize, value: bool, now: u64) {
        if let Some(Cond::Flag { on, since }) = self.conds.get_mut(cond) {
            if value && !*on {
                *since = now;
            }
            *on = value;
        }
    }

    pub fn feed(&mut self, cond: usize, s: Slice, rate: u32) {
        if let Some(Cond::Activity(d)) = self.conds.get_mut(cond) {
            d.feed(s, rate);
        }
    }

    fn holds(&self, now: u64, hold: u64) -> bool {
        let on = |c: &Cond| match c {
            Cond::Flag { on, .. } => *on,
            Cond::Activity(d) => d.is_on(now, hold),
        };
        match self.rule.logic {
            _ if self.conds.is_empty() => false,
            Logic::All => self.conds.iter().all(on),
            Logic::Any => self.conds.iter().any(on),
        }
    }

    /// When the current activity began.
    fn began(&self, now: u64, hold: u64) -> u64 {
        let starts = self.conds.iter().filter_map(|c| match c {
            Cond::Flag { on, since } => on.then_some(*since),
            Cond::Activity(d) => d.is_on(now, hold).then_some(d.start),
        });
        match self.rule.logic {
            Logic::All => starts.max(),
            Logic::Any => starts.min(),
        }
        .unwrap_or(now)
    }

    pub fn is_recording(&self) -> bool {
        matches!(self.phase, Phase::Recording { .. })
    }

    /// The user stopped the session: do not start again with the same activity.
    pub fn block(&mut self) {
        self.phase = Phase::Idle;
        self.blocked = true;
    }

    pub fn rearm(&mut self) {
        self.blocked = false;
        self.reset();
    }

    /// Back to waiting, forgetting the activity seen so far.
    pub fn reset(&mut self) {
        self.phase = Phase::Idle;
        for c in &mut self.conds {
            if let Cond::Activity(d) = c {
                d.reset();
            }
        }
    }

    pub fn step(&mut self, now: u64, rate: u32) -> Option<RuleEvent> {
        let fr = |s: f32| (f64::from(s) * f64::from(rate)) as u64;
        let r = &self.rule;
        let (silence, pre, post) = (fr(r.silence_s), fr(r.pre_s), fr(r.post_s));
        let pause = if r.pause_after_s > 0.0 {
            fr(r.pause_after_s)
        } else {
            u64::MAX
        };
        let hold = match (self.phase, self.blocked) {
            (Phase::Recording { .. }, _) => silence,
            (_, true) => silence.min(fr(REARM_S)),
            (_, false) => silence.min(fr(RECENT_S)),
        };
        let on = self.holds(now, hold);
        let event = match self.phase {
            Phase::Idle if self.blocked => {
                self.blocked = on;
                None
            }
            Phase::Idle if on => {
                let from = self.began(now, hold).saturating_sub(pre);
                self.phase = Phase::Recording {
                    off_at: None,
                    paused: false,
                };
                Some(RuleEvent::Start { from })
            }
            Phase::Idle => None,
            Phase::Recording { paused, .. } if on => {
                let quiet = !self.holds(now, pause.min(silence));
                self.phase = Phase::Recording {
                    off_at: None,
                    paused: quiet,
                };
                match (paused, quiet) {
                    (false, true) => Some(RuleEvent::Pause),
                    (true, false) => Some(RuleEvent::Resume {
                        from: now.saturating_sub(pre.max(fr(0.3))),
                    }),
                    _ => None,
                }
            }
            Phase::Recording { off_at, paused } => {
                let at = off_at.unwrap_or(now);
                if now >= at + post || paused {
                    self.reset();
                    Some(RuleEvent::Finish)
                } else {
                    self.phase = Phase::Recording {
                        off_at: Some(at),
                        paused,
                    };
                    None
                }
            }
        };
        // Old activity must not count for a later start.
        for c in &mut self.conds {
            if let Cond::Activity(d) = c {
                if d.active && !d.is_on(now, hold) {
                    d.reset();
                }
            }
        }
        event
    }

    pub fn state(&self) -> RuleState {
        match self.phase {
            _ if self.blocked => RuleState::Stopped,
            Phase::Recording { paused: true, .. } => RuleState::Paused,
            Phase::Recording {
                off_at: Some(_), ..
            } => RuleState::Ending,
            Phase::Recording { .. } => RuleState::Recording,
            Phase::Idle => {
                let p = self
                    .conds
                    .iter()
                    .filter_map(|c| match c {
                        Cond::Activity(d) => Some(d.progress()),
                        Cond::Flag { .. } => None,
                    })
                    .fold(0.0, f32::max);
                if p > 0.0 {
                    RuleState::Detecting(p)
                } else {
                    RuleState::Waiting
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use audioflow_config::ChannelRef;

    const RATE: u32 = 1_000;

    struct Sim {
        m: RuleMachine,
        now: u64,
        log: Vec<(f32, RuleEvent)>,
    }

    impl Sim {
        fn new(rule: RecordingRule) -> Self {
            Self {
                m: RuleMachine::new(rule),
                now: 0,
                log: Vec::new(),
            }
        }

        /// `levels[i]` feeds condition `i` for `secs`.
        fn run(&mut self, secs: f32, levels: &[(f32, f32)]) {
            let end = self.now + (secs * RATE as f32) as u64;
            while self.now < end {
                self.now += 10;
                for (i, (db, voice)) in levels.iter().enumerate() {
                    self.m.feed(
                        i,
                        Slice {
                            to: self.now,
                            frames: 10,
                            db: *db,
                            voice: *voice,
                        },
                        RATE,
                    );
                }
                if self.now.is_multiple_of(100) {
                    if let Some(e) = self.m.step(self.now, RATE) {
                        self.log.push((self.now as f32 / RATE as f32, e));
                    }
                }
            }
        }
    }

    fn audio() -> Condition {
        Condition::Audio {
            channel: ChannelRef::default(),
            detect: Detection::default(),
        }
    }

    fn rule(conditions: Vec<Condition>) -> RecordingRule {
        RecordingRule {
            conditions,
            pre_s: 10.0,
            silence_s: 300.0,
            ..RecordingRule::default()
        }
    }

    const LOUD: (f32, f32) = (-20.0, 0.0);
    const QUIET: (f32, f32) = (-80.0, 0.0);

    #[test]
    fn starts_after_two_seconds_and_ends_after_five_minutes_of_silence() {
        let mut s = Sim::new(rule(vec![audio()]));
        s.run(30.0, &[QUIET]);
        // Notifications: under two seconds, and never two of them added up.
        for _ in 0..5 {
            s.run(1.5, &[LOUD]);
            s.run(8.0, &[QUIET]);
        }
        s.run(2.0, &[LOUD]);
        assert!(s.log.is_empty(), "exactly two seconds is not more than two");
        s.run(8.0, &[QUIET]);
        let begin = s.now;
        s.run(4.0, &[LOUD]);
        assert_eq!(s.log.len(), 1);
        assert_eq!(
            s.log[0].1,
            RuleEvent::Start {
                from: begin - 10 * RATE as u64
            },
            "ten seconds before the activity began, not before it was confirmed"
        );
        s.run(299.0, &[QUIET]);
        s.run(1.0, &[LOUD]);
        assert_eq!(s.log.len(), 1, "somebody spoke: five more minutes");
        let quiet = s.now as f32 / RATE as f32;
        s.run(310.0, &[QUIET]);
        assert_eq!(s.log.len(), 2);
        assert_eq!(s.log[1].1, RuleEvent::Finish);
        assert!((s.log[1].0 - quiet - 300.0).abs() < 0.2);
        assert_eq!(s.m.state(), RuleState::Waiting);
    }

    #[test]
    fn hysteresis_pause_margin_and_resume() {
        let mut r = rule(vec![audio()]);
        r.pause_after_s = 5.0;
        r.silence_s = 20.0;
        r.pre_s = 1.0;
        r.post_s = 3.0;
        let mut s = Sim::new(r);
        s.run(3.0, &[LOUD]);
        s.run(30.0, &[(-48.0, 0.0)]);
        assert_eq!(s.log.len(), 1, "between exit and entry it keeps going");
        s.run(6.0, &[QUIET]);
        assert_eq!(s.log.last().map(|e| e.1), Some(RuleEvent::Pause));
        assert_eq!(s.m.state(), RuleState::Paused);
        s.run(0.2, &[LOUD]);
        let from = s.now - 100 - RATE as u64;
        assert_eq!(s.log.last().map(|e| e.1), Some(RuleEvent::Resume { from }));
        s.run(30.0, &[QUIET]);
        let kinds: Vec<_> = s.log.iter().skip(3).map(|e| e.1).collect();
        assert_eq!(kinds, [RuleEvent::Pause, RuleEvent::Finish]);
    }

    #[test]
    fn margin_after_the_app_closes_and_return_within_it() {
        let mut r = rule(vec![Condition::AppRunning {
            exe: "a.exe".into(),
        }]);
        r.post_s = 5.0;
        r.pre_s = 0.0;
        let mut s = Sim::new(r);
        s.m.set_flag(0, true, 0);
        s.run(1.0, &[]);
        assert!(matches!(s.log[..], [(_, RuleEvent::Start { from: 0 })]));
        s.m.set_flag(0, false, s.now);
        s.run(3.0, &[]);
        assert_eq!(s.m.state(), RuleState::Ending);
        s.m.set_flag(0, true, s.now);
        s.run(3.0, &[]);
        assert_eq!(s.m.state(), RuleState::Recording);
        s.m.set_flag(0, false, s.now);
        s.run(6.0, &[]);
        assert_eq!(s.log.last().map(|e| e.1), Some(RuleEvent::Finish));
    }

    #[test]
    fn stopping_by_hand_does_not_restart_until_the_activity_ends() {
        let mut s = Sim::new(rule(vec![audio()]));
        s.run(5.0, &[LOUD]);
        s.m.block();
        s.run(60.0, &[LOUD]);
        s.run(20.0, &[QUIET]);
        s.run(5.0, &[LOUD]);
        assert_eq!(s.log.len(), 1);
        assert_eq!(s.m.state(), RuleState::Stopped);
        s.run(31.0, &[QUIET]);
        assert_eq!(s.m.state(), RuleState::Waiting);
        s.run(5.0, &[LOUD]);
        assert_eq!(s.log.len(), 2);
        // Or at once, if the user asks.
        s.m.block();
        s.m.rearm();
        s.run(3.0, &[LOUD]);
        assert_eq!(s.log.len(), 3);
    }

    #[test]
    fn combined_conditions_all_and_any() {
        let app = Condition::AppRunning {
            exe: "a.exe".into(),
        };
        let mut s = Sim::new(rule(vec![app.clone(), audio()]));
        s.run(5.0, &[LOUD, LOUD]);
        s.run(60.0, &[QUIET, QUIET]);
        assert!(s.log.is_empty(), "the app is not running");
        s.m.set_flag(0, true, s.now);
        s.run(10.0, &[QUIET, QUIET]);
        assert!(s.log.is_empty(), "old activity does not count");
        let begin = s.now;
        s.run(3.0, &[LOUD, LOUD]);
        assert_eq!(
            s.log[0].1,
            RuleEvent::Start {
                from: begin - 10_000
            }
        );
        s.m.set_flag(0, false, s.now);
        s.run(0.2, &[LOUD, LOUD]);
        assert_eq!(s.log.last().map(|e| e.1), Some(RuleEvent::Finish));

        let mut r = rule(vec![app, audio()]);
        r.logic = Logic::Any;
        let mut s = Sim::new(r);
        s.run(3.0, &[QUIET, LOUD]);
        assert_eq!(s.log.len(), 1);
        assert!(!RuleMachine::new(rule(vec![])).holds(0, 10));
    }

    #[test]
    fn voice_needs_speech_and_sensitivity_tolerates_pauses() {
        let detect = Detection::default();
        let voice = Condition::Voice {
            channel: ChannelRef::default(),
            detect,
        };
        let mut s = Sim::new(rule(vec![voice]));
        s.run(30.0, &[(-10.0, 0.1)]);
        assert!(s.log.is_empty(), "loud but not speech");
        s.run(3.0, &[(-30.0, 0.95)]);
        assert_eq!(s.log.len(), 1);

        // Broken speech: 0.4 s on, 0.4 s off.
        let count = |sensitivity: f32| {
            let mut s = Sim::new(rule(vec![Condition::Audio {
                channel: ChannelRef::default(),
                detect: Detection {
                    sensitivity,
                    ..detect
                },
            }]));
            for _ in 0..20 {
                s.run(0.4, &[LOUD]);
                s.run(0.4, &[QUIET]);
            }
            s.log.len()
        };
        assert_eq!(count(0.0), 0);
        assert_eq!(count(1.0), 1);
    }
}
