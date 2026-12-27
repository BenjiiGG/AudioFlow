# Virtual cables

For Discord, OBS, Zoom or a game to receive your mix, Windows needs a device that they
can choose as a microphone. A normal program cannot create one: a driver has to. That
is what a **virtual cable** is.

A cable has two ends. What is played into its **Input** comes out of its **Output**:

```text
AudioFlow → CABLE Input  ══════  CABLE Output → Discord
```

## Getting one

AudioFlow does not include any. *Devices → Virtual cables: add more* shows the ones it
knows and which are installed.

For the free ones of [VB-Audio](https://vb-audio.com/Cable/), it can download the
official installer, check its digital signature and open it. That installer asks for
administrator permission, and Windows must be restarted afterwards. The others are
obtained from their official pages. Each one has its own licence, and VB-CABLE is
donationware: consider supporting its author.

## Connecting it

1. In the mixer, choose the **Input** end as the output of the *Virtual microphone* bus.
2. Turn on the `M` under *Sends* in the channels that the others should hear: usually your
   microphone and perhaps the soundboard.
3. In the other application, choose the **Output** end as the microphone.
4. Check it in *Home*: it says whether your microphone has signal, whether it is sent
   and whether it reaches the cable.

Set both ends to **48000 Hz** in the Windows sound settings. If they differ, the cable
delivers the sound in bursts and the latency goes up.

## Several cables

One cable carries one mix. With two you can give Discord your voice, and OBS your voice
and the game. *Settings → Advanced mode* and *+ Bus* let you add as many outputs as you
have cables.

## Avoiding surprises

- Do not send to a cable the sound that comes from the same cable: AudioFlow blocks it.
- Close the applications that you are not using: any of them can listen to the cable.
- While something is being sent, the output shows *ON AIR*. **PANIC** cuts it.
