# Filters

![Filters of a microphone](images/filters.png)

Every channel and every output has its own chain. The sound goes through it from top to
bottom, and the changes are heard without cuts.

## Starting point

*Microphone presets* replaces the chain with one ready to be adjusted: natural voice,
gaming, podcast, streaming, noisy room and others. They are moderate on purpose.

## The filters

| Filter | What for |
|---|---|
| High pass | Removes rumble, bumps on the table and air conditioning. 80–100 Hz for a voice |
| Noise suppression | Removes constant noise with a small neural network (RNNoise). Adds 10 ms and needs the engine at 48000 Hz |
| Noise gate | Closes the channel when you do not speak |
| Parametric equalizer | Up to 8 bands that you can drag on the curve |
| Compressor | Brings loud and quiet closer |
| De-esser | Softens the *s* sounds. Put it after the compressor |
| Limiter | Never lets it exceed a level. The last one |
| Gain | Raises or lowers before the next filter |
| Low pass | Removes highs, for example for a radio effect |
| Voice changer | Pitch and robot. Adds about 40 ms |

A usual order for a voice: high pass → noise suppression → equalizer → compressor →
de-esser → limiter.

## Advice

- If the other program also suppresses noise, turn it off in one of the two.
- If the gate cuts the end of words, lower its threshold or lengthen the release.
- If the de-esser makes you lisp, reduce its attenuation or raise its threshold.
- *Gain reduction* shows how much the compressor, the gate and the limiter are lowering
  right now. More than 6–8 dB all the time is usually too much.
