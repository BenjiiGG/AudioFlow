# The mixer

![The mixer](images/mixer.png)

Sources are on the left and outputs (*buses*) on the right.

## Channels

Each channel has one source:

| Source | What it is for |
|---|---|
| Input or cable | A microphone, or the end of a virtual cable |
| Whatever plays on… | Everything that sounds on a device |
| Application | A copy of the sound of one program, without cables |
| Soundboard, Player | The sounds and the music of AudioFlow itself |
| Test tone | Checking a route |

Double-click the name to change it. The `⋯` menu has filters, colour, icon, duplicate,
hide, lock and delete.

## Where each channel goes

The letters under *Sends* say who gets the channel. Do not confuse them with the two
buttons under the volume, `M` and `S`, which mute the channel or leave it alone (solo).

- `A` your headphones, `S` your speakers: what **you** hear.
- `M` the virtual microphone: what **other applications** hear.
- `T` the stream: a separate mix, for example for OBS.
- `R` the recording: which channels are saved when you record. It does not start a
  recording.

A bus only sounds outside AudioFlow if it has an output device.

*Routing* shows the same as a table, where each send can also have its own volume,
delay or balance (right-click).

## Not hearing yourself, and others not hearing themselves

- Your microphone is not sent to your headphones. If you turn it on, you will hear
  yourself with a slight delay.
- Do not send the voice chat to the virtual microphone: the others would hear
  themselves. AudioFlow warns you.
- Routes that would create a feedback loop through a virtual cable are blocked.

## Hearing an application twice

Choosing an application as a source gives AudioFlow a **copy**: the application goes on
playing where it was. If that channel also goes to your headphones, you hear it twice.
Choose one:

- Leave the `A` button of the channel off. You hear the application directly, and
  AudioFlow uses its copy for recording or streaming.
- To control its volume from AudioFlow, send the application to a virtual cable: in
  Windows, *Settings → System → Sound → Volume mixer*, choose the cable as its output,
  and use the other end of the cable as the source of the channel.

## Lowering the music when you speak

*Routing → Ducking → Lower the music when I speak*. You can change which channel is
listened to, how much the other goes down and how long it takes to come back.

## Panic

The red button, or `Ctrl+Alt+P`, instantly silences everything that goes out to virtual
microphones and cables. Your headphones are not affected.

## Quick mixer

A small window that stays on top, from the tray menu or with a shortcut. *Pin on top*
keeps the mixer visible while you use the other pages.

## Profiles

A profile keeps channels, outputs, routes, filters and devices. In *Settings →
Profiles* you can create one from a template, duplicate it, share it or import one.
Whoever imports it chooses their own devices, and nothing sounds until they do.
