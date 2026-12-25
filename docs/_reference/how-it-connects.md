# How It Connects

Fastsonic streams music directly from your server. Only that server receives
your credentials and extra headers. Fastsonic has no hosted service or
telemetry and doesn't accept incoming network connections.

## Other outbound traffic

| Destination | When | Request |
| --- | --- | --- |
| [LRCLIB](https://lrclib.net) | You open [lyrics](#lyrics) and neither your server nor the cache has a match | Sends artist and title, plus album and duration if known |
| GitHub API | Daily if enabled, or when you click **Check for updates** | Latest release details. No automatic update downloads. |
| GitHub | [MilkDrop](../_guide/milkdrop.md) opens with an empty preset folder | Two projectM preset packs (about 26 MB). Settings also offers each separately. |
| External image host | Your server provides an artist image URL on another host | The image at that URL |
| `picsum.photos` | [Demo mode](settings-and-files.md#demo-mode) only | Placeholder artwork |

Daily update checks wait for an unmetered connection on Windows and for
internet access on macOS. Manual checks run immediately.

## Sign-in and authentication

Include `https://` in your server address. A bare hostname defaults to
`http://`. Fastsonic requires certificates your operating system trusts.

When you enter a password, Fastsonic sends it with your username to
`POST /auth/login` on your server. Navidrome returns two credentials.
On servers without that endpoint, Fastsonic generates the Subsonic token
locally. It verifies access with `ping` and requests your profile with `getUser`.

- **Subsonic** requests (`/rest/*.view`) carry your username, salt and
  token (`MD5(password + salt)`). The salt and token grant access to your
  account. Treat them like a password.
- **Navidrome** uses a session token (JWT) for listening history, top songs
  and artists, and playlist cover edits. The default lifetime is 24 hours
  (`ND_SESSIONTIMEOUT`). Navidrome can renew it on API calls. If it expires,
  browsing and playback still work. Sign in with your password to restore
  personal history and cover editing.

### Saved credentials

`credentials.json` stores the tokens, salt and extra headers. Fastsonic
never saves your server password. It redacts secret query values and
authorization headers in errors, logs and crash reports.

Leave the password blank to reconnect with the same server and username.
Signing out clears the saved credentials and headers. The Windows
[portable copy](settings-and-files.md#portable-copies) imports them once.
Sign out of each copy separately.

## Extra headers

For a reverse proxy, open **Extra headers…** at sign-in and enter one
`Name: value` per line. [Cloudflare Access](../_guide/getting-started.md#connect-to-your-server)
uses `CF-Access-Client-Id` and `CF-Access-Client-Secret`.

- Extra headers require **HTTPS** except on loopback addresses such as
  `localhost`, `127.0.0.1` and `::1`.
- They accompany every request matching your server's scheme, host and
  port, including login, artwork and audio. Diagnostics show names only.
- With or without extra headers, redirects must stay on the same scheme,
  host and port. The only exception is HTTP port 80 to HTTPS port 443 on
  the same host.

Fastsonic reserves `Host`, `Content-Length`, `Content-Type`, `Transfer-Encoding`,
`Connection`, `Upgrade`, `TE`, `Range`, `Accept-Encoding` and `X-ND-Authorization`.

If Cloudflare returns HTTP 403 or redirects to sign-in, check the service
token and access policy. Correct the headers and click **Connect**.
Fastsonic restarts playback at the same position.

## Server requests

### Listening activity

Fastsonic sends `scrobble` reports even with the **Listening activity**
panel closed.

- **Now playing** reports the song ID at playback start and every 30 seconds
  while playing. Other users on your server may see it.
- **Play count** reports the song ID and start time after you listen to
  half the song or four minutes, whichever comes first. Seeking ahead
  doesn't count. Songs under 30 seconds never count.

The panel calls `getNowPlaying` on opening and 15 seconds after each reply.
It keeps results in memory and stops polling when hidden.

### Library and search

| Action | Server requests |
| --- | --- |
| Browse | `getPlaylist`, `getAlbum` or `getArtist`. Sorting albums or artists locally can load all remaining pages. |
| Open an artist page | One `getStarred2` finds your liked songs by the artist, unless all of Liked Songs has already loaded. |
| Search | `search3` returns up to 50 results each for songs, albums and artists. Filtered views load more in batches of 50. |
| Search playlists | Fastsonic fetches `getPlaylists` and matches names and comments locally. |
| Start or refresh [radio](../_guide/using-fastsonic.md#radio) | `getSimilarSongs` for a song, album or up to five songs from a playlist. Artists use `getSimilarSongs2`. Your server handles any Last.fm requests. |
| View Navidrome history | `/api/song` and `/api/artist` sorted by play date or play count. |

### Playlists

- To **append or remove songs**, Fastsonic posts `updatePlaylist`. Before
  removal it rereads the playlist to find the current row numbers
  (`songIndexToRemove`) of the selected copies.
- To **move or insert songs**, Fastsonic rereads the playlist and sends
  the full song order to `createPlaylist`, keeping the same ID and name.
- To **show which playlists hold the playing song**, the heart's checklist
  calls `getPlaylist` for up to 20 that are not loaded in full, four at a time
  and the playing one first. Open it again to check 20 more.
- To **keep the playlist on screen current**, Fastsonic calls `getPlaylists`
  every five minutes, and when you play from it, at most once a minute. It
  rereads the playlist only if its change time or song count differs, or if it
  is a smart playlist past its `validUntil`. Checks stop while the window is
  hidden.
- To **show a playlist's new cover after you change its songs**, Fastsonic
  takes it from the reread songs, or from `getPlaylists` if the playlist is not
  on screen. Until the server names a new cover, it calls `getPlaylists` again
  after 2, 8 and 30 seconds. If the cover keeps its ID, Fastsonic downloads one
  size again to see whether the picture changed.

### Navidrome playlist covers

**Edit details** calls `GET /api/playlist/{id}`. The
[cover controls](../_guide/using-fastsonic.md#playlist-covers) appear only
if the response includes `uploadedImage`.

The preview stays local. **Save** sends changed details through Subsonic
first, then uploads the **original file with embedded metadata** to
`POST /api/playlist/{id}/image` (field `image`, filename `cover`).
**Use default** sends `DELETE` to that URL on save. Fastsonic refreshes the
cover ID with `getPlaylist`.

### Artwork

`getCoverArt` requests use fixed sizes from 64 to 1280 pixels. Fastsonic
caches each size separately under a `sonic:art:` key without credentials.

The queue and the Albums and Artists pages also fetch the covers a little above
and below the visible ones, a few at a time. On metered Windows connections
covers load only as they come into view.

Desktop media controls get a local file (`file://` on Linux). Fastsonic
fetches a 640-pixel cover if needed, except on metered Windows connections.

### Lyrics

Fastsonic tries `getLyricsBySongId` before LRCLIB, with `enhanced=true` for the
times of the words where the server knows them. It caches lyrics for 30 days
and a miss for 7, and keeps older lyrics available during outages.

- Fastsonic limits LRCLIB requests to 5 seconds each and 20 seconds per
  lookup. If the exact lookup misses or briefly fails, it tries a search.
- Fastsonic retries HTTP 429 up to three times and HTTP 502–504 once.
  It waits one second by default. A `Retry-After` date or delay over five
  seconds ends the lookup.
- If the lookup fails, Fastsonic retries after 5, 15, 45 and 120 seconds
  while the song is current. Click the error to try again.

## Streaming and playback

Fastsonic requests the original file from `stream.view` without transcoding.
HTTP `Range` requests handle seeking and resuming. Decoding, the optional
[disk cache](settings-and-files.md#important-settings) and the [queue](queue.md)
stay on your computer.

After **7 seconds without data**, Fastsonic reconnects at the last playback
position. You can still pause or seek.

- The first retry is immediate. If playback doesn't resume, the next two
  attempts wait 2 and 4 seconds. Fastsonic avoids old connections for 90 seconds.
- Playback stops with an error after three retries without audio in
  10 minutes or six total retries in 30 minutes.
