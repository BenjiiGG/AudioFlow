# AudioFlow

**An audio mixer for Windows.** It brings together your microphone, your
applications and your sounds, and you decide where each one goes: your
headphones, Discord or OBS, a recording, or several of them at once.

*[Leer en español](README.es.md)*

![The mixer, with a microphone, a game, voice chat, music and a soundboard](docs/images/mixer.png)

> **Status: first public version.** It is developed and tested on Windows 11.
> See [what is not verified yet](ROADMAP.md#not-verified-yet) before relying on it
> for something important.

## What it does

- **Mixer** with as many channels and outputs as you need. A channel can be a
  microphone, one application, everything that plays on a device, the soundboard
  or the music player. → [guide](docs/mixer.md)
- **Virtual microphone** through a virtual cable: other people hear your mix,
  not only your voice. → [guide](docs/virtual-cables.md)
- **Filters** in real time: noise suppression, equalizer, gate, compressor,
  de-esser, limiter and voice changer. → [guide](docs/filters.md)
- **Soundboard** with keys that work inside games, text to speech and your own
  recordings. → [guide](docs/soundboard.md)
- **Multitrack recording**: by hand, automatically when *you* define a rule, or
  after the fact with the Replay Buffer. All of it is off until you turn it on.
  → [guide](docs/recording.md)
- **Audio editor** for trimming, cleaning and exporting. → [guide](docs/editor.md)
- **Profiles** for games, streaming, podcasts or meetings, which you can share
  without your devices or anything personal.
- English and Spanish.

AudioFlow works without an account and without a connection, and it sends no
usage data to anyone. → [Privacy](PRIVACY.md)

## Install

You need 64-bit Windows 10 (2004 or later) or Windows 11.

1. Download one of these from the Releases page of this repository:
   - `audioflow-<version>-windows-x64-setup.exe` installs it for your user,
     without administrator rights.
   - `audioflow-<version>-windows-x64-portable.zip` keeps everything in its own
     folder. Unzip it and open `audioflow.exe`.
2. Optional but recommended: check the download against `SHA256SUMS.txt`.

   ```powershell
   Get-FileHash .\audioflow-<version>-windows-x64-setup.exe -Algorithm SHA256
   ```

3. The programs are not signed with a certificate yet, so Windows SmartScreen may
   say that the publisher is unknown. Only go on if the checksum matches.

Updating is installing the new version on top: your settings, sounds and
recordings stay. Uninstalling keeps them too unless you ask to delete the
settings; recordings are never deleted.

## First five minutes

1. The assistant asks what you will use it for, and for your microphone and
   headphones. You can skip it and open it again from Home or Settings.
2. Nothing goes to other applications until you choose a **virtual cable**. If you
   want Discord to receive your mix, see the
   [virtual cable guide](docs/virtual-cables.md).
3. In the **Mixer**, the letter buttons under each channel say where it goes. Your
   microphone is not sent to your headphones, because you would hear an echo.
4. The red **PANIC** button (or `Ctrl+Alt+P`) instantly cuts everything that goes
   out to other applications.
5. Closing the window leaves AudioFlow in the system tray. To quit, right-click
   the icon → *Quit completely*.

Something does not sound right? → [Troubleshooting](TROUBLESHOOTING.md)

## Documentation

| | |
|---|---|
| Guides | [Mixer](docs/mixer.md) · [Virtual cables](docs/virtual-cables.md) · [Filters](docs/filters.md) · [Soundboard](docs/soundboard.md) · [Recording](docs/recording.md) · [Editor](docs/editor.md) · [Shortcuts](docs/shortcuts.md) |
| Help | [Troubleshooting](TROUBLESHOOTING.md) · [Privacy](PRIVACY.md) · [Security](SECURITY.md) |
| Development | [Building](BUILDING.md) · [Architecture](ARCHITECTURE.md) · [Contributing](CONTRIBUTING.md) · [Roadmap](ROADMAP.md) · [Changelog](CHANGELOG.md) |

## Licence

AudioFlow is available under the [MIT licence](LICENSE-MIT) or the
[Apache License 2.0](LICENSE-APACHE), at your option. The libraries it uses have
their own: see [third-party notices](THIRD_PARTY_NOTICES.md).

AudioFlow is not affiliated with Discord, OBS, VB-Audio, MyInstants or any other
product named here. Their names belong to their owners.
