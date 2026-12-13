# Fastsonic

> [!NOTE] 
> **tl;dr:** fork of [Fastpotify](https://github.com/crmne/fastpotify) modified for self-hosted music servers. Should work with Subsonic/OpenSubsonic to Navidrome, Gonic, and compatible servers.

![Fastsonic playing an album from the Navidrome demo server, with the queue open](docs/screenshot.png)

Tested with Navidrome and MacOS. It has no browser engine, telemetry, hosted backend - it's a thin client which streams the original audio file, and decodes it locally.

This fork will backport changes from `fastpotify` repository while removing Spotify-specific functionalities. Grab the newest binary from the [releases section](https://github.com/rwojsznis/fastsonic/releases). The macOS app is signed and notarized.

Looking for an iOS app? Check out [Fastsonic on the App Store](https://apps.apple.com/app/fastsonic/id6821304227).
It is free; downloads sit behind a small one-time purchase that keeps the
Apple developer account running.

## Features

- Songs, albums, artists, starred music, playlists, search, and a self-hosted
  library-focused Home page. A page opened from a list shows the title, byline
  and cover that list already had while the rest loads, and page headers use
  640-pixel covers, sharp on HiDPI screens. A song's menu copies its link,
  title or artists.
- A Library sidebar of Liked Songs, playlists, starred albums and artists to
  filter, pin, and drag into a custom order, or sort by name, creator, recent
  plays, or star date where the server records it; each section remembers its
  order. Liked Songs moves among the pins, or out of them, like any playlist.
  **By You** narrows the playlists to the ones your account owns. Show the
  Library as a list or as a responsive grid of cover cards.
- On Navidrome, open **Edit details** on a playlist you own to
  [choose a custom cover or restore the default](docs/_guide/using-fastsonic.md#playlist-covers).
- In-process playback of the formats in your library, including FLAC, MP3,
  AAC/ALAC, Vorbis, Opus, WAV, and AIFF, with the playing song's format named
  in the player bar; gapless transitions and byte-range seeking.
- Radio pages for a song, album, artist or playlist: the songs your server
  picks to go with it, which it finds through Last.fm or another agent.
  **Play** plays the songs on the page, **Refresh** asks for a new mix, and
  **Save as playlist** keeps it. Without an agent the page says so.
- An engine-owned queue that links back to its playing context, with
  Play next, drag-to-reorder, drop-in and one-at-a-time removal of songs
  under Playing next, shuffle and
  repeat, ReplayGain normalisation, a ten-band equalizer with presets of
  your own, and a bounded on-disk audio cache. The computer stays awake
  while music plays.
- Restores the last track, position, context, repeat mode, and manually
  queued songs.
- Listening activity: what the other people on your server are playing,
  in a side panel beside Queue and Lyrics.
- Servers behind Cloudflare Access or another gate: [extra
  headers](docs/_reference/how-it-connects.md#extra-headers) such as a service
  token are sent with every request to the server, and to no other host.
- Light, dark, and system themes, following the system by default, with
  optional album-art colour that fades between songs. On Linux, the system
  theme follows the desktop portal. The interface keeps still when the system
  asks for [less motion](docs/_guide/using-fastsonic.md#less-motion).
- [Custom themes](docs/_reference/settings-and-files.md#custom-themes): JSON
  colour palettes in a `themes` folder, picked in Settings after the built-in
  themes and applied at once, with an optional `tint` that washes page
  headers when album art doesn't. Twelve (Catppuccin, Dracula, Nord, Rose Pine, Tokyo
  Night and others) are put there on first start, as files to use, change or
  delete. With Follow system, one palette for light mode and one for dark
  mode switch with the system.
- System font fallbacks for titles in scripts Inter does not cover, among
  them Tibetan, Mongolian, N'Ko, Tai Le, Limbu and the other scripts people
  write names in, and for the styled, circled and Javanese letters people
  put in names; Arabic is
  enlarged to read as large as the Latin text around it, and Windows prefers
  its interface fonts for Arabic, Hebrew, Armenian, Georgian, Korean, Thai,
  and Indic scripts over novelty and pan-Unicode faces. A
  variable fallback font is drawn at regular weight, so Chinese, Japanese
  and Korean are not thin beside Latin.
- A player-bar spectrum or waveform that follows post-EQ sound and stays
  lively at zero volume, off by default. Click empty bar space to cycle modes;
  it draws at 30 or 60 frames a second, the screen's rate, or uncapped.
- A Winamp mini player for classic `.wsz` skins and Windows Media Player
  `.wmz` skins, two of them Fastsonic's own, spectrum analyser, oscilloscope, equalizer, and playlist; the
  analyser and oscilloscope keep moving in the rolled-up title bar, and on
  Windows and X11 you can hide its taskbar button in
  [Settings > Mini player](docs/_guide/winamp.md#skins-and-window-size).
- A projectM-powered MilkDrop window with optional preset packs.
- Native window behaviour: on macOS, double-clicking the top bar does what
  Desktop & Dock asks (Fill, Zoom, Minimize or nothing); on Windows and
  Linux, the desktop's title bar, or Fastsonic's own if you choose it, with
  GNOME's button layout on GNOME. In a narrow window, Library, Queue and
  Lyrics give up width before the top bar's controls run together, and get
  it back when the window widens.
- Background playback, Linux MPRIS, desktop media controls, keyboard
  shortcuts, starting with your computer, with the window or in the tray,
  tray/Dock reopening, a Play/Pause, Next and Previous Dock menu
  on macOS, where Fastsonic can also live in the menu bar alone, the same
  three buttons under the taskbar preview on Windows,
  and single-instance behavior. On a MacBook with a notch, an optional
  Now Playing card drops out of the notch when you hover it while
  Fastsonic is in the background.
- On Linux, [command-line controls](docs/_reference/settings-and-files.md#command-line)
  let you toggle the playing song's star or play a search result as soon
  as Fastsonic claims its D-Bus name.
- Smooth local Play and Pause transitions, plus searchable playlist choices
  when adding one song or a selection.
- Middle-click autoscroll: middle-click anywhere in a list and move the
  pointer to scroll it; let go of a held button, or click, press Esc, turn
  the wheel or switch windows to stop. It works
  automatically on Windows. On Linux, turn on **Middle-click autoscroll**
  under **Settings > Appearance**; it is off by default because a middle
  click usually pastes there. See
  [autoscroll](docs/_guide/using-fastsonic.md#middle-click-autoscroll).
- Synced lyrics in a side panel or full-screen view, with line seeking and
  automatic following. Words come from your server, with LRCLIB as fallback;
  lyrics found before stay available while either cannot answer. Full screen, from the player bar's button or **F**, places a large cover
  beside the lyrics in wide windows, or centres it when there are no words;
  **Q** adds a queue column beside them, and **V** puts MilkDrop behind
  the words in place of the cover.

Fastsonic plays only on single computer. It does not provide Spotify Connect,
Subsonic jukebox mode, podcasts, offline sync, multiple server profiles, or a
second source of audio.

## Development

The repository includes a deterministic demo mode:

```sh
cargo run --features demo -- --demo --demo-page playlist:pl1 --demo-show queue
```

The tests that talk to a real server are `#[ignore]`d and need a Navidrome
of your own; `FASTSONIC_TEST_SERVER`, `FASTSONIC_TEST_USER` and
`FASTSONIC_TEST_PASSWORD` point them at it. Read
[CONTRIBUTING.md](CONTRIBUTING.md) before making changes; it defines the
required checks. The architecture is centered on:

- `src/api/subsonic/` — Subsonic transport, conversion, scrobbling, and the
  isolated Navidrome-native calls.
- `src/engine/` — streaming, block cache, decoding, playback chain, and queue.
- `src/backend.rs` — the runtime and channels used by the interface.
- `src/app.rs` and `src/ui/` — application state, navigation, and views.

## Acknowledgements

Fastsonic was forked from
[Fastpotify](https://github.com/crmne/fastpotify). It uses
[egui](https://github.com/emilk/egui), the [Inter](https://rsms.me/inter/)
typeface, [Lucide](https://lucide.dev) icons, and
[projectM](https://github.com/projectM-visualizer/projectm).

Licensed under the [MIT License](LICENSE).
