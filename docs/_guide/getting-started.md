# Getting Started

## Install

Release builds for Linux, macOS and Windows are on the
[releases page](https://github.com/rwojsznis/fastsonic/releases), with a
`checksums.txt` beside them. The macOS app is signed with a Developer ID
and notarized by Apple, so it opens like any other downloaded app. The
Windows build is not signed, so SmartScreen will object on first open.
There is no Homebrew tap and no AUR package.

SmartScreen may warn about an unknown publisher the first time a Windows
file runs; choose **More info**, then **Run anyway**. The Windows files are
not signed with a publisher certificate, so Windows has no publisher name to
show.

To check a Windows download against `checksums.txt`, print its SHA-256 hash
in PowerShell and compare it with that file's line, ignoring letter case:

```powershell
Get-FileHash "$HOME\Downloads\fastsonic-v*-pc-windows-msvc*"
```

If Windows Security flags a download, open **Windows Security → Virus &
threat protection → Protection history** and note the threat name. Include
it, and the file's hash, when you
[report the problem](https://github.com/rwojsznis/fastsonic/issues/new?template=bug.yml).
To ask Microsoft to review the file, send it through
[Submit a file for malware analysis](https://www.microsoft.com/en-us/wdsi/filesubmission)
as incorrectly detected.

On Windows, the ZIP is a portable copy: extract it anywhere and open
`fastsonic.exe`. It keeps its settings, sign-in and caches in a
`fastsonic-data` folder next to it, starting the first time from a copy of
the installed copy's settings and sign-in, so the folder carries everything
(see [portable copies](../_reference/settings-and-files.md#portable-copies)).

Uninstalling on Windows while the installed copy runs stops before removing
anything and offers **Retry**, **Close Fastsonic** or **Cancel**. Close
Fastsonic ends that copy at once, never a portable one elsewhere. A silent
uninstall leaves everything in place instead.

Fastsonic draws its window with OpenGL 2.0 or newer, which the graphics
driver of any current PC or Mac provides. A virtual machine or remote session
without a graphics driver, such as Windows on the Microsoft Basic Display
Adapter, may not offer it; Fastsonic then cannot open its window and says
so in a dialog that offers to open this page: a message box on Windows, an
alert on macOS, and zenity or kdialog on Linux (with neither installed, the
reason is only in the log). Install the machine's graphics driver or enable
GPU acceleration for the virtual machine.
Snapdragon PCs running Windows on ARM have no OpenGL in their graphics
driver; Windows provides it through Microsoft's OpenCL, OpenGL & Vulkan
Compatibility Pack from the Microsoft Store, and when it is missing
Fastsonic says so and offers to open the pack's Store page, whichever
installer it came from. On an ARM PC, use the aarch64 installer: the x86_64
one runs there only under emulation, and asks before installing.
There is no separate software-rendering mode. MilkDrop needs OpenGL 3.3.
The log records the OpenGL renderer each window got, and the error when one
could not open, so a launch that shows nothing still leaves something to
report.

To build instead, with [Rust](https://rustup.rs) 1.95 or newer:

```sh
git clone https://github.com/rwojsznis/fastsonic
cd fastsonic
cargo install --path .
```

MilkDrop is enabled by default and builds projectM from source, which also
needs CMake, a C++ compiler, and libclang. Use `--no-default-features` if you
do not want MilkDrop. The repository's `nix develop` environment includes the
complete toolchain.

On Arch Linux:

```sh
sudo pacman -S --needed alsa-lib libpulse libxkbcommon wayland cmake clang
```

On Debian or Ubuntu:

```sh
sudo apt install libasound2-dev libpulse-dev libxkbcommon-dev libwayland-dev \
  libgl1-mesa-dev cmake clang libclang-dev
```

On Windows, the default build needs Visual Studio 2022, CMake, LLVM, and vcpkg
with `glew:x64-windows-static-md`; set `VCPKG_INSTALLATION_ROOT` to the vcpkg
folder.

Text is drawn the way the desktop draws its own: on Linux, Fastsonic reads the
font hinting and antialiasing settings from the desktop portal, or from
fontconfig, once at startup; macOS text is unhinted, as CoreText draws it; and
Windows uses slight hinting. Fastsonic uses system fonts for scripts that its
interface font does not cover. Where the face chosen for Chinese characters
lacks the simplified forms (a Japanese face does), a face that has them is
added behind it; on macOS the same goes for Japanese forms a Chinese face
lacks. On Linux, install `noto-fonts` and `noto-fonts-cjk` (Arch) or
`fonts-noto` and `fonts-noto-cjk` (Debian or Ubuntu) if titles appear as empty
boxes.

## Connect to your server

Start the app and enter:

1. The base URL of your server, such as `https://music.example.net` or
   `http://192.168.1.20:4533`.
2. Your server username.
3. Your password.

Press **Connect**. Fastsonic sends the password once to Navidrome's login
endpoint and stores the salted Subsonic token returned by the server, not the
password. A bare host is treated as `http://`; HTTPS certificates must be
trusted by the operating system. See [How It Connects](../_reference/how-it-connects.md) for
the exact network and credential behavior.

If the server sits behind a gate such as Cloudflare Access, choose **Extra
headers…** under the password and enter the headers it wants, one
`Name: value` a line. For Cloudflare Access, create a service token, allow it
in a Service Auth policy on the application, and enter both of its headers:

```
CF-Access-Client-Id: <client id>.access
CF-Access-Client-Secret: <client secret>
```

The headers are sent with every request to the server and to no other host,
and are kept with the sign-in until you sign out. The server address must
start with `https://` for them to be sent.

Fastsonic supports Navidrome 0.51.0 and newer. Other compatible
Subsonic/OpenSubsonic servers can provide the core library and playback
features; Navidrome-only personalisation sections may be empty.

## Basics

- Closing the window keeps music playing from the system tray (the menu bar
  on macOS) by default. Reopen it from the tray or Dock, and quit from the
  tray menu or Ctrl+Q (Cmd+Q).
  On macOS, Settings can also keep Fastsonic out of the Dock, in the menu
  bar only.
- Fastsonic can start with your computer. Under **Settings > Playback on
  this computer**, **Start with your computer** opens it when you log in,
  **With the window** or quietly **In the tray** (**In the menu bar** on
  macOS).
- The tray icon can match your panel. On Linux and Windows, **Settings >
  Playback on this computer > Tray icon** shows it in colour, white or
  black. The macOS menu bar already draws it black or white to match itself.
  Show on an open window brings it forward; Wayland compositors refuse
  that to the app itself, except niri and Hyprland, which Fastsonic asks
  through `niri msg` or `hyprctl dispatch` to focus the window and switch
  to its workspace.
- Space plays and pauses—even when a row or button has focus—Ctrl+F or `/`
  searches, selecting the current query so typing replaces it, and `Q` opens
  the queue. The other single-key shortcuts, such
  as M, S, R and B, also work from a focused song row; text fields keep
  these keys for typing, and an open dialog keeps the single letters.
  Ctrl+/ shows every shortcut. On macOS, Cmd replaces Ctrl.
- Page Up and Page Down scroll the page by a screen, and Home and End go to
  its top and bottom. A text field, an open menu or a dialog keeps these
  keys, and they leave the selected songs as they are.
- A mouse wheel notch scrolls as far as it does in Chrome: 120 points on
  Linux, 40 for each line macOS reports, and on Windows 100 for the
  default of three lines a notch, following the lines set under Mouse in
  Windows Settings.
- Right-click a song, playlist, album, or artist for actions such as Play
  next, star, add to playlist, and copy link.
  In **Add to playlist**, each playlist shows its cover; type to filter,
  use Up or Down to pick a match, and press Enter to add the song to it.
- **Pages keep their shape while they load.** Until the server answers, grey
  rows and cards in the shape of the songs, albums and artists to come stand
  in for them. A list that is loading more at its end still shows
  **Loading…**.
- **The heart likes, then checks off playlists.** In the player bar, the
  heart stars the playing song, adding it to Liked Songs. Once it is liked,
  the heart opens a list of your playlists with their covers, Liked Songs
  checked at the top. Check the playlists the song belongs in, uncheck Liked
  Songs to unstar it, then choose **Done**; nothing changes before that, and
  a click outside the list changes nothing. A playlist whose songs Fastsonic
  has read in full shows a check when it already holds the song, and
  unchecking it takes every copy of the song out. A fainter circle marks a
  playlist not read in full, which may already hold the song: checking it
  adds the song, as another copy if it is there already, and leaving it
  unchecked leaves the playlist as it is.

## Lyrics

Choose the microphone button in the player bar, or press **L**, to open lyrics.
Synced lyrics follow the playing line automatically. Scroll to pause following,
choose **Follow** to resume it, or choose a line to seek there.
Scrolling to the end of synced lyrics removes the empty room once the lines
below the sung line fill the view. Near the end, just enough room remains for
the sung line to reach its follow position about a fifth of the way down.
Untimed lyrics stop with only a small margin below the last line. The expand
button in the lyrics panel or at the right of the player bar, or **F** when no
text field has focus, opens the full-screen view;
press **F** or **Esc**, or choose the shrink button, to return to the previous
window mode. In a wide window, the cover sits beside the lyrics; a song with no
words shows its cover alone. There, **Q** shows or hides the queue as a column
on the right without leaving full screen, and a Queue panel open when you
enter becomes that column. Drag the column's left edge to resize it; the Queue
panel keeps the width you choose.

Press **V** in full screen lyrics, or click anywhere that isn't a line of
lyrics or a control, to put MilkDrop behind the words instead of the cover's
art, and do the same again to bring the art back; Fastsonic remembers which
you chose. **N** and **P** change the preset there. The picture is dimmed as
far as it takes to keep the words clear, and holds still while the music is
paused. It uses the presets you have: with none, they are downloaded and the
art stays until they arrive. It follows the sound after the equalizer and
before the volume, like every visualizer.

Click the album art in full screen lyrics to leave MilkDrop alone on the
screen, edge to edge and at full brightness, even if it was off. Move the mouse
to see the player's controls for a few seconds; the cursor hides with them.
Any other click brings everything back as it was, and **Esc** leaves full
screen. **V**, **N** and **P** still work. A song with no art, or a computer
with no MilkDrop to show, stays as it is.
