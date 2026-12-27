# Editor

![The editor with a recording of three tracks](images/editor-session.png)

It opens recordings, sounds of the soundboard and audio files. **The original does not
change**: you save the result wherever you want.

## Selecting

Drag on the waveform. Drag the edges to adjust them, Shift + click to extend, and
double-click to select the piece between two splits. The start, the end and the length
can also be typed.

The mouse wheel zooms under the pointer; with Shift, it scrolls.

## Cutting

Cut, copy, paste and delete affect every track, so that they stay in sync. *Keep* leaves
only the selection. *Split* marks where a piece starts and ends; on export, each piece
can go to its own file.

The joins are smoothed so that they do not click.

## Improving

The *Sound* menu works on the selection, or on everything, in the tracks checked on the
left:

- Gain, normalize, fade in and fade out.
- Speed and pitch, together or separately.
- Reverse, silence and insert silence.
- **Remove silences**: shows in red what would be removed before doing it.

Everything can be undone, up to 200 steps.

## Saving

- *Save to the soundboard* adds the selection as a sound.
- *Export* writes WAV files of 16, 24 or 32 bits: the mix, each track or each piece.
- *Overwrite the original* asks first, and offers to keep a copy.

## Keys

| Key | Action |
|---|---|
| Space | Play or stop, only in your headphones |
| L | Loop |
| Ctrl+X, C, V · Del | Cut, copy, paste · delete |
| Ctrl+T | Keep the selection |
| S · Ctrl+J | Split · join |
| M | Marker |
| Ctrl+Z · Ctrl+Y | Undo · redo |
| ← → | Move the cursor; with Shift, select |

The complete list is in *Options → Keyboard shortcuts*.
