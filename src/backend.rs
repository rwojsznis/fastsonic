//! Bridge between the UI thread and asynchronous work.
//!
//! egui runs on the main thread and must never block. A dedicated tokio
//! runtime hosts the music server's client, the sign-in, and artwork
//! fetches; the audio engine runs on a thread of its own beside them. The
//! three talk to the interface through channels, and every event wakes it
//! with `request_repaint`, so the app stays event-driven and idle when
//! nothing is happening.
//!
//! What changed when the server did: there is no browser sign-in, no second
//! application identity to route between, and no remote device to poll.
//! Signing in is a form, the credential is one salted-token pair (D10), and
//! playback state comes from [`crate::engine`] rather than from a request —
//! so requests from the retired remote-playback path answer nothing at all.
//! `migration/01-api-mapping.md` is the table this file implements.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::mpsc;

use crate::api::NetActivity;
use crate::api::models::*;
use crate::api::subsonic::{
    ApiError, Credentials, NativeClient, NativeError, NativeSession, Report, Scrobbler,
    ServerHeaders, SubsonicClient, auth::normalize_server, convert,
};
use crate::engine::{Engine, EngineConfig, EngineEvent, LocalState, PlayerCommand, QueueSnapshot};
use crate::images::{ArtLoader, CoverUpload};
use crate::model::CoverChange;
use crate::paths::AppDirs;

pub type ApiResult<T> = Result<T, ApiError>;

/// How many playlist entries a page of the interface holds. The server
/// returns every entry of a playlist in one response, so this is where the
/// list is cut rather than what is asked for.
pub const PLAYLIST_PAGE_SIZE: u32 = 50;

/// How many songs and artists the personalisation shelves ask the native
/// API for.
const PERSONAL_PAGE: u32 = 50;

/// How many records one of Home's album shelves holds.
const HOME_SHELF: u32 = 20;

/// How many of each kind a search asks for. Per type, not in total: the
/// server pages artists, albums and songs separately.
const SEARCH_LIMIT: u32 = 50;

#[derive(Clone, Debug, PartialEq)]
pub enum AuthStatus {
    Starting,
    SignedOut,
    Connecting,
    Connected { username: String },
    Failed(String),
}

/// One of Home's album shelves. All three are `getAlbumList2` with a
/// different `type`, and none of them needs the native API — which is what
/// keeps Home from being empty when the session behind the personalisation
/// shelves has lapsed (D13).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlbumShelf {
    /// Recently added to the library.
    Newest,
    /// Most played, by the server's own counts.
    Frequent,
    /// A different handful each time Home is loaded.
    Random,
}

/// Which of the two readers of the recently-played endpoint an answer
/// belongs to: the shelf on Home, or the Recents tab in the queue panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecentsFor {
    Home,
    Panel,
}

/// What the sign-in form collected.
///
/// `password` is `None` when the stored credential is being tried again —
/// after an unreachable server at startup, say. The password itself never
/// leaves this struct: it is exchanged once and the salted pair is what is
/// kept (D10).
#[derive(Clone)]
pub struct SignInRequest {
    pub server: String,
    pub username: String,
    pub password: Option<String>,
    /// What a gate in front of the server wants, as the form holds it. Used
    /// with a stored credential too, so a corrected token can be retried
    /// without the password.
    pub headers: ServerHeaders,
}

impl std::fmt::Debug for SignInRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SignInRequest")
            .field("server", &self.server)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("headers", &self.headers)
            .finish()
    }
}

#[derive(Clone, Debug)]
pub enum ApiRequest {
    Me,
    RecentlyPlayed {
        /// Request owner. Home and Recents use separate generation counters,
        /// so generation alone cannot route the response.
        who: RecentsFor,
        generation: u64,
        /// The offset to read from, as a number in a string: the native API
        /// pages by offset where the old service paged by timestamp, and the
        /// interface's cursor plumbing is unchanged.
        before: Option<String>,
        limit: u32,
    },
    TopTracks {
        offset: u32,
        full: bool,
        generation: u64,
    },
    TopArtists {
        generation: u64,
    },
    AlbumShelf {
        shelf: AlbumShelf,
        generation: u64,
    },
    /// The whole list in one answer: `getPlaylists` has no paging, so a
    /// slice of it would cost the whole request each time.
    MyPlaylists {
        offset: u32,
        /// `Library::playlists_generation` when asked; a reload or a
        /// sign-out makes an answer to an older one stale.
        generation: u64,
    },
    Playlist {
        id: String,
        generation: u64,
    },
    PlaylistItems {
        id: String,
        offset: u32,
        generation: u64,
    },
    /// A slice of a playlist read only for who added its songs; the rows
    /// on screen stay untouched.
    PlaylistSample {
        id: String,
        offset: u32,
        generation: u64,
    },
    /// Whether the cover at `url`, whose id outlived a change of its
    /// playlist's songs, has another picture now.
    RecheckCover {
        url: String,
    },
    /// Whether a playlist holds the song at `uri`.
    PlaylistHolds {
        id: String,
        uri: String,
    },
    /// Every playlist as the server lists it: when it last changed, how
    /// many songs it has and its cover, with none of its songs read.
    ListedPlaylists {
        generation: u64,
    },
    /// A playlist's details and all of its rows, from one read.
    WholePlaylist {
        id: String,
        generation: u64,
    },
    CreatePlaylist {
        name: String,
        public: bool,
        description: String,
    },
    PlaylistCover {
        id: String,
        generation: u64,
    },
    UpdatePlaylist {
        id: String,
        generation: u64,
        previous_cover: Option<String>,
        name: Option<String>,
        description: Option<String>,
        public: Option<bool>,
        cover: CoverChange,
    },
    AddToPlaylist {
        playlist_id: String,
        playlist_name: String,
        uris: Vec<String>,
        /// Before which row; `None` appends.
        position: Option<u32>,
    },
    RemoveFromPlaylist {
        playlist_id: String,
        uris: Vec<String>,
        /// The picked rows, when only those copies of a song the playlist
        /// holds more than once go; empty removes every copy of `uris`.
        rows: Vec<crate::api::models::PickedRow>,
        snapshot_id: Option<String>,
    },
    ReorderPlaylist {
        playlist_id: String,
        /// The rows to bring together, in the playlist's order.
        rows: Vec<crate::api::models::PickedRow>,
        /// Before which row, counted before the move.
        insert_before: u32,
        snapshot_id: Option<String>,
    },
    DeletePlaylist {
        id: String,
    },
    // These three carry `Library::generation`, so a page asked for by an
    // account that has since signed out stays out of the next one's lists.
    SavedTracks {
        offset: u32,
        generation: u64,
    },
    SavedAlbums {
        offset: u32,
        generation: u64,
    },
    FollowedArtists {
        after: Option<String>,
        generation: u64,
    },
    SetSaved {
        uris: Vec<String>,
        saved: bool,
    },
    Search {
        query: String,
        serial: u64,
    },
    /// The next page of the kind a search page is filtered to, from
    /// `offset`.
    SearchMore {
        query: String,
        filter: crate::model::SearchFilter,
        offset: u32,
        serial: u64,
    },
    /// Search for one kind of thing and report the best match, to play it:
    /// how `fastsonic play-search` plays a song by its name.
    PlaySearch {
        kind: crate::model::PlaySearchKind,
        query: String,
        serial: u64,
    },
    Artist {
        id: String,
    },
    ArtistTopTracks {
        id: String,
    },
    ArtistAlbums {
        id: String,
        groups: String,
        offset: u32,
    },
    RelatedArtists {
        id: String,
    },
    Album {
        id: String,
    },
    AlbumTracks {
        id: String,
        offset: u32,
    },
    /// Every song of a dropped album, to add to `target`.
    AlbumSongs {
        id: String,
        target: crate::model::AlbumTarget,
        generation: u64,
    },
    Track {
        id: String,
    },
    /// Songs to go with a song, album, artist or playlist, by its URI.
    /// `generation` tells a page's latest request from the ones before it.
    Radio {
        seed: String,
        generation: u64,
    },
    /// What everyone on the server is playing, from `getNowPlaying`, for
    /// the Listening activity panel's request `generation`.
    NowPlaying {
        generation: u64,
    },
}

impl ApiRequest {
    fn background(&self) -> bool {
        matches!(
            self,
            Self::RecentlyPlayed { .. }
                | Self::TopTracks { .. }
                | Self::TopArtists { .. }
                | Self::AlbumShelf { .. }
                | Self::MyPlaylists { .. }
                | Self::PlaylistSample { .. }
                | Self::PlaylistHolds { .. }
                | Self::RecheckCover { .. }
                | Self::ListedPlaylists { .. }
                | Self::WholePlaylist { .. }
                | Self::NowPlaying { .. }
        )
    }

    /// Whether this changes which songs a playlist holds, or their order.
    fn edits_playlist(&self) -> bool {
        matches!(
            self,
            Self::AddToPlaylist { .. }
                | Self::RemoveFromPlaylist { .. }
                | Self::ReorderPlaylist { .. }
        )
    }
}

#[derive(Debug)]
pub enum PlaylistUpdateError {
    Details(ApiError),
    Cover(NativeError),
}

#[derive(Debug)]
pub enum ApiResponse {
    Me(ApiResult<User>),
    RecentlyPlayed {
        who: RecentsFor,
        generation: u64,
        limit: u32,
        result: ApiResult<CursorPage<PlayHistory>>,
    },
    TopTracks {
        offset: u32,
        full: bool,
        generation: u64,
        result: ApiResult<Page<Track>>,
    },
    TopArtists {
        generation: u64,
        result: ApiResult<Vec<Artist>>,
    },
    AlbumShelf {
        shelf: AlbumShelf,
        generation: u64,
        result: ApiResult<Vec<Album>>,
    },
    MyPlaylists {
        offset: u32,
        generation: u64,
        result: ApiResult<Page<Playlist>>,
    },
    Playlist {
        id: String,
        generation: u64,
        result: ApiResult<Playlist>,
    },
    PlaylistItems {
        id: String,
        offset: u32,
        generation: u64,
        /// The playlist's details, which the read of its first rows brings.
        details: Option<Playlist>,
        result: ApiResult<Page<PlaylistItem>>,
    },
    PlaylistSample {
        id: String,
        generation: u64,
        result: ApiResult<Page<PlaylistItem>>,
    },
    PlaylistHolds {
        id: String,
        uri: String,
        result: ApiResult<bool>,
    },
    CoverRechecked {
        url: String,
        changed: bool,
    },
    ListedPlaylists {
        generation: u64,
        result: ApiResult<Vec<Playlist>>,
    },
    WholePlaylist {
        id: String,
        generation: u64,
        result: ApiResult<(Playlist, Vec<PlaylistItem>)>,
    },
    PlaylistCreated(ApiResult<Playlist>),
    PlaylistCover {
        generation: u64,
        result: Result<Option<bool>, NativeError>,
    },
    PlaylistUpdated {
        generation: u64,
        result: Result<Option<Playlist>, PlaylistUpdateError>,
    },
    PlaylistItemsChanged {
        id: String,
        message: String,
        result: ApiResult<Option<String>>,
    },
    PlaylistDeleted {
        id: String,
        result: ApiResult<()>,
    },
    SavedTracks {
        offset: u32,
        generation: u64,
        result: ApiResult<Page<SavedTrack>>,
    },
    SavedAlbums {
        offset: u32,
        generation: u64,
        result: ApiResult<Page<SavedAlbum>>,
    },
    FollowedArtists {
        after: Option<String>,
        generation: u64,
        result: ApiResult<CursorPage<Artist>>,
    },
    SavedChanged {
        uris: Vec<String>,
        saved: bool,
        /// How many of `uris`, from the first, changed before one failed.
        done: usize,
        result: ApiResult<()>,
    },
    Search {
        query: String,
        serial: u64,
        result: ApiResult<SearchResults>,
    },
    SearchMore {
        query: String,
        filter: crate::model::SearchFilter,
        offset: u32,
        serial: u64,
        result: ApiResult<SearchResults>,
    },
    /// The URI of the best match for an [`ApiRequest::PlaySearch`], or
    /// `None` when nothing matched.
    PlaySearch {
        query: String,
        serial: u64,
        result: ApiResult<Option<String>>,
    },
    Artist {
        id: String,
        result: ApiResult<Artist>,
    },
    ArtistTopTracks {
        id: String,
        result: ApiResult<Vec<Track>>,
    },
    ArtistAlbums {
        id: String,
        groups: String,
        offset: u32,
        result: ApiResult<Page<Album>>,
    },
    RelatedArtists {
        id: String,
        result: ApiResult<Vec<Artist>>,
    },
    Album {
        id: String,
        result: ApiResult<Album>,
    },
    AlbumTracks {
        id: String,
        offset: u32,
        result: ApiResult<Page<Track>>,
    },
    AlbumSongs {
        target: crate::model::AlbumTarget,
        generation: u64,
        result: ApiResult<Vec<Track>>,
    },
    Track {
        id: String,
        result: ApiResult<Track>,
    },
    Radio {
        seed: String,
        generation: u64,
        result: ApiResult<Radio>,
    },
    NowPlaying {
        generation: u64,
        result: ApiResult<Vec<crate::listeners::Listener>>,
    },
}

pub enum Command {
    /// Sign in to the music server with what the form collected.
    SignIn(Box<SignInRequest>),
    CancelSignIn,
    SignOut,
    /// Reload the engine config (audio settings changed).
    RestartEngine(EngineConfig),
    Player(PlayerCommand),
    Api(ApiRequest),
    ChoosePlaylistCover {
        ctx: egui::Context,
        generation: u64,
        path: Option<std::path::PathBuf>,
    },
    Accent {
        url: String,
    },
    Shutdown,
    /// Internal: the sign-in finished, one way or the other.
    SignedIn(Box<SignInOutcome>),
    /// Internal: what the scrobbler decided to tell the server, computed on
    /// the audio thread and sent because the calls belong on the runtime.
    Scrobble(Vec<Report>),
    /// Ask GitHub whether a newer release exists. Manual checks report every
    /// outcome; the daily check only announces a new release.
    CheckForUpdates {
        manual: bool,
    },
    /// The words of a track, from the server and then from LRCLIB.
    Lyrics(Box<LyricsRequest>),
    /// Read a playlist's cached items from disk.
    LoadPlaylistCache {
        id: String,
    },
    /// Remember a fully loaded playlist on disk under its snapshot.
    StorePlaylistCache {
        id: String,
        snapshot: String,
        items: Vec<PlaylistItem>,
    },
    /// Read or change the login registration, off the UI thread: it reads
    /// and writes a file, the registry or D-Bus, and the Flatpak portal may
    /// ask the person first.
    Autostart(crate::autostart::Request),
    /// Measure what Settings > Storage shows, for `generation` of
    /// [`crate::storage::Usage`].
    MeasureStorage {
        generation: u64,
    },
    /// Empty the audio cache: through the cache that owns it, so its budget
    /// keeps count, or the folder itself when none does.
    ClearAudioCache(Option<Arc<crate::engine::Cache>>),
    /// Create a folder if needed and open it in the file manager, off the UI
    /// thread: on Linux the launcher can wait until the file manager quits.
    OpenFolder(std::path::PathBuf),
}

/// What a sign-in attempt produced, on its way back to the command loop.
pub struct SignInOutcome {
    pub credentials: Credentials,
    /// Absent on a server that is not Navidrome, or one that refused the
    /// native sign-in. The personalisation shelves are empty then, which is
    /// D11's normal case rather than an error.
    pub session: Option<NativeSession>,
    pub user: User,
    pub error: Option<String>,
}

pub struct LyricsRequest {
    /// The track the answer is for, so a stale one is ignored.
    pub uri: String,
    pub query: crate::lyrics::Query,
}

pub enum Event {
    Auth(AuthStatus),
    Playback(LocalPlayback),
    Local(Box<LocalState>),
    /// What plays next, as the engine holds it. With no Connect there is no
    /// web API to ask, so this is the only source (P3.3).
    Queue(Box<QueueSnapshot>),
    Api(Box<ApiResponse>),
    PlaylistCoverChosen {
        generation: u64,
        result: Result<Option<CoverUpload>, String>,
    },
    /// The colours drawn from a cover, the accent first, for the
    /// visualizer: none when it has none to give, so nothing asks again, or
    /// why it could not be read for now.
    Accent {
        url: String,
        palette: Result<Vec<[u8; 3]>, String>,
    },
    Error(String),
    /// GitHub answered an update check, or the request failed.
    UpdateChecked {
        manual: bool,
        result: Result<Option<crate::updates::Release>, String>,
    },
    /// Track lyrics, or `None` when unavailable.
    Lyrics {
        uri: String,
        result: Result<Option<crate::lyrics::Lyrics>, String>,
    },
    /// The login registration after `request`: what the system has now, or
    /// why the change failed.
    Autostart {
        request: crate::autostart::Request,
        result: Result<crate::autostart::State, String>,
    },
    /// What Settings > Storage shows, measured for `generation`.
    StorageMeasured {
        generation: u64,
        sizes: crate::storage::Sizes,
    },
    /// The audio cache was emptied, freeing this many bytes, or why not.
    AudioCacheCleared(Result<u64, String>),
    /// A folder from [`Command::OpenFolder`] could not be made or opened.
    FolderNotOpened {
        folder: std::path::PathBuf,
        error: String,
    },
    /// A playlist's items as last cached, with the snapshot they belong to.
    PlaylistCache {
        account_id: String,
        id: String,
        snapshot: String,
        items: Vec<PlaylistItem>,
    },
    /// Who the app is signed in as, or was last signed in as. The form
    /// shows the first two, so a failed start comes back filled in rather
    /// than empty; `account` is which directory on disk this session's
    /// cached playlists belong to.
    KnownServer {
        server: String,
        username: String,
        navidrome: bool,
        headers: ServerHeaders,
        account: String,
    },
}

/// The state of playback on this computer.
///
/// It follows the credential now: an engine that has a server to stream from
/// is ready, and one that does not is unavailable. There is nothing to
/// authorize separately and nothing to connect to.
#[derive(Clone, Debug, PartialEq)]
pub enum LocalPlayback {
    Unavailable,
    Connecting,
    Ready,
    Failed(String),
}

/// Wakes whichever window currently exists, or the loop that runs the app
/// in the tray while none does.
///
/// Background services (the runtime, MPRIS, the tray) outlive individual
/// windows: the window is destroyed when it closes to the tray and created
/// again on demand. They therefore hold this handle instead of an
/// `egui::Context`.
#[derive(Clone, Default)]
pub struct Waker(Arc<WakerShared>);

#[derive(Default)]
struct WakerShared {
    ctx: std::sync::Mutex<Option<egui::Context>>,
    /// Whether a wake came since the tray loop last looked.
    rung: std::sync::Mutex<bool>,
    bell: std::sync::Condvar,
}

impl Waker {
    pub fn attach(&self, ctx: &egui::Context) {
        *self.0.ctx.lock().unwrap_or_else(|p| p.into_inner()) = Some(ctx.clone());
    }

    pub fn detach(&self) {
        *self.0.ctx.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }

    /// The window's context, while there is a window.
    fn ctx(&self) -> Option<egui::Context> {
        self.0.ctx.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn wake(&self) {
        if let Some(ctx) = self
            .0
            .ctx
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
        {
            ctx.request_repaint();
        }
        *self.0.rung.lock().unwrap_or_else(|p| p.into_inner()) = true;
        self.0.bell.notify_all();
        crate::tray::interrupt_idle();
    }

    /// Takes a wake that came since the last look, if one did.
    pub fn take(&self) -> bool {
        std::mem::take(&mut *self.0.rung.lock().unwrap_or_else(|p| p.into_inner()))
    }

    /// Waits up to `timeout` for a wake, or none at all if one already
    /// came since the last look. Returns whether one came.
    pub fn wait(&self, timeout: Duration) -> bool {
        let rung = self.0.rung.lock().unwrap_or_else(|p| p.into_inner());
        let (mut rung, _) = self
            .0
            .bell
            .wait_timeout_while(rung, timeout, |rung| !*rung)
            .unwrap_or_else(|p| p.into_inner());
        std::mem::take(&mut *rung)
    }
}

/// The interface's handle to the runtime.
pub struct Backend {
    commands: mpsc::UnboundedSender<Command>,
    events: std::sync::mpsc::Receiver<Event>,
    art: ArtLoader,
    activity: Arc<NetActivity>,
    thread: Option<std::thread::JoinHandle<()>>,
    offline: bool,
    /// What the interface asked the engine to do, kept for the queue tests
    /// in `src/app.rs`: the queue is the engine's since P3.3, so what the
    /// app owes those rules is the right command — and in a test there is
    /// no engine on the other end to observe it arriving.
    #[cfg(test)]
    asked: Mutex<Vec<PlayerCommand>>,
    /// Every server request, for the same reason.
    #[cfg(test)]
    asked_api: Mutex<Vec<ApiRequest>>,
}

impl Backend {
    pub fn spawn(dirs: AppDirs, engine_config: EngineConfig, waker: Waker) -> Self {
        let (command_tx, command_rx) = mpsc::unbounded_channel();
        let (event_tx, event_rx) = std::sync::mpsc::channel();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("fastsonic-runtime")
            .enable_all()
            .build()
            .expect("unable to start the async runtime");
        let http = crate::http_client_builder()
            .user_agent(concat!("fastsonic/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(30))
            .build()
            .expect("unable to build the HTTP client");
        // The server's requests carry its extra headers, so they go through
        // a client that follows no redirect to another host with them.
        let server_http = crate::http_client_builder()
            .user_agent(concat!("fastsonic/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(30))
            .redirect(crate::api::subsonic::headers::redirect_policy())
            .build()
            .expect("unable to build the HTTP client");
        let art = ArtLoader::new(
            http.clone(),
            server_http.clone(),
            runtime.handle().clone(),
            dirs.art_cache_dir(),
        );
        let activity = Arc::new(NetActivity::default());

        let worker_activity = Arc::clone(&activity);
        let worker_art = art.clone();
        let worker_commands = command_tx.clone();
        let thread = std::thread::Builder::new()
            .name("fastsonic-backend".to_string())
            .spawn(move || {
                runtime.block_on(async move {
                    let mut worker = Worker::new(
                        dirs,
                        engine_config,
                        http,
                        server_http,
                        worker_art,
                        worker_activity,
                        event_tx,
                        worker_commands,
                        waker,
                    );
                    worker.run(command_rx).await;
                });
                // Give the audio thread a moment to release the device.
                runtime.shutdown_timeout(Duration::from_secs(2));
            })
            .expect("unable to start the backend thread");

        Self {
            commands: command_tx,
            events: event_rx,
            art,
            activity,
            thread: Some(thread),
            offline: false,
            #[cfg(test)]
            asked: Mutex::new(Vec::new()),
            #[cfg(test)]
            asked_api: Mutex::new(Vec::new()),
        }
    }

    /// Live network activity, for the interface's busy indicator.
    pub fn activity(&self) -> &NetActivity {
        &self.activity
    }

    /// Stops server-bound commands from leaving the process; artwork,
    /// folders and storage on the disk and shutdown still work. Used by the
    /// demo mode and by headless tests.
    #[cfg_attr(not(any(test, feature = "demo")), allow(dead_code))]
    pub fn set_offline(&mut self, offline: bool) {
        self.offline = offline;
    }

    pub fn send(&self, command: Command) {
        if self.offline
            && !matches!(
                command,
                Command::Accent { .. }
                    | Command::ChoosePlaylistCover { .. }
                    | Command::MeasureStorage { .. }
                    | Command::ClearAudioCache(_)
                    | Command::OpenFolder(_)
                    | Command::Shutdown
            )
        {
            return;
        }
        let _ = self.commands.send(command);
    }

    pub fn api(&self, request: ApiRequest) {
        #[cfg(test)]
        self.asked_api
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(request.clone());
        self.send(Command::Api(request));
    }

    pub fn player(&self, command: PlayerCommand) {
        #[cfg(test)]
        self.asked
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(command.clone());
        self.send(Command::Player(command));
    }

    /// Every player command sent since the last call, oldest first.
    #[cfg(test)]
    pub fn asked(&self) -> Vec<PlayerCommand> {
        std::mem::take(
            &mut *self
                .asked
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        )
    }

    /// Every server request sent since the last call, oldest first.
    #[cfg(test)]
    pub fn asked_api(&self) -> Vec<ApiRequest> {
        std::mem::take(
            &mut *self
                .asked_api
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        )
    }

    pub fn poll(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }

    pub fn art(&self) -> &ArtLoader {
        &self.art
    }

    pub fn shutdown(&mut self) {
        self.send(Command::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The worker holds a sender to its own queue, so the queue never closes by
/// itself: a backend dropped without [`Backend::shutdown`] would keep its
/// threads and files for as long as the process runs.
impl Drop for Backend {
    fn drop(&mut self) {
        if self.thread.is_some() {
            self.send(Command::Shutdown);
        }
    }
}

struct Worker {
    dirs: AppDirs,
    engine_config: EngineConfig,
    /// For LRCLIB and GitHub. Nothing the server's headers go with.
    http: reqwest::Client,
    server_http: reqwest::Client,
    client: Arc<SubsonicClient>,
    native: Arc<NativeClient>,
    background_api: Arc<tokio::sync::Semaphore>,
    art: ArtLoader,
    events: std::sync::mpsc::Sender<Event>,
    commands: mpsc::UnboundedSender<Command>,
    waker: Waker,
    engine: Option<Arc<Engine>>,
    /// Shared with the audio thread, which is where a state change is first
    /// seen. It only decides; the calls it asks for are made here.
    scrobbler: Arc<Mutex<Scrobbler>>,
    signing_in: bool,
    account: Option<String>,
    /// The last edit of a playlist's songs, for the next one to wait for.
    playlist_edit: Option<tokio::task::JoinHandle<()>>,
}

impl Worker {
    #[allow(clippy::too_many_arguments)]
    fn new(
        dirs: AppDirs,
        engine_config: EngineConfig,
        http: reqwest::Client,
        server_http: reqwest::Client,
        art: ArtLoader,
        activity: Arc<NetActivity>,
        events: std::sync::mpsc::Sender<Event>,
        commands: mpsc::UnboundedSender<Command>,
        waker: Waker,
    ) -> Self {
        Self {
            dirs,
            engine_config,
            client: Arc::new(SubsonicClient::new(
                server_http.clone(),
                Arc::clone(&activity),
                SEARCH_LIMIT,
            )),
            native: Arc::new(NativeClient::new(server_http.clone(), activity)),
            background_api: Arc::new(tokio::sync::Semaphore::new(4)),
            http,
            server_http,
            art,
            events,
            commands,
            waker,
            engine: None,
            scrobbler: Arc::new(Mutex::new(Scrobbler::new())),
            signing_in: false,
            account: None,
            playlist_edit: None,
        }
    }

    fn emit(&self, event: Event) {
        let _ = self.events.send(event);
        self.waker.wake();
    }

    async fn run(&mut self, mut commands: mpsc::UnboundedReceiver<Command>) {
        self.restore_session();
        while let Some(command) = commands.recv().await {
            match command {
                Command::Shutdown => break,
                Command::SignIn(request) => self.sign_in(*request),
                Command::CancelSignIn => self.signing_in = false,
                Command::SignOut => self.sign_out(),
                Command::RestartEngine(config) => {
                    self.engine_config = config;
                    self.restart_engine();
                }
                Command::Player(command) => match &self.engine {
                    Some(engine) => {
                        if let Err(error) = engine.command(command) {
                            self.emit(Event::Error(format!("Playback error: {error}")));
                        }
                    }
                    None => self.emit(Event::Error(
                        "Sign in to your music server before playing anything".into(),
                    )),
                },
                Command::Api(request) => self.dispatch(request),
                Command::ChoosePlaylistCover {
                    ctx,
                    generation,
                    path,
                } => {
                    let events = self.events.clone();
                    let waker = self.waker.clone();
                    tokio::task::spawn_blocking(move || {
                        let path = path.or_else(|| {
                            rfd::FileDialog::new()
                                .set_title("Choose playlist cover")
                                .add_filter("Images", &["jpg", "jpeg", "png", "webp", "gif"])
                                .pick_file()
                        });
                        let result = path.map(|path| CoverUpload::read(&ctx, &path)).transpose();
                        let _ = events.send(Event::PlaylistCoverChosen { generation, result });
                        waker.wake();
                    });
                }
                Command::Accent { url } => self.accent(url),
                Command::SignedIn(outcome) => self.on_signed_in(*outcome),
                Command::Scrobble(reports) => self.scrobble(reports),
                Command::CheckForUpdates { manual } => self.check_for_updates(manual),
                Command::Lyrics(request) => self.fetch_lyrics(*request),
                Command::LoadPlaylistCache { id } => self.load_playlist_cache(id),
                Command::StorePlaylistCache {
                    id,
                    snapshot,
                    items,
                } => self.store_playlist_cache(id, snapshot, items),
                Command::Autostart(request) => {
                    let events = self.events.clone();
                    let waker = self.waker.clone();
                    tokio::task::spawn_blocking(move || {
                        let result = request.run();
                        let _ = events.send(Event::Autostart { request, result });
                        waker.wake();
                    });
                }
                Command::MeasureStorage { generation } => self.measure_storage(generation),
                Command::ClearAudioCache(cache) => self.clear_audio_cache(cache),
                Command::OpenFolder(folder) => self.open_folder(folder),
            }
        }
        if let Some(engine) = self.engine.take() {
            engine.shutdown();
        }
    }

    // ---- storage ----------------------------------------------------------

    /// Walks the storage folders on a blocking thread, which may wait for
    /// the disk as long as it likes: the commands go on meanwhile.
    fn measure_storage(&self, generation: u64) {
        let dirs = self.dirs.clone();
        let events = self.events.clone();
        let waker = self.waker.clone();
        tokio::task::spawn_blocking(move || {
            let sizes = crate::storage::measure_all(&dirs);
            let _ = events.send(Event::StorageMeasured { generation, sizes });
            waker.wake();
        });
    }

    /// Empties the audio cache on a blocking thread, so a slow disk holds up
    /// neither the interface nor the player's commands.
    fn clear_audio_cache(&self, cache: Option<Arc<crate::engine::Cache>>) {
        let folder = self.dirs.audio_cache_dir();
        let events = self.events.clone();
        let waker = self.waker.clone();
        tokio::task::spawn_blocking(move || {
            let result = match cache {
                Some(cache) => Ok(cache.clear()),
                None => crate::storage::clear_folder(&folder)
                    .map_err(|error| format!("{}: {error}", folder.display())),
            };
            let _ = events.send(Event::AudioCacheCleared(result));
            waker.wake();
        });
    }

    /// Makes a folder if needed and opens it, on a thread of its own rather
    /// than a blocking one of the runtime's, which quitting would wait for:
    /// where the launcher runs the file manager itself, it is there until the
    /// file manager quits.
    fn open_folder(&self, folder: std::path::PathBuf) {
        let events = self.events.clone();
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            if let Err(error) =
                std::fs::create_dir_all(&folder).and_then(|()| crate::opener::open(&folder))
            {
                let error = error.to_string();
                let _ = events.send(Event::FolderNotOpened { folder, error });
                waker.wake();
            }
        });
    }

    // ---- sign-in ----------------------------------------------------------

    /// Comes back to the server the app was last signed in to. The stored
    /// pair authenticates indefinitely, so this is a `ping` rather than a
    /// sign-in — but the native session may have run out while the app was
    /// closed, and then the personalisation shelves are empty until the
    /// password is typed again (D13).
    fn restore_session(&mut self) {
        let Some(stored) = StoredSession::load(&self.dirs.credentials_file()) else {
            self.emit(Event::Auth(AuthStatus::SignedOut));
            return;
        };
        self.account = Some(account_key(&stored.credentials));
        self.emit(Event::KnownServer {
            server: stored.credentials.server.clone(),
            username: stored.credentials.username.clone(),
            navidrome: stored.session.is_some(),
            headers: stored.credentials.headers.clone(),
            account: account_key(&stored.credentials),
        });
        self.emit(Event::Auth(AuthStatus::Connecting));
        self.adopt(&stored);
        let client = Arc::clone(&self.client);
        let commands = self.commands.clone();
        let events = self.events.clone();
        let waker = self.waker.clone();
        self.signing_in = true;
        tokio::spawn(async move {
            match client.me().await {
                Ok(user) => {
                    let _ = commands.send(Command::SignedIn(Box::new(stored.restored(user))));
                }
                Err(error) => {
                    let _ = events.send(Event::Auth(AuthStatus::Failed(error.to_string())));
                    waker.wake();
                    let _ = commands.send(Command::CancelSignIn);
                }
            }
        });
    }

    /// Points everything that needs a credential at the same one.
    fn adopt(&self, stored: &StoredSession) {
        self.client
            .set_credentials(Some(stored.credentials.clone()));
        self.art.set_credentials(Some(stored.credentials.clone()));
        self.native.set_session(stored.session.clone());
        self.native.set_headers(stored.credentials.headers.clone());
    }

    /// Exchanges the password for the pair that is kept, or tries the stored
    /// pair again when there is no password to exchange.
    ///
    /// A server that has no `/auth/login` is not a failure: Gonic and the
    /// other Subsonic servers do not have Navidrome's native API, and the
    /// salted pair can be derived here instead. What is lost is the
    /// personalisation the native API answers (D7, D11).
    fn sign_in(&mut self, request: SignInRequest) {
        if self.signing_in {
            return;
        }
        if request.server.trim().is_empty() || request.username.trim().is_empty() {
            self.emit(Event::Auth(AuthStatus::Failed(
                "A server address and a username are needed".into(),
            )));
            return;
        }
        self.signing_in = true;
        self.emit(Event::Auth(AuthStatus::Connecting));
        // Only for the account it was stored for: the form's headers go with
        // it, and they are for the server typed in beside them.
        let stored = (request.password.is_none())
            .then(|| StoredSession::load(&self.dirs.credentials_file()))
            .flatten()
            .filter(|stored| stored.is_for(&request.server, &request.username));
        let activity = self.client.activity();
        let client = Arc::new(SubsonicClient::new(
            self.server_http.clone(),
            activity,
            PLAYLIST_PAGE_SIZE,
        ));
        let native = Arc::clone(&self.native);
        let commands = self.commands.clone();
        let events = self.events.clone();
        let waker = self.waker.clone();
        tokio::spawn(async move {
            let (credentials, session, mut error) = match &request.password {
                Some(password) => match native
                    .sign_in(
                        &request.server,
                        &request.username,
                        password,
                        &request.headers,
                    )
                    .await
                {
                    Ok(signed) => (signed.credentials, Some(signed.session), None),
                    // Not Navidrome, so there is no native API — but the
                    // Subsonic half of the app works on any server that
                    // speaks the protocol, so carry on with a pair derived
                    // here and say what will be missing.
                    Err(NativeError::NotNavidrome) => (
                        Credentials::from_password(&request.server, &request.username, password)
                            .with_headers(request.headers.clone()),
                        None,
                        Some(
                            "This server has no listening history to read, so Home's \
                             personal shelves stay empty."
                                .to_string(),
                        ),
                    ),
                    Err(error) => {
                        let _ = events.send(Event::Auth(AuthStatus::Failed(error.to_string())));
                        waker.wake();
                        let _ = commands.send(Command::CancelSignIn);
                        return;
                    }
                },
                None => match stored {
                    Some(stored) => (
                        stored.credentials.with_headers(request.headers.clone()),
                        stored.session,
                        None,
                    ),
                    None => {
                        let _ = events.send(Event::Auth(AuthStatus::Failed(
                            "Enter the password for this server".into(),
                        )));
                        waker.wake();
                        let _ = commands.send(Command::CancelSignIn);
                        return;
                    }
                },
            };
            client.set_credentials(Some(credentials.clone()));
            match client.me().await {
                Ok(user) => {
                    let _ = commands.send(Command::SignedIn(Box::new(SignInOutcome {
                        credentials,
                        session,
                        user,
                        error: error.take(),
                    })));
                }
                Err(failure) => {
                    let _ = events.send(Event::Auth(AuthStatus::Failed(failure.to_string())));
                    waker.wake();
                    let _ = commands.send(Command::CancelSignIn);
                }
            }
        });
    }

    fn on_signed_in(&mut self, outcome: SignInOutcome) {
        // A sign-in that was cancelled while it was in flight must not
        // arrive anyway: `Command::CancelSignIn` is what clears this.
        if !self.signing_in {
            return;
        }
        self.signing_in = false;
        let stored = StoredSession {
            credentials: outcome.credentials,
            session: outcome.session,
        };
        // A running engine reads its stream with the headers it started
        // with, so new ones mean a new engine.
        let headers_changed = self
            .client
            .credentials()
            .is_some_and(|before| before.headers != stored.credentials.headers);
        if let Err(error) = stored.save(&self.dirs.credentials_file()) {
            log::warn!("unable to remember the sign-in: {error}");
        }
        self.adopt(&stored);
        self.account = Some(account_key(&stored.credentials));
        let username = outcome
            .user
            .display_name
            .clone()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| stored.credentials.username.clone());
        self.emit(Event::KnownServer {
            server: stored.credentials.server.clone(),
            username: stored.credentials.username.clone(),
            navidrome: stored.session.is_some(),
            headers: stored.credentials.headers.clone(),
            account: account_key(&stored.credentials),
        });
        self.emit(Event::Auth(AuthStatus::Connected { username }));
        self.emit(Event::Api(Box::new(ApiResponse::Me(Ok(outcome.user)))));
        if let Some(message) = outcome.error {
            self.emit(Event::Error(message));
        }
        if headers_changed && self.engine.is_some() {
            self.restart_engine();
        } else {
            self.start_engine();
        }
    }

    fn sign_out(&mut self) {
        if let Some(engine) = self.take_engine() {
            engine.shutdown();
        }
        self.signing_in = false;
        self.account = None;
        self.client.set_credentials(None);
        self.native.set_session(None);
        self.native.set_headers(ServerHeaders::default());
        self.art.set_credentials(None);
        StoredSession::remove(&self.dirs.credentials_file());
        self.emit(Event::Playback(LocalPlayback::Unavailable));
        self.emit(Event::Auth(AuthStatus::SignedOut));
    }

    // ---- the audio engine -------------------------------------------------

    /// The engine's side of the channel. It runs on the audio thread, so
    /// nothing here may block: the scrobbler decides in memory and the calls
    /// it asks for go back to the runtime as a command.
    fn engine_notify(&self) -> crate::engine::Notify {
        let events = self.events.clone();
        let commands = self.commands.clone();
        let waker = self.waker.clone();
        let scrobbler = Arc::clone(&self.scrobbler);
        Arc::new(move |event| match event {
            EngineEvent::State(state) => {
                let reports = observe(&scrobbler, &state);
                if !reports.is_empty() {
                    let _ = commands.send(Command::Scrobble(reports));
                }
                let _ = events.send(Event::Local(Box::new(state)));
                waker.wake();
            }
            EngineEvent::Queue(queue) => {
                let _ = events.send(Event::Queue(Box::new(queue)));
                waker.wake();
            }
        })
    }

    /// Takes the engine down, keeping the level it plays at for the next
    /// one: `engine_config` alone knows only the level from launch or the
    /// last restart, so signing out and in again at 5% came back at 80%.
    fn take_engine(&mut self) -> Option<Arc<Engine>> {
        let engine = self.engine.take()?;
        self.engine_config.initial_volume = engine.state().volume;
        Some(engine)
    }

    /// Brings the engine up against the credential the client is holding.
    fn start_engine(&mut self) {
        if self.engine.is_some() {
            return;
        }
        if self.client.credentials().is_none() {
            self.emit(Event::Playback(LocalPlayback::Unavailable));
            return;
        }
        self.emit(Event::Playback(LocalPlayback::Connecting));
        match Engine::start(
            &self.engine_config,
            Arc::clone(&self.client),
            tokio::runtime::Handle::current(),
            self.engine_notify(),
        ) {
            Ok(engine) => {
                self.engine = Some(Arc::new(engine));
                self.emit(Event::Playback(LocalPlayback::Ready));
            }
            Err(error) => {
                log::error!("unable to start local playback: {error:#}");
                self.emit(Event::Playback(LocalPlayback::Failed(format!("{error:#}"))));
            }
        }
    }

    /// Replaces the engine after an audio setting changed. Whatever was
    /// playing is picked up again at the same spot on the new one, and the
    /// queue comes across with it.
    ///
    /// The queue lives in the engine (P3.3), so the old one would take it
    /// away: rule 9 of `docs/_reference/queue.md` is what says it may not.
    /// `carry_over` writes it down as a load — the album by name, the songs
    /// queued by hand, and the place the album keeps under them.
    fn restart_engine(&mut self) {
        let before = self.engine.as_ref().map(|engine| engine.state());
        let carried = self
            .engine
            .as_ref()
            .zip(before.as_ref())
            .and_then(|(engine, state)| crate::engine::state::carry_over(state, &engine.queue()));
        if let Some(engine) = self.take_engine() {
            engine.shutdown();
        }
        self.start_engine();
        let Some(engine) = self.engine.as_ref() else {
            return;
        };
        // Shuffle and repeat travel with the load: a load without its repeat
        // mode is a song chosen by hand, which ends Repeat One. The sleep
        // timer follows, once there is a song whose end it can wait for.
        let load = carried.map(PlayerCommand::Load);
        let timer = before.and_then(|state| state.sleep);
        let timer = timer.map(|timer| PlayerCommand::Sleep(Some(timer)));
        for command in load.into_iter().chain(timer) {
            if let Err(error) = engine.command(command) {
                log::warn!("unable to pick playback up again: {error}");
            }
        }
    }

    /// Sends what the scrobbler asked for. Nothing here may interrupt
    /// playback, so a failure is a log line and not an error on screen.
    fn scrobble(&self, reports: Vec<Report>) {
        let client = Arc::clone(&self.client);
        tokio::spawn(async move {
            for report in reports {
                let outcome = match &report {
                    Report::NowPlaying { id } => client.scrobble(id, None, false).await,
                    Report::Played { id, started_at_ms } => {
                        client.scrobble(id, Some(*started_at_ms), true).await
                    }
                };
                if let Err(error) = outcome {
                    log::debug!("the server did not take a play report: {error}");
                }
            }
        });
    }

    // ---- odds and ends ----------------------------------------------------

    fn check_for_updates(&self, manual: bool) {
        let http = self.http.clone();
        let events = self.events.clone();
        let waker = self.waker.clone();
        tokio::spawn(async move {
            let result = crate::updates::newer_release(&http)
                .await
                .map_err(|error| format!("{error:#}"));
            let _ = events.send(Event::UpdateChecked { manual, result });
            waker.wake();
        });
    }

    /// The server's own words first — Navidrome reads the `.lrc` sidecar and
    /// answers with per-line timings — then LRCLIB, which is unchanged.
    fn fetch_lyrics(&self, request: LyricsRequest) {
        let http = self.http.clone();
        let events = self.events.clone();
        let waker = self.waker.clone();
        let cache_dir = self.dirs.lyrics_cache_dir();
        let client = Arc::clone(&self.client);
        tokio::spawn(async move {
            let result = match server_lyrics(&client, &request.uri, &cache_dir).await {
                Some(found) => Ok(Some(found)),
                None => crate::lyrics::fetch(&http, &cache_dir, &request.query)
                    .await
                    .map_err(|error| format!("{error:#}")),
            };
            let _ = events.send(Event::Lyrics {
                uri: request.uri,
                result,
            });
            waker.wake();
        });
    }

    /// Loads cached playlist items. The UI compares the cached snapshot with
    /// the live playlist before using them.
    fn load_playlist_cache(&self, id: String) {
        let Some(account) = self.account.clone() else {
            return;
        };
        let events = self.events.clone();
        let waker = self.waker.clone();
        let path = self.dirs.playlist_cache_file(&account, &id);
        tokio::spawn(async move {
            let Ok(cached) = read_cached_playlist(path).await else {
                return;
            };
            let _ = events.send(Event::PlaylistCache {
                account_id: account,
                id,
                snapshot: cached.snapshot,
                items: cached.items,
            });
            waker.wake();
        });
    }

    fn store_playlist_cache(&self, id: String, snapshot: String, items: Vec<PlaylistItem>) {
        let Some(account) = self.account.clone() else {
            return;
        };
        let path = self.dirs.playlist_cache_file(&account, &id);
        tokio::spawn(async move {
            let cached = CachedPlaylist { snapshot, items };
            if let Err(error) = write_cached_playlist(path.clone(), cached).await {
                log::warn!("unable to store playlist cache {}: {error}", path.display());
            }
        });
    }

    // ---- api ----------------------------------------------------------------

    fn dispatch(&mut self, request: ApiRequest) {
        let replaced = match &request {
            ApiRequest::UpdatePlaylist {
                previous_cover,
                cover,
                ..
            } if !matches!(cover, CoverChange::Unchanged) => Some(previous_cover.clone()),
            _ => None,
        };
        let client = Arc::clone(&self.client);
        let native = Arc::clone(&self.native);
        let art = self.art.clone();
        let background_api = Arc::clone(&self.background_api);
        let background = request.background();
        let events = self.events.clone();
        let waker = self.waker.clone();
        // Most edits of a playlist read its songs and write them back. One
        // that read them before the edit asked for just before it had landed
        // would undo it, so they go one at a time, in the order asked.
        let edits_playlist = request.edits_playlist();
        let before = self.playlist_edit.take_if(|_| edits_playlist);
        let task = tokio::spawn(async move {
            if let Some(before) = before {
                let _ = before.await;
            }
            let _background_permit = if background {
                background_api.acquire_owned().await.ok()
            } else {
                None
            };
            let Some(response) = handle(&client, &native, &art, &waker, request).await else {
                return;
            };
            if let Some(previous) = replaced
                && let ApiResponse::PlaylistUpdated {
                    result: Ok(fresh), ..
                } = &response
                && let Some(url) = outdated_cover(fresh.as_ref(), previous)
            {
                let ctx = waker.ctx();
                let _ = tokio::task::spawn_blocking(move || {
                    art.invalidate_cover(ctx.as_ref(), &url);
                })
                .await;
            }
            if let ApiResponse::Me(Err(error)) = &response
                && error.is_auth()
            {
                let _ = events.send(Event::Auth(AuthStatus::Failed(error.sign_in_lost())));
            }
            let _ = events.send(Event::Api(Box::new(response)));
            waker.wake();
        });
        if edits_playlist {
            self.playlist_edit = Some(task);
        }
    }

    fn accent(&self, url: String) {
        let art = self.art.clone();
        let events = self.events.clone();
        let waker = self.waker.clone();
        tokio::spawn(async move {
            // A read that could not finish is a failure to retry, not a
            // cover without a colour; bytes that do not decode are dropped
            // first, so the retry downloads the cover again.
            let palette = art.palette(&url).await;
            let _ = events.send(Event::Accent { url, palette });
            waker.wake();
        });
    }
}

/// Runs the scrobbler over one state snapshot. Separate from the closure so
/// that the rule — and the fact that a track with no id reports nothing —
/// can be tested without an engine.
fn observe(scrobbler: &Mutex<Scrobbler>, state: &LocalState) -> Vec<Report> {
    let song = state
        .track
        .as_ref()
        .and_then(|track| convert::id_of(&track.uri, convert::Kind::Track));
    let position = Duration::from_millis(u64::from(state.position_now()));
    let duration = state.track.as_ref().map_or(Duration::ZERO, |track| {
        Duration::from_millis(u64::from(track.duration_ms))
    });
    let playing = state.playback == crate::engine::Playback::Playing;
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    scrobbler
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .observe(song, position, duration, playing, now_ms)
}

/// The cover whose copies kept here an upload or a reset made outdated: the
/// one the playlist has now, whose id the server may have used before, for
/// the cover just replaced or for an older one. Navidrome from 0.64 on names
/// every new upload alike until it has taken it in. With no answer about the
/// playlist, it is the previous one.
fn outdated_cover(fresh: Option<&Playlist>, previous: Option<String>) -> Option<String> {
    match fresh {
        Some(playlist) => pick_image(&playlist.images, 64).map(str::to_string),
        None => previous,
    }
}

/// One request, one answer.
async fn handle(
    client: &SubsonicClient,
    native: &NativeClient,
    art: &ArtLoader,
    waker: &Waker,
    request: ApiRequest,
) -> Option<ApiResponse> {
    let response = match request {
        ApiRequest::Me => ApiResponse::Me(client.me().await),

        ApiRequest::RecentlyPlayed {
            who,
            generation,
            before,
            limit,
        } => {
            let offset = before
                .as_deref()
                .and_then(|at| at.parse().ok())
                .unwrap_or(0);
            let result = native
                .recently_played(offset, limit)
                .await
                .map(|tracks| history_page(tracks, offset, limit))
                .or_else(empty_cursor_page);
            ApiResponse::RecentlyPlayed {
                who,
                generation,
                limit,
                result,
            }
        }
        ApiRequest::TopTracks {
            offset,
            full,
            generation,
        } => {
            let limit = if full { PERSONAL_PAGE } else { 20 };
            let result = native
                .top_tracks(offset, limit)
                .await
                .map(|tracks| convert::page(tracks, offset, limit))
                .or_else(|error| empty_page(error).map(|()| Page::default()));
            ApiResponse::TopTracks {
                offset,
                full,
                generation,
                result,
            }
        }
        ApiRequest::TopArtists { generation } => ApiResponse::TopArtists {
            generation,
            result: native
                .top_artists(0, 20)
                .await
                .or_else(|error| empty_page(error).map(|()| Vec::new())),
        },

        ApiRequest::AlbumShelf { shelf, generation } => ApiResponse::AlbumShelf {
            result: match shelf {
                AlbumShelf::Newest => client.newest_albums(HOME_SHELF).await,
                AlbumShelf::Frequent => client.frequent_albums(HOME_SHELF).await,
                AlbumShelf::Random => client.random_albums(HOME_SHELF).await,
            },
            shelf,
            generation,
        },
        ApiRequest::MyPlaylists { offset, generation } => ApiResponse::MyPlaylists {
            offset,
            generation,
            result: client.my_playlists(offset, 0).await,
        },
        ApiRequest::Playlist { id, generation } => ApiResponse::Playlist {
            result: client.playlist(&id).await,
            id,
            generation,
        },
        ApiRequest::PlaylistItems {
            id,
            offset,
            generation,
        } => {
            let read = client.whole_playlist(&id).await;
            let (details, result) = match read {
                Ok((playlist, rows)) => (
                    (offset == 0).then_some(playlist),
                    Ok(convert::slice(&rows, offset, PLAYLIST_PAGE_SIZE)),
                ),
                Err(error) => (None, Err(error)),
            };
            ApiResponse::PlaylistItems {
                id,
                offset,
                generation,
                details,
                result,
            }
        }
        ApiRequest::PlaylistSample {
            id,
            offset,
            generation,
        } => ApiResponse::PlaylistSample {
            result: client.playlist_items(&id, offset, PLAYLIST_PAGE_SIZE).await,
            id,
            generation,
        },
        ApiRequest::RecheckCover { url } => ApiResponse::CoverRechecked {
            changed: art.recheck_cover(waker.ctx(), &url).await,
            url,
        },
        ApiRequest::PlaylistHolds { id, uri } => ApiResponse::PlaylistHolds {
            result: client.playlist_holds(&id, &uri).await,
            id,
            uri,
        },
        ApiRequest::ListedPlaylists { generation } => ApiResponse::ListedPlaylists {
            generation,
            result: client.my_playlists(0, 0).await.map(|page| page.items),
        },
        ApiRequest::WholePlaylist { id, generation } => ApiResponse::WholePlaylist {
            result: client.whole_playlist(&id).await,
            id,
            generation,
        },
        ApiRequest::CreatePlaylist {
            name,
            public,
            description,
        } => {
            ApiResponse::PlaylistCreated(client.create_playlist(&name, public, &description).await)
        }
        ApiRequest::DeletePlaylist { id } => ApiResponse::PlaylistDeleted {
            result: client.delete_playlist(&id).await,
            id,
        },
        ApiRequest::PlaylistCover { id, generation } => ApiResponse::PlaylistCover {
            generation,
            result: native.playlist_cover(&id).await,
        },
        ApiRequest::UpdatePlaylist {
            id,
            generation,
            name,
            description,
            public,
            cover,
            ..
        } => ApiResponse::PlaylistUpdated {
            generation,
            result: async {
                if name.is_some() || description.is_some() || public.is_some() {
                    client
                        .update_playlist(&id, name.as_deref(), description.as_deref(), public)
                        .await
                        .map_err(PlaylistUpdateError::Details)?;
                }
                if !matches!(cover, CoverChange::Unchanged) {
                    let image = match &cover {
                        CoverChange::Upload(upload) => Some(upload.bytes.as_ref()),
                        _ => None,
                    };
                    native
                        .set_playlist_cover(&id, image)
                        .await
                        .map_err(PlaylistUpdateError::Cover)?;
                }
                // The playlist's new coverArt ID versions every cached size.
                // A failed refresh must never cause a successful write to be retried.
                Ok(client.playlist(&id).await.ok())
            }
            .await,
        },
        ApiRequest::AddToPlaylist {
            playlist_id,
            playlist_name,
            uris,
            position,
        } => ApiResponse::PlaylistItemsChanged {
            result: match position {
                Some(position) => client
                    .insert_into_playlist(&playlist_id, &uris, position)
                    .await
                    .map(|playlist| playlist.snapshot_id),
                None => client
                    .add_to_playlist(&playlist_id, &uris)
                    .await
                    .map(|()| None),
            },
            id: playlist_id,
            message: format!("Added to {playlist_name}"),
        },
        ApiRequest::RemoveFromPlaylist {
            playlist_id,
            uris,
            rows,
            ..
        } => ApiResponse::PlaylistItemsChanged {
            result: if rows.is_empty() {
                client.remove_from_playlist(&playlist_id, &uris).await
            } else {
                client.remove_playlist_rows(&playlist_id, &rows).await
            }
            .map(|playlist| playlist.snapshot_id),
            id: playlist_id,
            message: "Removed from playlist".to_string(),
        },
        ApiRequest::ReorderPlaylist {
            playlist_id,
            rows,
            insert_before,
            ..
        } => ApiResponse::PlaylistItemsChanged {
            result: client
                .reorder_playlist(&playlist_id, &rows, insert_before)
                .await
                .map(|playlist| playlist.snapshot_id),
            id: playlist_id,
            message: String::new(),
        },

        ApiRequest::SavedTracks { offset, generation } => ApiResponse::SavedTracks {
            offset,
            generation,
            result: client.saved_tracks(offset, PLAYLIST_PAGE_SIZE).await,
        },
        ApiRequest::SavedAlbums { offset, generation } => ApiResponse::SavedAlbums {
            offset,
            generation,
            result: client.saved_albums(offset, PLAYLIST_PAGE_SIZE).await,
        },
        ApiRequest::FollowedArtists { after, generation } => {
            let offset = after.as_deref().and_then(|at| at.parse().ok()).unwrap_or(0);
            ApiResponse::FollowedArtists {
                result: client
                    .saved_artists(offset, PLAYLIST_PAGE_SIZE)
                    .await
                    .map(|page| CursorPage {
                        cursors: page.next_offset().map(|next| Cursors {
                            after: Some(next.to_string()),
                            before: None,
                        }),
                        next: page.next_offset().map(|next| next.to_string()),
                        total: Some(page.total),
                        items: page.items,
                    }),
                after,
                generation,
            }
        }
        ApiRequest::SetSaved { uris, saved } => {
            // One at a time, so that Liked Songs dates them in this order
            // and a failure says how far it got.
            let mut done = 0;
            let mut result = Ok(());
            for uri in &uris {
                result = client.set_saved(std::slice::from_ref(uri), saved).await;
                if result.is_err() {
                    break;
                }
                done += 1;
            }
            ApiResponse::SavedChanged {
                uris,
                saved,
                done,
                result,
            }
        }

        ApiRequest::Search { query, serial } => ApiResponse::Search {
            result: client.search(&query, 0).await,
            query,
            serial,
        },
        ApiRequest::SearchMore {
            query,
            filter,
            offset,
            serial,
        } => ApiResponse::SearchMore {
            result: client.search_more(&query, filter, offset).await,
            query,
            filter,
            offset,
            serial,
        },
        ApiRequest::PlaySearch {
            kind,
            query,
            serial,
        } => ApiResponse::PlaySearch {
            result: client.best_match(kind, &query).await,
            query,
            serial,
        },
        ApiRequest::Artist { id } => ApiResponse::Artist {
            result: client.artist(&id).await,
            id,
        },
        ApiRequest::ArtistTopTracks { id } => ApiResponse::ArtistTopTracks {
            result: client.artist_top_tracks(&id, 10).await,
            id,
        },
        ApiRequest::ArtistAlbums { id, groups, offset } => ApiResponse::ArtistAlbums {
            result: client
                .artist_albums(&id, &groups, offset, PLAYLIST_PAGE_SIZE)
                .await,
            id,
            groups,
            offset,
        },
        ApiRequest::RelatedArtists { id } => ApiResponse::RelatedArtists {
            result: client.related_artists(&id, 20).await,
            id,
        },
        ApiRequest::Album { id } => ApiResponse::Album {
            result: client.album(&id).await,
            id,
        },
        ApiRequest::AlbumTracks { id, offset } => ApiResponse::AlbumTracks {
            result: client.album_tracks(&id, offset, PLAYLIST_PAGE_SIZE).await,
            id,
            offset,
        },
        ApiRequest::AlbumSongs {
            id,
            target,
            generation,
        } => ApiResponse::AlbumSongs {
            target,
            generation,
            result: client.album_tracks(&id, 0, 0).await.map(|page| page.items),
        },
        ApiRequest::Track { id } => ApiResponse::Track {
            result: client.track(&id).await,
            id,
        },
        ApiRequest::Radio { seed, generation } => ApiResponse::Radio {
            result: client.radio(&seed).await,
            seed,
            generation,
        },
        ApiRequest::NowPlaying { generation } => ApiResponse::NowPlaying {
            generation,
            result: client.now_playing().await.map(|answer| {
                answer
                    .entry
                    .iter()
                    .map(crate::listeners::Listener::from_entry)
                    .collect()
            }),
        },
    };
    Some(response)
}

/// The Recents shelf, in the shape the interface reads. There are no
/// timestamps on the native API's answer beyond the order it came in, so
/// `played_at` is empty and the order is the fact.
fn history_page(tracks: Vec<Track>, offset: u32, limit: u32) -> CursorPage<PlayHistory> {
    let more = tracks.len() as u32 == limit;
    let next = more.then(|| (offset + limit).to_string());
    CursorPage {
        items: tracks
            .into_iter()
            .map(|track| PlayHistory {
                track,
                played_at: None,
                context: None,
            })
            .collect(),
        total: None,
        next: next.clone(),
        cursors: next.map(|before| Cursors {
            after: None,
            before: Some(before),
        }),
    }
}

/// A native-API section that this server cannot answer is empty, not
/// broken (D11, D13). Anything else is a real failure and is reported.
fn empty_page<T: Default>(error: NativeError) -> Result<T, ApiError> {
    if error.is_unavailable() {
        return Ok(T::default());
    }
    Err(ApiError::Server {
        code: 0,
        message: error.to_string(),
    })
}

fn empty_cursor_page<T>(error: NativeError) -> Result<CursorPage<T>, ApiError> {
    if error.is_unavailable() {
        return Ok(CursorPage {
            items: Vec::new(),
            total: None,
            next: None,
            cursors: None,
        });
    }
    Err(ApiError::Server {
        code: 0,
        message: error.to_string(),
    })
}

/// The server's own words, cached like LRCLIB's, "none" included; `None`
/// falls back to LRCLIB. When the server cannot answer, words it gave
/// before still serve, however old, and keep their age so the next answer
/// replaces them; an old "none" never does.
async fn server_lyrics(
    client: &SubsonicClient,
    uri: &str,
    cache_dir: &std::path::Path,
) -> Option<crate::lyrics::Lyrics> {
    let id = convert::id_of(uri, convert::Kind::Track)?;
    let path = cache_dir.join(format!("server-{id}.json"));
    if let Some(cached) = crate::lyrics::cached(&path) {
        return cached;
    }
    match client.lyrics(id).await {
        Ok(list) => {
            let found = crate::lyrics::from_subsonic(&list);
            crate::lyrics::store(&path, &found);
            found
        }
        Err(error) => {
            log::debug!("the server has no words for this song: {error}");
            crate::lyrics::previously_found(&path)
        }
    }
}

/// Which account's playlist cache to read: one server, one user, one
/// directory. The credential is not in it — the salt would change the
/// directory on every re-derivation, and it has no business on that path.
fn account_key(credentials: &Credentials) -> String {
    let host = credentials
        .server
        .rsplit('/')
        .next()
        .unwrap_or(&credentials.server);
    let key = format!("{}@{host}", credentials.username);
    key.chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.' | '@') {
                character
            } else {
                '-'
            }
        })
        .collect()
}

/// What is kept between runs so that starting the app is not signing in.
#[derive(Debug, Default, serde::Deserialize, serde::Serialize)]
struct StoredSession {
    credentials: Credentials,
    /// Navidrome's own session, which expires where the pair above does not
    /// (D13). Kept because a JWT with hours left on it saves the
    /// personalisation shelves from being empty for no reason.
    #[serde(default)]
    session: Option<NativeSession>,
}

impl StoredSession {
    /// Validating the Subsonic pair at startup does not replace the JWT.
    fn restored(self, user: User) -> SignInOutcome {
        SignInOutcome {
            credentials: self.credentials,
            session: self.session,
            user,
            error: None,
        }
    }

    fn load(path: &std::path::Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        let stored: Self = serde_json::from_str(&text).ok()?;
        (!stored.credentials.is_empty()).then_some(stored)
    }

    /// Whether this is the account the form names. Retrying without the
    /// password sends the form's headers with it, and they belong to the
    /// server typed in beside them.
    fn is_for(&self, server: &str, username: &str) -> bool {
        self.credentials.server == normalize_server(server)
            && self.credentials.username == username.trim()
    }

    /// Replaced whole, so an interrupted write cannot leave half a
    /// credential behind, and readable by its owner only (Unix).
    fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        let text = serde_json::to_string(self)?;
        crate::util::write_private(path, text)
    }

    fn remove(path: &std::path::Path) {
        let _ = std::fs::remove_file(path);
    }
}

/// A playlist's items on disk, valid for exactly one snapshot.
#[derive(serde::Serialize, serde::Deserialize)]
struct CachedPlaylist {
    snapshot: String,
    items: Vec<PlaylistItem>,
}

/// Writes a playlist's cache through a small buffer on the file worker, so
/// a long playlist is never held as one JSON string beside its rows, and
/// replaces the old file only once the new one is complete.
async fn write_cached_playlist(
    path: std::path::PathBuf,
    cached: CachedPlaylist,
) -> std::io::Result<()> {
    tokio::task::spawn_blocking(move || write_cached_playlist_file(&path, &cached))
        .await
        .map_err(std::io::Error::other)?
}

fn write_cached_playlist_file(
    path: &std::path::Path,
    cached: &CachedPlaylist,
) -> std::io::Result<()> {
    use std::io::Write;

    crate::util::write_with(path, crate::util::Access::Default, |file| {
        let mut writer = std::io::BufWriter::new(file);
        serde_json::to_writer(&mut writer, cached).map_err(std::io::Error::other)?;
        writer.flush()
    })
}

/// Reads a playlist's cache through a buffer on the file worker, without
/// holding the whole file as text beside the rows parsed from it.
async fn read_cached_playlist(path: std::path::PathBuf) -> std::io::Result<CachedPlaylist> {
    tokio::task::spawn_blocking(move || {
        let file = std::io::BufReader::new(std::fs::File::open(path)?);
        serde_json::from_reader(file).map_err(std::io::Error::other)
    })
    .await
    .map_err(std::io::Error::other)?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{LocalTrack, Playback};

    /// A cover saved here outdates the copies kept under the id it was given,
    /// whichever cover they are of: Navidrome gives each upload the same one
    /// at first. Only a playlist that could not be read has the id it had.
    #[test]
    fn a_saved_cover_outdates_what_was_kept_under_its_id() {
        let replaced = || Some("sonic:art:64:pl-1_a".to_string());
        let saved = Playlist {
            images: convert::art_images_for("pl-1"),
            ..Default::default()
        };
        assert_eq!(
            outdated_cover(Some(&saved), replaced()).as_deref(),
            Some("sonic:art:64:pl-1")
        );
        assert_eq!(outdated_cover(None, replaced()), replaced());
        assert_eq!(outdated_cover(Some(&Playlist::default()), replaced()), None);
    }

    /// A server that cannot answer still yields the words it gave before,
    /// however old, without renewing them, and never an old "none".
    #[tokio::test]
    async fn a_server_that_cannot_answer_still_yields_its_old_lyrics() {
        let root =
            std::env::temp_dir().join(format!("fastsonic-server-lyrics-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let found = Some(crate::lyrics::Lyrics {
            lines: crate::lyrics::parse_lrc("[00:01.00] A test line"),
            synced: true,
            instrumental: false,
        });
        let stale = std::time::SystemTime::now() - Duration::from_secs(60 * 60 * 24 * 60);
        let store_stale = |id: &str, found: &Option<crate::lyrics::Lyrics>| {
            let path = root.join(format!("server-{id}.json"));
            crate::lyrics::store(&path, found);
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_times(std::fs::FileTimes::new().set_modified(stale))
                .unwrap();
            assert!(crate::lyrics::cached(&path).is_none());
            path
        };
        let words = store_stale("tr1", &found);
        store_stale("tr2", &None);
        let signed_out = SubsonicClient::new(
            crate::http_client_builder().build().unwrap(),
            Arc::default(),
            50,
        );
        assert_eq!(
            server_lyrics(&signed_out, "sonic:track:tr1", &root).await,
            found
        );
        let modified = std::fs::metadata(&words).unwrap().modified().unwrap();
        assert!(modified.elapsed().unwrap() > Duration::from_secs(60 * 60 * 24 * 30));
        assert!(
            server_lyrics(&signed_out, "sonic:track:tr2", &root)
                .await
                .is_none()
        );
        assert!(
            server_lyrics(&signed_out, "sonic:track:tr3", &root)
                .await
                .is_none()
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    /// A server keeps the times of a song's words to itself unless it is
    /// asked for them.
    #[tokio::test]
    async fn the_server_is_asked_when_each_word_is_sung() {
        use crate::api::subsonic::headers::tests::{Listener, reply};
        let root =
            std::env::temp_dir().join(format!("fastsonic-server-words-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let server = Listener::new("127.0.0.1", |head| {
            let cues = r#""cueLine":[{"index":0,"value":"one two","cue":[
                {"start":500,"byteStart":0},{"start":900,"byteStart":4}]}],"#;
            let cues = if head.contains("enhanced=true") {
                cues
            } else {
                ""
            };
            let body = format!(
                r#"{{"subsonic-response":{{"status":"ok","lyricsList":{{"structuredLyrics":[
                {{"synced":true,{cues}"line":[{{"start":500,"value":"one two"}}]}}]}}}}}}"#
            );
            reply("200 OK", "Content-Type: application/json\r\n", &body)
        });
        let client = SubsonicClient::new(
            crate::http_client_builder().no_proxy().build().unwrap(),
            Arc::default(),
            50,
        );
        client.set_credentials(Some(Credentials::from_password(&server.base, "me", "x")));
        let lyrics = server_lyrics(&client, "sonic:track:tr1", &root)
            .await
            .unwrap();
        let words: Vec<_> = (lyrics.lines[0].words.iter())
            .map(|word| (word.at_ms, word.start))
            .collect();
        assert_eq!(words, [(500, 0), (900, 4)]);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// A signed-in worker for the server at `base`, and what it reports.
    fn worker(name: &str, base: &str) -> (Worker, std::sync::mpsc::Receiver<Event>) {
        let root = std::env::temp_dir().join(format!("fastsonic-{name}-{}", std::process::id()));
        let dirs = AppDirs {
            config: root.join("config"),
            state: root.join("state"),
            cache: root.join("cache"),
        };
        let http = crate::http_client_builder().build().unwrap();
        let art = ArtLoader::new(
            http.clone(),
            http.clone(),
            tokio::runtime::Handle::current(),
            dirs.art_cache_dir(),
        );
        let (events, received) = std::sync::mpsc::channel();
        let (commands, _) = mpsc::unbounded_channel();
        let worker = Worker::new(
            dirs,
            EngineConfig::default(),
            http.clone(),
            http,
            art,
            Arc::default(),
            events,
            commands,
            Waker::default(),
        );
        worker
            .client
            .set_credentials(Some(Credentials::from_pair(base, "me", "salt", "token")));
        (worker, received)
    }

    /// Edits of a playlist asked for together, before the first has its
    /// answer: a move reads the songs and writes them back, so each must
    /// read what the one before it wrote. A move is one read and one write
    /// however many rows it brings together.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn playlist_edits_go_one_at_a_time_in_the_order_asked() {
        use crate::api::models::PickedRow;
        use crate::api::subsonic::headers::tests::{Listener, reply};

        let songs: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(
            ["a", "b", "c", "d", "e"].map(String::from).to_vec(),
        ));
        let held = Arc::clone(&songs);
        let server = Listener::with_body("127.0.0.1", move |head, body| {
            let form = String::from_utf8_lossy(body);
            let form = reqwest::Url::parse(&format!("http://form/?{form}")).unwrap();
            let sent = |name: &str| -> Vec<String> {
                form.query_pairs()
                    .filter(|(key, _)| key == name)
                    .map(|(_, value)| value.into_owned())
                    .collect()
            };
            let mut songs = held.lock().unwrap();
            if head.contains("/rest/createplaylist") {
                *songs = sent("songId");
            } else if head.contains("/rest/updateplaylist") {
                songs.extend(sent("songIdToAdd"));
            }
            let entry: Vec<_> = songs
                .iter()
                .map(|id| serde_json::json!({ "id": id, "title": id }))
                .collect();
            drop(songs);
            if head.contains("/rest/getplaylist") {
                // Time for another edit's read to queue up behind this one.
                std::thread::sleep(Duration::from_millis(50));
            }
            let answer = serde_json::json!({ "subsonic-response": {
                "status": "ok",
                "playlist": { "id": "p", "name": "Mine", "entry": entry },
            }});
            reply(
                "200 OK",
                "Content-Type: application/json\r\n",
                &answer.to_string(),
            )
        });
        let (mut worker, events) = worker("playlist-edits", &server.base);

        let row = |id: &str, position| PickedRow {
            uri: convert::track_uri(id),
            position,
            copy: 0,
        };
        let moved = |rows, insert_before| ApiRequest::ReorderPlaylist {
            playlist_id: "p".into(),
            rows,
            insert_before,
            snapshot_id: None,
        };
        worker.dispatch(moved(vec![row("b", 1), row("d", 3)], 0));
        // Where "a" sits once the first move has landed.
        worker.dispatch(moved(vec![row("a", 2)], 5));
        worker.dispatch(ApiRequest::AddToPlaylist {
            playlist_id: "p".into(),
            playlist_name: "Mine".into(),
            uris: vec![convert::track_uri("f")],
            position: None,
        });
        for _ in 0..3 {
            let Ok(Event::Api(response)) = events.recv_timeout(Duration::from_secs(20)) else {
                panic!("three edits have three answers");
            };
            assert!(
                matches!(
                    *response,
                    ApiResponse::PlaylistItemsChanged { result: Ok(_), .. }
                ),
                "{response:?}"
            );
        }
        assert_eq!(*songs.lock().unwrap(), ["b", "d", "c", "e", "a", "f"]);
        let calls: Vec<String> = server
            .heads()
            .iter()
            .filter_map(|head| Some(head.split_once("/rest/")?.1.split_once(".view")?.0.into()))
            .collect();
        assert_eq!(
            calls,
            [
                "getplaylist",
                "createplaylist",
                "getplaylist",
                "createplaylist",
                "updateplaylist"
            ]
        );
    }

    /// Songs are starred one at a time and in order, which is what dates
    /// them, and the answer says how many were before one failed. The songs
    /// of a dropped album come whole and in its order from one call.
    #[tokio::test]
    async fn a_dropped_album_is_read_whole_and_starred_in_order() {
        use crate::api::subsonic::headers::tests::{Listener, reply};

        let server = Listener::new("127.0.0.1", |head| {
            let answer = if head.contains("/rest/getalbum") {
                let song = ["a", "b", "c"].map(|id| serde_json::json!({ "id": id, "title": id }));
                serde_json::json!({
                    "status": "ok",
                    "album": { "id": "al", "name": "Meridian", "song": song },
                })
            } else if head.contains("id=c") {
                serde_json::json!({
                    "status": "failed",
                    "error": { "code": 70, "message": "gone" },
                })
            } else {
                serde_json::json!({ "status": "ok" })
            };
            let answer = serde_json::json!({ "subsonic-response": answer });
            let json = "Content-Type: application/json\r\n";
            reply("200 OK", json, &answer.to_string())
        });
        let (worker, _events) = worker("dropped-album", &server.base);
        let ask = |request| {
            let Worker {
                client,
                native,
                art,
                waker,
                ..
            } = &worker;
            handle(client, native, art, waker, request)
        };
        let answer = ask(ApiRequest::AlbumSongs {
            id: "al".into(),
            target: crate::model::AlbumTarget::LikedSongs,
            generation: 0,
        })
        .await;
        let Some(ApiResponse::AlbumSongs {
            result: Ok(songs), ..
        }) = answer
        else {
            panic!("{answer:?}");
        };
        let mut uris: Vec<String> = songs.into_iter().map(|song| song.uri).collect();
        assert_eq!(uris, ["a", "b", "c"].map(convert::track_uri));

        uris.push(convert::track_uri("d"));
        let answer = ask(ApiRequest::SetSaved { uris, saved: true }).await;
        assert!(
            matches!(
                answer,
                Some(ApiResponse::SavedChanged {
                    done: 2,
                    result: Err(_),
                    ..
                })
            ),
            "{answer:?}"
        );
        let starred: Vec<String> = server
            .heads()
            .iter()
            .filter(|head| head.contains("/rest/star.view"))
            .filter_map(|head| Some(head.split_once("&id=")?.1.chars().take(1).collect()))
            .collect();
        assert_eq!(starred, ["a", "b", "c"]);
    }

    #[test]
    fn reconnecting_with_the_stored_pair_keeps_the_native_session_for_covers() {
        let session = NativeSession {
            server: "https://a.example".into(),
            token: "jwt".into(),
        };
        let stored = StoredSession {
            credentials: Credentials::from_pair(&session.server, "me", "s", "t"),
            session: Some(session.clone()),
        };
        let outcome = stored.restored(User::default());
        assert_eq!(outcome.session, Some(session));
    }

    #[test]
    fn a_stored_sign_in_is_retried_only_for_the_account_it_was_for() {
        let stored = StoredSession {
            credentials: Credentials::from_pair("https://a.example", "me", "s", "t"),
            session: None,
        };
        assert!(stored.is_for("https://a.example/", " me "));
        assert!(!stored.is_for("https://b.example", "me"));
        assert!(!stored.is_for("https://a.example", "someone-else"));
        // A bare host is the `http://` one, which is another address.
        assert!(!stored.is_for("a.example", "me"));
    }

    /// A playlist's cache comes back as it went in, repeated rows included,
    /// and a failed replacement keeps the old file and leaves no temporary.
    #[test]
    fn a_playlist_cache_round_trips_through_its_file() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let dir = std::env::temp_dir().join(format!("fastsonic-pl-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("pl1.json");
        let row = |id: &str| PlaylistItem {
            item: Some(crate::api::models::PlayableItem::Track(Track {
                id: Some(id.into()),
                name: format!("Song {id}"),
                uri: format!("sonic:track:{id}"),
                ..Track::default()
            })),
            ..PlaylistItem::default()
        };
        let items: Vec<PlaylistItem> = ["a", "b", "a"].map(row).to_vec();
        runtime
            .block_on(write_cached_playlist(
                path.clone(),
                CachedPlaylist {
                    snapshot: "s1".into(),
                    items: items.clone(),
                },
            ))
            .unwrap();
        let read = runtime
            .block_on(read_cached_playlist(path.clone()))
            .unwrap();
        assert_eq!(read.snapshot, "s1");
        assert_eq!(read.items, items);
        assert!(crate::util::temporary_files(&dir).is_empty());

        // A directory where the file should go cannot be replaced.
        let blocked = dir.join("blocked.json");
        std::fs::create_dir_all(blocked.join("inside")).unwrap();
        let failed = runtime.block_on(write_cached_playlist(
            blocked.clone(),
            CachedPlaylist {
                snapshot: "s2".into(),
                items,
            },
        ));
        assert!(failed.is_err());
        assert!(crate::util::temporary_files(&dir).is_empty());
        assert!(
            runtime
                .block_on(read_cached_playlist(dir.join("missing.json")))
                .is_err()
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The tray loop sleeps until something wakes the app: at once for a
    /// wake that came before it looked, early for one that comes while it
    /// waits, and the whole time for none.
    #[test]
    fn a_wake_ends_the_tray_loops_wait() {
        let waker = Waker::default();
        waker.wake();
        let started = std::time::Instant::now();
        assert!(waker.wait(Duration::from_secs(30)), "an earlier wake");
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(!waker.take(), "each wake is taken once");

        let ringer = waker.clone();
        let ring = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            ringer.wake();
        });
        let started = std::time::Instant::now();
        assert!(waker.wait(Duration::from_secs(30)));
        assert!(started.elapsed() < Duration::from_secs(10), "woken early");
        ring.join().unwrap();

        let started = std::time::Instant::now();
        assert!(!waker.wait(Duration::from_millis(30)));
        assert!(started.elapsed() >= Duration::from_millis(25));
    }

    /// An app dropped without shutting its backend down, as a test that
    /// fails does, leaves no worker running.
    #[test]
    fn dropping_a_backend_ends_its_worker() {
        let root =
            std::env::temp_dir().join(format!("fastsonic-backend-drop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dirs = AppDirs {
            config: root.join("config"),
            state: root.join("state"),
            cache: root.join("cache"),
        };
        let config = crate::app::engine_config(
            &crate::settings::Settings::default(),
            crate::vis::AudioTap::new(),
            crate::eq::shared(),
            None,
        );
        let mut backend = Backend::spawn(dirs, config, Waker::default());
        let thread = backend.thread.take().unwrap();
        // Dropped as the app drops it: with its thread still running.
        let (finished, wait) = std::sync::mpsc::channel();
        backend.thread = Some(std::thread::spawn(move || {
            let _ = thread.join();
            let _ = finished.send(());
        }));
        drop(backend);

        wait.recv_timeout(Duration::from_secs(20))
            .expect("the worker still runs after its backend was dropped");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Changing the output device or the normalisation switch replaces the
    /// engine, and a sleep timer set on the old one runs on.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_replaced_engine_hands_its_sleep_timer_on() {
        use crate::engine::SleepTimer;
        let (mut worker, _events) = worker("engine-sleep-timer", "http://127.0.0.1:9");
        worker.start_engine();
        let old = worker.engine.clone().expect("an engine");
        let end = std::time::Instant::now() + Duration::from_secs(600);
        let timer = Some(SleepTimer::At(end));
        old.command(PlayerCommand::Sleep(timer)).unwrap();
        let runs_on = |engine: &Engine| {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while engine.state().sleep != timer {
                assert!(std::time::Instant::now() < deadline, "no timer");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        runs_on(&old);
        worker.restart_engine();
        let new = worker.take_engine().expect("another engine");
        assert!(!Arc::ptr_eq(&old, &new));
        runs_on(&new);
        new.shutdown();
    }

    fn playing(uri: &str, position_ms: u32) -> LocalState {
        LocalState {
            playback: Playback::Playing,
            track: Some(LocalTrack {
                uri: uri.to_string(),
                duration_ms: 240_000,
                ..LocalTrack::default()
            }),
            position_ms,
            ..LocalState::default()
        }
    }

    /// A song announces itself as soon as it starts, so other clients see it
    /// in `getNowPlaying` under this app's name.
    #[test]
    fn a_started_song_is_announced() {
        let scrobbler = Mutex::new(Scrobbler::new());
        let reports = observe(&scrobbler, &playing("sonic:track:7", 0));
        assert_eq!(
            reports,
            vec![Report::NowPlaying {
                id: "7".to_string()
            }]
        );
    }

    /// Nothing is reported for a state with no song in it, and the next song
    /// that does arrive is announced rather than being taken for the same
    /// one continuing.
    #[test]
    fn a_stopped_player_reports_nothing() {
        let scrobbler = Mutex::new(Scrobbler::new());
        assert!(observe(&scrobbler, &LocalState::default()).is_empty());
        assert!(!observe(&scrobbler, &playing("sonic:track:7", 0)).is_empty());
    }

    /// A URI the server did not give us has no song id in it, so there is
    /// nothing to report and nothing that could be reported wrongly.
    #[test]
    fn an_unrecognised_uri_reports_nothing() {
        let scrobbler = Mutex::new(Scrobbler::new());
        assert!(observe(&scrobbler, &playing("something:else:7", 0)).is_empty());
    }

    /// The playlist cache is per account and per server, and the credential
    /// is not part of the path.
    #[test]
    fn the_account_key_names_the_user_and_the_server() {
        let credentials = Credentials::from_password("http://music.example:4533", "ada", "secret");
        let key = account_key(&credentials);
        assert_eq!(key, "ada@music.example-4533");
        assert!(!key.contains(&credentials.token));
    }

    /// A full page offers the next one; a short page is the end of the list.
    #[test]
    fn recents_page_forward_until_they_run_out() {
        let full = history_page(vec![Track::default(); 4], 8, 4);
        assert_eq!(full.next.as_deref(), Some("12"));
        assert_eq!(
            full.cursors.and_then(|cursors| cursors.before).as_deref(),
            Some("12")
        );
        let short = history_page(vec![Track::default(); 2], 8, 4);
        assert!(short.next.is_none());
    }

    /// A server with no native API leaves the section empty rather than
    /// putting an error on a page that is otherwise fine (D11).
    #[test]
    fn a_server_without_the_native_api_answers_empty() {
        let empty: Vec<Track> = empty_page(NativeError::NotNavidrome).unwrap();
        assert!(empty.is_empty());
        assert!(empty_cursor_page::<PlayHistory>(NativeError::NoSession).is_ok());
    }
}
