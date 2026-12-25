//! Every call the app makes, in two layers.
//!
//! The first layer is one method per Subsonic endpoint, returning the
//! server's own shapes. The second is the calls `src/backend.rs` makes,
//! returning `api::models` (D5) — that is the layer the `ApiRequest`
//! variants in `migration/01-api-mapping.md` map onto.
//!
//! The awkward parts of the protocol live here rather than in the callers:
//!
//! - **Most list endpoints do not page.** `getStarred2`, `getPlaylist` and
//!   `getArtist` return everything they have, so the `Page<T>` the interface
//!   asks for is cut locally. `getAlbumList2` and `search3` really do page.
//!   Cutting a page locally means paying for the whole list to draw fifty
//!   rows of it, so the starred library — the one every liked list is a
//!   slice of — is held between pages by `SubsonicClient::starred_all`.
//! - **A playlist entry is removed by index, not by id**, so a removal
//!   re-reads the playlist first. Removing while working from a stale view
//!   deletes the wrong row — with two songs of the same name in a playlist,
//!   silently.
//! - **There is no reorder endpoint.** Reordering rewrites the playlist:
//!   `createPlaylist` with the existing `playlistId` and the full ordered
//!   list of song ids, which keeps the id and the name.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::api::models::{
    Album, Artist, Page, PickedRow, Playlist, PlaylistItem, Radio, SavedAlbum, SavedTrack,
    SearchResults, Track, User,
};

use super::client::{ApiError, Result, SubsonicClient};
use super::convert;
use super::types::{
    AlbumId3, AlbumList2, ArtistInfo2, ArtistWithAlbumsId3, ArtistsId3, Child, LyricsList,
    NowPlaying, OpenSubsonicExtension, PlaylistWithSongs, Playlists, SearchResult3, SimilarSongs,
    SimilarSongs2, Songs, Starred2, TopSongs, User as SubsonicUser,
};

/// How many songs a radio holds.
const RADIO_SIZE: usize = 50;

/// How many of a playlist's songs its radio is based on.
const PLAYLIST_RADIO_SEEDS: usize = 5;

/// `getAlbumList2`'s orderings, as far as this app uses them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlbumListKind {
    /// Recently added to the library.
    Newest,
    /// Most played — driven entirely by what this app scrobbles.
    Frequent,
    /// Most recently played — likewise.
    Recent,
    Random,
    Starred,
    AlphabeticalByName,
    AlphabeticalByArtist,
}

impl AlbumListKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Newest => "newest",
            Self::Frequent => "frequent",
            Self::Recent => "recent",
            Self::Random => "random",
            Self::Starred => "starred",
            Self::AlphabeticalByName => "alphabeticalByName",
            Self::AlphabeticalByArtist => "alphabeticalByArtist",
        }
    }
}

/// What a `star` or `unstar` call is being asked about. Subsonic names the
/// parameter after the kind, so the caller has to know which it holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StarKind {
    Song,
    Album,
    Artist,
}

impl StarKind {
    fn parameter(self) -> &'static str {
        match self {
            Self::Song => "id",
            Self::Album => "albumId",
            Self::Artist => "artistId",
        }
    }
}

fn param(name: &'static str, value: impl ToString) -> (&'static str, String) {
    (name, value.to_string())
}

/// How long a `getStarred2` answer is reused for. Starring anything through
/// this client drops it at once, so this bounds only how stale *another*
/// client's starring can leave a list that is already open.
const STARRED_TTL: Duration = Duration::from_secs(5 * 60);

/// What the last `getStarred2` said, and the liked songs derived from it.
///
/// Both halves are kept because both are work proportional to the whole
/// library: the call returns every starred song, album and artist in one
/// body, and turning its songs into ordered rows walks all of them. A page
/// is fifty rows, so doing either per page is the same mistake twice.
pub(super) struct Starred {
    /// Everything the server said, for the lists that read it directly.
    all: Starred2,
    /// The liked songs, converted and ordered once.
    songs: Vec<SavedTrack>,
}

/// The client's memory of [`Starred`], and the lock that keeps two callers
/// from fetching it at the same moment.
#[derive(Default)]
pub(super) struct StarredCache {
    remembered: Mutex<Option<(Instant, Arc<Starred>)>>,
    fetching: tokio::sync::Mutex<()>,
}

impl StarredCache {
    /// What was last seen, while it is recent enough to answer with.
    fn get(&self) -> Option<Arc<Starred>> {
        self.remembered
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .filter(|(fetched, _)| fetched.elapsed() < STARRED_TTL)
            .map(|(_, starred)| Arc::clone(starred))
    }

    fn put(&self, starred: Arc<Starred>) {
        *self
            .remembered
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((Instant::now(), starred));
    }

    /// Forgets it, so the next reader asks the server. Starring anything,
    /// or signing in as somebody else, makes it wrong.
    pub(super) fn forget(&self) {
        *self
            .remembered
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }
}

// ---- one method per endpoint --------------------------------------------

impl SubsonicClient {
    /// Whether the server is there and the credential works. The sign-in
    /// screen's "test connection", and the first call of every session.
    pub async fn ping(&self) -> Result<()> {
        self.act("ping", &[]).await
    }

    pub async fn get_user(&self, username: &str) -> Result<SubsonicUser> {
        self.get("getUser", "user", &[param("username", username)])
            .await
    }

    /// What the server admits to supporting. `formPost` and `songLyrics`
    /// are the two this client leans on.
    pub async fn open_subsonic_extensions(&self) -> Result<Vec<OpenSubsonicExtension>> {
        self.get("getOpenSubsonicExtensions", "openSubsonicExtensions", &[])
            .await
    }

    /// Everything starred, in one answer: `size` and `offset` are accepted
    /// and ignored, which was measured, not assumed.
    pub async fn starred(&self) -> Result<Starred2> {
        self.get("getStarred2", "starred2", &[]).await
    }

    /// The same answer, kept between pages.
    ///
    /// Liked songs and starred artists are both slices of one `getStarred2`,
    /// and `getStarred2` is the entire starred library each time it is
    /// asked. Without this, a two-thousand-song Liked Songs downloaded that
    /// library forty times to page through it, one page at a time, and
    /// sorting the table — which loads every page before it can sort —
    /// did the whole forty in a row while the user watched.
    ///
    /// `fresh` says the caller is starting a listing over rather than
    /// continuing one, so it wants the server's current answer; the pages
    /// after it read what that call left behind. A listing therefore costs
    /// one request however long it is.
    async fn starred_all(&self, fresh: bool) -> Result<Arc<Starred>> {
        if !fresh && let Some(remembered) = self.starred.get() {
            return Ok(remembered);
        }
        // One request between however many callers arrive at once: the rest
        // wait here and then find the first one's answer.
        let _fetching = self.starred.fetching.lock().await;
        if !fresh && let Some(remembered) = self.starred.get() {
            return Ok(remembered);
        }
        let all = self.starred().await?;
        let starred = Arc::new(Starred {
            songs: newest_first(&all.song),
            all,
        });
        self.starred.put(Arc::clone(&starred));
        Ok(starred)
    }

    /// The starred songs that credit an artist, to be played. The page that
    /// lists them has usually just read the starred library, so a recent
    /// answer serves as it is.
    pub async fn starred_by(&self, artist_id: &str) -> Result<Vec<Child>> {
        Ok(songs_by(self.starred_all(false).await?.as_ref(), artist_id))
    }

    pub async fn album_list(
        &self,
        kind: AlbumListKind,
        size: u32,
        offset: u32,
    ) -> Result<Vec<AlbumId3>> {
        let list: AlbumList2 = self
            .get(
                "getAlbumList2",
                "albumList2",
                &[
                    param("type", kind.as_str()),
                    param("size", size),
                    param("offset", offset),
                ],
            )
            .await?;
        Ok(list.album)
    }

    /// The whole artist index. Album artists only: a performer who appears
    /// on no album of their own has a working artist page but is not in
    /// here.
    pub async fn artists(&self) -> Result<ArtistsId3> {
        self.get("getArtists", "artists", &[]).await
    }

    pub async fn get_artist(&self, id: &str) -> Result<ArtistWithAlbumsId3> {
        self.get("getArtist", "artist", &[param("id", id)]).await
    }

    /// Biography, images and similar artists. Navidrome fills the biography
    /// and the similar artists from Last.fm, so on a server with no key
    /// configured — the ordinary self-hosted case — only the images come
    /// back (D11).
    pub async fn artist_info(&self, id: &str, count: u32) -> Result<ArtistInfo2> {
        self.get(
            "getArtistInfo2",
            "artistInfo2",
            &[param("id", id), param("count", count)],
        )
        .await
    }

    pub async fn get_album(&self, id: &str) -> Result<PlaylistOrAlbumSongs> {
        self.get("getAlbum", "album", &[param("id", id)]).await
    }

    pub async fn get_song(&self, id: &str) -> Result<Child> {
        self.get("getSong", "song", &[param("id", id)]).await
    }

    /// Takes the artist's **name**, not its id — the one endpoint that does.
    /// Last.fm-backed, so empty without a key.
    pub async fn top_songs(&self, artist_name: &str, count: u32) -> Result<Vec<Child>> {
        let songs: TopSongs = self
            .get(
                "getTopSongs",
                "topSongs",
                &[param("artist", artist_name), param("count", count)],
            )
            .await?;
        Ok(songs.song)
    }

    /// Songs to go with a song, an album or an artist, by its id; Navidrome
    /// takes all three. Agent-backed, so `{}` on a server with no Last.fm
    /// key or other agent, which is the ordinary case and not an error.
    pub async fn similar_songs(&self, id: &str, count: u32) -> Result<Vec<Child>> {
        let songs: SimilarSongs = self
            .get(
                "getSimilarSongs",
                "similarSongs",
                &[param("id", id), param("count", count)],
            )
            .await?;
        Ok(songs.song)
    }

    /// The ID3 counterpart, for an artist. Empty for the same reason.
    pub async fn similar_songs2(&self, artist_id: &str, count: u32) -> Result<Vec<Child>> {
        let songs: SimilarSongs2 = self
            .get(
                "getSimilarSongs2",
                "similarSongs2",
                &[param("id", artist_id), param("count", count)],
            )
            .await?;
        Ok(songs.song)
    }

    pub async fn random_songs(&self, size: u32) -> Result<Vec<Child>> {
        let songs: Songs = self
            .get("getRandomSongs", "randomSongs", &[param("size", size)])
            .await?;
        Ok(songs.song)
    }

    /// An empty query matches the entire library, so callers must guard the
    /// empty search box rather than let it pull everything.
    pub async fn search3(&self, query: &str, count: u32, offset: u32) -> Result<SearchResult3> {
        self.get(
            "search3",
            "searchResult3",
            &[
                param("query", query),
                param("artistCount", count),
                param("artistOffset", offset),
                param("albumCount", count),
                param("albumOffset", offset),
                param("songCount", count),
                param("songOffset", offset),
            ],
        )
        .await
    }

    pub async fn get_playlists(&self) -> Result<Vec<super::types::Playlist>> {
        let playlists: Playlists = self.get("getPlaylists", "playlists", &[]).await?;
        Ok(playlists.playlist)
    }

    /// A playlist and **every** entry it has; there is no paging to ask for.
    pub async fn get_playlist(&self, id: &str) -> Result<PlaylistWithSongs> {
        self.get("getPlaylist", "playlist", &[param("id", id)])
            .await
    }

    /// Creates a playlist, or — with `playlist_id` — replaces the contents
    /// of one that exists, which is how reordering is done.
    async fn write_playlist(
        &self,
        playlist_id: Option<&str>,
        name: Option<&str>,
        song_ids: &[String],
    ) -> Result<PlaylistWithSongs> {
        let mut params = Vec::with_capacity(song_ids.len() + 2);
        if let Some(id) = playlist_id {
            params.push(param("playlistId", id));
        }
        if let Some(name) = name {
            params.push(param("name", name));
        }
        params.extend(song_ids.iter().map(|id| param("songId", id)));
        self.post_for("createPlaylist", "playlist", &params).await
    }

    pub async fn update_playlist_details(
        &self,
        id: &str,
        name: Option<&str>,
        comment: Option<&str>,
        public: Option<bool>,
    ) -> Result<()> {
        let mut params = vec![param("playlistId", id)];
        if let Some(name) = name {
            params.push(param("name", name));
        }
        if let Some(comment) = comment {
            params.push(param("comment", comment));
        }
        if let Some(public) = public {
            params.push(param("public", public));
        }
        self.post("updatePlaylist", &params).await
    }

    pub async fn delete_playlist(&self, id: &str) -> Result<()> {
        self.act("deletePlaylist", &[param("id", id)]).await
    }

    async fn star(&self, kind: StarKind, id: &str, starred: bool) -> Result<()> {
        let endpoint = if starred { "star" } else { "unstar" };
        self.act(endpoint, &[param(kind.parameter(), id)]).await
    }

    /// Tells the server what is being played. `submission=false` is
    /// now-playing; `submission=true` is the play itself, and the only
    /// thing that moves a play count. `time` is milliseconds since the
    /// epoch, and Navidrome's "recent" and "frequent" shelves are built
    /// from nothing else.
    pub async fn scrobble(&self, id: &str, time_ms: Option<u64>, submission: bool) -> Result<()> {
        let mut params = vec![param("id", id), param("submission", submission)];
        if let Some(time) = time_ms {
            params.push(param("time", time));
        }
        self.act("scrobble", &params).await
    }

    /// Who else is listening, and where this app's own playback is showing
    /// up. `c=fastsonic` is the name that appears.
    pub async fn now_playing(&self) -> Result<NowPlaying> {
        self.get("getNowPlaying", "nowPlaying", &[]).await
    }

    /// Lyrics from the server, synced where the library has an `.lrc`
    /// beside the file. LRCLIB stays as the fallback for everything else.
    ///
    /// `enhanced` asks for the times of the words as well. A server that does
    /// not know it, one from before `songLyrics` version 2, answers as ever.
    pub async fn lyrics(&self, song_id: &str) -> Result<LyricsList> {
        let params = [param("id", song_id), param("enhanced", true)];
        self.get("getLyricsBySongId", "lyricsList", &params).await
    }

    // ---- URLs for bytes rather than JSON --------------------------------

    /// The audio itself, raw: no `format`, so the server sends the file it
    /// has, with `Accept-Ranges: bytes` for seeking (D12).
    pub fn stream_url(&self, song_id: &str) -> Result<String> {
        self.url("stream", &[param("id", song_id)])
    }

    /// Cover art at a size. This URL carries the credential, so it is never
    /// logged and never stored — `src/images.rs` builds it at fetch time
    /// from the deferred request `convert::art_url` left in the model.
    pub fn cover_art_url(&self, cover_art_id: &str, size: u32) -> Result<String> {
        self.url(
            "getCoverArt",
            &[param("id", cover_art_id), param("size", size)],
        )
    }
}

/// `getAlbum` answers with an album that has its songs inside it.
pub type PlaylistOrAlbumSongs = super::types::AlbumWithSongsId3;

// ---- the calls the app makes --------------------------------------------

impl SubsonicClient {
    /// `ApiRequest::Me`. A ping first, so an unreachable server is reported
    /// as unreachable rather than as a strange user record.
    pub async fn me(&self) -> Result<User> {
        let username = self
            .credentials()
            .map(|credentials| credentials.username)
            .ok_or(ApiError::NotSignedIn)?;
        self.ping().await?;
        match self.get_user(&username).await {
            Ok(user) if !user.username.is_empty() => Ok(convert::user(&user)),
            // Not every Subsonic server lets an ordinary account read its
            // own record. The name is already known, so this is not a
            // failure worth showing anyone.
            Ok(_) | Err(_) => Ok(User {
                id: username.clone(),
                display_name: Some(username),
                ..User::default()
            }),
        }
    }

    /// `ApiRequest::SavedTracks`. `getStarred2` returns every starred song
    /// at once, so the page is cut here and the total is exact. The star
    /// date rides on the song, so the page carries it and the Date Added
    /// column has something true to show.
    pub async fn saved_tracks(&self, offset: u32, limit: u32) -> Result<Page<SavedTrack>> {
        let starred = self.starred_all(offset == 0).await?;
        Ok(convert::slice(&starred.songs, offset, limit))
    }

    /// `ApiRequest::SavedAlbums`. `getAlbumList2 type=starred` pages
    /// properly, unlike `getStarred2`, so this one asks the server. The
    /// star date rides on the album, so the Library can sort by it.
    pub async fn saved_albums(&self, offset: u32, limit: u32) -> Result<Page<SavedAlbum>> {
        let albums = self
            .album_list(AlbumListKind::Starred, limit, offset)
            .await?;
        Ok(convert::page(
            albums
                .iter()
                .map(|album| SavedAlbum {
                    added_at: album.starred.clone(),
                    album: convert::album(album),
                })
                .collect(),
            offset,
            limit,
        ))
    }

    /// `ApiRequest::FollowedArtists`. There is nothing to follow on a server
    /// you own, so this is the starred artists.
    pub async fn saved_artists(&self, offset: u32, limit: u32) -> Result<Page<Artist>> {
        let starred = self.starred_all(offset == 0).await?;
        let artists: Vec<Artist> = starred.all.artist.iter().map(convert::artist).collect();
        Ok(convert::slice(&artists, offset, limit))
    }

    /// Every artist in the library, for the artists page.
    pub async fn all_artists(&self, offset: u32, limit: u32) -> Result<Page<Artist>> {
        let index = self.artists().await?;
        let artists: Vec<Artist> = index
            .index
            .iter()
            .flat_map(|letter| letter.artist.iter())
            .map(convert::artist)
            .collect();
        Ok(convert::slice(&artists, offset, limit))
    }

    /// `ApiRequest::SetSaved`. The parameter is named after the kind, so
    /// the URI says which call to make.
    pub async fn set_saved(&self, uris: &[String], saved: bool) -> Result<()> {
        for uri in uris {
            let Some((kind, id)) = convert::parse_uri(uri) else {
                log::warn!("cannot star an unrecognised uri");
                continue;
            };
            let kind = match kind {
                convert::Kind::Track => StarKind::Song,
                convert::Kind::Album => StarKind::Album,
                convert::Kind::Artist => StarKind::Artist,
                // A playlist is owned or it is not, and the starred list
                // is not an object; there is nothing to star in either.
                convert::Kind::Playlist
                | convert::Kind::Collection
                | convert::Kind::ArtistLiked => continue,
            };
            self.star(kind, id, saved).await?;
            // Done one at a time, so that a call that fails half way
            // through has still forgotten what it managed to change.
            self.starred.forget();
        }
        Ok(())
    }

    /// `ApiRequest::MyPlaylists`. Returns all of them; the page is local.
    pub async fn my_playlists(&self, offset: u32, limit: u32) -> Result<Page<Playlist>> {
        let playlists: Vec<Playlist> = self
            .get_playlists()
            .await?
            .iter()
            .map(convert::playlist)
            .collect();
        Ok(convert::slice(&playlists, offset, limit))
    }

    /// `ApiRequest::Playlist`.
    pub async fn playlist(&self, id: &str) -> Result<Playlist> {
        let playlist = self.get_playlist(id).await?;
        Ok(convert::playlist(&playlist.playlist))
    }

    /// `ApiRequest::PlaylistItems` and `PlaylistSample`, which are the same
    /// call with a different slice.
    pub async fn playlist_items(
        &self,
        id: &str,
        offset: u32,
        limit: u32,
    ) -> Result<Page<PlaylistItem>> {
        let playlist = self.get_playlist(id).await?;
        let items = convert::playlist_items(&playlist.entry);
        Ok(convert::slice(&items, offset, limit))
    }

    /// `ApiRequest::WholePlaylist`: the details and every row, which is what
    /// one call answers anyway.
    pub async fn whole_playlist(&self, id: &str) -> Result<(Playlist, Vec<PlaylistItem>)> {
        let playlist = self.get_playlist(id).await?;
        Ok((
            convert::playlist(&playlist.playlist),
            convert::playlist_items(&playlist.entry),
        ))
    }

    /// `ApiRequest::PlaylistHolds`. Subsonic cannot be asked for one song of
    /// a playlist, so all of it is read.
    pub async fn playlist_holds(&self, id: &str, uri: &str) -> Result<bool> {
        let playlist = self.get_playlist(id).await?;
        Ok(playlist
            .entry
            .iter()
            .any(|song| convert::track_uri(&song.id) == uri))
    }

    /// `ApiRequest::CreatePlaylist`. Subsonic creates a playlist with its
    /// songs; the name is all `createPlaylist` takes, so the description
    /// and visibility follow in a second call.
    pub async fn create_playlist(
        &self,
        name: &str,
        public: bool,
        description: &str,
    ) -> Result<Playlist> {
        let created = self.write_playlist(None, Some(name), &[]).await?;
        let id = created.playlist.id.clone();
        if public || !description.is_empty() {
            self.update_playlist_details(
                &id,
                None,
                (!description.is_empty()).then_some(description),
                public.then_some(true),
            )
            .await?;
            return self.playlist(&id).await;
        }
        Ok(convert::playlist(&created.playlist))
    }

    /// `ApiRequest::UpdatePlaylist`. Subsonic has a comment where the old API
    /// had a description, and no image of its own.
    pub async fn update_playlist(
        &self,
        id: &str,
        name: Option<&str>,
        description: Option<&str>,
        public: Option<bool>,
    ) -> Result<()> {
        self.update_playlist_details(id, name, description, public)
            .await
    }

    /// `ApiRequest::AddToPlaylist`.
    pub async fn add_to_playlist(&self, id: &str, uris: &[String]) -> Result<()> {
        let mut params = vec![param("playlistId", id)];
        params.extend(
            uris.iter()
                .filter_map(|uri| convert::id_of(uri, convert::Kind::Track))
                .map(|id| param("songIdToAdd", id)),
        );
        if params.len() == 1 {
            return Ok(());
        }
        self.post("updatePlaylist", &params).await
    }

    /// `ApiRequest::RemoveFromPlaylist`. Removal is by index, so the
    /// playlist is re-read first and the indices are computed from what the
    /// server has *now*: working from a stale view removes the wrong row,
    /// and with two songs of the same name in a playlist it does so
    /// silently. Every occurrence of a URI goes, which is what the
    /// interface already did optimistically.
    ///
    /// Returns the playlist as it stands afterwards.
    pub async fn remove_from_playlist(&self, id: &str, uris: &[String]) -> Result<Playlist> {
        let current = self.get_playlist(id).await?;
        let doomed: Vec<&str> = uris
            .iter()
            .filter_map(|uri| convert::id_of(uri, convert::Kind::Track))
            .collect();
        let mut params = vec![param("playlistId", id)];
        params.extend(
            current
                .entry
                .iter()
                .enumerate()
                .filter(|(_, song)| doomed.contains(&song.id.as_str()))
                .map(|(index, _)| param("songIndexToRemove", index)),
        );
        if params.len() > 1 {
            self.post("updatePlaylist", &params).await?;
        }
        self.playlist(id).await
    }

    /// `ApiRequest::RemoveFromPlaylist` with the picked rows: only those
    /// copies of a song the playlist holds more than once go. Each row is
    /// found in a fresh read, at its position while that still holds its
    /// song, and otherwise as the same copy of the song; a row that is no
    /// longer there removes nothing.
    ///
    /// Returns the playlist as it stands afterwards.
    pub async fn remove_playlist_rows(&self, id: &str, rows: &[PickedRow]) -> Result<Playlist> {
        let current = self.get_playlist(id).await?;
        let songs: Vec<&str> = current.entry.iter().map(|song| song.id.as_str()).collect();
        let mut doomed: Vec<usize> = rows
            .iter()
            .filter_map(|row| row_index(&songs, row))
            .collect();
        doomed.sort_unstable();
        doomed.dedup();
        if !doomed.is_empty() {
            let mut params = vec![param("playlistId", id)];
            params.extend(
                doomed
                    .into_iter()
                    .map(|index| param("songIndexToRemove", index)),
            );
            self.post("updatePlaylist", &params).await?;
        }
        self.playlist(id).await
    }

    /// `ApiRequest::ReorderPlaylist`. There is no reorder endpoint, so the
    /// whole playlist is rewritten in the new order — the same
    /// `playlistId`, the same name, the full ordered list of song ids. It
    /// keeps the id and moves `changed`. However many rows move, that is one
    /// read and one rewrite, so no half-moved selection is ever stored.
    ///
    /// The rewrite is racy against another editor, which is a price worth
    /// paying on a server with one user; the read immediately beforehand is
    /// what keeps it honest. A picked row is found in it as
    /// [`remove_playlist_rows`](Self::remove_playlist_rows) finds one, and
    /// one that is no longer there is left out of the move.
    pub async fn reorder_playlist(
        &self,
        id: &str,
        rows: &[PickedRow],
        insert_before: u32,
    ) -> Result<Playlist> {
        let current = self.get_playlist(id).await?;
        let mut song_ids: Vec<String> = current.entry.iter().map(|song| song.id.clone()).collect();
        if !move_rows(&mut song_ids, rows, insert_before) {
            return Ok(convert::playlist(&current.playlist));
        }
        let name = current.playlist.name.clone();
        let rewritten = self
            .write_playlist(Some(id), Some(&name), &song_ids)
            .await?;
        Ok(convert::playlist(&rewritten.playlist))
    }

    /// `ApiRequest::AddToPlaylist` with a position: the songs go in before
    /// the row at `insert_before`. `updatePlaylist` can only append, so a
    /// drop above the last row rewrites the playlist the way a reorder does,
    /// from a fresh read; a drop past the end is an ordinary append.
    ///
    /// Returns the playlist as it stands afterwards.
    pub async fn insert_into_playlist(
        &self,
        id: &str,
        uris: &[String],
        insert_before: u32,
    ) -> Result<Playlist> {
        let current = self.get_playlist(id).await?;
        let mut song_ids: Vec<String> = current.entry.iter().map(|song| song.id.clone()).collect();
        let added: Vec<String> = uris
            .iter()
            .filter_map(|uri| convert::id_of(uri, convert::Kind::Track))
            .map(str::to_string)
            .collect();
        if insert_before as usize >= song_ids.len() {
            self.add_to_playlist(id, uris).await?;
            return self.playlist(id).await;
        }
        insert(&mut song_ids, added, insert_before as usize);
        let name = current.playlist.name.clone();
        let rewritten = self
            .write_playlist(Some(id), Some(&name), &song_ids)
            .await?;
        Ok(convert::playlist(&rewritten.playlist))
    }

    /// `ApiRequest::Search`. An empty query matches the whole library, so
    /// it is answered with nothing instead of being sent.
    pub async fn search(&self, query: &str, offset: u32) -> Result<SearchResults> {
        let limit = self.search_limit();
        if query.trim().is_empty() {
            return Ok(SearchResults::default());
        }
        let results = self.search3(query, limit, offset).await?;
        let playlists = self.playlists_matching(query).await?;
        Ok(convert::search_results(&results, playlists, offset, limit))
    }

    /// `ApiRequest::SearchMore`: the page of the kind a search page is
    /// filtered to that starts at `offset`. Songs, albums and artists are
    /// `search3` asked for that kind alone; playlists are matched again
    /// among the ones `getPlaylists` lists. Only that kind's page holds
    /// anything.
    pub async fn search_more(
        &self,
        query: &str,
        filter: crate::model::SearchFilter,
        offset: u32,
    ) -> Result<SearchResults> {
        use crate::model::SearchFilter;
        let limit = self.search_limit();
        if query.trim().is_empty() || filter == SearchFilter::All {
            return Ok(SearchResults::default());
        }
        let (results, playlists) = if filter == SearchFilter::Playlists {
            (
                SearchResult3::default(),
                self.playlists_matching(query).await?,
            )
        } else {
            let params = search3_one_kind(query, filter, limit, offset);
            (
                self.get("search3", "searchResult3", &params).await?,
                Vec::new(),
            )
        };
        Ok(convert::search_results(&results, playlists, offset, limit))
    }

    /// Subsonic's `search3` has no playlist result bucket, so the complete
    /// playlist list is fetched and the same query applied locally.
    async fn playlists_matching(&self, query: &str) -> Result<Vec<super::types::Playlist>> {
        let query_lower = query.to_lowercase();
        Ok(self
            .get_playlists()
            .await?
            .into_iter()
            .filter(|playlist| {
                playlist.name.to_lowercase().contains(&query_lower)
                    || playlist
                        .comment
                        .as_deref()
                        .is_some_and(|comment| comment.to_lowercase().contains(&query_lower))
            })
            .collect())
    }

    /// `ApiRequest::PlaySearch`: the URI of the best match of one kind, or
    /// `None` when nothing matches.
    ///
    /// Songs, albums and artists come from `search3`, asked for that kind
    /// alone. A result named exactly what was typed wins; otherwise the
    /// server's first, which is its own idea of the best. `search3` has no
    /// playlists, so they are matched by name among the ones `getPlaylists`
    /// lists, as the Search page matches them.
    pub async fn best_match(
        &self,
        kind: crate::model::PlaySearchKind,
        query: &str,
    ) -> Result<Option<String>> {
        use crate::model::PlaySearchKind;
        let query = query.trim();
        if query.is_empty() {
            return Ok(None);
        }
        if kind == PlaySearchKind::Playlist {
            let playlists = self.get_playlists().await?;
            return Ok(best_playlist(&playlists, query)
                .map(|playlist| convert::playlist_uri(&playlist.id)));
        }
        let count = |wanted: PlaySearchKind| if wanted == kind { MATCH_CANDIDATES } else { 0 };
        let results: SearchResult3 = self
            .get(
                "search3",
                "searchResult3",
                &[
                    param("query", query),
                    param("artistCount", count(PlaySearchKind::Artist)),
                    param("albumCount", count(PlaySearchKind::Album)),
                    param("songCount", count(PlaySearchKind::Track)),
                ],
            )
            .await?;
        Ok(match kind {
            PlaySearchKind::Track => best_named(&results.song, |song| &song.title, query)
                .map(|song| convert::track_uri(&song.id)),
            PlaySearchKind::Album => best_named(&results.album, |album| &album.name, query)
                .map(|album| convert::album_uri(&album.id)),
            PlaySearchKind::Artist => best_named(&results.artist, |artist| &artist.name, query)
                .map(|artist| convert::artist_uri(&artist.id)),
            PlaySearchKind::Playlist => None,
        })
    }

    /// `ApiRequest::Artist`. The artist page wants an image and a biography
    /// as well as the name, and those are a second call.
    pub async fn artist(&self, id: &str) -> Result<Artist> {
        let artist = self.get_artist(id).await?;
        let mut converted = convert::artist_with_albums(&artist);
        if let Ok(info) = self.artist_info(id, 0).await {
            converted.images = convert::info_images(&info, converted.images);
        }
        Ok(converted)
    }

    /// `ApiRequest::ArtistAlbums`. The albums came with the artist, so this
    /// is the same call and a local slice. Singles and compilations are not
    /// a separate query either: `groups`, the comma-separated categories of
    /// `DiscographyFilter::groups`, is matched here against each album.
    pub async fn artist_albums(
        &self,
        id: &str,
        groups: &str,
        offset: u32,
        limit: u32,
    ) -> Result<Page<Album>> {
        let artist = self.get_artist(id).await?;
        let albums: Vec<Album> = artist
            .album
            .iter()
            .filter(|album| {
                let group = convert::discography_group(album, id);
                groups.split(',').any(|wanted| wanted == group)
            })
            .map(convert::album)
            .collect();
        Ok(convert::slice(&albums, offset, limit))
    }

    /// `ApiRequest::ArtistTopTracks`. Last.fm-backed: on a server with no
    /// key this is empty, which is the ordinary case and not an error.
    pub async fn artist_top_tracks(&self, id: &str, count: u32) -> Result<Vec<Track>> {
        let artist = self.get_artist(id).await?;
        let songs = self.top_songs(&artist.name, count).await?;
        Ok(songs.iter().map(convert::track).collect())
    }

    /// `ApiRequest::RelatedArtists`. Last.fm-backed, and empty for the same
    /// reason.
    pub async fn related_artists(&self, id: &str, count: u32) -> Result<Vec<Artist>> {
        let info = self.artist_info(id, count).await?;
        Ok(info.similar_artist.iter().map(convert::artist).collect())
    }

    /// `ApiRequest::Album`, with its tracks already filled in, because the
    /// server sends them together and a second call would only be a way of
    /// throwing them away.
    pub async fn album(&self, id: &str) -> Result<Album> {
        let album = self.get_album(id).await?;
        let mut converted = convert::album(&album.album);
        let tracks: Vec<Track> = album.song.iter().map(convert::track).collect();
        converted.tracks = Some(convert::slice(&tracks, 0, 0));
        Ok(converted)
    }

    /// `ApiRequest::AlbumTracks`.
    pub async fn album_tracks(&self, id: &str, offset: u32, limit: u32) -> Result<Page<Track>> {
        let album = self.get_album(id).await?;
        let tracks: Vec<Track> = album.song.iter().map(convert::track).collect();
        Ok(convert::slice(&tracks, offset, limit))
    }

    /// `ApiRequest::Track`.
    pub async fn track(&self, id: &str) -> Result<Track> {
        Ok(convert::track(&self.get_song(id).await?))
    }

    /// `ApiRequest::Radio`: songs the server picks to go with `seed`, and
    /// the seed's name and art to title them with, asked for together.
    ///
    /// Subsonic takes no playlist as a seed, so a playlist's radio is the
    /// similar songs of a few of its songs, by different artists where it
    /// has them, taken in turn and without repeats.
    pub async fn radio(&self, seed: &str) -> Result<Radio> {
        let count = RADIO_SIZE as u32;
        let (name, images, songs) = match convert::parse_uri(seed) {
            Some((convert::Kind::Track, id)) => {
                let (song, similar) =
                    tokio::join!(self.get_song(id), self.similar_songs(id, count));
                let song = song?;
                let songs = seed_first(&song, similar?, RADIO_SIZE);
                let song = convert::track(&song);
                let images = song.album.map(|album| album.images).unwrap_or_default();
                (song.name, images, songs)
            }
            Some((convert::Kind::Album, id)) => {
                let (album, similar) =
                    tokio::join!(self.get_album(id), self.similar_songs(id, count));
                let album = convert::album(&album?.album);
                (album.name, album.images, similar?)
            }
            Some((convert::Kind::Artist, id)) => {
                let (artist, similar) =
                    tokio::join!(self.get_artist(id), self.similar_songs2(id, count));
                let artist = convert::artist_with_albums(&artist?);
                (artist.name, artist.images, similar?)
            }
            Some((convert::Kind::Playlist, id)) => {
                let playlist = self.get_playlist(id).await?;
                let seeds = playlist_seeds(&playlist.entry, PLAYLIST_RADIO_SEEDS, &mut rand::rng());
                let mut lists = Vec::with_capacity(seeds.len());
                for song in seeds {
                    lists.push(self.similar_songs(&song.id, count).await?);
                }
                let playlist = convert::playlist(&playlist.playlist);
                (
                    playlist.name,
                    playlist.images,
                    take_turns(lists, RADIO_SIZE),
                )
            }
            _ => {
                return Err(ApiError::Server {
                    code: 0,
                    message: "There is no radio for this.".into(),
                });
            }
        };
        Ok(Radio {
            name,
            images,
            songs: songs.iter().map(convert::track).collect(),
        })
    }

    // ---- what Home is made of now ---------------------------------------
    //
    // Recommendations, Discover and Made-for-you have no equivalent and are
    // cut. What is left is the library's own shape: what arrived recently,
    // what gets played, what was starred, and something at random. The
    // "recent" and "frequent" shelves are built from what this app
    // scrobbles and from nothing else, so they are empty until it does.

    pub async fn newest_albums(&self, count: u32) -> Result<Vec<Album>> {
        self.shelf(AlbumListKind::Newest, count).await
    }

    pub async fn frequent_albums(&self, count: u32) -> Result<Vec<Album>> {
        self.shelf(AlbumListKind::Frequent, count).await
    }

    pub async fn recent_albums(&self, count: u32) -> Result<Vec<Album>> {
        self.shelf(AlbumListKind::Recent, count).await
    }

    pub async fn random_albums(&self, count: u32) -> Result<Vec<Album>> {
        self.shelf(AlbumListKind::Random, count).await
    }

    async fn shelf(&self, kind: AlbumListKind, count: u32) -> Result<Vec<Album>> {
        let albums = self.album_list(kind, count, 0).await?;
        Ok(albums.iter().map(convert::album).collect())
    }

    /// A shelf of songs to start from when nothing else is known yet.
    pub async fn random_tracks(&self, count: u32) -> Result<Vec<Track>> {
        let songs = self.random_songs(count).await?;
        Ok(songs.iter().map(convert::track).collect())
    }
}

fn insert(ids: &mut Vec<String>, added: Vec<String>, insert_before: usize) {
    let at = insert_before.min(ids.len());
    ids.splice(at..at, added);
}

/// Where a picked row sits in the playlist as it is now: at its position
/// while that holds its song, else as the same copy of the song.
fn row_index(songs: &[&str], row: &PickedRow) -> Option<usize> {
    let song = convert::id_of(&row.uri, convert::Kind::Track)?;
    let position = row.position as usize;
    if songs.get(position) == Some(&song) {
        return Some(position);
    }
    songs
        .iter()
        .enumerate()
        .filter(|(_, held)| **held == song)
        .nth(row.copy as usize)
        .map(|(index, _)| index)
}

/// Moves the picked rows as they are found in the list, by the same rule the
/// interface already moved its own by. `insert_before` is the row they should
/// sit *before* in the list as it was, so moving one down by one is two past
/// it. Returns whether anything moved.
fn move_rows(ids: &mut Vec<String>, rows: &[PickedRow], insert_before: u32) -> bool {
    let songs: Vec<&str> = ids.iter().map(String::as_str).collect();
    let found: Vec<usize> = rows
        .iter()
        .filter_map(|row| row_index(&songs, row))
        .collect();
    let to = (insert_before as usize).min(ids.len());
    crate::model::move_together(ids, &found, to)
}

/// Up to `wanted` of a playlist's songs to base its radio on, picked at
/// random so that Refresh mixes afresh: one song per artist first, since
/// the server's similar songs follow the artist, then any others.
fn playlist_seeds<'a>(
    songs: &'a [Child],
    wanted: usize,
    rng: &mut impl rand::Rng,
) -> Vec<&'a Child> {
    use rand::seq::SliceRandom;
    let mut order: Vec<&Child> = songs.iter().filter(|song| !song.id.is_empty()).collect();
    order.shuffle(rng);
    let artist = |song: &Child| song.artist_id.clone().or_else(|| song.artist.clone());
    let mut seen = std::collections::HashSet::new();
    let (mut seeds, rest): (Vec<&Child>, Vec<&Child>) = order
        .into_iter()
        .partition(|song| seen.insert(artist(song)));
    seeds.truncate(wanted);
    let missing = wanted.saturating_sub(seeds.len());
    seeds.extend(rest.into_iter().take(missing));
    seeds
}

/// A song radio: the seed once, first, then the server's similar songs in
/// their order, at most `cap` in all. The server may leave the seed out or
/// put it anywhere, and a radio that never plays its own song is a strange
/// one. With no similar songs there is no radio, and the seed alone is not
/// one either.
fn seed_first(seed: &Child, similar: Vec<Child>, cap: usize) -> Vec<Child> {
    if similar.iter().all(|song| song.id == seed.id) {
        return Vec::new();
    }
    std::iter::once(seed.clone())
        .chain(similar.into_iter().filter(|song| song.id != seed.id))
        .take(cap)
        .collect()
}

/// One list from several, a song from each in turn, without repeats and at
/// most `cap` long, so that every seed is heard from near the top.
fn take_turns(lists: Vec<Vec<Child>>, cap: usize) -> Vec<Child> {
    let mut lists: Vec<std::vec::IntoIter<Child>> = lists.into_iter().map(Vec::into_iter).collect();
    let mut seen = std::collections::HashSet::new();
    let mut merged = Vec::new();
    while merged.len() < cap && !lists.is_empty() {
        lists.retain_mut(|list| {
            let Some(song) = list.next() else {
                return false;
            };
            if merged.len() < cap && seen.insert(song.id.clone()) {
                merged.push(song);
            }
            true
        });
    }
    merged
}

/// The starred songs as the Liked Songs page wants them: newest star
/// first, each carrying the date it was starred.
///
/// Navidrome answers in this order already, so on the server this app is
/// written against the sort is a no-op that documents the intent. It earns
/// its place on servers that answer in some other order, and it is stable,
/// so one that records no star dates at all keeps whatever order it chose.
fn newest_first(songs: &[Child]) -> Vec<SavedTrack> {
    let mut tracks: Vec<SavedTrack> = songs
        .iter()
        .map(|song| SavedTrack {
            added_at: song.starred.clone(),
            track: convert::track(song),
        })
        .collect();
    // Parsed rather than compared as text: the dates are only guaranteed to
    // be ISO 8601, not to share a format. `Reverse` puts the newest first
    // and the undated — `None`, the least of them — last.
    tracks.sort_by_cached_key(|saved| {
        std::cmp::Reverse(
            saved
                .added_at
                .as_deref()
                .and_then(|starred| starred.parse::<jiff::Timestamp>().ok()),
        )
    });
    tracks
}

/// The starred songs that credit an artist, in the order their page lists
/// them, as the server described them.
fn songs_by(starred: &Starred, artist_id: &str) -> Vec<Child> {
    let described: HashMap<&str, &Child> = starred
        .all
        .song
        .iter()
        .map(|song| (song.id.as_str(), song))
        .collect();
    starred
        .songs
        .iter()
        .filter(|saved| saved.track.credits(artist_id))
        .filter_map(|saved| described.get(saved.track.id.as_deref()?).copied())
        .cloned()
        .collect()
}

/// How many results `play-search` looks through for one named exactly what
/// was typed.
const MATCH_CANDIDATES: u32 = 20;

/// `search3` asked for `count` of the kind `filter` shows from `offset`.
/// The other two kinds are asked for none, since a count left out means
/// the server's default of 20.
fn search3_one_kind(
    query: &str,
    filter: crate::model::SearchFilter,
    count: u32,
    offset: u32,
) -> Vec<(&'static str, String)> {
    use crate::model::SearchFilter;
    let mut params = vec![param("query", query)];
    for (kind, count_name, offset_name) in [
        (SearchFilter::Artists, "artistCount", "artistOffset"),
        (SearchFilter::Albums, "albumCount", "albumOffset"),
        (SearchFilter::Songs, "songCount", "songOffset"),
    ] {
        if kind == filter {
            params.push(param(count_name, count));
            params.push(param(offset_name, offset));
        } else {
            params.push(param(count_name, 0));
        }
    }
    params
}

/// The result named exactly `query`, ignoring case, or else the first.
fn best_named<'a, T>(items: &'a [T], name: impl Fn(&T) -> &str, query: &str) -> Option<&'a T> {
    let query = query.to_lowercase();
    items
        .iter()
        .find(|item| name(item).trim().to_lowercase() == query)
        .or_else(|| items.first())
}

/// The playlist named `query`, ignoring case, else the first whose name
/// starts with it, else the first whose name holds it.
fn best_playlist<'a>(
    playlists: &'a [super::types::Playlist],
    query: &str,
) -> Option<&'a super::types::Playlist> {
    let query = query.to_lowercase();
    let named = |test: &dyn Fn(&str) -> bool| {
        playlists
            .iter()
            .find(|playlist| test(&playlist.name.trim().to_lowercase()))
    };
    named(&|name| name == query)
        .or_else(|| named(&|name| name.starts_with(&query)))
        .or_else(|| named(&|name| name.contains(&query)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_string()).collect()
    }

    #[test]
    fn play_search_prefers_the_exact_name_and_then_the_servers_order() {
        let names = ["Hey Jude (Live)", "hey jude", "Jude"];
        assert_eq!(
            best_named(&names, |name| name, "Hey Jude"),
            Some(&"hey jude")
        );
        assert_eq!(
            best_named(&names, |name| name, "jude beatles"),
            Some(&"Hey Jude (Live)"),
            "the server's first when nothing is named that"
        );
        assert_eq!(best_named(&[] as &[&str], |name| name, "x"), None);

        let playlist = |name: &str| super::super::types::Playlist {
            id: name.to_owned(),
            name: name.to_owned(),
            ..Default::default()
        };
        let playlists = [
            playlist("Old running mix"),
            playlist("Running late"),
            playlist("running"),
        ];
        let best = |query| best_playlist(&playlists, query).map(|found| found.name.as_str());
        assert_eq!(best("Running"), Some("running"));
        assert_eq!(best("runn"), Some("Running late"));
        assert_eq!(best("mix"), Some("Old running mix"));
        assert_eq!(best("jazz"), None, "a playlist must hold the words");
    }

    #[test]
    fn a_further_search_page_asks_search3_for_one_kind_from_its_offset() {
        use crate::model::SearchFilter;
        let asked = |filter| {
            search3_one_kind("air", filter, 50, 100)
                .into_iter()
                .map(|(name, value)| format!("{name}={value}"))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            asked(SearchFilter::Songs),
            [
                "query=air",
                "artistCount=0",
                "albumCount=0",
                "songCount=50",
                "songOffset=100"
            ]
        );
        assert_eq!(
            asked(SearchFilter::Artists),
            [
                "query=air",
                "artistCount=50",
                "artistOffset=100",
                "albumCount=0",
                "songCount=0"
            ]
        );
        assert_eq!(
            asked(SearchFilter::Albums),
            [
                "query=air",
                "artistCount=0",
                "albumCount=50",
                "albumOffset=100",
                "songCount=0"
            ]
        );
    }

    #[test]
    fn inserted_songs_go_in_before_the_row_they_were_dropped_on() {
        let mut list = ids(&["a", "b", "c"]);
        insert(&mut list, ids(&["x", "y"]), 1);
        assert_eq!(list, ids(&["a", "x", "y", "b", "c"]));
        let mut list = ids(&["a"]);
        insert(&mut list, ids(&["x"]), 0);
        assert_eq!(list, ids(&["x", "a"]));
        // A slot past the end is an append, never a panic.
        let mut list = ids(&["a"]);
        insert(&mut list, ids(&["x"]), 9);
        assert_eq!(list, ids(&["a", "x"]));
    }

    #[test]
    fn a_picked_copy_is_found_at_its_position_or_as_the_same_copy() {
        let row = |position, copy| PickedRow {
            uri: "sonic:track:b".into(),
            position,
            copy,
        };
        assert_eq!(row_index(&["a", "b", "c", "b"], &row(3, 1)), Some(3));
        // A row added above it since: the second copy is one further down.
        assert_eq!(row_index(&["x", "a", "b", "c", "b"], &row(3, 1)), Some(4));
        // The copy is gone: nothing else goes in its place.
        assert_eq!(row_index(&["a", "b", "c"], &row(3, 1)), None);
        assert_eq!(row_index(&["a", "c"], &row(1, 0)), None);
    }

    /// The rows at `positions` of a playlist of `songs`, as the interface
    /// picks them.
    fn picked(songs: &[&str], positions: &[u32]) -> Vec<PickedRow> {
        let songs: Vec<Child> = songs.iter().map(|id| song(id, None)).collect();
        PickedRow::all_at(&convert::playlist_items(&songs), positions)
    }

    #[test]
    fn a_row_moves_to_before_the_slot_it_was_dropped_at() {
        let shown = ["a", "b", "c"];
        for (row, to, expected) in [
            // What the "Move down" menu item sends, then "Move up".
            (0, 2, ["b", "a", "c"]),
            (2, 1, ["a", "c", "b"]),
            (0, 3, ["b", "c", "a"]),
        ] {
            let mut list = ids(&shown);
            assert!(move_rows(&mut list, &picked(&shown, &[row]), to));
            assert_eq!(list, ids(&expected), "{row} to before {to}");
        }
        let mut list = ids(&shown);
        assert!(!move_rows(&mut list, &picked(&shown, &[1]), 1));
        assert!(!move_rows(&mut list, &picked(&shown, &[1]), 2));
        assert_eq!(list, ids(&shown), "it was there already");
    }

    /// Picked copies of a repeated song move, and the other copies stay. When
    /// the playlist has changed since it was shown they are still the copies
    /// that move, and one that is gone moves nothing in its place.
    #[test]
    fn picked_copies_of_a_repeated_song_move_together() {
        let shown = ["b", "a", "b", "c", "b"];
        let rows = picked(&shown, &[2, 4]);
        assert_eq!(rows.iter().map(|row| row.copy).collect::<Vec<_>>(), [1, 2]);

        let mut list = ids(&shown);
        assert!(move_rows(&mut list, &rows, 1));
        assert_eq!(list, ids(&["b", "b", "b", "a", "c"]));

        let mut list = ids(&["x", "b", "a", "b", "c", "b"]);
        assert!(move_rows(&mut list, &rows, 0));
        assert_eq!(list, ids(&["b", "b", "x", "b", "a", "c"]));

        let mut list = ids(&["a", "b", "c", "b"]);
        assert!(move_rows(&mut list, &rows, 0));
        assert_eq!(list, ids(&["b", "a", "b", "c"]));

        let mut list = ids(&["a", "c"]);
        assert!(!move_rows(&mut list, &rows, 0));
        assert_eq!(list, ids(&["a", "c"]));
    }

    fn song(id: &str, starred: Option<&str>) -> Child {
        Child {
            id: id.to_string(),
            title: id.to_string(),
            starred: starred.map(str::to_string),
            ..Child::default()
        }
    }

    #[test]
    fn a_liked_song_carries_the_date_it_was_starred() {
        // Navidrome stamps it to the nanosecond; the column reads it as a
        // date, so it has to arrive intact rather than as a bare flag.
        let tracks = newest_first(&[song("a", Some("2026-09-02T16:22:48.153620511Z"))]);
        assert_eq!(
            tracks[0].added_at.as_deref(),
            Some("2026-09-02T16:22:48.153620511Z")
        );
    }

    #[test]
    fn liked_songs_come_back_newest_first() {
        let tracks = newest_first(&[
            song("older", Some("2026-09-01T10:00:00Z")),
            song("newest", Some("2026-09-03T10:00:00Z")),
            song("middle", Some("2026-09-02T10:00:00Z")),
        ]);
        let order: Vec<&str> = tracks
            .iter()
            .map(|saved| saved.track.name.as_str())
            .collect();
        assert_eq!(order, ["newest", "middle", "older"]);
    }

    /// Playing an artist's liked songs plays the ones their page lists, in
    /// its order: every song that credits them, whoever is named first. The
    /// answer their page was drawn from serves, until a star changes it.
    #[test]
    fn an_artists_liked_songs_are_those_that_credit_them_newest_first() {
        let by = |id: &str, day: &str, artists: &[&str]| Child {
            artists: artists
                .iter()
                .map(|artist| super::super::types::ArtistId3 {
                    id: (*artist).into(),
                    ..Default::default()
                })
                .collect(),
            ..song(id, Some(&format!("2026-09-{day}T10:00:00Z")))
        };
        // From a server without OpenSubsonic's list of artists.
        let one_artist = Child {
            artist: Some("Kestrel".into()),
            artist_id: Some("a1".into()),
            ..song("plain", Some("2026-09-04T10:00:00Z"))
        };
        let all = Starred2 {
            song: vec![
                by("older", "01", &["a1"]),
                by("guest", "03", &["a2", "a1"]),
                by("other", "02", &["a2"]),
                one_artist,
            ],
            ..Default::default()
        };
        // Signed out, so that asking the server is an error.
        let client = SubsonicClient::new(
            crate::http_client_builder().build().expect("a client"),
            Arc::default(),
            20,
        );
        client.starred.put(Arc::new(Starred {
            songs: newest_first(&all.song),
            all,
        }));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a runtime");
        let songs = |artist| runtime.block_on(client.starred_by(artist));
        assert_eq!(song_ids(&songs("a1").unwrap()), ["plain", "guest", "older"]);
        assert_eq!(song_ids(&songs("a2").unwrap()), ["guest", "other"]);
        assert!(songs("a3").unwrap().is_empty());
        client.starred.forget();
        assert!(matches!(songs("a1"), Err(ApiError::NotSignedIn)));
    }

    #[test]
    fn the_dates_are_compared_as_moments_rather_than_as_text() {
        // Same instant, two spellings. Sorted as text the offset one wins,
        // and a server that answers in local time gets a scrambled page.
        let tracks = newest_first(&[
            song("earlier", Some("2026-09-03T09:00:00+02:00")),
            song("later", Some("2026-09-03T08:00:00Z")),
        ]);
        let order: Vec<&str> = tracks
            .iter()
            .map(|saved| saved.track.name.as_str())
            .collect();
        assert_eq!(order, ["later", "earlier"]);
    }

    #[test]
    fn a_server_that_records_no_star_dates_keeps_its_own_order() {
        let tracks = newest_first(&[song("first", None), song("second", None)]);
        let order: Vec<&str> = tracks
            .iter()
            .map(|saved| saved.track.name.as_str())
            .collect();
        assert_eq!(order, ["first", "second"]);
    }

    fn by(id: &str, artist: &str) -> Child {
        Child {
            id: id.to_string(),
            artist_id: Some(artist.to_string()),
            ..Child::default()
        }
    }

    fn song_ids(songs: &[Child]) -> Vec<&str> {
        songs.iter().map(|song| song.id.as_str()).collect()
    }

    #[test]
    fn a_playlist_radio_is_based_on_songs_by_different_artists() {
        use rand::SeedableRng;
        let playlist = [
            by("a1", "a"),
            by("a2", "a"),
            by("a3", "a"),
            by("b1", "b"),
            by("b2", "b"),
            by("c1", "c"),
        ];
        for seed in 0..20 {
            let mut rng = rand::rngs::StdRng::seed_from_u64(seed);
            let picked = playlist_seeds(&playlist, 3, &mut rng);
            let mut artists: Vec<&str> = picked
                .iter()
                .map(|song| song.artist_id.as_deref().unwrap())
                .collect();
            artists.sort_unstable();
            assert_eq!(artists, ["a", "b", "c"], "rng seed {seed}");
        }
        // With fewer artists than seeds wanted, the rest are other songs,
        // each once.
        let mut rng = rand::rngs::StdRng::seed_from_u64(1);
        let mut picked: Vec<&str> = playlist_seeds(&playlist, 5, &mut rng)
            .iter()
            .map(|song| song.id.as_str())
            .collect();
        picked.sort_unstable();
        picked.dedup();
        assert_eq!(picked.len(), 5);
        assert_eq!(playlist_seeds(&playlist[..2], 5, &mut rng).len(), 2);
        assert!(playlist_seeds(&[], 5, &mut rng).is_empty());
    }

    #[test]
    fn a_song_radio_starts_with_its_seed_once() {
        let seed = by("seed", "s");
        let similar = vec![by("a", "x"), by("seed", "s"), by("b", "y")];
        assert_eq!(
            song_ids(&seed_first(&seed, similar.clone(), 50)),
            ["seed", "a", "b"]
        );
        assert_eq!(
            song_ids(&seed_first(&seed, vec![by("a", "x")], 50)),
            ["seed", "a"],
            "a mix without its seed still starts with it"
        );
        assert_eq!(song_ids(&seed_first(&seed, similar, 2)), ["seed", "a"]);
        assert!(seed_first(&seed, Vec::new(), 50).is_empty());
        assert!(
            seed_first(&seed, vec![by("seed", "s")], 50).is_empty(),
            "the seed alone is no radio"
        );
    }

    #[test]
    fn a_playlist_radio_takes_turns_without_repeats_up_to_its_size() {
        let lists = vec![
            vec![by("x1", "x"), by("shared", "s"), by("x2", "x")],
            vec![by("shared", "s"), by("y1", "y")],
            vec![by("z1", "z")],
        ];
        let merged = take_turns(lists.clone(), 50);
        assert_eq!(song_ids(&merged), ["x1", "shared", "z1", "y1", "x2"]);
        let capped = take_turns(lists, 3);
        assert_eq!(song_ids(&capped), ["x1", "shared", "z1"]);
        assert!(take_turns(vec![Vec::new(), Vec::new()], 50).is_empty());
        let long: Vec<Child> = (0..80).map(|index| by(&index.to_string(), "a")).collect();
        assert_eq!(take_turns(vec![long], RADIO_SIZE).len(), RADIO_SIZE);
    }

    #[test]
    fn an_undated_song_sorts_last_rather_than_first() {
        let tracks = newest_first(&[
            song("undated", None),
            song("dated", Some("2026-09-01T10:00:00Z")),
        ]);
        let order: Vec<&str> = tracks
            .iter()
            .map(|saved| saved.track.name.as_str())
            .collect();
        assert_eq!(order, ["dated", "undated"]);
    }
}
