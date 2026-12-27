# Roadmap

This is a list of intentions, not of promises or dates.

## Not verified yet

Said plainly so that nobody finds out in the middle of a stream:

- Windows 10: it should work from version 2004, but it has only been used on
  Windows 11.
- Unplugging and plugging back real USB and Bluetooth headphones. It is covered by tests
  with simulated devices.
- Suspending the computer while it is mixing. The engine is prepared for it, but there is
  no test.
- Long sessions (several hours) on many different sound cards.
- Screen readers and complete use with the keyboard only.
- Windows on ARM.

## Known limits

- Capturing an application gives a copy: the application also keeps playing through
  its own output. See [how to avoid hearing it twice](docs/mixer.md#hearing-an-application-twice).
- Cables whose two ends use different sample rates deliver audio in bursts, which
  adds latency. AudioFlow warns about it.
- WASAPI shared mode only; no ASIO and no exclusive mode.
- Discord does not let other programs know who is in a call. The rules detect sound
  or voice, not calls.

## Next

In this order, because of what they give for what they cost:

| Idea | What for | Difficulty | Effect on performance |
|---|---|---|---|
| Profile that changes with the running application | Start the game and have its mix ready | Low | None: it is checked in the background |
| Destination for each sound of the soundboard | Alerts only for you, jokes for everyone | Medium | One more internal source for each destination |
| Spectrum analyser in the equalizer | See what to cut | Medium | Only while it is on screen |
| Backup and restore of everything in one file | Change computer | Low | None |
| Export to FLAC and Ogg | Smaller files | Medium | None while mixing |
| Clip library with search and duplicates | Find old pieces | Medium | None |
| Formants independent of pitch | More natural voice changer | High | More load on that filter |
| Stream Deck and local remote control | Buttons outside the keyboard | High | Needs a local connection, off by default and with a key |

## Exploring

Without any commitment: signed programs, updates that check a signature, plugins in a
separate process, and an own driver so that no external cable is needed.
