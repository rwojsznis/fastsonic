# Fastsonic

Fastsonic is a native desktop music player for Navidrome, Gonic and other
self-hosted Subsonic or OpenSubsonic servers. It streams the original files
from your server and decodes them on your computer.

**[Download for macOS, Windows or Linux](https://github.com/rwojsznis/fastsonic/releases)** · [Setup guide](docs/_guide/getting-started.md) · [Documentation](docs/README.md)

![Fastsonic playing an album from Navidrome with the queue open](docs/screenshot.png)

## Getting started

Enter your server URL (such as `https://music.example.net`), username and
password, then click **Connect**. For Cloudflare Access, use
[Extra headers](docs/_reference/how-it-connects.md#extra-headers).

Fastsonic connects directly to one server. There's no separate account,
hosted backend, browser engine or telemetry.

Tested with Navidrome on macOS. The macOS app is signed and notarized.

## Features

- Gapless playback of FLAC, MP3, AAC, ALAC, Vorbis, Opus, WAV and AIFF.
- ReplayGain and a 10-band equalizer with custom presets.
- Library search, pinned favourites, editable playlists and
  [radio mixes](docs/_guide/using-fastsonic.md#radio) picked by your server.
- A [queue](docs/_guide/using-fastsonic.md#queue) you can reorder by dragging
  songs. Fastsonic remembers your place when you quit.
- Synced lyrics from your server or LRCLIB. Click a line to jump to it.
- Background playback, media keys, keyboard shortcuts and a sleep timer.
- [Custom themes](docs/_reference/settings-and-files.md#custom-themes),
  a [mini player with Winamp skins](docs/_guide/winamp.md) and
  [MilkDrop visualizations](docs/_guide/milkdrop.md).

The desktop app plays music on this computer only. It doesn't sync files
for offline listening.

## iOS

[Fastsonic for iOS](https://apps.apple.com/app/fastsonic/id6821304227) is free.
A one-time purchase unlocks offline downloads.

## Development

See the [build requirements](docs/_guide/getting-started.md#install) and
[contribution guide](CONTRIBUTING.md). Demo mode uses sample data and
needs no server.

```sh
cargo run --features demo -- --demo --demo-page playlist:pl1 --demo-show queue
```

The [live tests](src/api/subsonic/live.rs) are skipped by default. To run
them against your own Navidrome server, set `FASTSONIC_TEST_SERVER`,
`FASTSONIC_TEST_USER` and `FASTSONIC_TEST_PASSWORD`.

## Credits

Forked from [Fastpotify](https://github.com/crmne/fastpotify). Built with
[egui](https://github.com/emilk/egui), [Inter](https://rsms.me/inter/),
[Lucide](https://lucide.dev) and [projectM](https://github.com/projectM-visualizer/projectm).

[MIT License](LICENSE)
