# Syncing with upstream Fastpotify

Fastsonic is a fork of [crmne/fastpotify](https://github.com/crmne/fastpotify)
that replaced Spotify with Subsonic/OpenSubsonic and removed librespot, Spotify
Connect, devices and podcasts. Upstream still moves, and its backend-agnostic
fixes are worth taking.

## How the histories relate

This fork replayed upstream history by rebase rather than merge, so upstream's
commits are here under different hashes. Content-wise the fork is exactly
upstream 0.5.0-rc2 plus the Fastsonic work: `091e0a8` and upstream's `29fe2d0`
have identical trees.

Because the hashes differed, git computed a merge base 382 upstream commits
back and every sync conflicted with the whole rework. A `-s ours` merge of
`29fe2d0` fixed that once, without changing a byte of the tree. Keep it that
way: **merge sync branches into `main`, never squash or rebase them**, or the
merge base stops advancing and the next sync re-fights every resolved conflict.

## Reading the log after the graft

Recording `29fe2d0` as an ancestor made upstream's own copies of the replayed
commits reachable, so a plain `git log` shows everything before 0.5.0-rc2
twice: once as upstream wrote it, once as this fork rebased it. Nothing is
duplicated in the tree, only in the graph.

Use `--first-parent` for the fork's own line of development:

```sh
git log --first-parent --oneline
```

## Per-clone setup

```sh
git remote add upstream https://github.com/crmne/fastpotify.git
git config merge.ours.driver true    # activates .gitattributes 'merge=ours'
git config rerere.enabled true       # replays resolutions on the next sync
git config merge.conflictstyle zdiff3

# upstream's tags belong to upstream, and this fork numbers itself in the
# same `v*` space — so keep them apart:
git config remote.upstream.tagOpt --no-tags
git config --add remote.upstream.fetch "+refs/tags/*:refs/tags/upstream/*"
```

`merge.ours.driver` cannot live in the tree, so without it the `merge=ours`
entries in `.gitattributes` are inert and you resolve prose and packaging by
hand.

The driver applies to every three-way merge, not only to upstream syncs. A
`cherry-pick` or `rebase` of this fork's own commits that touch README.md or
`docs/**` keeps `main`'s copy of those files without a conflict, silently
dropping the commit's documentation. Move the fork's own commits with a real
text merge instead, and compare `git show --stat` before and after:

```sh
git -c merge.ours.driver="git merge-file --marker-size=%L %A %O %B" cherry-pick <commit>
```

## Tags

Upstream's release points arrive as `upstream/v0.6.0`, not `v0.6.0`. Without
the two tag settings above they land in the bare `v*` space, and because the
graft made upstream's commits ancestors of `main`, every one of them looks
like a tag on this fork's own history — `v0.6.0` pointing at "Update the Nix
vendor hash for 0.6.0", written by upstream's author, in the middle of this
fork's log. Then the fork cannot tag its own 0.6.0 without deleting
upstream's, and the next upstream release collides again.

The fork's own releases are the bare `v*` tags, and they are the only tags
pushed to `origin`. Sync to `upstream/v<version>`:

```sh
git merge upstream/v0.6.0
```

A clone that fetched upstream's tags before setting this up has them in the
bare space, mixed in with the fork's own. Do not sort them by hand — both
remotes hold the authority, so drop the local copies and fetch them back
into their two namespaces:

```sh
git tag -d $(git tag | grep -v '^upstream/')
git fetch upstream        # upstream's, under upstream/
git fetch origin --tags   # the fork's own, bare
```

## Doing a sync

```sh
git fetch upstream
git switch -c upstream-sync-<version> main
git merge <upstream waypoint>
# resolve, then:
cargo test
gh pr create --base main
```

Merge to upstream's release points — `upstream/v<version>` — rather than
jumping straight to `upstream/main`. Upstream sometimes lands a change and then reverts it, and a
single jump silently skips both sides of the resolution.

## What to skip

Resolve these to ours and move on. They stay recorded as merged, so they do not
come back:

- Nix vendor hash refreshes and website version publishing.
- Upstream's maintainer process docs and Copilot instructions.
- Anything Spotify-specific: librespot audio keys, Connect devices, Spotify
  deep links, the shared-application quota.

### Declined once, and why

These were looked at properly and turned down. A later sync will not offer
them again, so wanting one means cherry-picking it deliberately.

- **Optimistic song mutations** (`fa912c6`) and **duplicate-addition
  confirmation** (`930480d`). Worth having, but written on Spotify concepts:
  a recording key built from ISRC and `linked_from` for market relinking, and
  saved-state that branches on a `spotify:playlist:` prefix. Subsonic serves
  one recording under one id, so porting these is its own piece of work.
- **Resuming large playlists from cached progress** (`c052fe8`). `getPlaylist`
  returns every entry in one response; there is no partial fetch to resume.
- **Playlist folders** (`a3b8878`, `af022c2`) and **invitation edit grants**
  (`009309b`). Both ride on Spotify's rootlist, which went with `player.rs`.
- **Spotify links** (`594cc76`). No web address or URL scheme to open.
- **Removing clicks from explicit track changes** (`4c72bf3`). Wanted, and the
  fade itself is backend-agnostic: `Envelope` and `TransitionSource` are plain
  rodio. What does not carry over is the half that drives them. `AudioControl`
  exists because librespot's decoder keeps writing the old track after a skip,
  so the sink gates writes until the player says the replacement is loaded and
  reads a reset flag on its next `write`. This fork's engine owns both sides
  and calls `Output::restart` directly, so the port belongs in
  `src/engine/output.rs`, inline, and has its own question to answer: whether
  the worker may block the ~10 ms the fade needs to drain, and what to do when
  the sink is paused and so never drains at all. Its own piece of work.
- **Timing out stalled connection setup** (`800db1f`). A deadline on librespot
  session setup, carried by a patch to the librespot fork.
- **AccessKit's macOS adapter** (part of the 0.7.0 accessibility work). The
  accessibility itself is taken in full: `egui` carries the `accesskit` crate
  unconditionally, so every name, state, action and focus behaviour is here
  and its tests run. What is off on macOS is the one thing `eframe`'s
  `accesskit` feature actually adds, `egui-winit/accesskit`, which is the
  bridge to the platform screen reader. `accesskit_macos` puts a view in the
  window, and closing that window mid-session leaves AppKit's Touch Bar
  observation registered against it, so the next display flush aborts. The
  Winamp switch closes the window and starts a fresh event loop, so
  Cmd+Shift+M killed the app every time, reproducibly. Upstream 0.7.0 ships
  the same pair and has the same crash; see the comment in `Cargo.toml`.
  VoiceOver support here waits on an eframe that accepts `accesskit_macos`
  0.27.
- **The idle repaint interval** (part of `2221a30`). Upstream slows repaints to
  the API poll interval while local playback is idle, chosen through
  `Target::Local`. There is no remote target here and nothing to poll, so
  there is no second interval to pick.

What is worth taking is the backend-agnostic work: UI fixes, window and
platform behaviour, caching, fonts, and optimistic-update correctness.

## Sync through upstream 0.7.1

`upstream/v0.7.1` is recorded as the second parent of the Fastsonic sync
commit, so every original upstream commit remains in this fork's graph.

Taken and adapted to Fastsonic:

- Context menus on Home and Search cards.
- Shuffle Play keeps a filtered view but lets the engine shuffle an otherwise
  sorted collection.
- The queue names and links to the album, playlist, artist, or Liked Songs it
  is playing from.
- Flatpak tray registration uses the D-Bus connection's unique name.
- Play and Pause use a sample-clocked output fade after the visualizer tap.
- **Add to queue** names the FIFO behavior accurately, and the add-to-playlist
  submenu filters as the user types.

Already satisfied by Fastsonic's architecture:

- Clearing manual queue rows cannot remove the context's copy: the engine
  stores those as separate entries and its queue tests enforce the split.
- Shuffle needs no API recheck or stale-response defense: the engine changes
  and publishes its own queue before answering the command.
- Native media controls already receive artwork from Fastsonic's authenticated
  disk cache.

Declined because the corresponding product was removed: Spotify playback
authorization, Connect device discovery, credential-protection prose, and the
Spotify issue-triage and maintainer workflows. Upstream's website, packaging,
release metadata, and version remain fork-owned as usual.

## Sync through upstream 0.8.0

`upstream/v0.8.0` is recorded as the second parent of the Fastsonic sync
commit. The portable changes taken before that waypoint are:

- Long right-to-left titles are truncated to their actual shaped width.
- Yi artist names can use an installed system font, with a fixture-backed test.
- Shift-modified shortcuts no longer trigger their unmodified counterparts.
- Modified arrow keys stay with a focused text field for caret navigation.
- Selected song rows use a neutral fill and no focus outline, leaving the
  accent color to identify playback.

Upstream's Spotify personal-app authentication, session and cache work,
Spotifast rename, Spotify-specific history and playlist behavior, website,
packaging, update installer, release automation, translations, Omarchy
integration, and version metadata remain excluded. Larger portable features
whose implementations are coupled to upstream's rewritten Spotify app state
(finite collection scrolling, settings search, window restoration, and
Windows middle-button autoscroll) need separate Fastsonic-native ports.

## Sync through upstream 0.11.2

`upstream/v0.11.2` is recorded as the second parent of the Fastsonic sync
commit. The 0.9.0 merge, and the fork's 0.10 and 0.11 releases after it, had
left no record here, and this sync also audited what earlier merges marked as
merged: the 0.8.0 and 0.9.0 merges had recorded about fifty portable upstream
commits without taking them, and the 0.6.0 merge one. Those are taken now and
listed first. The early syncs (0.5.0 to 0.7.1) were checked commit by commit
and had dropped nothing else.

Recovered from the 0.6.0, 0.8.0 and 0.9.0 ranges:

- Library: persistent sort choices (`475a2d1`), Liked Songs that moves among
  the pins (`426ed0c`), a lit row for what is playing (`40e9ca6`),
  double-click to play a row (`27c6fab`), missing card menus (`78de9a8`),
  Refresh in a playlist's More menu (`6f1c4ea`), edge scrolling while dragging
  (`c374028`) and loading transitions with softened covers (`9f5a273`,
  `d1f093a`).
- Playlists: dragging the playing song (`8049ccc`), dropping songs between an
  open playlist's rows (`bac3fcd`), dragging a whole selection (`87d29eb`),
  arrow keys that stay on song rows (`f2a591d`), refreshes that wait for
  pending edits (`1e7beb8`), caches checked against the song count
  (`05473ec`), and cache files streamed through a buffer (`a07a8a5`,
  `b4de066`) sharing downloaded artwork (`edef8f0`).
- Queue and playback: albums queued as their songs and repeated songs kept
  in a batch (`5b8c1a4`, `8ea2b99`), filtered collections that play as their
  matching songs (`6ede8af`), Recent rows that play their named song and keep
  repeated short plays (`d0f8c4d`, `1c1586b`), and `fastsonic like` on Linux
  (`8eab887`).
- Windows and macOS windows: taskbar transport buttons (`fab4aa1`), a mini
  player without a taskbar button (`23bbb78`), middle-click autoscroll
  (`2ecbb4d`), the tray raising the window (`5eb054e`), maximized windows and
  the mini player's position restored safely (`119e7a5`, `09d7f17`,
  `a2c541f`) and a demo kept out of real window state (`20b7619`).
- Linux: always-on-top explained on Wayland (`2e9cc74`) and a named audio
  stream (`116105f`).
- Interface: Search kept clear of the update badge (`0bea123`, `1831928`, net),
  hideable Home shelves (`23c3a20`), local theme palettes without Omarchy
  (`ee16697`, `3e0f66d`, `125f052`), the system theme in new profiles
  (`b50be6e`), text-field editing menus (`1be1d77`), aligned submenus
  (`4294e55`), fallback baselines and graphics diagnostics (`46dc449`,
  `518f138`), EP labels and malformed dates (`01beed5`, `7b0a6ff`), compact
  artist credits (`75d98ac`), the update badge padding (`b6fe7c7`), stale
  library pages ignored (`b243f89`), bounded page caches (`b8250c7`), and the
  native media controls' artwork downloaded when no view has it (`0800158`,
  which the 0.7.1 section above had taken as already satisfied).

Taken from 0.9.0 to 0.11.2: the rest of the work since the last record,
among it radio pages through `getSimilarSongs` (`057cbbe`, `7ea2b29`), X11
taskbar hiding (`2cc5e43`), Linux middle-click autoscroll as an option
(`80b2e0b`), reordering Playing next and dropping on the Queue button
(`28384eb`, as engine commands and queue rule 10), the Library grid with its
300-pixel covers and narrow-heading fix (`73463cf`, `5e7f96b`, `c9f60e1`),
palette names and the bundled palettes (`e1ee031`, `2e7c150`, `929a213`), the
desktop's text rendering (`84a295f`, ported from fastframe-text rather than
taken as a dependency), nested skin folders, the macOS Dock menu and
title-bar double-click, MPRIS volume, credential redaction in errors, the
optional custom Windows title bar, vsync where a hidden window cannot block,
and the fixes listed in each commit's own message, which names its upstream
commit.

Declined:

- The fastframe crates and the egui and winit forks they ride on (`2ffa478`,
  `9a9c2c6`, `3bdc4ee`, `8840cbe`, `cd0bf03`, `fe8e0d3`, `a792a5b`,
  `aca81b8`, `8646630`, `554a313`, `e3251d7`), and what only they make
  possible: colour emoji (`3458210`, `f92da57`) and the Hyprland paste fix
  (`9f294ad`), which repairs the winit fork's Wayland file drops that stock
  winit does not have.
- Translations and the language setting (`880f3dd`, `872f426`, `b8ea5ad`,
  `fd49fe0`, `21f94c2`, `eee78da`), Omarchy (`14ae8e2` and the Omarchy halves
  of `ee16697` and `b50be6e`) and proxy settings (`a50347b`, apart from its
  accessible sign-in button, and `7ec0f17`).
- Spotify: remote devices (`7d07fe9`), access points (`caef305`), podcasts
  and episodes (`add8df6`, `cffda94`, `03ea765`), the personal app
  (`040c6e6`), Google Cast (`5bb82bd`), and Spotify-order and play-count
  prose (`9a906a7`, `e3a615a`).
- Branding and distribution: the icon refresh (`a0f4403`, `4666bcb`,
  `f01ce11`), AppImage (`41f8699`, `85b01ea`), the Spotifast rename and
  repository policy (`06bc3cf`, `dbde4f4`), website, launch film, release
  notes and versions, packaging, Homebrew, AUR, Nix and CI changes, and the
  author credit and sibling-app mentions (`910bc50`, `7e2d6c5`, `028036d`).
- Already true here, or not applicable: running without an audio output
  (`99ce5b4`), incremental playlist checkpoints and row appends (`ecab818`,
  `4d73105`; Subsonic sends a playlist whole), cached sort keys (`c6e6e13`),
  the Date added column (`befa5e3`), the Go to song control (`d58fc2a`),
  naming the next song on Next (`eaabab4`), glyph-level right-to-left
  reordering fixes (`7c3031a`, `74a4bae`; the fork reorders text before
  shaping), whole-pixel Inter (`092a9a7`, which `84a295f` replaced), the
  tinted-page fade (`a8c70b4`; the fade is off on every page), the shelf
  scroll-bar pair that reverted itself (`9754bd3`, `d4c3f56`), and the
  fallback-font log (`0ce65a1`).


## Sync through upstream 0.12.0

`upstream/v0.12.0` is recorded as the second parent of the Fastsonic sync
commit. Most of the range is upstream moving its own code into the fastframe
crates and finishing the Spotifast rename; the portable work in it is small.

Taken and adapted to Fastsonic:

- The Add to playlist submenu stays open when its filter is clicked, and
  grows back once the filter is cleared (`d732b06`).
- Library, Queue and Lyrics give up width before the top bar's controls run
  together, and the window's minimum width makes room for an open Queue or
  Lyrics panel (`e18b1b2`; the fork's bar has one badge, not two).
- The audio device rests while playback is paused (`2f81a7f`), ported into
  the engine's own output: a queue filled while paused leaves it resting,
  and it plays the sound it still holds before it rests.
- Two touchpad fixes from the scrolling upstream moved into fastframe-scroll
  (`5b70e3b`), applied to the fork's own copy: gestures are timed on the
  input clock, and only a frame's first pass may end one or move the glide.
- `fastsonic now-playing | head` ends quietly instead of panicking
  (`a2be13d`), a Windows clippy fix in the MilkDrop window (`d90b38c`), and
  the Winamp guide's note that Play restarts a playing song (`579edbe`).

Already true here, or not applicable:

- Repeated moves in Playing next (`916cd66`): the engine moves one named song
  per command, with no clear-and-re-add and no stale server answer to allow.
- Loading reported as paused to the media controls (`8f50455`), the default
  output followed and a failed output reopened (`c52deb0`), and the tray
  quitting rather than hiding when no panel shows it (`64d73b7`): the fork's
  own modules already do these.
- The macOS socket-path limit fixed in `b7ff417`: the fork's single-instance
  channel is a loopback port, not a socket.

Declined:

- The fastframe crates and the egui and winit forks: audio, scrolling,
  single instance, now playing, tray and shell (`c52deb0`, `5b70e3b`,
  `eead127`, `8f50455`, `4722ca1`, `cf880e1`, `af5477e`, `64d73b7`,
  `b7ff417`, `acf1f37`, `6e16b06`). `eead127` also replaced upstream's fixed,
  unauthenticated loopback control port with a user-private socket, or a
  token on Windows. The fork still has that port (47114) on macOS and
  Windows; closing it is its own piece of work, not a dependency swap.
- The Spotifast rename and the end of Fastpotify profile migration
  (`16a9dde`, `e10a8d4`, `d646a29`, `fa7ec94`), Turkish (`1f03a76`), and
  repository policy (`065ca22`, `d201d05`, `5f9c0d5`, `6b7a236`, `dce6a76`,
  `5138017`, `c036788`).
- Spotify: personal-app reauthorization (`4f42fe5`) and volume for remote
  devices (`059969c`).
- Release notes, website and version (`d6b45a7`, `5c66dde`, `ed9cb55`).

## Sync through upstream 0.13.0

`upstream/v0.13.0` is recorded as the second parent of the Fastsonic sync
commit. Every portable commit in the range was ported in its own fork
commit, whose message names the upstream commit and how it was adapted.

Taken and adapted to Fastsonic:

- Playback: the resampler's vector sums (`031e8c5`); a clean equalizer,
  limiter and visualiser on explicit track changes and seeks, sliders that
  answer a press, a 30 ms volume glide and 50 ms transport fades (`995c768`);
  the output fed when it has room instead of polled (`277a4fa`); playback
  that survives a changed or stalled output (`13876a8`, and the behaviour of
  `051d86d`), which also fixed the fork's own wrong speed after a reopen at
  another sample rate. The transport spinner (`4ba8d98`) was already true;
  only its test came across.
- Library and pages: pause on the playing context's cards and covers, and
  resume instead of restart (`556eda6`, `bc44757`); song radio named after
  its song (`6d970ac`); multi-song drags within a playlist (`a3e95f8`);
  green toggles under the pointer (`d692a22`, `ffd90cf`); album sort in
  track order (`5b7a5df`); Liked Songs honouring Colour from album art
  (`7f70ef1`); compact dialogs (`0c2560d`); the centred clear glyph
  (`09638fc`); the visualiser click setting (`224a0a1`); cheaper library
  sorting (`9d74afe`); the By You filter, by the Subsonic playlist owner
  (`25a8471`).
- Queue, search and command line: Remove from queue, as an engine command
  and queue rule 11 (`5553bdd`); one Recent search per run of typing
  (`4ebfcf0`); `fastsonic play-search`, through `search3` and, for playlists,
  their names (`7055320`).
- Artwork: WebP covers (`9d8902f`); covers asked for at the size they are
  drawn, through `getCoverArt`'s `size`, and scaled off the UI thread
  (`3566580`); cover colours in demo mode (`b85f17f`).
- Windows and platform: the Linux custom title bar, with GNOME's button
  layout read through the portal (`14db97c`, the behaviour of `7ebbf8d`);
  the Windows title bar's alignment (`d414667`); the mini player on a
  connected display (`54e2224`); closing a minimised window to the tray
  (`17f3a0d`); dual-GPU Macs (`12deee4`); from `5c3ae46` and `3d0b37b`,
  raising on niri, windows moved back from no monitor and the zoom kept in
  the settings; middle-click autoscroll (`cf5a802`, `13fedb9`); less motion
  (`04a3d26`); the MacBook notch card (`7eae8bb`, its device button and
  episodes left out).
- Power: the in-tree power module with its readers (`595ddc4`), playback
  out of App Nap (from `9d1ba8e`), paced visualisers and MilkDrop
  (`c07b5bf`), the tray asleep until something is due (`fea496e`, with the
  fork's own loop), the resume point and history kept safe (`f5a946c`),
  durable whole-file writes (the behaviour of `6c1465b`) and the daily
  update check and media-control covers held on metered connections
  (`73daaef`).
- Distribution: Windows on ARM with MilkDrop, built natively, and the ARM
  installer prompt and OpenGL message (`5d77caf`, `d0a1c5a`); the
  uninstaller's guard against a running copy, with its test in CI
  (`ef46278`); the login answer no longer `Debug` (`e9854af`'s point, applied
  to Navidrome's `/auth/login` answer). The rustls update (`68c453e`)
  arrived first through Dependabot.

Already true here, or not applicable:

- Liked Songs a page at a time (`6b5e8d9`): `getStarred2` answers whole.
- The tray icon's SVG filter (`36da0ff`): the fork's icon has none.
- `chacha20` (`de210c8`): not in the fork's lockfile.
- Signed update downloads (`1e37d0c`): the fork's update check only links
  to the release page and downloads nothing.

Declined:

- Spotify: adder names and Blends (`9dd23c9`, `cbe8176`), the login port
  (`98b37e7`, `f91ee83`), blank Web API playlists (`a9830c9`), Sonos and
  Google Cast (`60e112a`, `72192c8`), remote device polling and icons
  (`dd2d5e3`, `16c784c`, `58025c6`), artist top tracks (`d25a04b`), the
  cached library and Home behind the shared app (`778259e`), recording
  indexes (`ef49fba`), Web API logging, spinner and request scheduling
  (`412c187`, `ec6c2b6`, `3a7bee0`), Made for you (`f4b1539`), upcoming
  album pages (`fcf7baa`), playlist saves and owner avatars (`b27b240`;
  Subsonic counts no saves and Navidrome users have no pictures), the
  network-loss reconnection and offline views (`2ec2460`), and librespot
  (`3b89ea0`).
- The fastframe crates (`2b8f9f2`, `9132b28`, and the moves `9d1ba8e`,
  `051d86d`, `6c1465b`, `7ebbf8d`, `5c3ae46`, `3d0b37b` beyond the
  behaviours taken above).
- Translations (`eff77cd`, `88d5831`, `fc60826`).
- Packaging and distribution: the Windows Installer package and
  native-packages (`d72939f`, `63f8977`, `6d2ca90`, `0e87b95`, `cf2e27a`),
  the installers' copyright holder (`7048219`).
- Website, README, docs assets and repository policy (`457cb4a`, `34802e2`,
  `2590e33`, `92f0787`, `9e358bb`, `2010588`, `a6dc07b`, `6009eff`,
  `3813fa8`) and the release itself (`36964f1`).

## Sync through upstream 0.13.2

`upstream/v0.13.2` is recorded as the second parent of the Fastsonic sync
commit. Every portable commit in the range was ported in its own fork
commit, whose message names the upstream commit and how it was adapted.

Taken and adapted to Fastsonic:

- Saving: settings, the session and the history written off the UI thread
  by a file writer of the fork's own over `util::write_with` (`68160c5`,
  with `1735974`'s test flushes); a durable write on the UI thread refused,
  checked inside `util::write_with` itself (`4b2305f`); exit waiting 4 s
  and a suspend 1.5 s for pending writes (`71591cf`), and a flush that runs
  out of time logged (the behaviour of `cca1a82`); the rule in AGENTS.md
  (`e7ffe5f`).
- Stalls: an update of 250 ms or more logged, at most every ten seconds
  (`3fec863`, in the shape `8eef692` gave it, kept beside the fork's
  `Shell`).
- Visualisers and MilkDrop: a frame rate for the player bar and mini
  player visualisers (`96b1188`; Uncapped keeps the fork's full-rate
  request on Wayland, where vsync is off); Windows's 0 or 1 Hz hardware
  default ignored as a screen rate, and a frame rate learned from it
  forgotten (`82bc064`); the screen's rate asked of the window's monitor
  (`9270fc4`); presets listed off the UI thread (`c7d5dd8`).
- Interface: a `tint` palette colour and a header wash that scrolls with
  the page (`ecba317`); F for full-screen lyrics (`96827d4`), only where
  the expand button is, so not in the Winamp mini player or before
  signing in.
- Windows: the missing-OpenGL message on every build, pointing x64 at the
  getting-started guide (`01f7fb5`, `46ddcf3`); the main thread's window
  messages answered while the app waits in the tray, so Windows no longer
  calls it hung (fastframe 0.6.0's `99c53b6` and `d673207`, which upstream
  took in `8ec9775`), in `tray_native`'s idle.
- Flatpak: the Freedesktop 25.08 runtime (`8c4d87c`).

Already true here, or not applicable:

- Task Manager's name (`2ac8aad`): the fork's FileDescription already says
  Fastsonic.
- Local persistence for Windows grants (`bddf1cd`): the fork keeps its one
  credential in a file, not the Credential Manager.
- Cards taking the 640 pixel artwork (`173566d`): Spotify's renditions;
  covers here are asked for at their drawn size.

Declined:

- Spotify: genuine Cast devices (`6ddcceb`, `228002d`), playlist order read
  again on return (`e77ceb7`), the playback callback port (`fc9a8e2`) and
  retrying the saved playback grant (`bf9d916`).
- The fastframe crates (`cca1a82`, `8eef692`, `433bcd3`, and `8ec9775`
  beyond the tray fix taken above).
- Translations (`db1d60a`, `03a505a`, `7ec5de7`).
- The Windows Installer package's update leftovers (`38f05db`, `f833832`,
  `c6aabc7`): the fork ships no MSI and its update check downloads nothing.
- Repository policy (`18562a5`), the website (`f911ff7`, `0c9a989`) and
  the releases themselves (`30307eb`, `2c0f545`).

## Sync through upstream 0.13.3

`upstream/v0.13.3` is recorded as the second parent of the Fastsonic sync
commit. Every portable commit in the range was ported in its own fork
commit, whose message names the upstream commit and how it was adapted.

Taken and adapted to Fastsonic:

- MilkDrop: preset pack entries written only under a plain file name, so
  `C:x.milk` cannot leave the presets folder on Windows (`34aa7df`); the
  libprojectM length check on HLSL identifiers (`6a60c30`'s projectm-sys
  revision), which the fork's `respect-cmake-generator` branch now builds.
- Artwork refused by its declared length or as soon as it passes the
  limit, rather than once it is all in memory, and a stored zip entry
  held to the size it declares (`f70a58a`), in the fork's fetch, which
  sends the server's extra headers and checks the content type.

Declined:

- Spotify: the sign-in redirect listener's limits (`b60ea01`; Subsonic
  sign-in has no browser redirect) and the librespot fixes (`6a60c30`
  beyond projectM).
- The website (`677dbf6`) and the release itself (`a4c1b3e`).

## Sync through upstream 0.14.2

`upstream/v0.14.2` is recorded as the second parent of the Fastsonic sync
commit. Every portable commit in the range was ported in its own fork
commit, whose message names the upstream commit and how it was adapted.
Upstream moved its fastframe crates from 0.6.0 to 0.14.0 in the range, and
the fixes and features it adopted through them were ported in-tree.

Taken and adapted to Fastsonic:

- Playback: the repeat mode kept across restarts (`e8057e9`); Repeat One
  turned back into Repeat All by Next, a Previous that steps back or
  playing something else (`cb415c2`); the engine's thread raised above
  other work on every platform (`24e3b57`, fastframe `760e829`); the gaps
  the audio device played logged (`b772e08`, fastframe `cf01365`'s
  counting); the app's icon beside its stream in Linux volume mixers
  (`f3d47d9`, the icon only); the computer kept awake while music plays
  (`d995a36`, fastframe `ba9b89b`, `58fc5c3`), in the power module.
- Rows and the queue: the chosen copy of a repeated playlist song started
  and marked alone (`93dd3d2`); only the picked copy removed, through
  `updatePlaylist`'s `songIndexToRemove` (`bdabd61`); Play next in song and
  selection menus (`67f31e9`); a search song played on its own
  (`c3faf59`); the seed first in song radio (`f71df0a`); the Recent tab
  shared rather than copied (`08d88f4`); Home's top tiles following what
  was played from (`55d1b5f`, playlists, albums and Liked Songs, as the
  fork records them).
- Interface: Add to playlist from a liked song's heart (`dff96e4`); the
  header cover enlarged on a click (`7c0e77c`); skeleton loading pages
  (`ee8900d`); the visualizer changed from beside the player bar's words
  (`2bc03fd`); the visualizer swept across the cover's colours
  (`447a0ee`); a Release notes button in About (`3037975`); even padding in
  settings cards (`2526523`); a light and a dark theme for Follow system
  (`3428548`, fastframe `4edd14d`, without Omarchy); Han fallback faces
  for simplified Chinese and Japanese (fastframe `0ecccb4`, `c3187b5`);
  egui 0.36.2 from crates.io (`d54bf07`'s version, not the egui fork).
- Keys, lyrics and the mini player: single-key shortcuts with a song row
  focused (`2bf13b1`); Page Up, Page Down, Home and End (`da44f07`); no
  side panel room in full-screen lyrics (`703c0b1`); the queue column in
  full-screen lyrics, toggled by Q (`3737062`); the mini player's sliders
  moved only by their own track (`d44db71`); D stepping through 1x
  (`d69bb2e`); visualizers in shade mode (`5aec231`); your own equalizer
  presets (`952da3b`); LRCLIB's 429 waited out (`cffb506`); a byte order
  mark kept from eating the first synced line (`a910bfe`, applied to
  LRCLIB's synced lyrics, as the fork reads no `.lrc` files); the main
  window opened at its default size below its minimum (`7bb1d95`).
- Listening activity (`3a735af`), rebuilt on `getNowPlaying`: what other
  people on the same server are playing, polled every 15 seconds only
  while the panel is open.
- Desktop: starting with your computer, with the window or in the tray
  (`3dbb309`, with `77339ee`, `dc27a83` and fastframe `cee4b40`, `55652f5`),
  in-tree in `src/autostart`; the menu bar named on macOS (`9188c5e`);
  menu-bar only, without a Dock icon (`e3b8627`, fastframe `a415de7`); a
  white or black tray icon (`4115b0e`, fastframe `77b4274`); the menu-bar
  menu on any click (`9d1f7a6`, fastframe `1f3d7d7`); the menu-bar item
  rebuilt after a window's event loop ends, the symptom `dffb1be`'s winit
  patch fixes, and the Dock icon of an unbundled run (fastframe `97ceedd`);
  memory kept flat in the tray (`0cfb8c9`, fastframe `3ee0dbb`); a portable
  Windows copy's data next to it (`83e1546`, fastframe `08b1f6b`, sharing
  the one single-instance port rather than taking a slot of its own as
  fastframe `8cf7b6c` does); checking a Windows download (`1bd872b`).

Already true here, or not applicable:

- `c85c038`: the engine's queue is already measured in time.
- `d5e4e6b` (fastframe `e46fe7b`): cpal 0.16 opens the Windows default
  as a real endpoint; the virtual default device arrived in cpal 0.18.
- `118e26a` (fastframe `2b5ab56`): the libpulse backend is upstream's own,
  and cpal 0.16 has no device ids; the fork opens a saved output by name.
- Fastframe `e504c70` (the device already rests while paused), `ab6f5c8`
  and `e03f4e5` (the fork's callback allocates no conversion buffers),
  `1cccc82` (a suspend hook keep-awake does not need).
- `dcb43ad`: no Home shelf here waits on a seed. `e3b8b45`: the fork keeps
  no lasting unlike record, and `getStarred2` answers whole. `a8b8033`:
  every playlist entry is a playable row. `6aaf503`: the fork has one
  locale. `ad21363`: the account menu has one line. `7c177d1`: the sign-in
  card already grows to fit. `7807d21`: the fork's bidi tests have no
  glyph-counting helper.

Declined:

- The real-time output callback on Linux (fastframe `cf01365`, `b722c80`,
  upstream `e3d03db`, `a3ff025`): the fork plays through cpal's ALSA host,
  normally to `default`, `pipewire` or `pulse`, which `b722c80`'s own rule
  keeps out of real time.
- Following the desktop's text size (fastframe `55910e8`): upstream does
  not call it as of 0.14.2. Validated local fonts (fastframe `fcf20de`):
  an API for a font picker the fork does not have.
- Spotify: the playback-session rootlist, buddylist, Pathfinder and
  librespot work (`bda7b8c`, `97844ec`, `7d63f55`, `f9f2060`, `fade33e`,
  `cd93c5e`, `a0efaeb`, `56ec5ac`, `466bdf5`), podcast refresh (`d284f5a`),
  folders (`46a4ecf`), Your top mixes (`f0b5522`), the device picker's
  output and Cast ranking (`fa527b6`, `b96f805`), the Windows grant copy
  (`46b827a`; the fork keeps its credential in a file), play counts
  (`247c2ac`; Subsonic's `playCount` is your own, not a song's
  popularity), New releases from followed artists (`2e5142f`), hidden
  songs (`4322346`), a playlist's local files (`3e63cb4`, `88edc38`,
  `2784cbd`, `e86d3de`), the shared app, audio keys and their banners
  (`19b7443`, `8a4a6bc`, `791fab0`), Top Songs periods (`6911a79`, from
  `/me/top`), remote volume (`cd5ba1f`) and the personal-app sign-in
  (`f06b05b`, `7ed46cc`, `f7b3810`).
- The winit fork's AppKit patches (`dffb1be`, `0b3e980`); with stock
  winit the macOS hidden start opens a transparent first window that closes
  itself to the menu bar.
- The fastframe crates and their version moves (`d5e4e6b`, `77339ee`,
  `0cfb8c9`, `e3d03db`, `a3ff025`, `d54bf07`, `7c78448`, `118e26a` and
  `f3d47d9` beyond the behaviours taken above), with fastframe's cpal fork
  and PipeWire host (`6f87eb8`, `861716c`, `504962c`), notifications,
  audio input, the AppImage updater and its own release feed.
- AppImage (`a3282ba`, `c5f2639`, `c303ef6`), translations (`3e82631`,
  `35f4837`, `9775fc7`) and repository policy and triage (`dc23c1c`,
  `673aaed`, `cd9cd41`, `e5449a1`, `076aa3b`, `e53fa09`, `a31e35f`).
- The website (`4ba5a6a`, `1bc082f`, `ebc0341`, `5730dbc`) and the
  releases themselves (`b6c939d`, `c2e41ee`, `3ce8b3f`, `3bc6bb4`).

## Sync through upstream 0.15.0

`upstream/v0.15.0` is recorded as the second parent of the Fastsonic sync
commit. Every portable commit in the range was ported in its own fork
commit, whose message names the upstream commit and how it was adapted.
Most of the range is Soloist, upstream's managed Spotify playback, which
has no counterpart here. Upstream moved its fastframe crates from 0.14.0
to 0.15.2; the two behaviours it adopted through them were ported in-tree.

Taken and adapted to Fastsonic:

- Menus, tooltips and dialogs coloured from a palette that leaves
  `overlay` out, as every bundled one does (`0f8cf68c`).
- Turkish letters folded into the Winamp skin font (`cba8fa7b`).
- The connection status centred by its measured width (`f2278d45`).
- LRCLIB overloads retried and searched around, within a lookup budget,
  and earlier found lyrics kept through an outage without caching it as a
  miss (`af906d8e`); the same fallback for the server's own lyrics, where
  upstream has it for Spotify's.
- An album's full release date on hover over its year (`b708e0a6`), from
  OpenSubsonic's `releaseDate`, or `originalReleaseDate` within the same
  year.
- Liked Songs rows played in the whole collection, and the playing row
  kept marked when a song above it is unliked (`a2689f4d`).
- The no-window dialog on macOS and Linux as well as Windows, with Windows
  on ARM found at run time (`0511dd8a`, `f00ab3a0`, fastframe `b248f4d`,
  `e4d95cd`, `32300f1`), in `src/no_window`, without the wgpu fallback.
- The earlier run's log kept as `fastsonic.previous.log` (fastframe
  `3424f5b`, through `5b6591bc`); the file opens only once this run is the
  only instance, so a second launch no longer touches the running one's.
- A release tag refused when it disagrees with `Cargo.toml` (`cd40da02`).
- tokio 1.53.3, a security release (`4afff8ce`), with rustls, rustls-webpki,
  hyper-util, flate2, clap, jiff, memmap2, objc2 and open at upstream's
  versions (`646979b3`, `12735e28`, `55342480`, `2c837cad`, `f209d7a7`,
  `69d45513`, `9a359d4d`, `a47f4310`, `e65e2281`, `f03d7d1b`).

Already true here, or not applicable:

- `372d5abf`: the flake already reads `Cargo.lock`. `028b86e9`: the fork's
  CI has no native credential-store test. `f0864da2`, `c4b2ac3a`: the
  fork depends on neither keyring-core nor mdns-sd.

Declined:

- Soloist (`55df7b9f`, `7349b95a`, `e3cdb08c`, `b324d7e4`, `80a3073d`,
  `eee757ce`, `2abcf1b0`, `7232637c`, `deba936c`, `5566620f`, `2bb58d5b`,
  `49ef1f70`, `3e0878d7`, `5aafc911`, `791c7fb3`, `01c2642d`, `9f6f17c4`)
  and encoded names of Spotify local files (`b2264c68`).
- The fastframe crates and their version moves (`5b6591bc`, `a73ba9eb`,
  and `0511dd8a`, `f00ab3a0` beyond the behaviours taken above).
- Only the MSI on Windows (`66507650`): the fork ships its Inno Setup
  installer and the zip, and never shipped an MSI. Azure Artifact Signing
  (`ab29f20a`): upstream's own signing account.
- Upstream's CI scope for its shared runners (`09b74212`), Renovate
  (`7632c5cc`, `efb831c3`, `f6813786`, `02c5cd0e`, `5ff240ba`), repository
  policy (`ec48b3cf`), triage (`0332b91c`, `a5f7e1c4`) and AUR
  (`41869199`).
- The website (`197ee4d6`, `2c8b9975`, `699accfd`, `6b85cc20`) and the
  release itself (`1216c48b`).

## Sync through upstream 0.16.0

`upstream/v0.16.0` is recorded as the second parent of the Fastsonic sync
commit. Every portable commit in the range was ported in its own fork
commit, whose message names the upstream commit and how it was adapted.
Much of the range is again Soloist and Spotify's own services. Upstream
moved its fastframe crates from 0.15.2 to 0.15.4; neither behaviour they
add applies here (Linux real-time audio promotion with no CPU budget, which
the fork's output never asks for, and a Dock-only macOS mode upstream does
not use).

Taken and adapted to Fastsonic:

- Windows Media Player skins (`.wmz`, `.zip` or a folder) in the mini
  player, beside Winamp skins, with Settings' Mini player section split by
  skin kind and Random as a switch (`d722d489`). GIF pictures decode
  through image's `gif` feature.
- Settings > Storage shows the size of the artwork cache, the audio cache
  and the play history, measured on the backend runtime while the section
  is visible, and Clear audio runs there too, emptying what an earlier run
  left even with audio caching off (`04298fd3`), without the librespot
  cache accounting.
- A Copy details submenu in the song menu: title, artist, and
  "Artist - Title" (`7ccf2450`); Copy link keeps the server's URI.
- Web links in a playlist's description open in the browser (`0a152975`),
  including bare `http(s)://` addresses in a Subsonic comment, without
  upstream's in-app Spotify links.
- The artist page keeps its scroll when a discography category first loads
  (`f51f512d`).
- With shuffle on, the header Play of a sorted or filtered list starts at a
  random shown row (`f5615772`), which includes the radio page's Play.
- MilkDrop's Time per preset counted by Fastsonic against the current
  setting, so a change applies to the playing preset and a preset that
  fails to load no longer stops automatic changes (`8b5ed04f`).
- A portable copy keeps eframe's `app.ron` in its own folder, seeded from
  the per-user file on its first run (`e1b501be`).
- A Linux window restored full screen by the compositor, with no
  fullscreen lyrics behind it, opens as a window (`094b2fa2`).
- The album and cover of a song added to a playlist from the player bar
  (`fcde734e`).
- Accessible names and focus rings for the topbar's buttons and the player
  bar's loading disc (`8b7ca39d`).

Already true here, or not applicable:

- `93b6b829`: the fork's update check already uses the backend's one HTTP
  client and downloads nothing.
- `773c9227`: the skin sliders already preview a drag; the rest is
  Soloist's volume.
- `9e98f028`: sorting album songs by plays needs a Plays column the fork
  left out on purpose (see the 0.14.2 sync, `247c2ac`).

Declined:

- Soloist (`abdf8ca5`, `8ef20c7b`, `08ad0c8d`, `d0759ec7`, `e785c531`,
  `f2690aa9`, `d09ae88b`, `38ac1bc6`, `a9bb1d70`), its Flatpak PipeWire
  socket (`9b7d7982`) and its Nix test fixes (`5f716802`, `fdbb6123`).
- Spotify Connect and remote devices (`14641bff`, `c4da45ec`, `22c5110a`),
  the Spotify session's Popular retries (`932ca444`), Home recommendations
  (`255c6fb7`), monthly listeners (`38832e64`), upcoming releases
  (`9bc5b21b`), hidden songs (`ccab2890`), playlist folders under By You
  (`e1cfc72b`) and playlist snapshot rechecks (`da9f70bb`).
- The fastframe crates and their version move (`91b511ad`) and the
  translation catalogues (`758651b1`).
- The website (`796393c4`) and the release itself (`2a57faf1`).

## Sync through upstream 0.17.1

`upstream/v0.17.1` is recorded as the second parent of the Fastsonic sync
commit. Every portable commit in the range was ported in its own fork
commit, whose message names the upstream commit and how it was adapted.
Upstream's fastframe crates stayed at 0.15.4. Most of the range is
Windows Media Player skins and MilkDrop, which carry over almost whole;
much of the rest is again Soloist and Spotify's own services.

Taken and adapted to Fastsonic:

- Windows Media Player skins run as Windows Media Player ran them: a
  sandboxed JScript interpreter for skin scripts (`2d05a39e`, `11157ba9`,
  `eaab50bd`), a skin runtime that also reads skins with damaged zip
  headers (`20ba019d`), and the renderer and control fixes after it
  (`b2bc28b7`, `48be87d2`, `db102e76`, `1fba9bf0`, `7bd0dddc`, `5a7c8d82`,
  `aaa906b7`, `c38c4361` folded into its parent). Settings gives each kind
  of skin its source and one folder button (`72877ab1`) and shows skins as
  preview cards (`9b26a46f`, `991a22bf`, `bd1cb961`, `efa35d7b`), without
  upstream's Settings-search demo flags, since the fork's Settings has no
  search. Hyprland loses its border round a skin (`7bd0dddc`).
- MilkDrop inside a skin's pane (`c2a413f6`), with the pane's ring delayed
  by the audio queued at the device like the rest of the fork's tap, and
  in the classic skin's generic window (`ed62a2b8`), with
  `assets/skins/fastsonic.wsz` rebuilt from `examples/default_skin.rs`.
- MilkDrop behind full screen lyrics (`467b0cd7`, `92642a73` folded in,
  `5e931fd1`), where clicking switches the backdrop between MilkDrop and
  the album art, and the art leaves MilkDrop alone (`6ced8ade`); a full
  screen button on the player bar (`3ae2b946`), fitted to the fork's bar,
  which has no devices button; the sung line stands out in the theme's
  accent (`ef949f09`, `eb3f2df6`, `4238db5b`), and MilkDrop starts after an
  update.
- MilkDrop docked in the mini player, kept to the player's width
  (`60c9f1f3`, `38baf124`).
- Skin details: previewing a volume drag (the skin half of `d5175da1`),
  fallback bar colours (`505f2b02`), a slim strip of the sound
  (`f05aad57`), waiting for the window and reaching the preamp
  (`a5675ea8`), reopening the mini player after a quit from a skin
  (`bb2f75b9`), and Hyprland's blur off behind skins (`58d9c8c7`).
- Upstream's own Windows Media Player skins ship as Fastsonic Tall and
  Fastsonic Wide (`5bc072e4`, `ecd35e24`, `d14b0c57`, `72f8ca2e`), with
  upstream's artwork and the archives rebuilt from the renamed sources by
  `examples/ribbon_skin.rs`, whose sources stay byte for byte on Windows
  (`c97f46bb`). A new install opens the mini player in Fastsonic Wide
  (`11b87b7b`); a settings file that names a skin, or none, keeps it.
- A playlist shows its song as playing only while it is the playing
  context (`5a359cc9`).
- A paused song of a sorted playlist keeps its playlist across a restart
  (`89c0e5fe`), without the half about Spotify's last state.
- A restore whose saved song left its playlist on the server plays that
  song on its own with the saved queue after it, in the engine, rather than
  the playlist's first song (`b9332612`'s symptom; upstream's trigger is a
  librespot fallback).
- Artist pages gain a Compilations chip (`6a22cddd`), and every
  discography chip now filters: until this sync each showed the whole
  `getArtist` list. Categories come from OpenSubsonic `releaseTypes` and
  `isCompilation`, and Appears on from albums that do not credit the
  artist.
- Shift+Q and Shift+N add the selected songs to the queue or play them
  next (`92cf9665`).
- Page chips stay on one scrolling row (`37f6da09`).
- "Mini player" whatever kind of skin is on (`800facb6`).
- Settings and other pages keep their scroll across the mini player and
  the tray (`3767d53a`).
- A failed LRCLIB lookup is asked again after 5, 15, 45 and 120 s before
  the failure shows (`fc76af90`); the server's own lyrics never fail that
  way.

Already true here, or not applicable:

- `1155dee9`: the fork's chips already wrap.
- `1aae7124`: guards against a late Spotify poll; the fork's playing
  context arrives from the engine with its track.
- `687dbdb4`: selects the song a Spotify track link names; the fork opens
  no links.
- `3960ed89`: the docs it adds are the website's and Soloist's.

Declined:

- Soloist (`b51b7755`, `8e65c56a`, `f0584788`, `ea091c86`, `29425fdc`,
  `45c18eee`, `722287b7`, `43fa2db6`, `9b47b55c`, `195ddfb2`, `bed3235b`,
  `2b692cc4`, `dd067f3d`, `da10519f`, `e2a9f1ca`, `029f5a35`, `efb8a6e8`,
  `26d712c4`), and the Soloist volume half of `d5175da1`.
- Spotify links in the search bar (`aac03b88`), Spotify's lyrics
  (`5cb44618`, `ba095e38`) and the Client ID wording (`966f9b33`).
- The translation catalogues (`f2f5330f`, `26ae69d1`, `d1cab458`,
  `1bf2f815`), the account repository policy (`7163c71f`, `37923223`),
  the Arch packages (`d9710b9c`) and the DMG's size (`3563c578`), which
  the fork builds differently.
- The website (`bf9371ba`, `160141f8`, `1bfd18ae`, `4959e110`), the release
  notes (`6513e38b`, `59d0a5ce`, `a6fa73ff`) and the releases themselves
  (`ca2cfab6`, `d22e8185`).

## Sync through upstream 0.17.2

`upstream/v0.17.2` is recorded as the second parent of the Fastsonic sync
commit. Every portable commit in the range was ported in its own fork
commit, whose message names the upstream commit and how it was adapted.
The range is small: most of it is Soloist, Spotify's own services,
upstream's self-updater and its website.

Taken and adapted to Fastsonic:

- The heart's menu is a checklist (`2128cb4e`): Liked Songs and each
  playlist known to hold the song are checked, Done applies the changes as
  one action (star or unstar, `songIdToAdd`, every copy out through
  `songIndexToRemove`) and a click outside changes nothing. A playlist
  whose rows are not all held shows as unknown and is never emptied of the
  song. Unlike upstream, the app keeps each edit it sends until a full read
  agrees, so a lagging read cannot clear a check. Every playlist picker
  shows covers. The duplicate questions' queue is left out with the
  confirmation it belongs to (`930480d`, declined above).
- The logs, the crash log and the folders made for them and for private
  files are the user's alone on Unix (fastframe `e341da9` and `f1bd05d`,
  arriving upstream with the fastframe 0.16.1 bump `d0c2f052`), in the
  fork's own log and `util::write_with`; the state folder made at start is
  private too.
- No rectangular shadow round skin windows on Windows (`eb0596b7`).
  Upstream moved to an egui fork revision for it; this fork keeps egui from
  crates.io and subclasses the see-through mini player's window instead.

Already true here, or not applicable:

- `6b4a6fa0`: a clicked queue row already starts at once, since the
  engine's `skip_to` moves to the row in one step and loads only that
  song; the rows above never play.
- `047a0b8d`: the demo's `place_skin` already carries that `cfg`.

Declined:

- Soloist (`d4a91791`, `353d1d3a`, `3e41c012`, `d7dbe668`).
- Spotify and its devices: Sonos (`d5160e5c`, `b99170f2`), Recent's
  pairing with Spotify's own plays (`dd225bac`), Spotify's queue padding
  (`6bbcf5c8`), shuffle that Spotify forbids (`df755258`) and librespot's
  picked-song fix (`7e28c310`).
- Upstream's self-updater: package installs' update commands
  (`54019718`), installing at the next start (`214a9ca9`, `793d2a0d`),
  the Updates section (`e11e1dee`) and the sign-in redirect address that
  shares its widget (`40cd04af`). The fork's update check only links to
  the release. The rest of fastframe 0.16 is that updater.
- Omarchy's own shades (`b75af93a`): the fork has no Omarchy palette.
- The translation catalogues (`eada9e75`), Fedora COPR (`58ec4560`), the
  website and its docs publishing (`672d665f`, `0afc9bcb`, `d3ad3a61`,
  `733c1684`, `b54adb16`, `52863632`), the release notes (`0a8a409e`) and
  the release itself (`aae7452b`).

## Sync through upstream 0.17.3

`upstream/v0.17.3` is recorded as the second parent of the Fastsonic sync
commit. Every portable commit in the range was ported in its own fork
commit, whose message names the upstream commit and how it was adapted.
Most of the range is Soloist, Spotify's own services, and egui, winit and
librespot fork revisions.

Taken and adapted to Fastsonic:

- A song whose audio stops arriving after a network change is held where
  it got to and opened again from that byte on a new connection
  (`95bdd4d4`, `43cd847d`, `9ff5879e`). Upstream's fix reconnects
  librespot's session; here the engine's own stream gives up on a wait
  after 7 s without a byte instead of reqwest's 30 s, which also froze
  Pause and Next, and keeps upstream's limits: a retry counts as working
  only once sound plays, three that brought none back in ten minutes or
  six in half an hour end it.
- Full screen lyrics stop growing the font atlas without bound
  (`c31bba55`) and paint their backdrop as one layer (`8c539711`); the
  MilkDrop backdrop is untouched.
- A cover whose cached bytes do not decode is dropped and read again after
  5 and 10 s (`458694db`). The fork has no network event like upstream's,
  so going back online is read from the power state's online flag, which
  Linux does not report.
- The mini player's playlist shapes and orders right-to-left text with
  harfrust (`eaaf3c6c`), already built for epaint, so no crate is added.
- A skin window on the seam of two differently scaled displays stops
  resizing every frame (`721bb03f`).
- The worn skin is read again when its file is rewritten (`b717bbc5`).
  Upstream watches the skins folder with `notify`; the fork polls the one
  worn file once a second while the mini player is open, adding no crate.
- Cmd+F and Ctrl+F select the search query (`2221816a`).
- A playlist id that is not plain letters, digits, `.`, `_` or `-` names
  its disk cache in hex (`7327f842`). The other half, a cache read on
  every frame, never happened here: the read is asked once with the
  playlist's first page.
- Windows gives the main window its minimum size back after leaving it
  tiny (`5183622a`).
- Windows frames are paced with `DwmFlush` instead of a vsync swap
  (`4aea9209`). Upstream moved to an egui fork revision (emilk/egui#8900,
  unmerged); this fork turns eframe's vsync off on Windows and waits for
  the compositor at the start of each frame. Not run on Windows.
- The title bar's drag area is no Tab stop (fastframe `329fb7d`, with the
  fastframe 0.17.2 bump `510456f1`).
- `fastsonic.log` is kept under 10 MiB (`71e515d4`, fastframe `aca8301`),
  in the fork's own log writer.
- The Nix flake's lock moves to a current nixos-unstable (`7b5bf364`).
- CI: Windows caches keyed on the MSVC version (`dd606d11`),
  download-artifact v8 (`915ccca4`) and action-gh-release v3
  (`33e852c5`).

Already true here, or not applicable:

- `9d40c94a`: the fork's notch overlay already orders its panel only when
  it changes.
- `36efbad0`: `getAlbum`'s songs carry their `albumId`, so the playing
  title already links to its album.
- `15336660`, `0d3422ba`: the fork's CI has no Nix job.
- `e421c3c3`: the fork's Flatpak does not use the shared keyring; the
  credential is in `credentials.json`.

Declined:

- Soloist (`5e3cf01f`, `3db0017f`, `af4d38fa`, `3cd84315`, `ed9d8ab9`,
  `5491bc92`, `6fed6e24`, `b6685899`, `8a3b53a6`, `fb668f6f`, `a5fb7f35`,
  `f87451b0`, `f2039da8`, `cf823e62`, `6b4b8936`).
- Spotify and librespot: Liked Songs for non-ASCII account ids
  (`98267c12`), autoplay after a lone song (`9f64f4a7`), adder names
  (`d7731935`), Sonos volume (`e1addc59`), seeks on another device
  (`33e67be2`), the waiting load and refused audio keys (`8b6270d0`,
  `01919f79`) and local files (`2a1d48ca`).
- The egui and winit fork revisions for a display going away
  (`837030b7`: Wayland outputs bound after a round trip, macOS redraws
  held during a scale change, winit's half of the Windows minimum size).
  None is released or merged upstream of crmne's forks, and this fork
  keeps egui and winit from crates.io. A Wayland session that adds and
  removes a monitor while Fastsonic sits in the tray can still lose its
  connection when the window comes back.
- Upstream's self-updater: the rest of fastframe 0.17 and the Windows
  restart toast (`a3bd0f28`). The fork's update check only links to the
  release.
- Takt (`e18b7316`, `10f68a13`), the website (`de570710`, `e457255b`),
  the release notes (`4510aef6`) and the release itself (`4b606de5`).

## Sync through upstream 0.18.0

`upstream/v0.18.0` is recorded as the second parent of the Fastsonic sync
commit. Every portable commit in the range was ported in its own fork
commit, whose message names the upstream commit and how it was adapted.
Most of the range is Soloist, Spotify's own services, packaging and the
move of the whole interface onto fastframe-ui.

Taken and adapted to Fastsonic:

- A search page filtered to Songs, Artists, Albums or Playlists loads the
  next 50 of that kind as it scrolls (`1d47ddee`). Upstream pages
  Spotify's ten-a-request search up to offset 1000; here a further page is
  `search3` asked for one kind from its offset, with no cap, and the
  Playlists filter, which `getPlaylists` capped at 50 too, pages its local
  matches the same way.
- The player bar names the playing song's format, such as `FLAC 24/44.1`
  or `MP3 320`, in the accent colour when lossless (`8d13a965`). Upstream
  reads it from Soloist's log; here the engine publishes what its decoder
  opened, with the server's `bitRate` only while the stream is the file
  the server described.
- No empty room past the last lyric line, in the panel and full screen
  (`69b4cf38`).
- A MilkDrop pane, in a skin's visualizer or behind full screen lyrics,
  fetches the preset packs the first time it shows with none (`b6e923d8`).
- The play disc's hover follows the theme's text colour instead of white
  (`6bc0a57d`); the fork has no episode page, upstream's other disc.
- An error identical to the newest toast is not shown again while that
  toast is under three seconds old (the toast half of `a8a3a0df`).
- The taskbar vtable test skips a session with no taskbar window
  (`5ab5560e`).
- From fastframe 0.17.2 to 0.19.0, which arrive with `3647d912`, ported
  into the fork's own code:
  - A saved file whose path is a symbolic link stays a link; the write
    replaces the file it points to (`4fa5c5d`).
  - When copies run at once because the check for a running Fastsonic
    could not be made, a start never replaces a log a running copy still
    writes: the run before goes to the next free
    `fastsonic.previous.N.log` (`c105a7a`, with the part of `aca8301` the
    0.17.3 sync left out).
  - Show raises the open window on Hyprland, through `hyprctl`
    (`2f0a4c0`).
  - The Catppuccin Frappe and Macchiato, Dracula and Alucard palettes
    (`a7dc9bd`, `46a5634`), which an upgrade brings once.
  - A wheel notch scrolls as far as in Chrome (`03d4a5d`, upstream's
    #1458): 40 points a line on macOS, where it went three times as far,
    120 on Linux, and Windows' lines-a-notch setting.
  - Windows' caption buttons fill the header and reach the corner of a
    maximized window (`56c2665`).
  - Fallback fonts: variable faces at regular weight (`0044f2a`,
    `3297554`), faces for Tai Le, Limbu and other scripts (`9ca9061`),
    Windows' own interface faces first (`015b816`), each script drawn
    with the face chosen for it (`6be71b2`), and one family name per
    weight (`4c2a342`).

Already true here, or not applicable:

- `c842fc7f`: the fork's storage test already draws only Settings, offline
  and without the sample library, so no cover can land in the art cache.
- `c4c4bbcc`: Done fell out of fastframe-ui's dialog; the fork's own
  shortcuts dialog keeps it in view (`the_shortcuts_dialog_fits_a_small_window`).
- `099c07cc`: the fork does not use `notify`.
- fastframe `630727f`, `f575e04` and `140752e`: the fork's tray already
  sleeps until its next pass, a macOS menu click already wakes an open
  window, and its font readers are already private.
- fastframe features upstream's app never uses: the MPRIS playback rate
  (`6f5f711`; the fork always plays at normal speed), a tray icon named
  by file (`8faf28f`), traffic light insets (`a0522d1`, `b70c5be`,
  `6e12767`), the platform monospace face (`f3bf06e`), a touchpad scale
  (`1d4fc77`) and fastframe's autoscroll (`e5ca84f`; both keep their
  own). `2695806`, `ecd4ffd` and `0377bf4` work on crmne's egui-winit and
  winit forks.

Declined:

- Soloist (`8ca4d512`, `181d405a`, `1b4b5dda`, `cc9e618b`, `c9a4d4bd`).
  Its quality and normalization preferences have no counterpart: the fork
  streams the original file and already offers ReplayGain.
- Spotify: its own playlists after an early sign-in (`c43c3606`),
  pre-saved albums' countdown (`321295a3`) and the Connect device half of
  `a8a3a0df`.
- fastframe-ui (`3647d912`): every control redrawn with fastframe-ui on
  fastframe 0.19, egui 0.38 from crmne's egui fork and crmne's winit fork.
  This fork keeps egui 0.36 and winit from crates.io and its own widgets.
- The rest of fastframe 0.18 and 0.19: fastframe-ui and its looks,
  including Inter at its display size (`cceded3`), which comes with
  upstream's new look; colour emoji (`2c7428b`, `07aaebf`);
  notifications; the egui 0.37 and 0.38 moves; and the self-updater.
- native-packages and its distribution (`0f70d924`, `d4b2d887`,
  `97830440`, `6f44a068`, `ac64efc0`, `fbda30df`), Takt (`b79098ee`), the
  website and its installer (`aa1b4767`, `b6f90f7c`, `51f08e84`) and the
  release itself (`231797af`).

## Sync through upstream 0.19.0

`upstream/v0.19.0` is recorded as the second parent of the Fastsonic sync
commit. Every portable commit in the range was ported in its own fork
commit, whose message names the upstream commit and how it was adapted.
About half the range is Soloist, Connect devices, Spotify's own services,
the beta channel, packaging and translations.

Taken and adapted to Fastsonic:

- Lyrics:
  - The sung line fills word by word where the lyrics time their words
    (`6fff2a6a`, `826c216c`, and the motion pin of `aeedc257`). Here the
    server is asked for the words' times (`enhanced`), stamps it left in the
    text are read too, and the words are coloured in the finished line, where
    upstream lays them out one by one.
  - A song with no lyrics is asked about again after a week, not a month
    (`9217b4d2`). Upstream changed LRCLIB's answers only; here the server's
    follow the same rule.
  - The dash before a featured artist goes too when a song is looked up on
    LRCLIB (`f33cf7b0`).
  - The title and artists by the cover in full screen open their pages
    (`121209bb`).
  - Paused lyrics without timing no longer repaint the window at full rate
    (`7cd65143`).
- Playlists:
  - The playlist on screen picks up changes made in another app, without
    losing the scroll position, the filter, the sort or the picked songs
    (`bf10fdc3`). Upstream reads the playlist's header; here one
    `getPlaylists` every five minutes says whether to read it again.
  - A playlist's saved songs show, and play, while the server has not
    answered or cannot be reached (`fae75426`).
  - A new playlist shows the songs it was created with (`a53b0ad9`). The
    same race was open to every playlist edited while its rows were read.
  - The heart's checklist finds the playing song in playlists that were
    never opened (`7b5c2ea3`). Subsonic has to answer each one whole, so
    one look reads at most 20.
  - A playlist's cover, song count and version follow its songs, on its page
    and in the Library (`a3e46075`). Upstream asks for one playlist's images;
    here the answer that rereads the songs has them, and the list of
    playlists is asked again for the cover that Navidrome 0.64 and later make
    some seconds later. A cover saved in the fork's own editor stays, and
    copies kept under the id it gets are dropped.
  - The header says that a playlist is private (`dafd7200`). Its count of
    saves has nothing to go by on a Subsonic server.
- Song lists:
  - Sort by artist, from the Title heading (`cba090d8`).
  - A heading above each disc of a multi-disc album, with the title an
    OpenSubsonic server has for it (`2d150732`).
  - An artist's page leads to their songs you liked (`47c05c3e`, `5d5b5367`).
    Upstream avoids loading all of Liked Songs for it; `getStarred2` answers
    with every one at once, so here the count is exact and all of the list
    plays. A song liked while the list is here no longer empties it.
- A sleep timer in the playing song's menu (`772e73b6`, `1c831859`).
  Upstream works out the end of a song from the clock; here the engine
  stops between two songs, so nothing of the next one is heard. That one
  can wait for hours, so a play is now dated from when it is first heard.
- A palette that goes to a page, playlist or recent search with Ctrl+K, or
  Cmd+K on macOS (`0f5bf816`, `ddb860fa`), with Your top songs where upstream
  has podcasts.
- The player bar and top bar:
  - The song's format moves from a badge to a line under its artist
    (`76cf9e68`), after getting its own tooltip back (`d29c1041`). The
    fork's engine names it, and a song still opening keeps the line's room.
  - Listening activity and the mini player's button trade places
    (`d629144e`).
  - Pause cancels a play that waits for the engine to connect (`ecfdd8a9`,
    `e2782721`). Here the queue the last session left stays owed until a
    play carries it out.
  - The play button's spinner fades in (`b56bd36e`).
  - The window's minimum size stays within its monitor, and the top bar
    leaves out what does not fit (`e1170e51`, `175cde5a`). The fork's
    minimum has a height as well, which the monitor caps too.
- Less drawing while idle: a notice draws only while it fades (`775aff4b`),
  and a relative date only when its words change (`4b850f11`).
- Cards and dragging:
  - A row of cards scrolls a page with round arrows, or by dragging it, and
    has no scroll bar (`ff1aa9c0`, `77e48527`). Only the primary button
    drags here: a held middle button would have scrolled it twice.
  - Albums can be dragged onto playlists and Liked Songs (`6900e1f4`,
    `b1b1b12c`). One `getAlbum` answers every song. An album's card is
    picked up where the other cards still scroll their row.
  - Several picked songs move together within their playlist (`1339f34e`).
    Subsonic has no reorder call, so however many move, that is one read
    and one write; and playlist edits reach the server one at a time, so a
    second move no longer overwrites the first.
  - A queue row dropped back on the queue is never queued again
    (`2f1425a5`).
  - A middle click scrolls the shelf under the pointer (`b459f1c1`).
- Covers load ahead in the queue and on the Albums and Artists pages, and
  not on a metered connection (`215603d2`). Each list asks for at most
  eight at a time, because the server is the listener's own.
- Playback:
  - A device that briefly fails to open again no longer stops the music
    (`55f25727`). Upstream waits inside its sink; here the engine's loop
    goes on, so Next and a seek are answered meanwhile.
  - Previous on a restored playlist's first song starts it again (the
    restored half of `066fcac0`).
  - The limiter works out no decibels below its knee (the limiter half of
    `007160ea`).
- The window and the platforms:
  - Opening the skins, MilkDrop or themes folder no longer freezes the
    window until the file manager quits (`a7f14e9e`).
  - Quitting in full screen lyrics no longer brings the window back full
    screen on macOS (`546bc527`), and the MilkDrop window opens on a screen
    that is connected (`26d6c771`).
  - MilkDrop's pane draws without AppKit on macOS (`a368402f`).
  - Icons keep their textures while a hover changes their size
    (`576a37c8`).
  - A dropped backend stops its worker (`5b66d965`).
  - A Japanese title in a skin's marquee is drawn at the bar's own height
    (`14afc3ed`). Below the playlist's text size it is smoothed, where
    upstream's hard pixels lose strokes.
  - From fastframe 0.19.1, ported into the fork's own code: a touchpad glide
    ends when the pointer moves away (`2f47611`), and Windows' own faces draw
    Chinese, Japanese and Korean before other fonts (`58348ff`).
- Builds and dependencies:
  - The macOS app is built for macOS 11, as its bundle promises
    (`b5edfc9b`).
  - The Flatpak is built for ARM too, on Freedesktop 26.08 (`9a77ef84`,
    `d6035825`), as a matrix of the release's one job.
  - Crates with security advisories (`13b39c79` and part of `d98097d7`) and
    the other shared crates (`b480b13f` and the rest of `d98097d7`) move to
    the versions of upstream's lockfile.
  - The guide explains the black window on Windows laptops with two GPUs
    (`fa0eb05d`, `4f879dc4`).

Already true here, or not applicable:

- `85a75bbb`: a song radio already counts the song it starts from.
- `65345c7f`, `29197813`, and the player half of `066fcac0`: the engine
  publishes the song Previous goes back to before it opens it, and already
  restarts the first one.
- `1213032d`: a playlist arrives whole, so shuffle already starts anywhere
  in it.
- `4f4f3534`, `24a3adc7`: Liked Songs and playlists arrive whole, with no
  pages to scroll past or load in bulk.
- `6785aed2`: every song a Subsonic server lists can play.
- fastframe `2d46d1b`: the fork never left mpris-server 0.10 and zbus 5, so
  its Flatpak kept its media controls on Ubuntu 24.04 and Linux Mint 22.
- `832e9d79`: the fork has no Objective-C of its own to link.
- `81edc772`: it gives the Connect device badge the padding of the update
  badge, which is the only one here.
- `e7fa7fbf`: the theme buttons already stand clear of the theme menu.
- `d475b1b2`: the account menu is egui's own popup, which already holds
  still at a fractional zoom; only the test was taken.
- `186e7244`: the fork reads no lyrics from a file's tags.
- `42a5240d`: the card under the notch has been a nonactivating panel whose
  buttons take the first press since the fork added it.
- `b99a2320`: the fork's copy menu test already clears what each of its
  frames loads.
- `89b34646`: the discography test already scrolls far enough on every
  platform.
- `ab78b968`, `7ce25020`: the fork's CI has no Nix job and its docs no Ruby
  site.
- `d30baf59`, `cf6c89e9`: comments on code the fork does not have.

Declined:

- The beta channel (`86b26122`): the fork publishes no package repositories.
  A tag with a suffix stays a GitHub prerelease that the update check never
  offers.
- Upstream's package repository and updater (`f6098000`, `336a8ae4`,
  `bea98b9c`, `0d72fbfb`, and fastframe's updater changes `53ef77e`,
  `9f6c742`, `be6bf98` and `ac9c664`).
- Soloist (`7874464e`, `42b32fca`, `cbda6926`, `89c27501`, `a7891baf`,
  `f3de4821`, `829a5a23`, `3221d14e`, `2cb7094e`, `fa13b712`, `0d44180c`,
  `0d3d96b4`, `e2a9e287`, `1f93020f`, `32b22684`, `506426f4`, `697b5778`,
  `3f7f1b40`, `7357d410`, `a152a9c4`, `a039ce9f`, `b46423e9`, `7486418f`).
- Spotify Connect, Cast and Sonos (`e4a62dbf`, `76c11e25`, `50ed76af`,
  `25c5d031`, `f70672b7`, `86bd564d`, `1eff74bd`, `04b9ea23`, `6a212003`,
  `c295ff2c`, `5f6cab57`, `16612cd1`).
- Spotify's own services: the playback session's reads and the Web API quota
  (`dd642bb2`, `319fc717`, `66b44992`, `eb61ec4b`, `11751e57`, `02f6e540`,
  `045fec4d`, `6b0df0fb`), local files (`d9709d3b`, `51e7bb1f`), adders'
  pictures (`7544a6a0`; Subsonic does not say who added a song), podcasts
  (`4979239b`, `7b1f1bf4`, and the episode half of `007160ea`), and the audio
  key and Client ID wording (`1fdb3c4c`, `871a4696`).
- Skipping songs a playlist already has (`44c5b336`): a button in the
  duplicate confirmation declined above (`930480d`).
- jiff 1.0 (`31d7ec3a`): it only renames what the fork calls, and
  env_logger still brings jiff 0.2, so the build would carry both.
- The egui and winit fork revisions (`7a1ea408` and the rest of `5ae9c3f0`):
  text fields that clip tall marks, Ctrl+Alt characters on Windows, a
  cancelled touch that leaves a button pressed, and the old window frame
  flashing when full screen ends on Windows. This fork keeps egui and winit
  from crates.io, so these wait for their releases.
- Colour emoji (fastframe `d0c83ee`) and fastframe's credit in About
  (`8ded37c6`).
- The translation catalogues (`78af8685`, `8ca27e60`, `31646d50`,
  `9c4f1c05`, `cc078a27`, `c5d1799b`).
- The website and its download page (`5cfb0302`, `35139df8`, `f2c2d40a`,
  `12bb71ac`, `507f0043`) and the releases themselves (`89483b62`,
  `ba128427`, `89a7c12e`, `1ae9b885`).
