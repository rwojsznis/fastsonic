# Settings & Files

## Where things live

Fastsonic separates preferences, durable state, and disposable caches. On
Linux the default locations are:

| What | Where | Safe to delete? |
| --- | --- | --- |
| Settings | `~/.config/fastsonic/settings.json` | Yes; preferences reset |
| Custom themes | `~/.config/fastsonic/themes/` | Yes; the bundled palettes come back |
| Winamp and Windows Media Player skins | `~/.config/fastsonic/skins/` | Yes; add them again |
| What Windows Media Player skins remember | `~/.config/fastsonic/skin-preferences/` | Yes; skins forget their own choices |
| MilkDrop presets | `~/.config/fastsonic/milkdrop/` | Yes; fetch them again |
| Server credential | `~/.local/state/fastsonic/credentials.json` | Yes; sign in again |
| Last session | `~/.local/state/fastsonic/session.json` | Yes |
| Local play history | `~/.local/state/fastsonic/history.json` | Yes |
| Current log | `~/.local/state/fastsonic/fastsonic.log`, at most 10 MiB, with the lines before them in `fastsonic.1.log` | Yes |
| Previous run's log | `~/.local/state/fastsonic/fastsonic.previous.log` | Yes |
| Crash log | `~/.local/state/fastsonic/panic.log` | Yes |
| Audio cache | `~/.cache/fastsonic/audio/` | Always |
| Artwork cache | `~/.cache/fastsonic/art/` | Always |
| Lyrics cache | `~/.cache/fastsonic/lyrics/` | Always |
| Skin previews | `~/.cache/fastsonic/skin-previews/` | Always; they are drawn again |
| Per-account playlist cache | `~/.cache/fastsonic/playlists/` | Always |

On macOS, configuration and state use `~/Library/Application Support/io.github.rwojsznis.fastsonic`
and caches use `~/Library/Caches/io.github.rwojsznis.fastsonic`. On Windows,
configuration uses `%APPDATA%\\github.rwojsznis\\fastsonic\\config`, state uses
`%LOCALAPPDATA%\\github.rwojsznis\\fastsonic\\data`, and caches use the sibling
`cache` directory. The main window's interface memory, which eframe keeps in
`app.ron`, is in eframe's own folder: `~/.local/share/fastsonic` on Linux,
`~/Library/Application Support/fastsonic` on macOS and
`%APPDATA%\fastsonic\data` on Windows.

### Portable copies

Fastsonic started from the Windows ZIP keeps its files in a `fastsonic-data`
folder next to `fastsonic.exe`, instead of the folders above. It knows it is
the ZIP copy by the `fastsonic-portable.txt` file beside it, which the
installer never installs.

| What | Where |
| --- | --- |
| Settings, skins, MilkDrop presets, themes | `fastsonic-data\config\` |
| State: the credential, session, history, logs and `app.ron` | `fastsonic-data\state\` |
| Caches | `fastsonic-data\cache\` |

The first time it starts without that folder, it copies (never moves) your
settings and state from the folders above, so a ZIP copy you ran before
keeps your preferences and sign-in. Caches and old logs are not copied;
Fastsonic fills the caches again. The installed Fastsonic keeps its own
files, and from then on the two never share settings, history, sign-in or
caches: signing out of one leaves the other signed in. The copy is made in
`fastsonic-data.partial` and renamed when complete, so a copy interrupted by
a crash or a power cut is made again at the next start.

A portable copy that has no `app.ron` yet starts from a copy of
`%APPDATA%\fastsonic\data\app.ron`, so the window opens as you left it.
That file stays where it is, because the installed Fastsonic uses it;
without an installed copy you can delete it.

If Fastsonic cannot write next to its executable, for example in `Program
Files` or on read-only media, it uses the folders above and says why in the
log. To start a portable copy afresh, quit it and delete `fastsonic-data`;
the next start copies from the folders above again. Anyone who can read the
folder, on a shared USB drive say, can read what is in it, the credential
included.

Only one Fastsonic runs at a time for your Windows account, portable or
installed: a second one, whichever it is, brings the running one forward,
because the `fastsonic` command and media controls find it by a fixed
local port.

The Linux `.tar.gz` and the macOS app keep the folders above.

Starting with your computer (Settings → Playback on this computer) is kept
where each system keeps it, not in `settings.json`:

| Platform | Where |
| --- | --- |
| Linux | `~/.config/autostart/fastsonic.desktop` (`$XDG_CONFIG_HOME/autostart`), which runs `fastsonic`, with `--start-hidden` for the tray |
| Flatpak | Registered through the desktop's background portal; Fastsonic keeps a copy of what it asked for in `~/.var/app/io.github.rwojsznis.Fastsonic/config/autostart/fastsonic.desktop` |
| macOS 13 and later | Login Items: Fastsonic itself to open with the window, or the `io.github.rwojsznis.fastsonic.autostart` agent inside the app, which opens it with `--start-hidden` |
| Windows | The `Fastsonic` value under `HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run` |

Deleting the entry turns it off. Uninstalling Fastsonic does not remove the
Linux or Windows entry; choose **Off** first.

The session is saved shortly after it changes, including when a new song
starts, and every 30 seconds while music plays, so a crash or a power cut
resumes close to where you were. It keeps the shuffle and repeat modes too,
so the next start plays the way the last one left off; a session saved
before repeat was kept starts with it off.

Settings, the session, the play history, the credential and the playlist
cache's files are never rewritten in place. Each is written to a temporary
file beside it (a hidden `.<name>.<number>.tmp`), flushed to the disk, and
then moved over the old file, so a crash or a power cut leaves the old
contents or the new ones, never half of either; a write that fails removes
its temporary file and leaves the old file as it was. When one of them is a
symbolic link, as a dotfiles manager leaves, the link stays and the file it
leads to is replaced, through a temporary file beside that one; a loop of
links writes nothing. On Linux and macOS,
`history.json`, `credentials.json` and the three logs are written readable by
your account only, and so is a log an older version left readable by others
(a link at a log's path keeps its target's permissions). A state folder
Fastsonic creates, and any folder it creates for those files, is your
account's alone too; a folder already there keeps its permissions.

Settings, the session and the play history are written on a thread of their
own, so a slow disk never stops the window; a newer save of a file still
waiting to be written replaces it. Quitting waits up to four seconds for what
is still on its way to the disk.

The session and the play history are also written just before the computer
sleeps (Linux and Windows) and when you sign out or shut down (Windows),
waiting up to a second and a half for the disk, within the time the system
is held back. On Linux, Fastsonic takes a short logind "delay" lock for this,
listed by `systemd-inhibit --list`; inside Flatpak it needs
`--system-talk-name=org.freedesktop.login1`.

`session.json` also keeps the window's size and position. A window left
maximized, or on macOS full screen, reopens that way; the remembered size and
position describe an ordinary window and are not applied to one that already
fills the screen, because sizing or moving it would restore it down. A remembered
size below the main window's 760 by 520 minimum is not restored, and the
window opens at its default size in its remembered place. Quitting while
lyrics are full screen returns the next window to the mode it had before
them, rather than starting full screen without the lyrics. A window that
opens on no connected monitor, because its display was unplugged or comes
up late, is moved to the middle of the primary one on its first frames;
Wayland does not tell the app where its windows are, so nothing moves
there. On Windows, a main window the system leaves under its minimum, as it
does when it moves a window off a monitor that went away, grows back to the
minimum on its short edges, once for each size it is left at.

In memory, Fastsonic keeps the 12 playlists, 16 albums and 10 artists you
opened last, and the details of 800 songs, so a long session does not grow
without bound; the open page, what is playing, and playlists with an edit on
its way are always kept. A page dropped from memory is read again when you
open it. A cover on screen is held only as a texture scaled to the pixels it
covers; its downloaded and decoded copies are let go of once it is drawn, and
read back from the artwork cache when another size of it is needed. Textures
and the downloads still waiting to be drawn share a 64 MB budget, the
longest unseen artwork going first. Each size of a cover asked of the server
is its own file in the artwork cache. Besides the artwork itself, up to 64
softened 256-pixel covers, made from the 64-pixel thumbnails of sidebar rows
to stand in for a page's cover while it loads, are kept in memory; nothing
about them is written to disk beyond the thumbnail itself.

A playlist read in full is kept in the playlist cache under the server's
`changed` time. Opening it again shows the cached songs at once, and they play
as the list on screen while the server is slow or cannot be reached. You can
move and remove them once that time still matches and the cache holds as many
songs as the server counts; otherwise the server's songs replace them. Each
playlist is one file named after the server's id for it; an id holding
anything but letters, digits, dots, dashes and underscores is written in
hexadecimal behind a `~`, so every file system accepts the name.

Settings → Storage shows how much the artwork cache, the audio cache and the
play history take beside their names, in decimal units (1 MB is 1,000,000
bytes). The sizes are measured in the background while the section is on
screen, again about every five seconds, and again after each clear. A folder
that cannot be read shows Unavailable rather than part of its size. They are
file sizes, never read from the files' contents; links are not followed. The
artwork size counts the files **Clear artwork** removes, and the audio size
includes its nested folders.

**Clear audio** empties the audio cache in the background, and the button
says Clearing… until it is done. With audio caching switched off it still
removes what an earlier run left in the folder. It keeps the folder itself,
the sign-in, the history and every setting. Playback goes on, reading from
the server what is no longer on the disk, and fills the cache again as it
plays.

Clearing caches never signs you out. `credentials.json` contains a salted
Subsonic token, not the password, plus a short-lived Navidrome session when
available, and any [extra headers](how-it-connects.md#extra-headers) entered
at sign-in, such as a Cloudflare Access service token. Treat it like a password and do not share it; on Linux and macOS
Fastsonic writes it readable by your account only. Settings → Storage
shows the exact paths and provides cache/history controls.

## Important settings

`settings.json` is readable JSON, written atomically, and accepts missing or
unknown fields for forward and backward compatibility. The server address and
username are deliberately not settings: they live with the credential so a
copied preferences file contains no account-specific connection details.

Audio settings select the output device, Windows buffer size, ReplayGain
normalisation, and whether the block cache is enabled with a 512 MB, 1 GB, or
4 GB budget. Fastsonic streams source files as-is and plays supported contexts
gaplessly. There is no audio-quality selector because the source file is not
transcoded, and there is no autoplay source after a context ends.

Interface settings cover theme, album-art accents, compact rows, shortcut
hints, sidebar state, zoom, player bar visualizer, Winamp skin/random
selection/windows/equalizer, and MilkDrop. `player_bar_vis_click` (on by
default, so older files keep it) lets a click on the player bar's empty space
cycle `player_bar_vis` through `off`, `spectrum` and `waveform`.
`skin` names the mini player's skin: a file or folder in the skins folder,
`Fastsonic Tall` or `Fastsonic Wide`, or `null` for the built-in Winamp skin.
A new install opens in `Fastsonic Wide`; a file that already holds a choice,
`null` included, keeps it.
`eq_user_presets` holds the equalizer presets you saved, each with a `name`,
its `preamp_db` and its ten `bands_db`, listed after the built-in presets; a
file from before them has none.
`visualizer_fps` (60 by default) is how many frames a second the player bar's
visualizer and the mini player's analyser draw; `0` is uncapped, every
refresh of the display, or 60 a second on Wayland, where the window does not
wait for the display. It is halved while the window is out of focus or the
system saves energy, held to at most 30 while the system saves energy, and no
frames are drawn while nobody can see the window. The screen rate its dial
offers is asked of the monitor showing the window and is not saved; until
that monitor has answered, the rate MilkDrop's window last reported
(`milkdrop_screen_hz`) stands in. The interface
zoom (`zoom`) belongs to the main window: each main window opens at it, and
the mini player keeps its own scale. MilkDrop's frame rate (`milkdrop_fps`,
`0` for uncapped) is held to at most 30 while the system saves energy, and to
one a second while the display is off or the screen is locked; the setting
itself is left as you chose it. `milkdrop_seconds` (10 by default) is how
long each MilkDrop preset plays, never less than its 2.7-second fade; a new
value applies to the preset playing. `lyrics_milkdrop` (`false` by default)
puts MilkDrop rather than the cover's art behind full screen lyrics, as **V**
there leaves it. `milkdrop_panel_height` (`232`) is the MilkDrop panel's height
in the mini player, in skin pixels; it is as wide as the player. The sidebar's Library keeps
`library_sort`, the order chosen for each section (`playlists`, `albums`,
`artists`), as one of `library`, `recently_played`, `name`, `creator`,
`recently_added` or `local` where the section supports it; a section missing
from it keeps the order it had before sorts could be chosen, and an entry this
version does not know is ignored. `sidebar_order` is the dragged playlist
arrangement, an unpinned Liked Songs included, kept while another order is
chosen, and `pinned_contexts` the pins, in order. Both name Liked Songs by
its context URI, `sonic:collection:songs`. `liked_songs_pinned` (on by
default) keeps Liked Songs among the pins; an older file places it first
until it is moved. `sidebar_grid` (off by default, so older files keep the
list) shows the Library as cover cards instead of rows. `library_by_you` (off
by default) keeps only the signed-in account's own playlists, and Liked
Songs, in the Playlists section. On
Linux, Follow system reads the light or dark preference from the desktop portal.
The theme can also be a palette file of your own; see
[Custom themes](#custom-themes).
On Windows and Linux the main window uses the desktop's title bar; **Custom
title bar** (`custom_titlebar`) draws Fastsonic's own title bar and window
buttons instead, and changing it replaces only the native window. On GNOME
the buttons follow the desktop's button layout, left or right and only those
it shows, drawn with its icon theme's pictures; both come from the desktop
portal, so a Flatpak sees them too. Other Linux desktops get Minimize,
Maximize and Close on the right. On Windows the buttons fill the title bar's
height and, on a maximized window, reach its top and right edges, so the
top-right pixel lands on Close as in Windows' own apps; on a restored window
they start where the resize border ends. On Windows, **Show in taskbar** under Mini
player (`winamp_show_taskbar`, on by default) decides
whether the mini player keeps a taskbar button; the main window always keeps
its own. Linux X11 sessions offer the same switch; Wayland and macOS do not.
On Linux, **Middle-click autoscroll** (`middle_click_autoscroll`, off by
default) lets a middle click on a list scroll it as the pointer moves; it
starts off because Linux desktops usually paste the primary selection on
middle click, and older settings files read it as off. Windows always
autoscrolls and macOS never does, so neither shows the switch.
On macOS,
**MacBook notch widget** (`mac_notch_widget`, off by default, and off in an
older settings file) shows a Now Playing card under the notch of a notched
display while Fastsonic is in the background; see
[MacBook notch](../_guide/using-fastsonic.md#macbook-notch). Its cover is
the one the system's media controls are handed, so it adds no request to the
server. Also on macOS, **Show in Dock** (`mac_show_in_dock`, on by default,
and on in an older settings file) keeps Fastsonic in the Dock and Cmd+Tab;
off, it runs from the menu bar alone, and the menu-bar icon always stays.
Close
to tray and daily GitHub update checks are enabled by default and can be
disabled. On Linux and Windows, **Tray icon** (`tray_icon`: `colour`, the
default, `white` or `black`) draws the tray icon in colour, or in white or
black to match the panel or taskbar, and changes it in place; a file without
the field, or with a value this version does not know, keeps the colour
icon. macOS does not show the row and ignores the field: the menu bar
already draws its icon black or white to match itself. **Check for updates** asks straight away and reports the answer
either way, including when the version installed is the current one; on macOS
the application menu asks the same question. When a newer release
exists, a badge beside Search names it and opens its GitHub release; in a
narrow window it shows only its icon, and hovering it gives the version, so
Search keeps its room. **Release notes**, beside **Check for updates** in
**Settings → About**, opens the GitHub release page of the version you are
running, to read what changed.

## Custom themes

**Settings → Appearance → Theme** lists **Follow system**, **Light** and
**Dark**, then, after a separator, the palette files in the `themes` folder
beside `settings.json`: `~/.config/fastsonic/themes/` on Linux,
`~/Library/Application Support/io.github.rwojsznis.fastsonic/themes/` on
macOS, and `%APPDATA%\\github.rwojsznis\\fastsonic\\config\\themes\\` on
Windows. **Open themes folder** beside the picker creates the folder if needed
and opens it in your file manager, and **How to make a theme** opens this
section. A palette is listed by its filename without `.json` (`Gruvbox.json`
is **Gruvbox**), and picking it applies it at once. Choosing Follow system,
Light or Dark sets the palette aside again. A theme changes colours only;
fonts and layout stay as they are, and mini player skins keep their own look.

While **Follow system** is chosen, two more pickers appear below the Theme
row: **Light mode theme** and **Dark mode theme**. Each starts with
Fastsonic's own **Light** or **Dark**, then lists the palettes whose `base`
matches: only light palettes for light mode and only dark ones for dark mode,
because the base also decides whether the standard controls are drawn light
or dark, and those follow the system. Fastsonic then shows one or the other
as the system switches between light and dark, while it runs and without
interrupting playback. The two choices are kept when you pick a single theme,
and come back when you choose Follow system again.

The first time Fastsonic starts, it puts twelve palettes in the folder:
Alucard, Catppuccin, Catppuccin Frappe, Catppuccin Latte, Catppuccin
Macchiato, Dracula, Nord, Ristretto, Rose Pine, Rose Pine Dawn, Rose Pine
Moon and Tokyo Night. They are ordinary palette files: read them to
see how a theme is written, change them, or delete the ones you do not want.
Fastsonic never rewrites them, and a deleted one stays deleted;
`.installed-palettes` in the folder records which it has already put there. A
palette added in a later version arrives once, and never over a file of yours
with the same name.

A palette file is a UTF-8 JSON file ending in `.json`. It names a `base`,
`dark` (the default) or `light`, and the `colors` it changes from that base;
any colour it leaves out is the base's own, so a file can be as short as one
colour. The base also decides whether egui's own controls, such as text
fields and scroll bars, are drawn light or dark. For example,
`themes/Gruvbox.json`:

```json
{
  "base": "dark",
  "colors": {
    "window": "#282828",
    "panel": "#1d2021",
    "surface": "#32302f",
    "surface_hover": "#3c3836",
    "surface_active": "#504945",
    "outline": "#3c3836",
    "text": "#ebdbb2",
    "secondary": "#bdae93",
    "dim": "#928374",
    "accent": "#b8bb26",
    "accent_hover": "#98971a",
    "on_accent": "#282828",
    "danger": "#fb4934",
    "warning": "#fabd2f",
    "overlay": "#32302f",
    "shadow": "#0000008c"
  }
}
```

Each colour is `#RRGGBB`, or `#RRGGBBAA` with an alpha channel. These are all
of them:

| Colour | What it paints |
| --- | --- |
| `window` | The page background, and the label of a chosen button |
| `panel` | The sidebar, the player bar, and the queue and lyrics panels |
| `surface` | Cards, buttons, fields and the settings sections |
| `surface_hover` | A surface under the pointer |
| `surface_active` | A surface being pressed, and the empty part of a slider |
| `outline` | Borders and separators |
| `text` | Titles, labels and icons |
| `secondary` | Descriptions, artists and other quieter text |
| `dim` | The quietest text and icons, and anything unavailable |
| `accent` | Primary buttons, switches, a liked heart, shuffle and repeat when on |
| `accent_hover` | An accent control under the pointer |
| `on_accent` | Text and icons drawn on the accent |
| `danger` | Errors |
| `warning` | Warnings |
| `overlay` | Menus, dialogs and notifications; left out of a file that sets `window`, a step from the window toward the text in a dark theme, the panel in a light one |
| `shadow` | The shadow under menus and dialogs, usually with alpha |
| `tint` | The wash at the top of a page that album art does not colour |

`tint` is the colour the top of a page fades from when album art does not
colour it: with **Colour from album art** off, or when neither the page nor
the playing song has a cover to take a colour from. Its alpha is the
strength, so `#00000018` is a faint dark wash and `#ffffff20` a faint light
one. Leave it out for a plain page, as every bundled palette does. Like a
cover's colour, the wash scrolls away with the top of the page.

**Colour from album art** tints pages with the playing cover over any theme,
and colours the player bar visualizer with up to four of the cover's colours;
turn it off to keep a palette's colours everywhere.

The folder is read in the background when Fastsonic starts, when Settings
opens, and when the Theme picker opens, so a palette added or edited while the
app runs shows up there without a restart, and an edit to the chosen palette
is applied. Subfolders and links are not followed, each file may be up to
64 KiB, and up to 128 palettes in a folder of at most 512 entries are listed.

A file that cannot be read, because it is not valid JSON, names a colour or
field that does not exist, or has a colour in another format, is left out of
the picker, and the Theme row says which file and why; the log has every
one. Fastsonic keeps a copy of the chosen palette in `settings.json`
(`custom_theme` names the file, `custom_theme_cache` holds its colours), so it
starts in those colours before the folder has been read. If the chosen file is
later deleted or broken, its last colours stay, including across restarts, and
the Theme row explains why until you fix the file or choose another theme. A
damaged copy is ignored without resetting any other setting.

The light and dark mode themes are kept the same way, in `theme_pair`:
`{"light": {"filename": "Catppuccin Latte.json", "palette": {...}}, "dark":
{...}}`, each `palette` the last accepted copy of that file's colours. A
side that is left out, or the whole field, is Fastsonic's own Light or Dark,
so a settings file from before it looks as it did, and the field is written
only once you choose a side. A file that disappears, or whose `base` changes
to the other one, keeps its last colours, and its row says why.

## Home shelves

Each of Home's shelves can be hidden on its own. Quit Fastsonic before editing
`settings.json`, then start it again. This hides the random shelf and your top
artists:

```json
"home": {
  "random": { "visible": false },
  "top_artists": { "visible": false }
}
```

The shelves are `recently_added`, `recently_played`, `top_songs`,
`most_played`, `top_artists` and `random`. Set `visible` back to `true`, or
remove the entry, to show a shelf again; anything left out stays visible. The
shortcuts at the top of Home are not a shelf and always show. Hidden shelves
still refresh in the background, so this changes only what is drawn.

## Command line

`fastsonic --start-hidden` starts in the tray, without a window: it is what
**Start with your computer → In the tray** (**In the menu bar** on macOS)
runs at login. Without the tray,
or with **Keep music playing when the window closes** off, the window opens
anyway, and on Linux it also opens when no panel shows the tray icon within
30 seconds. When Fastsonic is already running, it stays as it is.

`fastsonic -v` logs more from the audio engine and server API client. Attach
`fastsonic.log` to bug reports and `panic.log` after a crash; credential values
are redacted. The log is kept under 10 MiB: past that, it becomes
`fastsonic.1.log` and a new one starts, so attach `fastsonic.1.log` too when
there is one from the same run. Each start keeps the run before as
`fastsonic.previous.log`, so after restarting a Fastsonic that hung, attach
that one; one over 100 MiB, which only an older version leaves, is deleted
instead. A second launch that
only brings the running window forward leaves both logs alone. When copies
run at once anyway, because the check for a running Fastsonic could not be
made (no D-Bus session on Linux, or another program holding its port), a
start never replaces a log a running copy still writes: the run before goes
to `fastsonic.previous.2.log`, or the next number no running copy writes. A window that stops responding for a quarter of a second or more
is logged as a warning with how long it stalled, at most once every ten
seconds, the next warning counting the stalls in between.

On Linux, control the running player over MPRIS, for example:

```sh
playerctl --player=fastsonic play-pause
```

MPRIS has no verb for starring a song or for playing one by name.
On Linux, `fastsonic like` and `fastsonic play-search` use Fastsonic's
own D-Bus interface. A launcher can send either command as soon as
`io.github.rwojsznis.Fastsonic.Instance` appears on the session bus.

On macOS and Windows, `fastsonic play-pause`, `play`, `pause`, `next`,
`previous`, `seek`, `seek-to`, `volume`, `volume-up`, `volume-down`, `mute`,
`shuffle`, `repeat`, `like`, `play-uri`, `play-search`, `now-playing`, and
`show` address the running instance. Run `fastsonic --help` or a subcommand's
`--help` for exact arguments.

`fastsonic play-search hey jude` searches your server and plays the best
match, the way a launcher or a voice assistant asks for something by name:
`play-uri` needs an id that only a search can find. With `--kind album`,
`artist`, or `playlist` it plays one of those from the start instead of a
song. A song, album or artist comes from the server's search, and one named
exactly what you typed is preferred over the server's first result; a
playlist is one of yours whose name is, starts with, or holds the words. When
nothing matches, the app says so. A match that arrives after a newer search,
or after you have played, paused or skipped something since, is dropped. The
words are limited to 200 characters.

## Demo mode

Builds made with `--features demo` accept `--demo` for deterministic sample
data and no server connection. `--demo-page` opens a named page;
`--demo-show` adds comma-separated panels or states (among them `rtl`, for
right-to-left titles, `signed-out` and `connecting`, for the sign-in card,
`sign-in-headers`, for the sign-in card with extra headers open,
`library-list`, `library-list-narrow`, `library-list-wide`, `library-grid`,
`library-grid-narrow` and `library-grid-wide`, for the Library as rows or
cards in a 380, 230 or 440 pixel sidebar with the artwork collapsed,
`library-by-you`, for the playlists with **By You** on, `listeners` and
`listeners-empty`, for the Listening activity panel with sample people or
none, `palette`, for the field Ctrl+K opens (`palette=TEXT` types into it),
`collection-loading`, for a playlist, album or artist page still waiting for
its details, `home-loading`, for Home while its shelves are still loading,
`system-light` and `system-dark`, for Follow system with Catppuccin Latte
and Catppuccin as the light and dark mode themes, on a desktop fixed light
or dark on Linux and as the system is elsewhere, `eq-user-presets`, for a
saved equalizer preset in use, and `start-in-tray`, for **Start with your
computer** set to **In the tray**); and `--demo-shot <PATH>`
writes a PNG after the optional `--demo-shot-delay <MS>`. Demo mode runs in a
profile of its own under the system temporary directory, so it never reads the
saved sign-in, never contacts your server, and leaves your settings, session,
history, caches and log alone. It never reads or changes the real login
entry either.
