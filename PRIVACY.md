# Privacy

AudioFlow processes audio on your computer. It has no account, no telemetry, no
advertising and no server of its own.

## What it never does on its own

- It does not record. Recording by hand, automatic rules and the Replay Buffer are
  all off until you turn them on, and the first time it explains what will be kept.
- It does not send your microphone anywhere. The virtual microphone needs a cable
  that you choose, and your voice is not played back to you by default.
- It does not connect to the Internet.

## When it does connect

Only after you press something, and only to these places:

| What you do | It connects to | What they receive |
|---|---|---|
| Browse, play or add sounds in *Soundboard → Browse MyInstants* | `www.myinstants.com` | Your IP address, what you search for and the program name and version |
| Press *Download and install* for a virtual cable | `download.vb-audio.com` | Your IP address, as with any download |
| Press a link to an official page | Your browser opens it | Whatever your browser sends |

There is no automatic check for updates.

## What it stores, and where

| What | Where (normal installation) |
|---|---|
| Settings, profiles and a backup copy | `%APPDATA%\AudioFlow\AudioFlow\config` |
| Sounds you generate, record or download | `%APPDATA%\AudioFlow\AudioFlow\sounds` |
| Position of the window | `%APPDATA%\AudioFlow\data` |
| Log of technical events (the current file and the previous one; it changes to a new one after 2 MB) | `%LOCALAPPDATA%\AudioFlow\AudioFlow\data\logs` |
| Recordings | `Music\AudioFlow Recordings`, or the folder you choose |

The folder names appear in Spanish if that was the language when they were created.
The portable version keeps all of it in the `data` folder next to the program.

The settings and the log contain the names of your audio devices, of the
applications you chose as sources and paths to your sounds. They stay on your
computer. Read them before giving them to somebody.

The Replay Buffer and the *previous seconds* of a rule live only in memory. They
never reach the disk unless you save them, and *Clear* erases them.

## What you can share safely

- **A profile** (*Settings → Profiles → Share*) has channels, routes, volumes and
  filters. It has no devices, folders, sounds, recordings or shortcuts. It does
  keep the channel names and the file name of the applications they capture, and
  shows them to you before saving.
- **The diagnostic report** (*Diagnostics → Copy report*) has versions, formats and
  counters, without names of devices, applications, profiles or folders. You can
  read it before copying it.

## Recording other people

Recording a conversation may need the permission of everyone in it, depending on
where you and they are. AudioFlow reminds you, but asking is your responsibility.

## Deleting everything

Uninstall it and tick *Delete my settings and sounds*. Recordings are never deleted
by the uninstaller: they are normal WAV files in your Music folder.
