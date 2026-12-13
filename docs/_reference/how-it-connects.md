# How It Connects

Fastsonic has no hosted service or application account. It connects directly
from this computer to the one music server entered on the sign-in screen.

## Sign-in and authentication

For Navidrome, sign-in is one `POST /auth/login` request containing the server
username and password. The response contains two different credentials:

- A Subsonic salt and token pair used for `/rest/*.view` calls. The token is
  MD5 of the password and salt because that is the protocol's wire format.
  Fastsonic stores this pair and never stores the password. The pair is still
  password-equivalent for that server and must be kept private.
- A Navidrome JWT used only by the small native-API module. It supplies
  personalisation and playlist cover editing, and normally expires after 24 hours.
  Navidrome administrators can change that period with `ND_SESSIONTIMEOUT`.

The salted token continues to provide library browsing and playback after the
JWT expires. Personalised Home sections then appear empty until the next
password sign-in. On a compatible non-Navidrome server, the same core features
can work while Navidrome-only sections remain empty.

An empty password field retries the stored Subsonic credential, which is
useful after a server was temporarily unreachable. Signing out removes both
stored credentials. A copy started from the Windows zip keeps them in its
own `fastsonic-data` folder, starting from a copy of the installed copy's
the first time, so signing out of one leaves the other signed in (see
[portable copies](settings-and-files.md#portable-copies)).

## Extra headers

A server behind a gate, such as Cloudflare Access or a proxy that asks for
basic authentication, can be given extra headers on the sign-in screen under
**Extra headers…**, one `Name: value` a line: for Cloudflare Access, a
service token's `CF-Access-Client-Id` and `CF-Access-Client-Secret`. Headers
the transport sets itself (`Host`, `Content-Length`, `Content-Type`,
`Transfer-Encoding`, `Connection`, `Upgrade`, `TE`, `Range`,
`Accept-Encoding`) and Navidrome's `X-ND-Authorization` are refused. So is
an `http://` address with extra headers, a bare host included, because they
would cross the network readable; only this computer's own address
(`localhost`, `127.0.0.1`, `::1`) is allowed over `http://`.

They go with every request to the server: the login, Subsonic calls,
Navidrome's own API, artwork, and the audio stream. A request goes to the
server when its scheme, host and port are the server's, so an artist image the
server names on its own host gets them, and LRCLIB, GitHub, an artist image on
another host and the MilkDrop preset downloads do not. The requests that carry
them follow a redirect only to the same scheme, host and port, or from
`http` to `https` on the same host between the default ports 80 and 443; a
redirect anywhere else, another port on the same host and a drop from `https`
back to `http` included, is not followed and is shown as an error, so the
headers cannot be carried to another service. This rule applies to every
server request, with or without extra headers.

When the gate turns a request away, the error says so instead of calling the
server something other than a music server: a redirect to Cloudflare Access's
sign-in page, a redirect to any other host, or Cloudflare refusing with
HTTP 403. The sign-in screen shows that message, also when the gate starts
refusing while the app runs; correct the headers under **Extra headers** and
press **Connect**. An empty password retries the stored credential with the
corrected headers, but only for the server address and username it was
stored for; another address or account needs its password.

The headers are stored with the Subsonic credential in `credentials.json`,
never logged, and shown in logs and diagnostics by name only. Signing out
removes them with the rest, from the file and from the sign-in form. Signing in again with different headers while
the audio engine runs restarts it with the new ones, and the queue is picked
up again at the same spot, as after a change to an audio setting.

Every Subsonic request carries the username, salt, and token. Fastsonic strips
credential query parameters and authorization headers from logs, from the
network errors it logs and shows, and from the panic log. Artwork is
cached under an opaque `sonic:art:` key rather than a credential-bearing URL.
The desktop's media controls get the playing song's cover as a file from that
cache, never a URL: when a song starts, its full-size cover is downloaded once
if nothing on screen has fetched it yet, and Linux MPRIS hands the desktop a
`file://` path. On a connection Windows reports as metered (charged by use,
roaming, or over its data limit), the controls go without that cover rather
than download one for every song, and fetch it once the connection is not.

## Server requests

Opening **Edit details** with a Navidrome session asks
`GET /api/playlist/{id}` whether the playlist has an uploaded cover.
The `uploadedImage` field distinguishes it from artwork the server picked.
Without that field Fastsonic leaves out the cover controls. Choosing an image
reads and previews it locally. On **Save**, changed playlist details go
through Subsonic first. A new cover goes to `POST /api/playlist/{id}/image`
as a multipart file named `cover` in the `image` field. The original bytes
include any embedded metadata. **Use default** sends `DELETE` to the same
endpoint on save. A cover-only change skips the Subsonic write. After saving,
`getPlaylist` supplies the updated cover ID for `getCoverArt`.

Library, search, playlists, stars, artwork, lyrics supplied by the server,
streams, and scrobbles use Subsonic/OpenSubsonic. Playlist edits use form POST
when necessary. Subsonic can only append to a playlist or remove rows from it,
so a move, or a song dropped between rows, reads the playlist again and
rewrites it whole in the new order under the same id and name. A removal
reads the playlist first too and sends `updatePlaylist` the rows to drop by
`songIndexToRemove`, counted in that fresh read: every row of a removed song,
or, when the playlist holds the song more than once, only the copies picked,
each found where it was seen or else as the same copy of its song; a copy no
longer there removes nothing. While an
edit is on its way, Fastsonic asks for none of the playlist's rows and ignores
any that arrive, so a read from before the edit cannot undo it on screen;
**Refresh** waits too, and the last edit's answer reloads the rows in place. Playback requests the original file, without transcoding, so
HTTP byte ranges remain available for seeking and the in-process decoder sees
the library's real format.

A search sends `search3` for up to 50 songs, 50 albums and 50 artists, and
`getPlaylists`, whose playlists are matched against the query by name and
comment on this computer, since `search3` has no playlists. All shows that
first set. A search page filtered to Songs, Artists or Albums sends `search3`
again as it scrolls near the end, for the next 50 of that kind alone from
`songOffset`, `artistOffset` or `albumOffset`; filtered to Playlists, it reads
`getPlaylists` again for the next 50 matches. It asks only once the search has
answered, one page at a time, and stops at an error, a page shorter than 50,
or a page that adds nothing new. A result the server repeats shows once, and a
page still loading when a newer query starts is ignored when it answers.

While the **Listening activity** panel is open in the main window, and only
then, Fastsonic sends `getNowPlaying` when the panel opens and again 15
seconds after each answer, never with one still on its way. The answer lists
every player's song, this app's own report included, and is kept in memory
only. Closing the panel, closing the window to the tray, switching to the
mini player or signing out stops the requests.

A radio page asks the server for similar songs: `getSimilarSongs` for a song
or an album, `getSimilarSongs2` for an artist, each beside `getSong`,
`getAlbum` or `getArtist` for the name and cover it is titled with. Subsonic
takes no playlist, so a playlist's radio reads the playlist with `getPlaylist`
and sends `getSimilarSongs` for up to five of its songs. **Refresh** repeats
the same requests. The server answers from its own agents, such as Last.fm,
which it may contact itself; Fastsonic talks only to the server, and without
an agent the answers are empty.

Opening a playlist, album or artist keeps the title, byline and cover that the
sidebar, Home, Search or another page already holds for it while `getPlaylist`,
`getAlbum` or `getArtist` answers; this adds no request. Controls that need the
answer stay disabled above grey skeleton rows, and if the request fails the
known header stays above **Retry**. A link to something no list has shown has
only the skeleton rows or the error row.

Each cover is requested from `getCoverArt` at about a quarter more pixels
than it covers on the window's display, rounded up to one of 64, 128, 192,
300, 448, 640, 960 or 1280 pixels, so a panel being dragged wider does not
ask for a new size at every pixel, nor fill the server's resize cache and
the artwork cache with near copies. The 64-pixel size serves only covers of
32 pixels or less. At 100% scaling a sidebar row asks for 128, a card for
192 and a page header for 300; at 200% a card asks for 448 and a header for
640. A header's cover clicked to enlarge it asks for the size it then covers,
up to 1280 on a HiDPI screen. The colour a page is tinted with and the softened stand-in for a page's
cover use the 64-pixel size, and the media controls the 640-pixel one. Each
size is downloaded once and cached under its own request, so artwork cached
in those three sizes by earlier versions is still read. Fastsonic then
scales each cover on this computer to the pixels it covers before drawing
it.

A cover whose colour could not be read, because its thumbnail did not
download, did not decode or the read did not finish, is read again after five
seconds, then ten, three reads in all, and once more when the system says the
network is back (macOS and Windows report this; Linux does not). Each read
goes through the same request and artwork cache; cached bytes
that do not decode are deleted from the cache first, so the next read
downloads them again. A cover with no colour to give is read once.

While a cover at a new size is on its way, after a panel is resized or the
window moves to another display, the nearest size of the same cover already
drawn stands in. While a page header's cover is on its way, the card cover
of the same item stands in if it is already drawn, and otherwise the
64-pixel thumbnail, enlarged and softened. The player bar, the sidebar's
large artwork and the lyrics keep the last song's cover for up to two
seconds while the next one's arrives. A ready cover stays until its
replacement is ready, and a page whose answer has no cover shows its
placeholder rather than an old image. Hovering a sidebar row works out the
page's tint from its thumbnail before the page opens. An artist image the
server offers as its own URL is fetched as is, and only scaled here.

Sorting the Library's albums or artists by anything but the server's own
order loads the rest of that section, one page after another through the same
calls that list it, while the loaded entries stay visible. A failed page stops
the loading. Album star dates come with those pages; sorting adds no request
of its own, and every order is applied in the client.

The audio engine runs outside the UI thread. It reads the HTTP stream through
a bounded on-disk block cache, decodes and resamples it, applies ReplayGain and
the equalizer, sends post-EQ/pre-volume samples to the visualisers, then sends
the volume-adjusted signal to the selected local output device. The queue is
owned by this engine and does not exist on the server. When no device is
selected, playback follows the system's default output, so connecting
headphones moves the music to them. A device that goes away, or a stream that
stops playing for two seconds without reporting an error (time the computer
spent asleep does not count), is opened again and the song carries on from
where it was heard, converted to the new device's rate; only a device that
will not open stops playback with an error. On Linux, when ALSA
plays through PulseAudio's plugin, including PipeWire's PulseAudio server, the
stream is named **Fastsonic** with **Music playback** as its description and
the app's icon (`fastsonic`, or the app id inside Flatpak), so mixers and audio
processors can identify and route it. No media role is set, so a mixer
remembers a volume for Fastsonic rather than one shared by every music player.
Explicit `PULSE_PROP_application.name`, `PULSE_PROP_application.icon_name` and
`PULSE_PROP_stream.description` values take precedence. PipeWire's own ALSA
plugin names the stream after the program.

A connection can die without closing when the computer moves to another
network, a VPN comes up or a cable replaces Wi-Fi: the song's audio stops
arriving, and a request for the next song on a connection kept from before
gets no answer. A wait for the server, for an answer or for more of a song,
gives up after 7 seconds with no bytes at all; a slow connection that still
delivers is not cut off. The song is then held where its sound got to,
shown loading rather than failed, and asked for again from that byte with
an HTTP `Range` request on a new connection, so nothing is skipped and the
next song does not start in its place. For 90 seconds after such a failure
no connection kept from before is used, which outlasts them all. Pause
during the hold keeps the song paused until Play, and a seek moves where it
opens. A retry is made at once; one after which no sound played waits 2
seconds, then 4. Three of those in ten minutes, or six retries in half an
hour in all, end the recovery, and the song stops with the error as before.

On macOS, playback declares a user-initiated activity while a song plays or
loads, so App Nap does not slow the engine down when another application
covers Fastsonic. Pausing, stopping, an output error or signing out releases
it. The activity permits idle system sleep and does not keep the display
awake.

Playing and loading also keep the computer from sleeping when idle,
released at the same moments: on macOS an activity with idle system sleep
disabled (`pmset -g assertions`), on Windows a system power request
(`powercfg /requests`), and on Linux the desktop portal's Inhibit request
for suspend over the session bus, or a systemd-logind `idle` inhibitor on the
system bus when there is no portal (`systemd-inhibit --list`). None of them
keeps the display on, and a sleep you ask for still happens.

## Other outbound traffic

- When the lyrics panel is open and the server has no lyrics, Fastsonic sends
  the track's artist, title, album, and duration to
  [LRCLIB](https://lrclib.net). Lyrics are cached locally for a month.
  When LRCLIB answers that it is busy (429), Fastsonic waits as long as it
  asks, one second if it does not say, and asks again up to three times; a
  short overload (502 to 504) is asked once more. A wait longer than five
  seconds, or a `Retry-After` date, is never shortened: that lookup fails
  instead. A failed lookup for the playing song is made again after 5, 15,
  45 and 120 seconds while the panel keeps looking; only then does it show
  the error, and a click on it starts over. If the exact lookup is
  briefly unavailable, LRCLIB's search is tried. One lookup gets 20 seconds
  in all and each request five. A failed lookup is never saved as "no
  lyrics"; lyrics found earlier, from the server or LRCLIB, still show
  while either cannot answer, even after their month, and are replaced by
  the next answer.
- If update checks are enabled, Fastsonic asks GitHub's API once a day whether
  a newer release exists. **Check for updates** asks the same question once,
  whether or not the daily check is on. Fastsonic never downloads an update
  itself. On a connection Windows reports as metered, the daily check waits
  for one that is not; on macOS it also waits while the system reports no way
  to the internet. Fastsonic asks macOS about the internet as a whole rather
  than about a host, so that look sends nothing over the network. A check by
  hand always runs, and the daily one goes ahead on its own once the
  connection changes.
- The first time MilkDrop opens with an empty preset folder, in its own
  window, in a mini player skin's visualizer, or behind full screen lyrics,
  the two projectM preset packs are downloaded from GitHub (about 26 MB) and
  stored in the config directory. Settings can download either pack from the
  same place.

There is no telemetry, analytics, inbound listener, receiver discovery,
peer-to-peer traffic, or server-side playback control. TLS certificates use
the operating system's trust decisions; there is currently no switch to allow
a self-signed certificate.
