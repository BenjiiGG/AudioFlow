# Troubleshooting

## I hear nothing

1. In the **Mixer**, does the meter of the channel move? If not, look at its source:
   the chip under it says whether the device is active, missing or waiting.
2. Is the letter of your headphones (`A`) on under *Sends* in that channel?
3. Does the *Headphones* output have a device, and is it the right one?
4. Did you press **PANIC**? It only cuts what goes to other applications; press
   *Turn virtual sends back on* to undo it.

## Discord, OBS or Zoom do not hear me

1. The microphone channel needs the `M` under *Sends* on (the other `M`, next to `S`, mutes
   the channel), and the *Virtual microphone* output
   needs a cable: the end called **Input**.
2. In the other application, choose the end called **Output** as the microphone.
3. *Home* checks the three steps: microphone with signal, sent to the cable, signal
   reaching the cable.
4. Turn off the noise suppression of one of the two programs: both at once make the
   voice sound as if it were under water.

## The others hear themselves

The voice chat is being sent to the virtual microphone. Turn off the `M` under
*Sends* in that channel. AudioFlow warns about this in *Routing*.

## I hear myself with an echo

- Turn off the `A` under *Sends* in your microphone.
- Look for *Listen to this device* in the Windows properties of the microphone and
  turn it off.
- With speakers, your microphone picks up what they play. Use headphones.

## An application is heard twice

See [the mixer guide](docs/mixer.md#hearing-an-application-twice).

## Clicks, cuts or a robotic voice

1. *Diagnostics* shows the underruns of each device. If one grows, that is the one.
2. Set both ends of each virtual cable to **48000 Hz** in the Windows sound settings.
   *Devices* warns when they differ.
3. *Settings → Audio engine*: increase the initial margin or the internal block.
4. On a laptop, use the high-performance power mode while you stream.

## A Bluetooth headset sounds bad

When its microphone is used, Windows switches it to the call profile, with much lower
quality. Use another microphone and keep the headset only for listening.

## The application I want is not in the list

It appears when it has opened audio: play something in it. If it runs as administrator,
Windows may not allow capturing it.

## A device disappeared

Its place in the mixer is kept, in red, and it comes back on its own when Windows sees
it again. AudioFlow never moves the sound to another device unless you have chosen a
fallback for that output (*Settings → Advanced mode*).

## A shortcut does not work

Another program may be using it: *Settings* says so next to the shortcut. Keys without
Ctrl or Alt stop typing in other programs while *Keys on* is active in the soundboard.

## AudioFlow does not start, or the settings are damaged

- It may already be open in the system tray, sometimes under the `^` arrow.
- If the settings cannot be read, the backup copy is used and the damaged file is kept
  next to it. Nothing is deleted.
- To start from zero without losing anything, close AudioFlow and rename
  `%APPDATA%\AudioFlow\AudioFlow\config`.

## Asking for help

Open an issue with the *Problem* template and paste the text of *Diagnostics → Copy
report*. It has no names of devices, applications, profiles or folders.
