# Architecture

AudioFlow is a Rust workspace. The interface edits a description of the mixer; a
separate thread turns that description into sound.

## Crates

| Crate | What it does | Depends on |
|---|---|---|
| `audioflow-i18n`, `-i18n-macros` | Texts in several languages, checked when compiling | — |
| `audioflow-dsp` | Filters, meters, resampler and gain ramps that can run on the audio thread | i18n |
| `audioflow-routing` | The graph of inputs, buses and sends, and its validation (cycles, feedback through cables, mix-minus). No audio | dsp |
| `audioflow-config` | Versioned settings, migrations, atomic saving, templates and shared profiles | routing |
| `audioflow-engine` | The engine: device adapters, audio thread, supervisor, recording taps and the simulated backend | config |
| `audioflow-windows` | WASAPI, applications, notifications, keys, tray helpers and Windows voices. The only crate with `unsafe` | engine |
| `audioflow-soundboard` | Decoding, sound voices, music player, MyInstants, and the internal sources that feed the engine | engine |
| `audioflow-recording` | Memory of the last seconds, rules, replay and writing of the tracks | engine |
| `audioflow-editor` | Non-destructive editing document, waveform, processes and export | dsp |
| `audioflow-ui` | The interface, with egui | all |
| `audioflow-app` | The program: options and log | ui |

## The model

```text
Graph { inputs, buses, sends }
Input { source: none | capture | loopback | application | tone, fader, mute, solo, filters… }
Bus   { role: monitor | virtual microphone | stream | record | aux, output, fallback, filters… }
Send  { from, to, gain, pan, pre-fader, mono, delay }
```

- There are no fixed quantities; the limits are only for safety (128 inputs, 64
  buses).
- A **bus is not a Windows device**: it is a mix inside AudioFlow, and it is only heard
  outside if it has an output device.
- Devices are identified by their Windows identifier. The name is used to show them,
  and to find them again when Windows changes the identifier and there is exactly one
  with the same name.
- A device that is missing keeps its place and is reopened when it comes back. The
  output never moves to another device unless the user has chosen a fallback.

## Threads

```text
 interface ──edits──> settings ──snapshot or parameter──> Engine (control)
                                                  │  ▲ retired objects
                                     lock-free    ▼  │ lock-free
                                          [audio thread]
                                      ▲ ring            │ ring
              [capture device thread]─┘                 └─>[render device thread]

 helper threads: open and close devices, list them, decode, record, edit
```

- The audio thread follows the clock of the system and processes blocks of a fixed
  size (256 samples at 48 kHz by default). No device is the master, so the failure of
  one does not stop the rest.
- Every device drifts from that clock. Its adapter has a resampler whose ratio is
  corrected with the level of its ring.
- Opening a device can take seconds with some drivers. It happens on a helper thread
  with a ticket; the result is applied in `Engine::tick()` and discarded if the user
  has changed their mind in the meantime.

## Rules of the audio thread

`GraphRt::process`, `IoTable` and the adapters (`on_frames`, `fill`) must never
allocate or free memory, wait for a lock, write to the log or panic.

- What the thread stops using goes back through a queue and is freed outside. If the
  queue were full it would be leaked and counted, not freed there.
- `ParamChange` and `FilterSpec` are `Copy`, without heap.
- Changes of structure go through `Engine::apply_graph`; values, through
  `Engine::set_param`. The interface applies the same change to its own copy.
- Nothing is sent to a virtual microphone, and no microphone is monitored, by default.
- The simulated backend is used only with `--simulated` or in tests.

## Recording

The engine copies each channel to be recorded into a `TapSlot`, a ring of atomics that
never waits. All taps share one clock, so the tracks stay aligned. The recording
thread empties them into `History` (the last seconds of each channel, in memory), asks
`RuleMachine` whether to start or stop, and writes the sessions: one WAV file per track
and a `sesion.json` that describes them. The interface controls it from `App::logic`,
which also runs with the window closed to the tray.

## Editor

The original samples are never modified. A document is a list of pieces of the original
with gains and fades, so undoing is cheap. Long processes run in the background and can
be cancelled; the waveform is drawn from peaks at several scales.

## Interface

- With the window hidden, egui does not call `App::ui`. Shortcuts, the tray, saving and
  recording live in `App::logic`.
- Private listening uses `preview::play`, which goes straight to the monitoring output
  and never through the soundboard.
- Some emoji are not in the fonts of egui and are drawn as squares.
  `widgets::safe_icon` replaces the ones that come from saved settings.

## Settings

`config.json` has a version. Older files are migrated and a copy of the previous one is
kept. It is written to a temporary file and renamed, with a backup of the last valid
version; a damaged file is set aside, never deleted.

## Why

| Decision | Reason |
|---|---|
| The `windows` crate directly | Full control of WASAPI: application capture, small periods, identifiers |
| The clock of the system, not of a device | One device cannot drag the rest |
| Own resampler | Continuous ratio and no allocations; a better one for fixed conversions is pending |
| Stereo inside | Covers nearly every use and keeps the thread simple |
| Texts in Spanish in the source | It is the language of the project, and a missing translation is visible instead of empty |
