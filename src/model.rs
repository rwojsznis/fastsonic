//! UI state, loaded data, and pending actions.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use crate::api::models::*;
use crate::backend::AlbumShelf;

/// One table row: the playable, when it was added, who added it.
pub type TableItem = (PlayableItem, Option<String>, Option<String>);

/// Cached track-table rows for one page.
///
/// Lives on the app, not in egui temp data, so it dies with page eviction,
/// sign-out, and `reset_data`. A generation token stops a recreated page
/// from reusing a stale copy that still has the old revision number.
pub struct TableRowsCache {
    pub generation: u64,
    pub items_revision: u64,
    pub user_names_revision: u64,
    pub items: Arc<[TableItem]>,
}

impl TableRowsCache {
    /// Retained heap for this cache: nested track metadata, not just
    /// the top-level URI and title.
    pub fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self
                .items
                .iter()
                .map(|(item, added, by)| {
                    playable_retained_bytes(item)
                        + added.as_ref().map(String::len).unwrap_or(0)
                        + by.as_ref().map(String::len).unwrap_or(0)
                })
                .sum::<usize>()
    }
}

fn playable_retained_bytes(item: &PlayableItem) -> usize {
    match item {
        PlayableItem::Track(track) => track_retained_bytes(track),
    }
}

fn artist_ref_retained_bytes(artist: &ArtistRef) -> usize {
    artist.name.len()
        + artist.id.as_ref().map(String::len).unwrap_or(0)
        + artist.uri.as_ref().map(String::len).unwrap_or(0)
}

fn image_retained_bytes(images: &[Image]) -> usize {
    images.iter().map(|image| image.url.len()).sum()
}

fn album_retained_bytes(album: &Album) -> usize {
    album.id.len()
        + album.name.len()
        + album.uri.len()
        + album.album_type.as_ref().map(String::len).unwrap_or(0)
        + album.release_date.as_ref().map(String::len).unwrap_or(0)
        + image_retained_bytes(&album.images)
        + album
            .artists
            .iter()
            .map(artist_ref_retained_bytes)
            .sum::<usize>()
}

fn track_retained_bytes(track: &Track) -> usize {
    std::mem::size_of::<Track>()
        + track.name.len()
        + track.uri.len()
        + track.id.as_ref().map(String::len).unwrap_or(0)
        + track
            .artists
            .iter()
            .map(artist_ref_retained_bytes)
            .sum::<usize>()
        + track.album.as_ref().map(album_retained_bytes).unwrap_or(0)
}

/// Every screen the central panel can show.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    Home,
    TopSongs,
    Search,
    LikedSongs,
    Albums,
    Artists,
    Playlist(String),
    Album(String),
    Artist(String),
    /// The liked songs that credit an artist, by the artist's id.
    ArtistLikedSongs(String),
    /// Songs the server picks to go with a song, playlist, album or
    /// artist, by the seed's URI.
    Radio(String),
    Queue,
    Settings,
}

impl Page {
    pub fn encode(&self) -> String {
        match self {
            Page::Home => "home".into(),
            Page::TopSongs => "top-songs".into(),
            Page::Search => "search".into(),
            Page::LikedSongs => "liked".into(),
            Page::Albums => "albums".into(),
            Page::Artists => "artists".into(),
            Page::Playlist(id) => format!("playlist:{id}"),
            Page::Album(id) => format!("album:{id}"),
            Page::Artist(id) => format!("artist:{id}"),
            Page::ArtistLikedSongs(id) => format!("artist-liked:{id}"),
            Page::Radio(seed) => format!("radio:{seed}"),
            Page::Queue => "queue".into(),
            Page::Settings => "settings".into(),
        }
    }

    pub fn decode(text: &str) -> Option<Self> {
        Some(match text {
            "home" => Page::Home,
            "top-songs" => Page::TopSongs,
            "search" => Page::Search,
            "liked" => Page::LikedSongs,
            "albums" => Page::Albums,
            "artists" => Page::Artists,
            "queue" => Page::Queue,
            "settings" => Page::Settings,
            other => {
                let (kind, id) = other.split_once(':')?;
                match kind {
                    "playlist" => Page::Playlist(id.into()),
                    "album" => Page::Album(id.into()),
                    "artist" => Page::Artist(id.into()),
                    "artist-liked" => Page::ArtistLikedSongs(id.into()),
                    "radio" if crate::api::subsonic::convert::is_radio_seed(id) => {
                        Page::Radio(id.into())
                    }
                    _ => return None,
                }
            }
        })
    }

    /// Opens whatever a library URI points at.
    pub fn from_uri(uri: &str) -> Option<Self> {
        let mut parts = uri.split(':');
        let _ = parts.next()?;
        let kind = parts.next()?;
        let id = parts.next()?.to_string();
        Some(match kind {
            "playlist" => Page::Playlist(id),
            "album" => Page::Album(id),
            "artist" => Page::Artist(id),
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum QueueTab {
    #[default]
    Queue,
    Recents,
}

impl QueueTab {
    pub fn encode(self) -> &'static str {
        match self {
            Self::Queue => "queue",
            Self::Recents => "recents",
        }
    }

    pub fn decode(text: &str) -> Option<Self> {
        match text {
            "queue" => Some(Self::Queue),
            "recents" => Some(Self::Recents),
            // Backward compatibility with the old tab name.
            "recently_played" => Some(Self::Recents),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Loadable<T> {
    #[default]
    NotLoaded,
    Loading,
    Loaded(T),
    Failed(String),
}

impl<T> Loadable<T> {
    pub fn get(&self) -> Option<&T> {
        match self {
            Loadable::Loaded(value) => Some(value),
            _ => None,
        }
    }

    pub fn get_mut(&mut self) -> Option<&mut T> {
        match self {
            Loadable::Loaded(value) => Some(value),
            _ => None,
        }
    }

    pub fn is_loading(&self) -> bool {
        matches!(self, Loadable::Loading)
    }

    pub fn needs_load(&self) -> bool {
        matches!(self, Loadable::NotLoaded | Loadable::Failed(_))
    }

    pub fn from_result<E: std::fmt::Display>(result: Result<T, E>) -> Self {
        match result {
            Ok(value) => Loadable::Loaded(value),
            Err(error) => Loadable::Failed(error.to_string()),
        }
    }

    /// Keeps an already loaded value when a refresh fails.
    pub fn refresh<E: std::fmt::Display>(&mut self, result: Result<T, E>) {
        if result.is_ok() || self.get().is_none() {
            *self = Self::from_result(result);
        }
    }
}

/// An offset-paginated list that loads on demand as the user scrolls.
#[derive(Clone, Debug)]
pub struct PagedList<T> {
    pub items: Vec<T>,
    pub total: Option<u32>,
    pub next_offset: Option<u32>,
    pub loading: bool,
    pub error: Option<String>,
    pub loaded_once: bool,
    pub revision: u64,
    /// Reading the list again while its old rows stay on screen: pages
    /// replace the rows at their offsets instead of cutting the list short.
    pub refreshing: bool,
}

impl<T> Default for PagedList<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            total: None,
            next_offset: Some(0),
            loading: false,
            error: None,
            loaded_once: false,
            revision: 0,
            refreshing: false,
        }
    }
}

impl<T> PagedList<T> {
    pub fn reset(&mut self) {
        *self = Self {
            revision: self.revision.wrapping_add(1),
            ..Default::default()
        };
    }

    pub fn can_load_more(&self) -> bool {
        !self.loading && self.next_offset.is_some()
    }

    pub fn is_complete(&self) -> bool {
        self.loaded_once && self.next_offset.is_none()
    }

    /// Asks for the list again from the top, keeping what is shown until
    /// the answer replaces it, so an edit's reload never blanks the list.
    pub fn reload(&mut self) {
        self.next_offset = Some(0);
        self.loaded_once = false;
        self.loading = false;
        self.error = None;
        self.refreshing = true;
    }

    pub fn absorb(&mut self, offset: u32, page: Page_<T>) {
        let next_offset = page.next_offset();
        if self.refreshing {
            let start = (offset as usize).min(self.items.len());
            let end = (start + page.items.len()).min(self.items.len());
            self.items.splice(start..end, page.items);
            self.items.truncate(page.total as usize);
            self.refreshing = next_offset.is_some();
        } else {
            if offset == 0 {
                self.items.clear();
            }
            if (offset as usize) < self.items.len() {
                self.items.truncate(offset as usize);
            }
            self.items.extend(page.items);
        }
        self.total = Some(page.total);
        self.next_offset = next_offset;
        self.loading = false;
        self.error = None;
        self.loaded_once = true;
        self.revision = self.revision.wrapping_add(1);
    }

    /// Takes rows out. The next page to fetch moves up with the rows below
    /// them, so that none is passed over.
    pub fn retain<F>(&mut self, f: F)
    where
        F: FnMut(&T) -> bool,
    {
        let before = self.items.len();
        self.items.retain(f);
        let gone = (before - self.items.len()) as u32;
        if let Some(next) = &mut self.next_offset {
            *next = next.saturating_sub(gone);
        }
        self.revision = self.revision.wrapping_add(1);
    }

    /// Puts rows in before `at`, counting them into the total. Rows beyond
    /// what is loaded shift the next page to fetch, so it is not read twice.
    pub fn insert(&mut self, at: usize, rows: impl IntoIterator<Item = T>) {
        if at > self.items.len() {
            return;
        }
        let before = self.items.len();
        self.items.splice(at..at, rows);
        let added = (self.items.len() - before) as u32;
        self.total = self.total.map(|total| total.saturating_add(added));
        if let Some(next) = &mut self.next_offset
            && self.loaded_once
        {
            *next = next.saturating_add(added);
        }
        self.revision = self.revision.wrapping_add(1);
    }

    /// [`move_together`] over the loaded rows.
    pub fn move_together(&mut self, rows: &[usize], to: usize) -> bool {
        let moved = move_together(&mut self.items, rows, to);
        if moved {
            self.revision = self.revision.wrapping_add(1);
        }
        moved
    }

    pub fn set_cached(&mut self, items: Vec<T>) {
        self.refreshing = false;
        self.total = Some(items.len() as u32);
        self.items = items;
        self.next_offset = None;
        self.loading = false;
        self.loaded_once = true;
        self.error = None;
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn fail(&mut self, error: String) {
        self.loading = false;
        self.error = Some(error);
        self.loaded_once = true;
    }
}

type Page_<T> = crate::api::models::Page<T>;

/// Brings the items at `rows` together before the one at `to`, in the order
/// the list has them, and leaves the others in theirs. Every position counts
/// the list as it is before the move. Whether that changed the order: a
/// block dropped on its own edges stays, and so does everything when a
/// position is past the end.
pub fn move_together<T>(items: &mut Vec<T>, rows: &[usize], to: usize) -> bool {
    let rows: std::collections::BTreeSet<usize> = rows.iter().copied().collect();
    let (Some(&first), Some(&last)) = (rows.first(), rows.last()) else {
        return false;
    };
    if last >= items.len() || to > items.len() {
        return false;
    }
    let at = to - rows.range(..to).count();
    if at == first && last - first + 1 == rows.len() {
        return false;
    }
    let mut moved = Vec::with_capacity(rows.len());
    let mut rest = Vec::with_capacity(items.len());
    for (index, item) in std::mem::take(items).into_iter().enumerate() {
        if rows.contains(&index) {
            moved.push(item);
        } else {
            rest.push(item);
        }
    }
    rest.splice(at..at, moved);
    *items = rest;
    true
}

/// The view of a selection whose rows are places in a playlist that was read
/// again, until its table draws them and knows which rows show them.
pub const MOVED_ROWS: &str = "moved";

/// Selected track-table rows for batch actions.
///
/// Selection belongs to one page and clears when sorting, filtering, or paging
/// changes the row order.
#[derive(Clone, Debug, Default)]
pub struct RowSelection {
    pub rows: std::collections::BTreeSet<usize>,
    /// Row used as the anchor for shift-click ranges.
    pub anchor: Option<usize>,
}

/// Selection behavior for a row click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowPick {
    /// Select only this row.
    Only,
    /// Toggle this row.
    Toggle,
    /// Everything from the anchor to here.
    Range,
}

/// A cursor-paginated list (followed artists).
#[derive(Clone, Debug)]
pub struct CursorList<T> {
    pub items: Vec<T>,
    pub after: Option<String>,
    pub loading: bool,
    pub error: Option<String>,
    pub loaded_once: bool,
    pub complete: bool,
}

impl<T> Default for CursorList<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            after: None,
            loading: false,
            error: None,
            loaded_once: false,
            complete: false,
        }
    }
}

impl<T> CursorList<T> {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn can_load_more(&self) -> bool {
        !self.loading && !self.complete
    }
}

#[derive(Default)]
pub struct Library {
    pub playlists: Loadable<Vec<Playlist>>,
    pub playlists_next: Option<u32>,
    /// Which load of the playlists an answer belongs to. Following,
    /// creating or editing a playlist reloads them from the top, and an
    /// answer to an earlier load must not replace the newer list.
    pub playlists_generation: u64,
    /// Which account the starred songs, albums and artists were asked for.
    /// Kept across sign-out, so a late page cannot land in the next
    /// account's lists.
    pub generation: u64,
    pub liked: PagedList<SavedTrack>,
    pub albums: PagedList<SavedAlbum>,
    pub artists: CursorList<Artist>,
    pub filter: String,
}

#[derive(Default)]
pub struct HomeData {
    pub recently_played: Loadable<Vec<PlayHistory>>,
    pub top_artists: Loadable<Vec<Artist>>,
    /// The 20-track preview shown on Home.
    pub top_tracks: Loadable<Vec<Track>>,
    /// The separately loaded, complete ranking shown by the Top Songs page.
    pub top_songs: Loadable<Vec<Track>>,
    pub top_songs_loading: bool,
    pub top_songs_complete: bool,
    /// Recently added to the library.
    pub newest_albums: Loadable<Vec<Album>>,
    /// Most played, by the server's own counts.
    pub frequent_albums: Loadable<Vec<Album>>,
    /// A different handful each time Home loads.
    pub random_albums: Loadable<Vec<Album>>,
    pub generation: u64,
    pub top_songs_generation: u64,
    pub requested: bool,
    pub loaded_at: Option<Instant>,
}

impl HomeData {
    /// The slot one of Home's album shelves loads into.
    pub fn shelf_mut(&mut self, shelf: AlbumShelf) -> &mut Loadable<Vec<Album>> {
        match shelf {
            AlbumShelf::Newest => &mut self.newest_albums,
            AlbumShelf::Frequent => &mut self.frequent_albums,
            AlbumShelf::Random => &mut self.random_albums,
        }
    }
}

/// Home's album shelves, in the order they are asked for.
pub const ALBUM_SHELVES: [AlbumShelf; 3] =
    [AlbumShelf::Newest, AlbumShelf::Frequent, AlbumShelf::Random];

/// What `fastsonic play-search` looks for: a song, or something to play
/// from the start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaySearchKind {
    Track,
    Album,
    Artist,
    Playlist,
}

impl PlaySearchKind {
    pub const ALL: [Self; 4] = [Self::Track, Self::Album, Self::Artist, Self::Playlist];

    /// The word the control channel carries.
    pub fn word(self) -> &'static str {
        match self {
            Self::Track => "track",
            Self::Album => "album",
            Self::Artist => "artist",
            Self::Playlist => "playlist",
        }
    }

    pub fn from_word(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.word() == word)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchFilter {
    #[default]
    All,
    Songs,
    Artists,
    Albums,
    Playlists,
}

impl SearchFilter {
    pub const ALL: [SearchFilter; 5] = [
        Self::All,
        Self::Songs,
        Self::Artists,
        Self::Albums,
        Self::Playlists,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Songs => "Songs",
            Self::Artists => "Artists",
            Self::Albums => "Albums",
            Self::Playlists => "Playlists",
        }
    }
}

#[cfg(test)]
mod migration_tests {
    use super::{Page, SearchFilter};

    #[test]
    fn a_radio_page_is_named_by_its_whole_seed() {
        for seed in [
            "sonic:track:s1",
            "sonic:album:al1",
            "sonic:artist:ar1",
            "sonic:playlist:p1",
            // Ids are opaque and may hold a colon.
            "sonic:track:a:b",
        ] {
            let page = Page::Radio(seed.into());
            assert_eq!(page.encode(), format!("radio:{seed}"));
            assert_eq!(Page::decode(&page.encode()), Some(page));
        }
        for text in [
            "radio:",
            "radio:s1",
            "radio:sonic:collection:songs",
            "radio:sonic:radio:track:s1",
        ] {
            assert_eq!(Page::decode(text), None, "{text}");
        }
    }

    #[test]
    fn podcast_pages_and_search_filters_are_no_longer_exposed() {
        assert_eq!(Page::decode("podcasts"), None);
        assert_eq!(Page::decode("episodes"), None);
        assert_eq!(Page::decode("show:old-id"), None);
        assert_eq!(
            SearchFilter::ALL.map(SearchFilter::label),
            ["All", "Songs", "Artists", "Albums", "Playlists"]
        );
    }
}

#[derive(Default)]
pub struct SearchState {
    pub query: String,
    pub committed: String,
    pub serial: u64,
    pub results: Loadable<SearchResults>,
    /// The search whose answer `results` holds. Until the committed one
    /// answers, the previous query's results stay on screen and no further
    /// page is asked for.
    pub results_serial: u64,
    /// The filter and offset of a further page of results being loaded.
    pub more: Option<(SearchFilter, u32)>,
    /// Why a further page failed. No more are asked for until the next
    /// search.
    pub more_error: Option<String>,
    pub filter: SearchFilter,
    pub typed_at: Option<Instant>,
    /// Counts runs of typing in the search field. A run ends when the field
    /// is emptied, its selected text is typed over, or a query is submitted.
    pub edit_run: u64,
    /// The run the committed query came from, and whether it is still being
    /// typed. `None` for a recent search.
    pub committed_run: Option<(u64, bool)>,
    /// The Recent searches entry a run recorded. A pause while typing
    /// commits a prefix; the next query of the same run replaces it.
    pub typed_entry: Option<(u64, String)>,
    pub focus_requested: bool,
}

#[derive(Default)]
pub struct PlaylistPage {
    pub generation: u64,
    /// A details read from this generation predates the last save. Rows
    /// of the same generation can still arrive and belong to this page.
    pub details_saved_at: Option<u64>,
    pub playlist: Loadable<Playlist>,
    pub items: PagedList<PlaylistItem>,
    pub filter: String,
    /// Contributor IDs from loaded pages and a sample of the final page.
    pub contributors: std::collections::BTreeSet<String>,
    /// Whether contributors were sampled from the final page.
    pub tail_checked: bool,
    /// Whether the complete disk cache matches the live snapshot.
    pub cache_complete: bool,
    /// The songs saved on disk, shown until the server confirms them or its
    /// own are in.
    pub pending_cache: Option<SavedPlaylist>,
    /// Edits sent and not yet answered. Until the last answer, a read of
    /// the rows could come from before them, so none is asked for or taken.
    pub pending_writes: usize,
    /// When the server was last asked whether the list changed, counted at
    /// first from its rows coming in.
    pub checked_at: Option<Instant>,
    /// The playlist as the server listed it when a check found it changed.
    pub listed: Option<Playlist>,
    /// The changed list, until the page can show it.
    pub fresh: Option<FreshPlaylist>,
}

/// A playlist's songs as the disk holds them, before the server has said
/// whether they are still its songs.
#[derive(Clone, Debug)]
pub struct SavedPlaylist {
    /// The version of the playlist they were saved from.
    pub snapshot: String,
    pub rows: Vec<PlaylistItem>,
    /// What playing one of them plays: the list on screen.
    pub uris: Arc<[String]>,
    /// What their table is drawn under, unlike any other rows of the page.
    pub revision: u64,
}

impl SavedPlaylist {
    pub fn new(snapshot: String, rows: Vec<PlaylistItem>, revision: u64) -> Self {
        let uris = rows
            .iter()
            .filter_map(|row| Some(row.playable()?.uri().to_string()))
            .collect();
        Self {
            snapshot,
            rows,
            uris,
            revision,
        }
    }
}

/// A playlist read again, whole, because it changed on the server.
#[derive(Clone, Debug)]
pub struct FreshPlaylist {
    /// The page's generation the read belongs to.
    pub generation: u64,
    pub playlist: Playlist,
    pub rows: Vec<PlaylistItem>,
    /// Whether its cover may be nothing but another pick from its songs.
    pub cover_repicked: bool,
}

#[derive(Default)]
pub struct AlbumPage {
    pub generation: u64,
    pub album: Loadable<Album>,
    pub tracks: PagedList<Track>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DiscographyFilter {
    #[default]
    All,
    Albums,
    Singles,
    Compilations,
    AppearsOn,
}

impl DiscographyFilter {
    pub const ALL: [DiscographyFilter; 5] = [
        Self::All,
        Self::Albums,
        Self::Singles,
        Self::Compilations,
        Self::AppearsOn,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Albums => "Albums",
            Self::Singles => "Singles & EPs",
            Self::Compilations => "Compilations",
            Self::AppearsOn => "Appears On",
        }
    }

    /// The categories of `convert::discography_group` this chip shows. All
    /// is every album the server lists under the artist.
    pub fn groups(self) -> &'static str {
        match self {
            Self::All => "album,single,compilation,appears_on",
            Self::Albums => "album",
            Self::Singles => "single",
            Self::Compilations => "compilation",
            Self::AppearsOn => "appears_on",
        }
    }
}

#[derive(Default)]
pub struct ArtistPage {
    pub artist: Loadable<Artist>,
    pub top_tracks: Loadable<Vec<Track>>,
    pub albums: HashMap<String, PagedList<Album>>,
    pub related: Loadable<Vec<Artist>>,
    pub filter: DiscographyFilter,
    pub show_all_top: bool,
}

/// A radio page: the songs the server picked for its seed, which are the
/// songs its Play button plays.
#[derive(Default)]
pub struct RadioPage {
    pub songs: Loadable<Vec<Track>>,
    /// The seed's name and art, as the server last gave them.
    pub name: Option<String>,
    pub images: Vec<Image>,
    /// Identifies the request whose answer may fill `songs`.
    pub generation: u64,
    /// A new mix is on its way; the songs shown stay until it arrives.
    pub refreshing: bool,
}

/// A table's sort, chosen by clicking a column heading.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TableSort {
    pub column: SortColumn,
    pub ascending: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum SortColumn {
    Title,
    /// Reached from the Title heading after Title Z–A.
    Artist,
    Album,
    Added,
    Duration,
    AddedBy,
    /// The list's own order, for playing it reversed from the # heading.
    Index,
}

impl SortColumn {
    /// The column whose heading chooses this sort: Title's also leads to
    /// the artist sort.
    pub fn heading(self) -> Self {
        match self {
            Self::Artist => Self::Title,
            column => column,
        }
    }
}

/// Playback and action context for a track row.
#[derive(Clone, Debug, PartialEq)]
pub enum RowContext {
    /// A context (playlist, album) that can be played from an offset.
    Context {
        uri: String,
        /// The playlist id when the user owns it, enabling removal.
        editable_playlist: Option<(String, Option<String>)>,
    },
    /// A loose list of tracks, played as a queue of URIs.
    Uris(Arc<[String]>),
    /// A Next up row. Playing it consumes that row and all rows before it.
    Queue,
    /// A sorted or filtered context view that plays the displayed rows.
    View {
        uris: Arc<[String]>,
        context_uri: String,
        /// The playlist id when the user can edit it, enabling removal.
        /// Screen positions no longer match server positions, so moves
        /// stay disabled; removal is URI-based and safe.
        editable_playlist: Option<(String, Option<String>)>,
    },
}

/// Track data held during a drag.
#[derive(Clone, Debug)]
pub struct DragTrack {
    pub title: String,
    /// Cover art for the drag preview.
    pub image: Option<String>,
    /// Full row data, so a drop can show the songs in an open playlist at
    /// once.
    pub items: Vec<PlayableItem>,
    /// Whether it is a row of the queue, from either section. Its song is
    /// there already, so dropped back on the queue it may move, and must
    /// never be queued again.
    pub from_queue: bool,
    /// The "Playing next" row it was picked up from, for moves within it.
    pub queued: Option<usize>,
    /// The editable playlist the rows were dragged from, and the position
    /// of each in it, in the order of `items`; none when the view does not
    /// know them. Dropped back between that playlist's rows they move, and
    /// must never add copies of themselves.
    pub source_playlist: Option<(String, Vec<u32>)>,
}

impl DragTrack {
    /// One song, and its row when it comes out of an editable playlist.
    pub fn song(item: &PlayableItem, from: Option<(String, u32)>) -> Self {
        Self {
            title: item.name().to_string(),
            image: item.image(64).map(str::to_string),
            items: vec![item.clone()],
            from_queue: false,
            queued: None,
            source_playlist: from.map(|(playlist, row)| (playlist, vec![row])),
        }
    }

    pub fn uris(&self) -> Vec<String> {
        self.items
            .iter()
            .map(|item| item.uri().to_string())
            .collect()
    }
}

/// An album held during a drag, wherever its cover or name was picked up.
#[derive(Clone, Debug)]
pub struct DragAlbum {
    pub id: String,
    pub title: String,
    /// Cover art for the drag preview.
    pub image: Option<String>,
}

impl DragAlbum {
    pub fn of(album: &Album) -> Self {
        Self {
            id: album.id.clone(),
            title: album.name.clone(),
            image: pick_image(&album.images, 64).map(str::to_string),
        }
    }
}

/// Where a dropped album's songs go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AlbumTarget {
    /// Before the row at `position` of a playlist, or at its end.
    Playlist {
        id: String,
        name: String,
        position: Option<u32>,
    },
    LikedSongs,
}

/// Sidebar entry held during a drag.
#[derive(Clone, Debug)]
pub struct DragEntry {
    pub uri: String,
    pub title: String,
    pub image: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub enum CoverChange {
    #[default]
    Unchanged,
    Upload(crate::images::CoverUpload),
    UseDefault,
}

#[derive(Clone, Debug)]
pub struct PlaylistEditor {
    pub generation: u64,
    pub original: Arc<Playlist>,
    pub name: String,
    pub description: String,
    pub public: bool,
    /// Only servers with a native session are asked. A loaded value
    /// distinguishes a custom cover from the server's default artwork.
    pub uploaded: Loadable<bool>,
    pub change: CoverChange,
    pub choosing: bool,
    pub saving: bool,
    pub error: Option<String>,
}

impl PlaylistEditor {
    pub fn new(playlist: &Playlist) -> Self {
        Self {
            generation: 0,
            original: Arc::new(playlist.clone()),
            name: playlist.name.clone(),
            description: playlist
                .description
                .as_deref()
                .map(crate::util::strip_html)
                .unwrap_or_default(),
            public: playlist.public.unwrap_or_default(),
            uploaded: Loadable::NotLoaded,
            change: CoverChange::Unchanged,
            choosing: false,
            saving: false,
            error: None,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Dialog {
    /// A page's header cover, enlarged. Clicking anywhere or Esc closes it.
    CoverArt {
        /// The largest artwork the page names; a cover-art request asks the
        /// server for the size the enlarged cover covers.
        url: String,
        /// The header's own artwork, already loaded, shown until `url` is.
        shown: Option<String>,
        title: String,
    },
    CreatePlaylist {
        name: String,
        public: bool,
        add_uris: Vec<String>,
    },
    EditPlaylist(Box<PlaylistEditor>),
    ConfirmDeletePlaylist {
        id: String,
        name: String,
        owned: bool,
    },
    Shortcuts,
    /// The palette Ctrl+K opens, with what is typed into it. See
    /// `ui::palette`.
    Palette {
        query: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Error,
}

#[derive(Clone, Debug)]
pub struct Toast {
    pub message: String,
    pub kind: ToastKind,
    pub created: Instant,
}

/// Where the playing songs come from, as the queue's header names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayingFrom {
    pub name: String,
    pub page: Page,
}

/// What part of a track's lyrics the view last positioned itself for, so it
/// scrolls only when playback moves on or following is reset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LyricsPosition {
    /// Timed lyrics: the active line index, or `None` before the first line.
    Line(Option<usize>),
    /// Untimed lyrics: the playback position and track length last followed.
    Clock { position_ms: u32, duration_ms: u32 },
}

/// Actions emitted while drawing and applied afterward to avoid borrow conflicts.
#[derive(Clone, Debug)]
pub enum Action {
    Open(Page),
    /// Opens the radio of a song shown in a list, after caching the row's
    /// song so the page has its name and cover from the start.
    OpenSongRadio {
        uri: String,
        track: Box<Track>,
    },
    /// Extracts a page's tint while its library row is hovered.
    PrepareTint(String),
    OpenUri(String),
    Back,
    Forward,
    PlayContext {
        uri: String,
        offset_uri: Option<String>,
        offset_index: Option<u32>,
    },
    /// Search the server for one kind of thing and play the best match, as
    /// `fastsonic play-search` asks. Queued like the other play actions, so
    /// it takes precedence in the order it was asked for.
    PlaySearch {
        kind: PlaySearchKind,
        query: String,
    },
    /// The match a play-search found, played only if nothing has taken
    /// precedence since: a newer play queued in the same frame as the
    /// answer must still win.
    PlaySearchMatch {
        uri: String,
        serial: u64,
    },
    PlayUris {
        uris: Vec<String>,
        index: u32,
    },
    PlayFromRow {
        context: RowContext,
        uri: String,
        index: u32,
    },
    /// A station seeded by this song.
    ShufflePlay(String),
    TogglePlay,
    Next,
    Previous,
    Seek(u32),
    SeekBy(i64),
    SetVolume(u8),
    /// Preview volume locally during a drag; send it to the engine on release.
    PreviewVolume(u8),
    VolumeBy(i8),
    ToggleMute,
    ToggleShuffle,
    CycleRepeat,
    SetShuffle(bool),
    SetRepeat(crate::engine::RepeatMode),
    /// Sets the sleep timer, or cancels it.
    SetSleepTimer(Option<crate::engine::SleepTimer>),
    AddToQueue {
        uri: String,
        label: String,
    },
    ToggleSaved(String),
    /// Queue several songs in order and show one notification.
    QueueMany {
        songs: Vec<(String, String)>,
    },
    /// Put songs first in "Playing next", in the order given.
    PlayNext {
        items: Vec<PlayableItem>,
    },
    /// Move the "Playing next" row shown at `from`, holding `uri`, to the
    /// slot before row `to` (rule 10 of `docs/_reference/queue.md`).
    MoveInQueue {
        from: usize,
        to: usize,
        uri: String,
    },
    /// Put dragged songs into "Playing next" before row `at`.
    InsertInQueue {
        items: Vec<PlayableItem>,
        at: usize,
    },
    /// Take rows out of "Playing next", each named by its index in the
    /// queue and the song it holds there (rule 11).
    RemoveFromQueue {
        rows: Vec<(usize, String)>,
    },
    /// Set saved state for several songs explicitly.
    SetSavedMany {
        uris: Vec<String>,
        saved: bool,
    },
    AddToPlaylist {
        playlist_id: String,
        playlist_name: String,
        uris: Vec<String>,
    },
    /// Done in the heart's checklist, for all its playlists at once: the
    /// song `uri` goes into each of `add` (id and name) and every copy of it
    /// out of each of `remove`.
    UpdatePlaylists {
        uri: String,
        add: Vec<(String, String)>,
        remove: Vec<String>,
    },
    /// Find out which playlists hold the song at this URI, for the heart's
    /// checklist.
    FindInPlaylists(String),
    /// Put these songs on the clipboard, one `sonic:track:` link a line.
    CopySongs(Vec<String>),
    /// Add the songs on a pasted clipboard to a playlist.
    PasteSongs {
        playlist_id: String,
        text: String,
    },
    RemoveFromPlaylist {
        playlist_id: String,
        uris: Vec<String>,
        /// The picked rows' playlist positions, one for each of `uris`, when
        /// the view knows them; empty otherwise. With them, a song the list
        /// holds more than once loses only the picked copies.
        positions: Vec<u32>,
    },
    /// Move the rows at these playlist positions together, in the order the
    /// playlist has them, to before the row at `to`.
    MoveInPlaylist {
        playlist_id: String,
        rows: Vec<u32>,
        to: u32,
    },
    /// Copy dragged songs into an open playlist, before the row at
    /// `position`.
    InsertInPlaylist {
        playlist_id: String,
        position: u32,
        items: Vec<PlayableItem>,
    },
    /// Add every song of a dropped album, in the album's order.
    AddAlbum {
        album: DragAlbum,
        target: AlbumTarget,
    },
    ShowDialog(Dialog),
    CloseDialog,
    CreatePlaylist {
        name: String,
        public: bool,
        add_uris: Vec<String>,
    },
    ChoosePlaylistCover(Option<std::path::PathBuf>),
    ResetPlaylistCover,
    UpdatePlaylist,
    DeletePlaylist(String),
    /// Empty Next up of its queued songs, keeping the context's own.
    ClearQueue,
    /// Save the current and upcoming queue as a playlist.
    SaveQueueAsPlaylist,
    /// Save a radio page's songs as a new playlist, by the seed's URI.
    SaveRadio(String),
    CopyLink(String),
    /// Copy plain text, such as a song's title or its artists.
    CopyText(String),
    /// Open a web page in the browser.
    OpenUrl(String),
    Search(String),
    /// The search field was emptied or its selection typed over, so the
    /// next query starts a new run of typing.
    EndSearchRun,
    ForgetSearch(String),
    SetSearchFilter(SearchFilter),
    FocusSearch,
    LoadMore(Page),
    LoadMoreRecents,
    ReloadRecents,
    SetQueueTab(QueueTab),
    LoadMoreArtistAlbums(String),
    SetDiscographyFilter {
        artist_id: String,
        filter: DiscographyFilter,
    },
    ToggleShowAllTop(String),
    Reload(Page),
    SignIn,
    CancelSignIn,
    SignOut,
    ToggleSidebar,
    ToggleQueuePanel,
    ToggleLyricsPanel,
    /// Show or hide what other people on the server are playing, in the
    /// right panel.
    ToggleListenersPanel,
    SetLyricsFullscreen(bool),
    LyricsLineShown(LyricsPosition),
    FollowLyrics,
    PauseLyricsFollow,
    RetryLyrics,
    /// Ask GitHub for the latest release and report the result to the user.
    CheckForUpdates,
    SettingsChanged,
    /// Show a built-in theme, setting aside any palette file.
    SetTheme(crate::settings::ThemeChoice),
    /// Show a palette from the themes folder, by filename.
    SetCustomTheme(String),
    /// Follow system shows this palette file while the system is dark (or
    /// light), or Fastsonic's own with `None`.
    SetPairTheme {
        dark: bool,
        filename: Option<String>,
    },
    /// List the themes folder again, and take the chosen palette's new
    /// colours if its file changed.
    ReloadThemes,
    OpenThemesFolder,
    /// Start Fastsonic when the person logs in, this way, or not at all.
    SetStartWithComputer(Option<crate::autostart::Start>),
    /// Choose how one Library section is ordered.
    SetLibrarySort {
        shelf: crate::settings::LibraryShelf,
        sort: crate::settings::LibrarySort,
    },
    /// Show only the signed-in account's own playlists in the Library.
    SetLibraryByYou(bool),
    /// Show the Library as cover cards, or as rows.
    SetLibraryGrid(bool),
    /// Rearrange the Library's pins, Liked Songs' key among them.
    ArrangeLibrary {
        pinned: Vec<String>,
        /// A drag outside the pin block chooses this custom playlist order.
        playlist_order: Option<Vec<String>>,
    },
    RestartEngine,
    ShowWindow,
    HideWindow,
    ClearArtCache,
    /// Empty the audio cache on the backend runtime.
    ClearAudioCache,
    /// Clear local play history.
    ClearPlayHistory,
    /// Settings > Storage is on screen: measure its sizes when they are due.
    MeasureStorage,
    /// Open or close the Winamp window.
    ToggleWinampWindow,
    /// The pointer or a key on a view of a Windows Media Player skin.
    WmpInput {
        view: u32,
        input: crate::skin::wmp::runtime::Input,
        modifiers: crate::skin::wmp::runtime::Modifiers,
    },
    /// Select a skin, or the built-in skin for `None`.
    SetSkin(Option<String>),
    SetRandomSkin(bool),
    /// Windows: draw Fastsonic's own title bar instead of the standard one.
    SetCustomTitlebar(bool),
    /// Install and select a skin file.
    InstallSkin(std::path::PathBuf),
    /// Screen pixels per skin pixel in the Winamp window.
    SetSkinScale(u8),
    ToggleWinampOnTop,
    SetWinampTaskbar(bool),
    OpenSkinsFolder,
    /// Cycle bars, scope, and off.
    CycleVisualiser,
    CyclePlayerBarVis,
    /// Set the visualizer mode directly.
    SetVisualiser(crate::settings::VisMode),
    /// Open or close the playlist window under the mini player.
    ToggleWinampPlaylist,
    /// The playlist window's height, in skin pixels.
    SetPlaylistHeight(u32),
    /// Open or close the equalizer window under the mini player.
    ToggleWinampEq,
    /// Switch the equalizer's effect on the sound on or off.
    ToggleEq,
    SetEqBand(usize, f32),
    SetEqPreamp(f32),
    /// One of Winamp's presets, by its place in the list.
    ApplyEqPreset(usize),
    /// A preset saved here, by name: its preamp and bands.
    ApplyUserEqPreset(String),
    /// Save the preamp and bands as a preset of this name, replacing one
    /// already saved under it.
    SaveEqPreset(String),
    /// Forget a saved preset, by name.
    DeleteEqPreset(String),
    /// The balance, -1 all left to 1 all right.
    SetBalance(f32),
    ToggleMono,
    /// Roll the playlist window up to its title bar, or down again.
    ToggleWinampPlaylistShade,
    /// Roll the equalizer window up to its title bar, or down again.
    ToggleWinampEqShade,
    /// Close the window the way its close button does: into the tray when
    /// that is on, out of the app otherwise.
    CloseWindow,
    /// Roll the main window up to its title bar, or down again.
    ToggleWinampShade,
    /// Open or close the MilkDrop window.
    ToggleWinampMilkdrop,
    /// Move the MilkDrop picture in the skinned window on or back a preset.
    MilkdropEffect(i32),
    /// Take the skinned MilkDrop window to full screen, in the plain window.
    MilkdropFullscreen,
    /// MilkDrop alone in the window, from full screen lyrics.
    EnterImmersive,
    /// Full screen lyrics back as they were.
    LeaveImmersive,
    /// Puts MilkDrop behind full screen lyrics, or the cover's art back.
    ToggleLyricsMilkdrop,
    /// The size of the picture in the skinned MilkDrop window, in points.
    SetMilkdropPanel(u32),
    /// How long each MilkDrop preset plays, in seconds.
    SetMilkdropSeconds(u32),
    SetMilkdropScale(u32),
    /// How many frames a second the MilkDrop window draws; 0 is uncapped.
    SetMilkdropFps(u32),
    OpenMilkdropFolder,
    /// Fetch one of projectM's preset packs into the folder, by its place
    /// in the list.
    DownloadMilkdropPack(usize),
    Quit,
}

#[cfg(test)]
mod paged_list_tests {
    use super::*;

    /// Every pick of rows in a short list, dropped at every slot, ends as one
    /// block where it was dropped, in the list's own order, with the other
    /// rows in theirs. It says so only when the order changed.
    #[test]
    fn picked_rows_land_together_at_the_slot() {
        for len in 0..=7_usize {
            for mask in 0_u32..(1 << len) {
                let picked = |row: &usize| mask & (1 << row) != 0;
                // Picked from the bottom up: the order of the clicks is not
                // the order they land in.
                let rows: Vec<usize> = (0..len).rev().filter(picked).collect();
                for to in 0..=len {
                    let original: Vec<usize> = (0..len).collect();
                    let mut list = original.clone();
                    let moved = move_together(&mut list, &rows, to);
                    let expected: Vec<usize> = (0..to)
                        .filter(|row| !picked(row))
                        .chain((0..len).filter(picked))
                        .chain((to..len).filter(|row| !picked(row)))
                        .collect();
                    assert_eq!(list, expected, "{rows:?} dropped before {to}");
                    assert_eq!(moved, list != original, "{rows:?} before {to}");
                }
            }
        }
    }

    #[test]
    fn rows_stay_when_dropped_on_their_own_edges_or_past_the_end() {
        let mut list = vec!["a", "b", "c", "d", "e"];
        for to in 1..=3 {
            assert!(!move_together(&mut list, &[2, 1], to), "before {to}");
        }
        // "Move down" on the last row asks for a slot past the end.
        assert!(!move_together(&mut list, &[4], 6));
        assert!(!move_together(&mut list, &[1, 5], 0), "no such row");
        assert_eq!(list, ["a", "b", "c", "d", "e"]);

        // Moving rows nowhere leaves the list's revision alone, which keeps
        // the selection; moving them does not.
        let mut paged = PagedList {
            items: list,
            ..Default::default()
        };
        assert!(!paged.move_together(&[1, 2], 3));
        assert_eq!(paged.revision, 0);
        assert!(paged.move_together(&[1, 3], 5));
        assert_eq!(paged.items, ["a", "c", "e", "b", "d"]);
        assert_eq!(paged.revision, 1);
    }

    fn page(items: &[&str], offset: u32, total: u32, more: bool) -> Page_<String> {
        Page_ {
            items: items.iter().map(|item| (*item).to_string()).collect(),
            total,
            limit: items.len() as u32,
            offset,
            next: more.then(|| "more".into()),
        }
    }

    /// An edit's reload keeps the rows up until the answer lands, then the
    /// answer replaces them in place, page by page, without cutting the
    /// rows below short.
    #[test]
    fn a_reload_replaces_rows_in_place_instead_of_blanking_them() {
        let mut list = PagedList::default();
        list.absorb(0, page(&["a", "b"], 0, 4, true));
        list.absorb(2, page(&["c", "d"], 2, 4, false));
        list.reload();
        assert_eq!(list.items, ["a", "b", "c", "d"], "nothing vanishes");
        assert!(list.can_load_more() && !list.loaded_once);

        list.absorb(0, page(&["x", "a"], 0, 5, true));
        assert_eq!(list.items, ["x", "a", "c", "d"], "the tail waits its turn");
        assert_eq!(list.next_offset, Some(2));
        list.absorb(2, page(&["b", "c", "d"], 2, 5, false));
        assert_eq!(list.items, ["x", "a", "b", "c", "d"]);
        assert!(!list.refreshing);

        // Done refreshing, the first page starts the list over as before.
        list.absorb(0, page(&["only"], 0, 1, false));
        assert_eq!(list.items, ["only"]);
    }

    /// A reload that finds fewer rows than are shown drops the extra ones.
    #[test]
    fn a_reload_that_finds_fewer_rows_drops_the_rest() {
        let mut list = PagedList::default();
        list.absorb(0, page(&["a", "b", "c"], 0, 3, false));
        list.reload();
        list.absorb(0, page(&["a", "c"], 0, 2, false));
        assert_eq!(list.items, ["a", "c"]);
        assert_eq!(list.total, Some(2));
    }
}
