# Getting Started

You'll need your music server's address, username and password. Fastsonic
works with Navidrome (0.51.0 or newer), Gonic and other Subsonic/OpenSubsonic
servers.

## Install

[Download Fastsonic](https://github.com/rwojsznis/fastsonic/releases) ·
[Build from source](#build-from-source) · [Troubleshooting](#troubleshooting)

| Platform | What to do |
| --- | --- |
| macOS | Open the universal `.dmg` and drag Fastsonic to **Applications**. The app is signed and notarized. |
| Windows | Run the installer ending in `-setup.exe`. For a [portable copy](../_reference/settings-and-files.md#portable-copies), extract the ZIP and open `fastsonic.exe`. |
| Linux | Extract the archive ending in `linux-gnu.tar.gz` and run `./fastsonic` from its folder. |

On Windows and Linux, choose `x86_64` for Intel or AMD and `aarch64` for ARM64.

## Connect to your server

1. In **Server address**, enter the full URL, such as
   `https://music.example.net` or `http://192.168.1.20:4533`.
2. Enter your server username and password. If you use
   [Cloudflare Access](#cloudflare-access), add the headers below.
3. Click **Connect**.

Fastsonic [saves a token](../_reference/how-it-connects.md#saved-credentials)
and never stores your password. Some Home sections require Navidrome.

### Cloudflare Access

Use HTTPS. Create a service token and allow it in a **Service Auth** policy
for your application. Under **Extra headers…**, enter the two headers on
separate lines.

```text
CF-Access-Client-Id: <client id>.access
CF-Access-Client-Secret: <client secret>
```

Only your server receives these [headers](../_reference/how-it-connects.md#extra-headers).

## Basics

Press `/` to search, then double-click a song to play it. Right-click a song
for **Play next**, **Add to queue** or **Add to playlist**.

Click the heart in the player bar to save the song to **Liked Songs**.
Click it again to choose playlists, then select **Done**.

| Action | Shortcut |
| --- | --- |
| Play or pause | `Space` |
| Search | `/` or `Ctrl+F` |
| Go to a page, playlist or recent search | `Ctrl+K` |
| Queue | `Q` |
| Lyrics | `L` |
| Full-screen lyrics | `F` |
| Show all shortcuts | `?` or `Ctrl+/` |
| Quit | `Ctrl+Q` |

On macOS, use `Cmd` in place of `Ctrl`.

By default, music keeps playing when you close the window. Reopen Fastsonic
from the system tray (menu bar or Dock on macOS). See
[Everyday Use](using-fastsonic.md) for more controls.

## Lyrics

Press `L` or click the microphone. Click a synced line to jump to it, or
scroll ahead and click **Follow** to return to the current line. If the
lyrics time each word, the line fills as it is sung.

In full screen, `Q` toggles the queue and `V` toggles
[MilkDrop](milkdrop.md) behind the lyrics. Use `N` and `P` to change presets.
The song's title opens its album, and an artist's name their page. Press `Esc`
to leave full screen.

## Troubleshooting

### Fastsonic can't connect

Check the full server URL, including the port. A bare hostname defaults to
`http://`. For `https://`, your operating system must trust the server's
certificate.

### Fastsonic won't open

Fastsonic needs OpenGL 2.0 or newer. MilkDrop needs OpenGL 3.3.
Install your graphics driver or enable GPU acceleration in your virtual
machine. For Windows on ARM, install or repair the **OpenCL, OpenGL & Vulkan
Compatibility Pack** from the Microsoft Store.

Check [`fastsonic.log`](../_reference/settings-and-files.md#where-things-live)
for the startup error.

### The window stays black on Windows

On a laptop with two graphics cards, an old AMD driver can leave everything
below the title bar black. Update the AMD driver, or have Windows use the
other card:

1. Open **Settings → System → Display → Graphics** and add `fastsonic.exe`.
   The installer puts it in `%LOCALAPPDATA%\Programs\Fastsonic`. For a
   portable copy, pick the one in its folder.
2. Choose **High performance**, then **Save** if Windows shows that button.
3. Quit Fastsonic from the tray icon and start it again.

The `OpenGL renderer:` line in `fastsonic.log` names the card in use.

### Windows shows an unknown publisher

Windows builds are unsigned. To check a download, run this in PowerShell
and compare the SHA-256 hash with the matching entry in `checksums.txt`
on the releases page.

```powershell
Get-FileHash "$HOME\Downloads\fastsonic-v*-pc-windows-msvc*"
```

If the hash matches and you trust the download, choose **More info** →
**Run anyway** in SmartScreen.

If Windows Security flags a threat, check **Protection history** and
[report the threat name and file hash](https://github.com/rwojsznis/fastsonic/issues/new?template=bug.yml).

### Song titles show empty boxes on Linux

Install `noto-fonts` and `noto-fonts-cjk` on Arch, or `fonts-noto` and
`fonts-noto-cjk` on Debian or Ubuntu.

## Build from source

Install [Rust](https://rustup.rs) 1.95 or newer. The default build includes
MilkDrop and needs CMake, a C++ compiler and libclang. To skip MilkDrop,
add `--no-default-features` to the install command.

### Arch Linux

```sh
sudo pacman -S --needed alsa-lib libpulse libxkbcommon wayland cmake clang
```

### Debian or Ubuntu

```sh
sudo apt install libasound2-dev libpulse-dev libxkbcommon-dev libwayland-dev \
  libgl1-mesa-dev cmake clang libclang-dev
```

### Windows

For MilkDrop, install Visual Studio 2022 with C++ tools, CMake, LLVM and
vcpkg. Set `VCPKG_INSTALLATION_ROOT` to your vcpkg folder. Run
`vcpkg install glew:x64-windows-static` on x64 or
`vcpkg install glew:arm64-windows-static` on ARM64.

### Build and install

If you use Nix, run `nix develop` after `cd fastsonic` to load the toolchain
and dependencies.

```sh
git clone https://github.com/rwojsznis/fastsonic
cd fastsonic
cargo install --locked --path .
```
