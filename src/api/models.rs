//! Application-facing music library shapes.
//!
//! Every field that a server may omit, null, or rename is optional or
//! defaulted, so a response that changed shape degrades to a blank field
//! instead of a failed page. The 2026 endpoint changes (`/playlists/{id}/items`
//! returning `item` instead of `track`, `items.total` beside `tracks.total`)
//! are accepted alongside the classic shapes.

use serde::{Deserialize, Deserializer, Serialize};

use crate::model::SearchFilter;

fn skip_nulls<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    let items: Vec<Option<T>> = Vec::deserialize(deserializer)?;
    Ok(items.into_iter().flatten().collect())
}

fn null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// One page of a paginated collection.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(bound(deserialize = "T: Deserialize<'de>", serialize = "T: Serialize"))]
pub struct Page<T> {
    #[serde(default = "Vec::new", deserialize_with = "skip_nulls")]
    pub items: Vec<T>,
    #[serde(default)]
    pub total: u32,
    #[serde(default)]
    pub limit: u32,
    #[serde(default)]
    pub offset: u32,
    #[serde(default)]
    pub next: Option<String>,
}

impl<T> Page<T> {
    pub fn next_offset(&self) -> Option<u32> {
        let consumed = self.limit.max(self.items.len() as u32);
        (self.next.is_some() && consumed > 0).then_some(self.offset + consumed)
    }

    /// The same page holding something else. The server answers in songs
    /// and albums where the interface reads saved songs and saved albums,
    /// and only the items differ.
    pub fn map<U>(self, transform: impl FnMut(T) -> U) -> Page<U> {
        Page {
            items: self.items.into_iter().map(transform).collect(),
            total: self.total,
            limit: self.limit,
            offset: self.offset,
            next: self.next,
        }
    }
}

/// A cursor-paginated collection (followed artists, recently played).
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
pub struct CursorPage<T> {
    #[serde(default = "Vec::new", deserialize_with = "skip_nulls")]
    pub items: Vec<T>,
    #[serde(default)]
    pub total: Option<u32>,
    #[serde(default)]
    pub next: Option<String>,
    #[serde(default)]
    pub cursors: Option<Cursors>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Cursors {
    #[serde(default)]
    pub after: Option<String>,
    #[serde(default)]
    pub before: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Image {
    #[serde(default, deserialize_with = "null_default")]
    pub url: String,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
}

/// Picks the smallest image at least `target` pixels wide, or the largest.
pub fn pick_image(images: &[Image], target: u32) -> Option<&str> {
    let mut best: Option<&Image> = None;
    for image in images {
        let width = image.width.unwrap_or(u32::MAX);
        match best {
            None => best = Some(image),
            Some(current) => {
                let current_width = current.width.unwrap_or(u32::MAX);
                let current_ok = current_width >= target;
                let candidate_ok = width >= target;
                let better = match (current_ok, candidate_ok) {
                    (true, true) => width < current_width,
                    (false, true) => true,
                    (true, false) => false,
                    (false, false) => width > current_width,
                };
                if better {
                    best = Some(image);
                }
            }
        }
    }
    best.map(|image| image.url.as_str())
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Followers {
    #[serde(default)]
    pub total: u64,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct ArtistRef {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    #[serde(deserialize_with = "null_default")]
    pub name: String,
    #[serde(default)]
    pub uri: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Artist {
    #[serde(default)]
    #[serde(deserialize_with = "null_default")]
    pub id: String,
    #[serde(default)]
    #[serde(deserialize_with = "null_default")]
    pub name: String,
    #[serde(default)]
    #[serde(deserialize_with = "null_default")]
    pub uri: String,
    #[serde(default, deserialize_with = "null_default")]
    pub images: Vec<Image>,
    #[serde(default, deserialize_with = "null_default")]
    pub genres: Vec<String>,
    #[serde(default)]
    pub followers: Option<Followers>,
    #[serde(default)]
    pub popularity: Option<u8>,
    /// Whether the server says this is starred. `None` means it did not
    /// say — an object carried inside another one, or one from an endpoint
    /// that omits the flag — so a page must not read it as "not starred".
    #[serde(default)]
    pub starred: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Album {
    #[serde(default)]
    #[serde(deserialize_with = "null_default")]
    pub id: String,
    #[serde(default)]
    #[serde(deserialize_with = "null_default")]
    pub name: String,
    #[serde(default)]
    #[serde(deserialize_with = "null_default")]
    pub uri: String,
    #[serde(default)]
    pub album_type: Option<String>,
    #[serde(default)]
    pub album_group: Option<String>,
    #[serde(default)]
    pub total_tracks: Option<u32>,
    #[serde(default, deserialize_with = "null_default")]
    pub images: Vec<Image>,
    #[serde(default, deserialize_with = "null_default")]
    pub artists: Vec<ArtistRef>,
    #[serde(default)]
    pub release_date: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default, deserialize_with = "null_default")]
    pub genres: Vec<String>,
    #[serde(default)]
    pub popularity: Option<u8>,
    #[serde(default)]
    pub tracks: Option<Page<Track>>,
    #[serde(default, deserialize_with = "null_default")]
    pub copyrights: Vec<Copyright>,
    /// The discs that have a title of their own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disc_titles: Vec<DiscTitle>,
    /// See [`Artist::starred`].
    #[serde(default)]
    pub starred: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Copyright {
    #[serde(default)]
    #[serde(deserialize_with = "null_default")]
    pub text: String,
    #[serde(default, rename = "type")]
    #[serde(deserialize_with = "null_default")]
    pub kind: String,
}

/// What one disc of an album is called.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct DiscTitle {
    #[serde(default)]
    pub disc: u32,
    #[serde(default)]
    #[serde(deserialize_with = "null_default")]
    pub title: String,
}

impl Album {
    pub fn year(&self) -> Option<&str> {
        self.release_date
            .as_deref()
            .map(|date| date.get(..4).unwrap_or(date))
    }

    pub fn kind_label(&self) -> &'static str {
        match self
            .album_group
            .as_deref()
            .or(self.album_type.as_deref())
            .unwrap_or("album")
        {
            "single" => "Single",
            "ep" => "EP",
            "compilation" => "Compilation",
            "appears_on" => "Appears On",
            _ => "Album",
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Track {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    #[serde(deserialize_with = "null_default")]
    pub name: String,
    #[serde(default)]
    #[serde(deserialize_with = "null_default")]
    pub uri: String,
    #[serde(default)]
    pub duration_ms: u32,
    #[serde(default)]
    pub explicit: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub artists: Vec<ArtistRef>,
    #[serde(default)]
    pub album: Option<Album>,
    #[serde(default)]
    pub track_number: Option<u32>,
    #[serde(default)]
    pub disc_number: Option<u32>,
    #[serde(default)]
    pub is_local: bool,
    #[serde(default)]
    pub is_playable: Option<bool>,
    #[serde(default)]
    pub popularity: Option<u8>,
    /// See [`Artist::starred`].
    #[serde(default)]
    pub starred: Option<bool>,
}

impl Track {
    pub fn artist_names(&self) -> String {
        join_names(self.artists.iter().map(|artist| artist.name.as_str()))
    }

    /// Whether the song names this artist, as its main one or beside others.
    pub fn credits(&self, artist_id: &str) -> bool {
        self.artists
            .iter()
            .any(|artist| artist.id.as_deref() == Some(artist_id))
    }

    pub fn image(&self, target: u32) -> Option<&str> {
        self.album
            .as_ref()
            .and_then(|album| pick_image(&album.images, target))
    }

    /// The album whose page the song can open. A server may name an album
    /// without saying which it is.
    pub fn album_id(&self) -> Option<String> {
        let album = self.album.as_ref()?;
        (!album.id.is_empty()).then(|| album.id.clone())
    }
}

pub fn join_names<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let mut out = String::new();
    for (index, name) in names.enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        out.push_str(name);
    }
    out
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Owner {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub uri: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct TrackCount {
    #[serde(default)]
    pub total: u32,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Playlist {
    #[serde(default)]
    #[serde(deserialize_with = "null_default")]
    pub id: String,
    #[serde(default)]
    #[serde(deserialize_with = "null_default")]
    pub name: String,
    #[serde(default)]
    #[serde(deserialize_with = "null_default")]
    pub uri: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default, deserialize_with = "null_default")]
    pub images: Vec<Image>,
    #[serde(default)]
    pub owner: Owner,
    #[serde(default)]
    pub public: Option<bool>,
    #[serde(default)]
    pub collaborative: bool,
    #[serde(default)]
    pub snapshot_id: Option<String>,
    /// Until when a smart playlist, whose songs the server picks by rules,
    /// stays as last picked. `None` for any other, and from a server that
    /// does not say.
    #[serde(default)]
    pub valid_until: Option<String>,
    #[serde(default)]
    pub tracks: Option<TrackCount>,
    #[serde(default, rename = "items")]
    pub items_count: Option<TrackCount>,
}

impl Playlist {
    pub fn track_total(&self) -> u32 {
        self.items_count
            .as_ref()
            .or(self.tracks.as_ref())
            .map_or(0, |count| count.total)
    }

    pub fn owner_name(&self) -> &str {
        self.owner.display_name.as_deref().unwrap_or("Unknown")
    }

    pub fn owned_by(&self, user_id: &str) -> bool {
        self.owner.id.as_deref() == Some(user_id)
    }

    /// Whether reading a smart playlist at `now` makes the server pick its
    /// songs again. Nothing else does, so its `snapshot_id` cannot say.
    pub fn is_outdated(&self, now: jiff::Timestamp) -> bool {
        self.valid_until
            .as_deref()
            .and_then(|until| until.parse::<jiff::Timestamp>().ok())
            .is_some_and(|until| until <= now)
    }
}

/// Something the server may state a starred flag on.
///
/// The flag rides on the object rather than being asked for separately:
/// Subsonic puts `starred` on every song, album and artist it returns, so a
/// page that has loaded its contents already knows which hearts are filled
/// (`migration/01-api-mapping.md`, `Contains`). `None` means the answer
/// this object came in did not carry the flag, which is not the same as
/// "not starred" and must never be drawn as one.
pub trait Starred {
    fn starred_flag(&self) -> Option<(&str, bool)>;
}

impl Starred for Track {
    fn starred_flag(&self) -> Option<(&str, bool)> {
        self.starred.map(|flag| (self.uri.as_str(), flag))
    }
}

impl Starred for Album {
    fn starred_flag(&self) -> Option<(&str, bool)> {
        self.starred.map(|flag| (self.uri.as_str(), flag))
    }
}

impl Starred for Artist {
    fn starred_flag(&self) -> Option<(&str, bool)> {
        self.starred.map(|flag| (self.uri.as_str(), flag))
    }
}

impl Starred for PlayableItem {
    fn starred_flag(&self) -> Option<(&str, bool)> {
        match self {
            Self::Track(track) => track.starred_flag(),
        }
    }
}

impl Starred for PlaylistItem {
    fn starred_flag(&self) -> Option<(&str, bool)> {
        self.playable()?.starred_flag()
    }
}

impl Starred for SavedTrack {
    fn starred_flag(&self) -> Option<(&str, bool)> {
        self.track.starred_flag()
    }
}

impl Starred for SavedAlbum {
    fn starred_flag(&self) -> Option<(&str, bool)> {
        self.album.starred_flag()
    }
}

impl Starred for PlayHistory {
    fn starred_flag(&self) -> Option<(&str, bool)> {
        self.track.starred_flag()
    }
}

/// A playable song returned in a playlist or queue.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum PlayableItem {
    Track(Track),
}

impl PlayableItem {
    pub fn uri(&self) -> &str {
        match self {
            Self::Track(track) => &track.uri,
        }
    }

    pub fn id(&self) -> Option<&str> {
        match self {
            Self::Track(track) => track.id.as_deref(),
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Track(track) => &track.name,
        }
    }

    pub fn duration_ms(&self) -> u32 {
        match self {
            Self::Track(track) => track.duration_ms,
        }
    }

    pub fn subtitle(&self) -> String {
        match self {
            Self::Track(track) => track.artist_names(),
        }
    }

    pub fn image(&self, target: u32) -> Option<&str> {
        match self {
            Self::Track(track) => track.image(target),
        }
    }
}

/// An entry in a playlist. `item` is the 2026 name, `track` the classic one.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct PlaylistItem {
    #[serde(default)]
    pub added_at: Option<String>,
    #[serde(default)]
    pub added_by: Option<UserRef>,
    #[serde(default)]
    pub is_local: bool,
    #[serde(default)]
    pub item: Option<PlayableItem>,
    #[serde(default)]
    pub track: Option<PlayableItem>,
}

/// A bare user reference, as `added_by` carries it.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct UserRef {
    #[serde(default)]
    pub id: Option<String>,
}

impl PlaylistItem {
    pub fn playable(&self) -> Option<&PlayableItem> {
        self.item.as_ref().or(self.track.as_ref())
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct SavedTrack {
    #[serde(default)]
    pub added_at: Option<String>,
    pub track: Track,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct SavedAlbum {
    #[serde(default)]
    pub added_at: Option<String>,
    pub album: Album,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct FollowedArtists {
    pub artists: CursorPage<Artist>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct PlayHistory {
    pub track: Track,
    #[serde(default)]
    pub played_at: Option<String>,
    #[serde(default)]
    pub context: Option<Context>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Context {
    #[serde(default)]
    #[serde(deserialize_with = "null_default")]
    pub uri: String,
    #[serde(default, rename = "type")]
    #[serde(deserialize_with = "null_default")]
    pub kind: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Queue {
    #[serde(default)]
    pub currently_playing: Option<PlayableItem>,
    #[serde(default, deserialize_with = "skip_nulls")]
    pub queue: Vec<PlayableItem>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct SearchResults {
    #[serde(default)]
    pub tracks: Option<Page<Track>>,
    #[serde(default)]
    pub artists: Option<Page<Artist>>,
    #[serde(default)]
    pub albums: Option<Page<Album>>,
    #[serde(default)]
    pub playlists: Option<Page<Playlist>>,
}

impl SearchResults {
    pub fn is_empty(&self) -> bool {
        [
            self.tracks
                .as_ref()
                .is_none_or(|page| page.items.is_empty()),
            self.artists
                .as_ref()
                .is_none_or(|page| page.items.is_empty()),
            self.albums
                .as_ref()
                .is_none_or(|page| page.items.is_empty()),
            self.playlists
                .as_ref()
                .is_none_or(|page| page.items.is_empty()),
        ]
        .iter()
        .all(|empty| *empty)
    }

    /// Where the next page of the kind a search page is filtered to
    /// starts. All shows the first set of each kind and loads no more.
    pub fn next_offset(&self, filter: SearchFilter) -> Option<u32> {
        match filter {
            SearchFilter::All => None,
            SearchFilter::Songs => self.tracks.as_ref()?.next_offset(),
            SearchFilter::Artists => self.artists.as_ref()?.next_offset(),
            SearchFilter::Albums => self.albums.as_ref()?.next_offset(),
            SearchFilter::Playlists => self.playlists.as_ref()?.next_offset(),
        }
    }

    /// Adds the next page of the kind a search page is filtered to. A
    /// result already shown is not shown twice.
    pub fn append(&mut self, filter: SearchFilter, more: SearchResults) {
        match filter {
            SearchFilter::All => {}
            SearchFilter::Songs => append_page(&mut self.tracks, more.tracks, |item| &item.uri),
            SearchFilter::Artists => {
                append_page(&mut self.artists, more.artists, |item| &item.uri);
            }
            SearchFilter::Albums => append_page(&mut self.albums, more.albums, |item| &item.uri),
            SearchFilter::Playlists => {
                append_page(&mut self.playlists, more.playlists, |item| &item.uri);
            }
        }
    }
}

/// Joins a later page onto the results so far, which start at offset zero.
/// The joined page's limit is everything read so far, repeats included, so
/// `next_offset` continues after the later page.
fn append_page<T>(page: &mut Option<Page<T>>, more: Option<Page<T>>, uri: impl Fn(&T) -> &str) {
    let (Some(page), Some(more)) = (page.as_mut(), more) else {
        return;
    };
    let read = more
        .offset
        .saturating_add(more.limit.max(more.items.len() as u32));
    let mut seen: std::collections::HashSet<String> =
        page.items.iter().map(|item| uri(item).to_owned()).collect();
    let before = page.items.len();
    page.items.extend(
        more.items
            .into_iter()
            .filter(|item| seen.insert(uri(item).to_owned())),
    );
    page.offset = 0;
    page.limit = read;
    page.total = more.total.max(page.items.len() as u32);
    // A page that adds nothing new ends the list, so a server that repeats
    // itself is not asked for page after page.
    page.next = more.next.filter(|_| page.items.len() > before);
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct User {
    #[serde(default)]
    #[serde(deserialize_with = "null_default")]
    pub id: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default, deserialize_with = "null_default")]
    pub images: Vec<Image>,
    #[serde(default)]
    pub country: Option<String>,
    #[serde(default)]
    pub uri: Option<String>,
}

impl User {
    pub fn name(&self) -> &str {
        self.display_name.as_deref().unwrap_or(&self.id)
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct TopTracks {
    #[serde(default, deserialize_with = "skip_nulls")]
    pub tracks: Vec<Track>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct RelatedArtists {
    #[serde(default, deserialize_with = "skip_nulls")]
    pub artists: Vec<Artist>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Recommendations {
    #[serde(default, deserialize_with = "skip_nulls")]
    pub tracks: Vec<Track>,
}

/// Songs the server picks to go with a song, album, artist or playlist,
/// and the name and art of what they go with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Radio {
    pub name: String,
    pub images: Vec<Image>,
    pub songs: Vec<Track>,
}

/// One picked row of a playlist, to remove or to move: the song, the position
/// it was seen at, and which copy of the song it was (0 for the first), to
/// find it by if the position no longer holds the song.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickedRow {
    pub uri: String,
    pub position: u32,
    pub copy: u32,
}

impl PickedRow {
    /// The rows of a playlist at `positions`, in the playlist's order.
    pub fn all_at(rows: &[PlaylistItem], positions: &[u32]) -> Vec<Self> {
        let mut copies = std::collections::HashMap::new();
        (0..)
            .zip(rows)
            .filter_map(|(position, row)| {
                let uri = row.playable()?.uri();
                let next = copies.entry(uri).or_insert(0);
                let copy = *next;
                *next += 1;
                positions.contains(&position).then(|| Self {
                    uri: uri.to_string(),
                    position,
                    copy,
                })
            })
            .collect()
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct SnapshotId {
    #[serde(default)]
    pub snapshot_id: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct ApiErrorBody {
    #[serde(default)]
    pub error: ApiErrorDetail,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct ApiErrorDetail {
    #[serde(default)]
    pub status: u16,
    #[serde(default)]
    #[serde(deserialize_with = "null_default")]
    pub message: String,
    #[serde(default)]
    pub reason: Option<String>,
}

/// What to start playing, as the interface expresses it: a context to play
/// in order, or a list of songs to play as it stands, with an optional row
/// to start at. `src/app.rs` turns one of these into the engine's
/// [`LoadSpec`](crate::engine::LoadSpec).
///
/// This was a remote request body once. It survives the migration as a
/// vocabulary rather than a payload — the interface has many ways of saying
/// "play this", and the engine has one way of being told.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayRequest {
    pub context_uri: Option<String>,
    pub uris: Vec<String>,
    pub offset_uri: Option<String>,
    pub offset_position: Option<u32>,
    pub position_ms: u32,
    /// Songs owed to "Playing next", oldest first: rule 9 of
    /// `docs/_reference/queue.md`. Only the resume of a closed session
    /// carries them, and they travel with the play so that the queue is
    /// whole in the engine's first answer rather than a moment later.
    pub restore_queued: Vec<String>,
    /// The remembered song, when it was one of the queued ones rather than
    /// the context's row. `offset_uri` is then where the album was.
    pub restore_current: Option<String>,
    /// The repeat mode the remembered song played under. Only the resume
    /// carries it: any other play is choosing another song, which ends
    /// Repeat One.
    pub restore_repeat: Option<crate::engine::RepeatMode>,
}

impl PlayRequest {
    pub fn context(uri: impl Into<String>) -> Self {
        Self {
            context_uri: Some(uri.into()),
            ..Self::default()
        }
    }

    pub fn tracks(uris: Vec<String>) -> Self {
        Self {
            uris,
            ..Self::default()
        }
    }

    pub fn starting_at_uri(mut self, uri: impl Into<String>) -> Self {
        self.offset_uri = Some(uri.into());
        self
    }

    pub fn starting_at_index(mut self, index: u32) -> Self {
        self.offset_position = Some(index);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_albums_year_reads_any_date_without_panicking() {
        let dated = |date: &str| Album {
            release_date: Some(date.into()),
            ..Album::default()
        };
        assert_eq!(dated("2024-03-15").year(), Some("2024"));
        assert_eq!(dated("2024").year(), Some("2024"));
        // Shorter than a year, which `min` was there to hold.
        assert_eq!(dated("20").year(), Some("20"));
        // A date whose fourth byte is inside a character. `min` clamps the
        // length and says nothing about boundaries, so this used to panic.
        assert_eq!(dated("\u{c791}\u{b144}").year(), Some("\u{c791}\u{b144}"));
        assert_eq!(Album::default().year(), None);
    }

    /// Only a date the server named, and that has passed, makes a playlist
    /// one to read again.
    #[test]
    fn a_smart_playlist_is_outdated_once_its_date_has_passed() {
        let now = "2026-12-25T12:00:00Z".parse().unwrap();
        for (until, outdated) in [
            (None, false),
            (Some("soon"), false),
            (Some("2026-12-25T11:59:59.123456789Z"), true),
            (Some("2026-12-25T13:30:00+02:00"), true),
            (Some("2026-12-25T12:00:05Z"), false),
        ] {
            let playlist = Playlist {
                valid_until: until.map(Into::into),
                ..Playlist::default()
            };
            assert_eq!(playlist.is_outdated(now), outdated, "{until:?}");
        }
    }

    #[test]
    fn playlist_items_accept_both_item_and_track_keys() {
        let classic = r#"{"items":[{"added_at":"2024-01-01T00:00:00Z","track":{"type":"track","id":"a","name":"One","uri":"sonic:track:a","duration_ms":1000,"artists":[{"name":"Artist"}]}}],"total":1}"#;
        let modern = r#"{"items":[{"added_at":"2024-01-01T00:00:00Z","item":{"type":"track","id":"b","name":"Two","uri":"sonic:track:b","duration_ms":2000}}, null],"total":2}"#;
        let classic: Page<PlaylistItem> = serde_json::from_str(classic).unwrap();
        let modern: Page<PlaylistItem> = serde_json::from_str(modern).unwrap();
        assert_eq!(classic.items[0].playable().unwrap().name(), "One");
        assert_eq!(modern.items.len(), 1);
        assert_eq!(modern.items[0].playable().unwrap().name(), "Two");
    }

    #[test]
    fn playlist_total_prefers_items_count() {
        let json = r#"{"id":"p","name":"P","uri":"sonic:playlist:p","items":{"total":12},"tracks":{"total":3},"owner":{"id":"me","display_name":"Me"}}"#;
        let playlist: Playlist = serde_json::from_str(json).unwrap();
        assert_eq!(playlist.track_total(), 12);
        assert!(playlist.owned_by("me"));
        assert_eq!(playlist.owner_name(), "Me");
    }

    #[test]
    fn image_picker_prefers_smallest_sufficient() {
        let images = vec![
            Image {
                url: "large".into(),
                width: Some(640),
                height: Some(640),
            },
            Image {
                url: "medium".into(),
                width: Some(300),
                height: Some(300),
            },
            Image {
                url: "small".into(),
                width: Some(64),
                height: Some(64),
            },
        ];
        assert_eq!(pick_image(&images, 64), Some("small"));
        assert_eq!(pick_image(&images, 100), Some("medium"));
        assert_eq!(pick_image(&images, 1000), Some("large"));
        assert_eq!(pick_image(&[], 64), None);
    }

    #[test]
    fn null_fields_fall_back_to_defaults() {
        let json = r#"{"id":"x","name":"X","uri":"sonic:artist:x","images":null,"genres":null,"followers":null}"#;
        let artist: Artist = serde_json::from_str(json).unwrap();
        assert!(artist.images.is_empty());
        assert!(artist.genres.is_empty());
    }

    #[test]
    fn track_keeps_artist_objects_when_a_name_has_a_comma() {
        let json = r#"{"name":"Song","artists":[{"id":"tyler","name":"Tyler, the Creator"},{"id":"guest","name":"Guest"}]}"#;
        let track: Track = serde_json::from_str(json).unwrap();

        assert_eq!(track.artists.len(), 2);
        assert_eq!(track.artists[0].name, "Tyler, the Creator");
        assert_eq!(track.artists[1].id.as_deref(), Some("guest"));
    }

    #[test]
    fn search_playlists_skip_null_entries() {
        let json = r#"{"playlists":{"items":[null,{"id":"p","name":"P","uri":"sonic:playlist:p"}],"total":2,"limit":2,"offset":0,"next":"next page"}}"#;
        let results: SearchResults = serde_json::from_str(json).unwrap();
        let playlists = results.playlists.unwrap();
        assert_eq!(playlists.items.len(), 1);
        assert_eq!(playlists.next_offset(), Some(2));
    }

    #[test]
    fn a_further_search_page_continues_after_repeats_and_ends_when_nothing_is_new() {
        let page = |uris: &[&str], offset: u32, full: bool| SearchResults {
            artists: Some(Page {
                items: uris
                    .iter()
                    .map(|uri| Artist {
                        uri: (*uri).into(),
                        ..Artist::default()
                    })
                    .collect(),
                limit: 2,
                offset,
                next: full.then(|| (offset + 2).to_string()),
                ..Page::default()
            }),
            ..SearchResults::default()
        };
        let shown = |results: &SearchResults| -> Vec<String> {
            let artists = &results.artists.as_ref().unwrap().items;
            artists.iter().map(|artist| artist.uri.clone()).collect()
        };
        let mut results = page(&["a", "b"], 0, true);
        assert_eq!(results.next_offset(SearchFilter::All), None, "All stops");
        assert_eq!(results.next_offset(SearchFilter::Artists), Some(2));
        assert_eq!(results.next_offset(SearchFilter::Songs), None);

        // A repeat shows once, and the next page still starts after it.
        results.append(SearchFilter::Artists, page(&["b", "c"], 2, true));
        assert_eq!(shown(&results), ["a", "b", "c"]);
        assert_eq!(results.next_offset(SearchFilter::Artists), Some(4));

        // Another kind's page changes nothing.
        results.append(SearchFilter::Albums, page(&["d", "e"], 4, true));
        assert_eq!(shown(&results), ["a", "b", "c"]);

        // A page of nothing new ends the list, even a full one.
        let mut repeated = results.clone();
        repeated.append(SearchFilter::Artists, page(&["a", "c"], 4, true));
        assert_eq!(shown(&repeated), ["a", "b", "c"]);
        assert_eq!(repeated.next_offset(SearchFilter::Artists), None);

        // So does a page shorter than asked for.
        results.append(SearchFilter::Artists, page(&["d"], 4, false));
        assert_eq!(shown(&results), ["a", "b", "c", "d"]);
        assert_eq!(results.next_offset(SearchFilter::Artists), None);
    }
}
