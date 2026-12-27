# Recording

![A rule for automatic recording](images/recordings-rules.png)

Each channel is saved in its own WAV file, so that later you can turn down the music or
remove your voice. **Nothing is recorded until you ask for it.** While recording, the
window and the icon next to the clock show it.

> Recording other people may need their permission. Ask first.

## By hand

1. In the mixer, turn on the `R` under *Sends* in the channels you want.
2. *Recordings → Record now*. You can also pause, add markers and stop, with buttons or
   with [shortcuts](shortcuts.md).

## Automatically

A **rule** says what to listen to and what to save. For example: *when there is sound in
Voice chat for more than 2 seconds, record Voice chat and Microphone on separate tracks,
with the previous 10 seconds, and end after 5 minutes of silence.*

It can start when:

| Condition | What it really detects |
|---|---|
| A channel has sound | Any sound, also a long notification |
| A voice is heard on a channel | Something that sounds like speech, also in a video |
| A program is open | That it is open, even if nobody speaks |
| A device is connected | That Windows sees it |

Discord does not let other programs know whether you are in a call, so no rule can
promise that. *A channel has sound* on the channel that captures Discord is the closest.

Every rule starts turned off. The first time you turn one on, AudioFlow explains what it
will keep. If you stop a recording by hand, the rule does not start again with the same
activity.

## After it happened: Replay Buffer

While it is on, AudioFlow remembers the last seconds (up to 15 minutes) of the channels
you choose. Press the shortcut and they are saved. Until then they are only in memory,
and the oldest are erased as new ones arrive.

## Space

One hour is about 345 MB per track, or 690 MB in stereo. When the recordings exceed the
maximum you set, the oldest are deleted, except the ones marked *Always keep*. If the
disk is running out, recording stops and what was recorded is saved.

## Where they are

In `Music\AudioFlow Recordings`, one folder for each session, with normal WAV files that
any program can open. You can choose another folder in *Recordings → Settings*.
