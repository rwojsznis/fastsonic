//! The application: state, event handling, and the actions views ask for.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use egui::Color32;

use crate::api::PlayRequest;
use crate::api::models::{
    Album, Artist, ArtistRef, Image, PlayableItem, Playlist, Queue, SavedTrack, SearchResults,
    Starred, Track, User, pick_image,
};
use crate::api::subsonic::ServerHeaders;
use crate::api::subsonic::convert::{self, COLLECTION_URI, Kind};
use crate::backend::{
    ApiRequest, ApiResponse, AuthStatus, Backend, Command, Event, LocalPlayback, LyricsRequest,
    PLAYLIST_PAGE_SIZE, RecentsFor, Waker,
};
use crate::engine::{EngineConfig, LoadSpec, LocalState, Playback, PlayerCommand, RepeatMode};
use crate::media::{MediaCommand, MediaState, MediaTrack};
use crate::media_controls::MediaService;
use crate::model::QueueTab;
use crate::model::*;
use crate::paths::AppDirs;
use crate::settings::{SessionState, Settings, ThemeChoice};
use crate::single_instance::ControlCommand;
use crate::theme::{self, Palette};
use crate::tray::{TrayCommand, TrayService};
use crate::util;

const SEARCH_DEBOUNCE: Duration = Duration::from_millis(280);
/// How many playlists one look at the heart's checklist reads for the song.
const SONG_PLAYLIST_READS: usize = 20;
/// How often the open Listening activity panel asks the server again.
const LISTENERS_POLL: Duration = Duration::from_secs(15);
/// How long a suspend or the end of the session waits for pending file
/// writes. The power readers hold the system back for 1.5 s before a
/// suspend (3 s at the end of a session), so a longer wait would only
/// answer after the system has gone ahead without us.
const SUSPEND_FLUSH_TIMEOUT: Duration = Duration::from_millis(1500);
/// How old the saved resume point may grow while music plays.
const SESSION_REFRESH: Duration = Duration::from_secs(30);
/// The longest the app sleeps in the tray with nothing due, so the timers
/// in `tick` (saving, eviction, the update check) keep running.
const HEADLESS_SLEEP: Duration = Duration::from_secs(2);
/// How often the app looks at MilkDrop's window from the tray: it outlives
/// the main window, and its keys arrive through a pipe that wakes nothing.
const HEADLESS_TICK: Duration = Duration::from_millis(150);
/// How long a start in the tray waits for a panel to show the tray item
/// before it opens the window. GNOME's AppIndicator extension, for one,
/// loads after the session's autostart apps.
const TRAY_WAIT: Duration = Duration::from_secs(30);
/// Whether a main window eframe restores full screen, with no fullscreen
/// lyrics to explain it, opens as an ordinary window. Demo shots open full
/// screen on purpose.
const STARTS_WINDOWED: bool =
    cfg!(windows) || (cfg!(target_os = "linux") && !cfg!(feature = "demo"));
/// How far into a song Previous restarts it rather than stepping back,
/// matching what librespot does during playback.
const RESTART_BEFORE_PREVIOUS: u32 = 3_000;

/// How long a toast stays on screen, its fades included.
pub(crate) const TOAST_LIFETIME: Duration = Duration::from_millis(3200);
/// Identical errors arriving closer than this are one event, not several:
/// a queued click can ask again before the last answer lands.
const TOAST_DEDUPE: Duration = Duration::from_secs(3);
const OPTIMISTIC_HOLD: Duration = Duration::from_millis(2500);

/// How long a newly started context remains visible while the backend catches up.
/// During local takeover, the backend may briefly alternate between old and new
/// context state.
const ASSUMED_CONTEXT_HOLD: Duration = Duration::from_secs(8);
/// How long the interface trusts its own play/pause over a polled state that
/// has not caught up yet. A backend can take a moment to report a command it
/// has already carried out.
const PLAYBACK_HOLD: Duration = Duration::from_secs(6);
/// Delay before checking playback again after a command.
/// Duplicate Add to queue events within this window count as one click, which
/// is the second half of rule 2 in `docs/_reference/queue.md`: two asks are
/// two rows, but one double-click is one ask.
const QUEUE_ADD_DEBOUNCE: Duration = Duration::from_millis(1500);
/// How long to wait before each new try at lyrics that failed.
const LYRICS_RETRIES: [Duration; 4] = [
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(45),
    Duration::from_secs(120),
];
/// How long a cover whose colour could not be read waits to be asked again,
/// doubling after each failure, and how many times it is read in all.
const ACCENT_RETRY: Duration = Duration::from_secs(5);
const ACCENT_READS: u32 = 3;

/// A cover whose colour could not be read: how often it failed, and when to
/// ask for it again.
struct AccentFailure {
    failures: u32,
    retry_at: Instant,
}

/// A seek shown before the engine has answered it.
struct HeldSeek {
    position_ms: u32,
    at: Instant,
    /// Seeks asked for since the engine last caught up. It counts each one
    /// it carries out in `seek_sequence`, so several asks in a row are held
    /// until the last of them lands, not the first.
    unanswered: u64,
}

/// A context shown as playing before the backend confirms it.
struct AssumedContext {
    uri: String,
    /// Shuffle state included in the play request, if any.
    shuffle: Option<bool>,
    at: Instant,
}

/// The row a song was started from, so a list holding that song more than
/// once marks only the copy that was chosen.
struct PlayedRow {
    /// The playlist, album or collection the row belongs to.
    context: String,
    /// Whether the row was in a sorted or filtered view, whose indices are
    /// places in the view rather than playlist positions.
    view: bool,
    index: u32,
    uri: String,
}

/// The playing item as the interface sees it, whichever device plays it.
#[derive(Clone, Debug, PartialEq)]
pub struct NowPlaying {
    pub uri: String,
    pub id: Option<String>,
    pub title: String,
    pub artists: Vec<ArtistRef>,
    pub subtitle: String,
    pub album_name: String,
    pub album_id: Option<String>,
    pub art_url: Option<String>,
    pub art_small: Option<String>,
    pub duration_ms: u32,
    pub position_ms: u32,
    pub playing: bool,
    pub loading: bool,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub volume_percent: u8,
    pub can_control: bool,
    /// The remembered song from the last session, shown until the engine has
    /// a song. Nothing is playing yet, even while a play waits to resume it.
    pub resuming: bool,
}

/// How the application is being started.
#[derive(Clone, Copy, Debug)]
pub struct AppOptions {
    /// Register the media-control service (MPRIS on Linux), follow the
    /// desktop's light or dark preference (Linux) and follow the system's
    /// power and session state.
    pub media_controls: bool,
    /// Register the system-tray item (Linux).
    pub tray: bool,
}

impl Default for AppOptions {
    fn default() -> Self {
        Self {
            media_controls: true,
            tray: true,
        }
    }
}

/// Listening time for the current track.
///
/// `listened` stores completed intervals. `playing_since` starts the current
/// interval and is `None` while paused.
struct Listening {
    uri: String,
    listened: std::time::Duration,
    playing_since: Option<Instant>,
    recorded: bool,
}

/// MilkDrop edge to edge, what it replaced, and its controls.
#[derive(Clone, Copy)]
struct Immersive {
    /// Whether MilkDrop was behind the lyrics before; it goes back to that.
    backdrop_was: bool,
    /// A frame has arrived, so the lyrics, cover and bars have gone.
    showing: bool,
    /// Until when the controls show, on the input clock.
    controls_until: f64,
}

pub struct App {
    pub dirs: AppDirs,
    pub settings: Settings,
    settings_dirty: bool,
    last_settings_save: Instant,
    pub backend: Backend,
    media_controls: Option<MediaService>,
    #[cfg(target_os = "linux")]
    pub(crate) system_appearance: Option<crate::appearance::SystemAppearance>,
    /// The artwork the media controls were last given, and the URL it came
    /// from. Finding the file touches the disk and the controls are synced
    /// every frame, so the answer is kept until the artwork changes.
    media_art: Option<(String, PathBuf)>,
    tray: Option<TrayService>,
    /// A start in the tray's deadline for a panel to show the tray item:
    /// a start at login can beat the desktop's tray host, and without one
    /// by then the window opens, since nothing else could bring it back.
    tray_wait: Option<Instant>,
    /// macOS: this run starts in the menu bar, so its first window, which
    /// AppKit needs to launch the app, closes itself unseen at once.
    #[cfg(target_os = "macos")]
    hidden_start: bool,
    /// What the system has registered to start Fastsonic at login, for
    /// Settings' Start with your computer.
    pub autostart: crate::autostart::Registration,
    /// Whether this run reads and changes the real login registration.
    /// Tests and demo runs leave it alone.
    autostart_live: bool,
    /// The system's power and session state.
    power: crate::power::Power,
    /// Whether the system's word on reaching the internet holds back the
    /// daily update check. macOS only: Windows's connectivity hint can say
    /// "no internet" on networks where GitHub still answers (a proxy, a
    /// blocked probe), and Linux reports nothing.
    follows_reachability: bool,
    /// What the system last said about reaching the network, so the moment
    /// it comes back can be noticed.
    network_online: bool,
    /// Keeps playback out of App Nap while it plays or loads (macOS).
    playback_activity: Option<crate::power::Activity>,
    /// Keeps the computer from going to sleep on its own while playback
    /// plays or loads.
    keep_awake: Option<crate::power::KeepAwake>,
    /// What the app may spend on drawing, from the power state and the
    /// window's; worked out in each logic pass.
    pub budget: crate::power::Budget,
    /// How often the monitor showing the main window refreshes, in hertz,
    /// once it has said; 0 before. Not saved: the window may open on
    /// another screen next time.
    pub screen_hz: u32,
    /// macOS: whether the Dock shows Fastsonic as this window last made
    /// it, or `None` until the window applies the setting.
    #[cfg(target_os = "macos")]
    dock_icon_shown: Option<bool>,
    pub window_hidden: bool,
    /// The window should close but the process should stay in the tray.
    pub hide_intent: bool,
    /// The outer loop should recreate the hidden window.
    pub wants_show: bool,
    /// The window should close and reopen at once as the other kind: the
    /// big window or the Winamp mini player.
    pub switch_intent: bool,
    /// Commands from control clients (a second `fastsonic <verb>` launch,
    /// a Raycast script), on the platforms where they do not arrive through
    /// MPRIS. Drained every frame.
    control_commands: Option<std::sync::Arc<std::sync::Mutex<Vec<ControlCommand>>>>,
    /// Now-playing snapshot for the control channel.
    control_now_playing: Option<std::sync::Arc<std::sync::Mutex<String>>>,
    /// Clicks on the MacBook notch's card, read every pass with or without
    /// a window.
    pub(crate) notch: crate::notch::NotchLink,
    /// Sample data is loaded; server requests are disabled.
    pub offline: bool,
    pub palette: Palette,
    /// Whether this window's native backend can keep it above other windows.
    pub window_level_supported: bool,
    /// Whether this window's native backend can leave the mini player out of
    /// the taskbar: Windows and X11.
    pub taskbar_hiding_supported: bool,
    applied_dark: Option<bool>,
    /// The palette files in the themes folder.
    pub custom_themes: theme::custom::Catalog,
    /// Wakes the window when the themes folder has been listed.
    waker: Waker,

    pub auth: AuthStatus,
    pub(crate) navidrome: bool,
    pub user: Option<User>,
    /// Local playback is authorized and the engine is connected.
    pub local_ready: bool,
    pub local_playback: LocalPlayback,
    pub local: LocalState,
    /// The restorable session (sorts, recents, resume point) changed and
    /// should be written shortly, not only at exit.
    pub session_dirty: bool,
    last_session_save: Instant,
    /// Frames left to re-send the Winamp window's always-on-top level after the
    /// window opens. X11 window managers drop `_NET_WM_STATE_ABOVE` set before
    /// the window is mapped, so the creation-time level does not stick; a level
    /// pushed on the first frames after mapping does.
    winamp_level_reassert: u8,
    /// The page on screen and how far down it was, for the next window.
    pub page_scroll: Option<(String, f32)>,
    /// What a new window takes up from `page_scroll` on its first frame.
    pub restore_scroll: Option<(String, f32)>,
    /// The queue as the engine last published it, in the vocabulary the
    /// panel draws: what is playing, then every row below it in play order
    /// (rule 1 of `docs/_reference/queue.md`). It is never fetched and
    /// never fails — the queue is the engine's since P3.3, and the only
    /// other writer is the remembered one restored at startup.
    pub queue: Queue,
    /// How many leading rows of `queue` are songs queued by hand — the
    /// "Playing next" section. The engine says where the line falls, so
    /// two copies of one song land on the right sides of it.
    queued_len: usize,
    /// Whether the queue on show is the engine's rather than the one
    /// remembered from the last session. Only the engine's can be acted
    /// on: Clear asks the engine, and it has never heard of the other.
    queue_is_live: bool,
    /// Names for rows the engine has not described yet, from Add to queue
    /// that queued them. A row is an id until the server answers about it,
    /// and a nameless row is not a queue panel.
    queue_names: HashMap<String, String>,
    /// What the window's title bar says, as last set.
    window_title: String,

    pub library: Library,
    pub home: HomeData,
    /// Local play history. See [`crate::history`].
    pub plays: crate::history::History,
    /// Writes settings, session and history off the UI thread.
    files: crate::file_writer::FileWriter,
    /// Current track timing used to decide when a play counts.
    listening: Option<Listening>,
    pub recents: crate::model::CursorList<crate::api::models::PlayHistory>,
    /// The Recent tab's rows: the server's recent plays and local
    /// history, as one list. Rebuilt when either side changes rather than
    /// every frame, and shared so that drawing it never copies the list.
    pub recents_view: std::sync::Arc<[crate::api::models::PlayHistory]>,
    pub recents_generation: u64,
    pub queue_tab: QueueTab,
    pub search: SearchState,
    pub playlist_pages: HashMap<String, PlaylistPage>,
    /// Songs this client put into (`true`) or took out of (`false`) a
    /// playlist, by playlist id then song, until a full read of its rows
    /// agrees. The heart's checklist reads them before the rows, so an edit
    /// shows at once and a read that lags behind it cannot undo it.
    playlist_edits: HashMap<String, HashMap<String, bool>>,
    /// The song the heart's checklist last looked for.
    song_playlists_uri: String,
    /// Whether the playlists read for that song hold it, by playlist id.
    /// `None` while the answer is on its way.
    song_playlists: HashMap<String, Option<bool>>,
    awaited_covers: playlist_cover::AwaitedCovers,
    load_generation: u64,
    pub album_pages: HashMap<String, AlbumPage>,
    pub artist_pages: HashMap<String, ArtistPage>,
    /// Radio pages, by the seed's URI.
    pub radio_pages: HashMap<String, RadioPage>,
    pub track_cache: HashMap<String, Track>,
    track_requests: HashSet<String>,
    /// When each cached page and track was last used, for evicting the
    /// least recently used past the caps in `evict_stale_pages`.
    page_used: HashMap<Page, Instant>,
    track_used: HashMap<String, Instant>,
    /// Built table rows, keyed by page. Capped; dropped on reset and eviction.
    pub table_rows: HashMap<Page, TableRowsCache>,
    /// The artist whose liked songs were counted last: the revision of Liked
    /// Songs then, the artist's id and the count.
    liked_count: Option<(u64, String, usize)>,
    /// A song was liked or unliked while a page of Liked Songs was on its
    /// way. The page may have left the server before that.
    liked_outdated: bool,

    pub history: Vec<Page>,
    pub history_index: usize,

    pub saved: HashMap<String, bool>,
    /// Stars the user just changed, until the server answers, with what
    /// each was before, where that was known.
    saved_pending: HashMap<String, Option<bool>>,
    pub accents: HashMap<String, Color32>,
    /// Each cover's colours, as read from the art, by the same URL.
    art_palettes: HashMap<String, Vec<[u8; 3]>>,
    accent_pending: HashSet<String>,
    /// Covers that gave no colour, so nothing reads them again.
    accent_missing: HashSet<String>,
    /// Covers that could not be read, for now or for good.
    accent_failed: HashMap<String, AccentFailure>,

    pub dialog: Option<Dialog>,
    pub show_queue_panel: bool,
    pub show_lyrics_panel: bool,
    /// Listening activity takes the right panel's place, so at most one of
    /// the Queue, Lyrics and Listening activity is open.
    pub show_listeners_panel: bool,
    /// What the other people on the server last played. A refresh keeps the
    /// last answer on screen.
    pub listeners: Loadable<Vec<crate::listeners::Listener>>,
    listeners_in_flight: bool,
    listeners_fetched_at: Option<Instant>,
    /// Bumped when the account changes, so an answer for the last one is
    /// dropped.
    listeners_generation: u64,
    /// The ids of this app's latest songs, the newest last, which tell its
    /// own report apart from everyone else's.
    played_here: Vec<String>,
    pub lyrics_fullscreen: Option<bool>,
    pub lyrics_fullscreen_seen: bool,
    lyrics_fullscreen_restoring: Option<bool>,
    lyrics_restore_maximized: bool,
    pub lyrics_backdrop: crate::images::LyricsBackdrop,
    pub softened_covers: crate::images::SoftenedCovers,
    /// The track the lyrics below are for.
    pub lyrics_uri: Option<String>,
    /// How many of `LYRICS_RETRIES` this song has used.
    lyrics_retries: usize,
    /// When to ask again for lyrics a busy service didn't answer for.
    lyrics_retry_at: Option<Instant>,
    /// `Loaded(None)` when no lyrics are available.
    pub lyrics: Loadable<Option<crate::lyrics::Lyrics>>,
    /// Whether the panel follows the current line. Manual scrolling disables
    /// it until Follow is used or the track changes.
    pub lyrics_following: bool,
    /// The lyric line or untimed playback position the view last positioned
    /// itself for, so it moves once per change; `None` until it has positioned
    /// itself at all for this track.
    pub lyrics_line_shown: Option<LyricsPosition>,
    pub toasts: Vec<Toast>,
    pub actions: Vec<Action>,
    volume_before_mute: Option<u8>,
    /// Context and track URIs whose pending play buttons show a spinner.
    pending_play_keys: Vec<String>,
    pending_play_at: Option<Instant>,
    /// A play request made while the local engine was still connecting; it
    /// starts the moment the engine reports ready.
    queued_play: Option<PlayRequest>,
    /// The latest `play-search` command. Its answer plays only while this
    /// still names it: a newer search or anything the listener started
    /// since takes precedence over a search that finishes late.
    play_search_serial: u64,
    /// Last list sent to local playback, used to restore and replace contexts.
    local_list: Option<Vec<String>>,
    /// When to take a confirming look at remote playback after a command.
    pub seek_preview: Option<f32>,
    pub volume_preview: Option<f32>,
    /// Window geometry to restore on the next main window, from the session
    /// file.
    session_window_size: Option<[f32; 2]>,
    /// The mode to return the window to when the app closed in
    /// fullscreen lyrics.
    session_lyrics_fullscreen_from: Option<crate::settings::WindowMode>,
    session_window_pos: Option<[f32; 2]>,
    /// Last observed window geometry, updated each frame for saving.
    last_window_size: Option<[f32; 2]>,
    /// Where the open dialog drew itself, so its own layout can be held
    /// to the window it has to fit inside.
    pub dialog_rect: Option<egui::Rect>,
    last_window_pos: Option<[f32; 2]>,
    /// Where the MilkDrop window last was, as it reported, for restoring it.
    pub milkdrop_pos: Option<[f32; 2]>,
    /// The MilkDrop child process; `None` until it is first opened. Its
    /// `Drop` stops the child when the app does.
    #[cfg(feature = "milkdrop")]
    milkdrop_host: Option<crate::milkdrop::host::Host>,
    /// MilkDrop's frames for a skin's pane; `None` until one first shows.
    #[cfg(feature = "milkdrop")]
    milkdrop_pane: Option<crate::milkdrop::pane::Stream>,
    /// What fills full screen lyrics: MilkDrop rather than the cover's art.
    /// Follows `settings.lyrics_milkdrop`, or is on for a trip from a skin.
    milkdrop_backdrop: bool,
    /// Full screen lyrics came from the mini player and go back to it.
    skin_return: bool,
    /// The main window is on its way, and full screen with it.
    lyrics_after_switch: bool,
    /// The next switch to the mini player goes back to the same skin.
    keep_skin: bool,
    /// Full screen lyrics stepped aside for MilkDrop alone. Not remembered.
    immersive: Option<Immersive>,
    last_eviction: Instant,
    /// Playback snapshot for the current frame, built once per redraw.
    frame_now: Option<NowPlaying>,
    pub sign_in_url: Option<String>,
    /// The sign-in form: the server's address, the account on it, and the
    /// password on its way to being exchanged for the pair that is stored.
    /// The first two come back from the backend so a failed start returns to
    /// a filled-in form; the third is cleared the moment it is sent and is
    /// never written anywhere.
    pub server: String,
    pub server_user: String,
    pub server_password: String,
    /// The gate's extra headers, one `Name: value` a line. They come back
    /// with the first two, because they are kept with the credential.
    pub server_headers: String,
    /// Whether the form shows the box for them.
    pub server_headers_open: bool,
    /// Which account's files on disk belong to this session — the playlist
    /// cache's directory, and the check that a cached answer is this
    /// account's.
    pub account_id: Option<String>,
    /// The bytes of streams kept on disk, shared with the engine and held
    /// here so that replacing the engine does not rescan them (P3.6).
    pub audio_cache: Option<std::sync::Arc<crate::engine::Cache>>,
    /// What Settings > Storage shows beside each row.
    pub storage_usage: crate::storage::Usage,
    /// The audio cache is being emptied on the backend runtime.
    pub clearing_audio_cache: bool,
    /// A local volume set here that the engine has not echoed back yet. It
    /// reports `VolumeChanged` asynchronously while position snapshots land
    /// every second, so a snapshot must not undo the change on its way past.
    pending_local_volume: Option<(u16, Instant)>,
    /// A seek asked for here that the engine has not carried out yet. Its
    /// snapshots still report the place before the jump until then, and the
    /// bar must not go back there in the meantime.
    held_seek: Option<HeldSeek>,
    optimistic_playing: Option<(bool, Instant)>,
    /// Track shown immediately after a play request, until the engine reports.
    intent_track: Option<(String, Instant)>,
    /// The row the current song was started from, while it still plays.
    played_row: Option<PlayedRow>,
    /// Requested shuffle mode, applied to every context until changed.
    shuffle_wanted: bool,
    /// The repeat mode the last run saved, which the engine is given when it
    /// starts: it starts at off. Followed until the engine has a song.
    repeat_wanted: RepeatMode,
    /// Last local shuffle change, used to ignore its echo from the engine.
    shuffle_set_at: Option<Instant>,
    /// Context shown immediately after play, until the engine confirms it.
    /// An empty URI means a plain track list, whose lack of a context must
    /// also hide stale state.
    assumed_context: Option<AssumedContext>,
    last_now_playing_uri: Option<String>,
    pub playlist_busy: bool,
    pub quit_requested: bool,
    /// The axis a scroll gesture settled on, and when it last moved, on the
    /// frames' input clock.
    scroll_lock: Option<(ScrollAxis, f64)>,
    /// Whether the current scroll gesture comes from a trackpad.
    scroll_from_trackpad: bool,
    /// Recent scroll positions, to read the gesture's speed when it ends.
    scroll_history: egui::util::History<egui::Vec2>,
    /// Where the gesture has scrolled to so far, for the history.
    scroll_accum: egui::Vec2,
    /// The speed still carrying the page after the fingers lifted.
    glide: Option<egui::Vec2>,
    /// Where the pointer was when the glide started.
    glide_at: Option<egui::Pos2>,
    /// Input time of the last scroll event, used to detect the end of a
    /// gesture.
    scroll_last_event: Option<f64>,
    /// The platform says when fingers touch and lift (Wayland does, X11
    /// does not), so a pause with fingers resting is not taken for a lift.
    scroll_lift_announced: bool,
    autoscroll: crate::autoscroll::Autoscroll,
    /// Whether the desktop asks for less motion.
    motion: crate::motion::Motion,
    /// How each table is sorted, per page, for as long as the app runs.
    /// The rows picked out in a track table, and the page they belong to.
    /// One table at a time: picking rows on another page replaces it.
    /// The page it belongs to, what that page's list looked like when the
    /// rows were picked, and the rows.
    pub selection: Option<(Page, String, RowSelection)>,
    /// Which of its page's items each row of the last table drawn showed.
    pub drawn_rows: Option<(Page, std::sync::Arc<[usize]>)>,
    /// Whether something acts on the rows on screen, which then stay as they
    /// are until it is done.
    rows_held: bool,
    pub table_sorts: HashMap<Page, TableSort>,
    /// User ids resolved to display names; `None` while unknown, so an id
    /// is asked about only once per run.
    pub user_names: HashMap<String, Option<String>>,
    pub user_names_revision: u64,
    /// Context URIs most recently played, newest first: the sidebar's
    /// order. Kept with the session, so it survives a restart.
    pub recent_contexts: Vec<String>,
    /// What was playing when the app last closed, to resume from cold.
    pub resume_context: Option<String>,
    pub resume_track: Option<String>,
    pub resume_position_ms: u32,
    /// The context row the remembered track was playing over, when it was
    /// a song queued by hand (rule 3). `None` means the remembered track
    /// *is* the album's row, which is the ordinary case.
    pub resume_context_track: Option<String>,
    /// Manually queued songs restored with the remembered track. Rule 9:
    /// they are handed back to the engine with the play that resumes it.
    pub resume_queue: Vec<String>,
    /// What the engine says it is playing from, and how far the album has
    /// got: the truth an assumed context is checked against, and what the
    /// session file remembers so a restart can put the album back.
    local_context: Option<String>,
    local_context_at: Option<String>,
    /// The songs queued by hand, oldest first, as the engine last reported
    /// them. This is what the session file keeps; the panel's own split
    /// comes from `queued_len`.
    pub manual_queue: Vec<String>,
    /// Add to queue clicks in the last moment, to tell a double-click from two
    /// asks (rule 2). The engine has already been told about all of them.
    queue_add_clicks: Vec<(String, Instant)>,
    /// A newer release than this build, once GitHub has said so.
    pub update: Option<crate::updates::Release>,
    last_update_check: Option<Instant>,
    pub update_checking: bool,
    /// Winamp window state and active skin.
    pub winamp: crate::winamp::WinampState,
    pub player_bar_analyser: crate::vis::WideAnalyser,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScrollAxis {
    Horizontal,
    Vertical,
}

/// A trackpad gesture that pauses this long, in seconds, has ended; the
/// next movement picks its axis afresh.
const SCROLL_GESTURE_GAP: f64 = 0.15;

/// How far short Linux trackpad deltas land of what other players scroll.
const TRACKPAD_SCALE: f32 = 1.8;

/// The glide's exponential decay time, in seconds; the speed below which a
/// lift starts no glide; and the speed at which a glide stops, points per
/// second.
/// How many plays the Home shelf asks for: it shows sixteen cards.
const HOME_RECENTS: u32 = 50;
/// How many plays the Recents tab asks for at a time. The server's
/// endpoint limit is fifty. A shorter page marks the end.
const RECENTS_PAGE: u32 = 50;

const GLIDE_DECAY: f32 = 0.35;
const GLIDE_START: f32 = 120.0;
const GLIDE_STOP: f32 = 40.0;
/// How long fingers may rest on the pad before lifting and still glide,
/// in seconds: the span the release speed is measured over.
const GLIDE_REST: f64 = 0.1;
/// How far the pointer may drift, in points, before it ends a glide: room for
/// a hand resting on a mouse, not enough to reach another pane unnoticed.
const GLIDE_DRIFT: f32 = 8.0;

impl App {
    pub fn new(waker: &Waker, dirs: AppDirs, settings: Settings, options: AppOptions) -> Self {
        let milkdrop_backdrop = settings.lyrics_milkdrop;
        let plays = crate::history::History::load(&dirs.history_file());
        let tap = crate::vis::AudioTap::new();
        let eq = crate::eq::shared();
        if let Ok(mut shared) = eq.lock() {
            *shared = eq_settings(&settings);
        }
        let audio_cache = audio_cache(&dirs, &settings);
        let engine_config = engine_config(
            &settings,
            std::sync::Arc::clone(&tap),
            std::sync::Arc::clone(&eq),
            audio_cache.clone(),
        );
        let backend = Backend::spawn(dirs.clone(), engine_config, waker.clone());
        let session = SessionState::load(&dirs.session_file());
        let wake = waker.clone();
        let media_controls = options
            .media_controls
            .then(|| MediaService::spawn(move || wake.wake()));
        #[cfg(target_os = "linux")]
        let system_appearance = {
            let wake = waker.clone();
            options
                .media_controls
                .then(|| crate::appearance::SystemAppearance::spawn(move || wake.wake()))
        };
        #[cfg(target_os = "macos")]
        let media_controls = {
            let mut media_controls = media_controls;
            if let (Some(controls), Some(track)) =
                (&mut media_controls, session.last_track.as_deref())
            {
                controls.claim_resume(track, session.last_position_ms);
            }
            media_controls
        };
        let wake = waker.clone();
        let tray = options
            .tray
            .then(|| TrayService::spawn(move || wake.wake()))
            .flatten();
        let power = if options.media_controls {
            let wake = waker.clone();
            crate::power::Power::spawn(move || wake.wake())
        } else {
            crate::power::Power::fixed(crate::power::Conditions::default())
        };

        let first_page = session
            .last_page
            .as_deref()
            .and_then(Page::decode)
            .filter(|page| !matches!(page, Page::Settings | Page::Queue))
            .unwrap_or(Page::Home);
        // The chosen palette file's colours from the last run, so even the
        // first frame wears them while the folder is read again.
        let palette = settings.cached_palette().unwrap_or_else(Palette::dark);

        let mut app = Self {
            dirs,
            settings,
            settings_dirty: false,
            last_settings_save: Instant::now(),
            backend,
            media_controls,
            #[cfg(target_os = "linux")]
            system_appearance,
            media_art: None,
            tray,
            tray_wait: None,
            #[cfg(target_os = "macos")]
            hidden_start: false,
            autostart: crate::autostart::Registration::default(),
            autostart_live: false,
            power,
            follows_reachability: cfg!(target_os = "macos"),
            network_online: true,
            playback_activity: None,
            keep_awake: None,
            budget: crate::power::Budget::default(),
            screen_hz: 0,
            #[cfg(target_os = "macos")]
            dock_icon_shown: None,
            window_hidden: false,
            hide_intent: false,
            wants_show: false,
            switch_intent: false,
            control_commands: None,
            control_now_playing: None,
            notch: {
                let wake = waker.clone();
                crate::notch::NotchLink::new(move || wake.wake())
            },
            offline: false,
            palette,
            window_level_supported: true,
            taskbar_hiding_supported: cfg!(windows),
            applied_dark: None,
            custom_themes: theme::custom::Catalog::default(),
            waker: waker.clone(),
            auth: AuthStatus::Starting,
            navidrome: false,
            user: None,
            local_ready: false,
            local_playback: LocalPlayback::Unavailable,
            local: LocalState::default(),
            session_dirty: false,
            last_session_save: Instant::now(),
            winamp_level_reassert: 0,
            page_scroll: None,
            restore_scroll: None,
            // Filled in below, from what the last session left (rule 9).
            queue: Queue::default(),
            queued_len: 0,
            queue_is_live: false,
            queue_names: HashMap::new(),
            window_title: String::new(),
            library: Library::default(),
            home: HomeData::default(),
            plays,
            files: crate::file_writer::FileWriter::new(),
            listening: None,
            recents: crate::model::CursorList::default(),
            recents_view: std::sync::Arc::from([]),
            recents_generation: 0,
            queue_tab: session
                .queue_tab
                .as_deref()
                .and_then(QueueTab::decode)
                .unwrap_or_default(),
            search: SearchState::default(),
            playlist_pages: HashMap::new(),
            playlist_edits: HashMap::new(),
            song_playlists_uri: String::new(),
            song_playlists: HashMap::new(),
            awaited_covers: playlist_cover::AwaitedCovers::default(),
            load_generation: 0,
            album_pages: HashMap::new(),
            artist_pages: HashMap::new(),
            radio_pages: HashMap::new(),
            track_cache: HashMap::new(),
            track_requests: HashSet::new(),
            page_used: HashMap::new(),
            track_used: HashMap::new(),
            table_rows: HashMap::new(),
            liked_count: None,
            liked_outdated: false,
            history: vec![first_page],
            history_index: 0,
            saved: HashMap::new(),
            saved_pending: HashMap::new(),
            accents: HashMap::new(),
            art_palettes: HashMap::new(),
            accent_pending: HashSet::new(),
            accent_missing: HashSet::new(),
            accent_failed: HashMap::new(),
            dialog: None,
            show_queue_panel: session.queue_open.unwrap_or(false),
            show_lyrics_panel: false,
            show_listeners_panel: false,
            listeners: Loadable::NotLoaded,
            listeners_in_flight: false,
            listeners_fetched_at: None,
            listeners_generation: 0,
            played_here: Vec::new(),
            lyrics_fullscreen: None,
            lyrics_fullscreen_seen: false,
            lyrics_fullscreen_restoring: None,
            lyrics_restore_maximized: false,
            lyrics_backdrop: Default::default(),
            softened_covers: Default::default(),
            lyrics_uri: None,
            lyrics_retries: 0,
            lyrics_retry_at: None,
            lyrics: Loadable::NotLoaded,
            lyrics_following: true,
            lyrics_line_shown: None,
            toasts: Vec::new(),
            actions: Vec::new(),
            volume_before_mute: None,
            pending_play_keys: Vec::new(),
            pending_play_at: None,
            queued_play: None,
            play_search_serial: 0,
            local_list: None,
            seek_preview: None,
            volume_preview: None,
            session_window_size: session.window_size,
            session_lyrics_fullscreen_from: session.lyrics_fullscreen_from,
            session_window_pos: session.window_pos,
            last_window_size: None,
            dialog_rect: None,
            last_window_pos: None,
            milkdrop_pos: session.milkdrop_pos,
            #[cfg(feature = "milkdrop")]
            milkdrop_host: None,
            #[cfg(feature = "milkdrop")]
            milkdrop_pane: None,
            milkdrop_backdrop,
            skin_return: false,
            lyrics_after_switch: false,
            keep_skin: false,
            immersive: None,
            last_eviction: Instant::now(),
            frame_now: None,
            sign_in_url: None,
            server: String::new(),
            server_user: String::new(),
            server_password: String::new(),
            server_headers: String::new(),
            server_headers_open: false,
            account_id: None,
            audio_cache,
            storage_usage: crate::storage::Usage::default(),
            clearing_audio_cache: false,
            pending_local_volume: None,
            held_seek: None,
            optimistic_playing: None,
            intent_track: None,
            played_row: None,
            shuffle_wanted: session.shuffle_on,
            repeat_wanted: RepeatMode::from_api(&session.repeat),
            shuffle_set_at: None,
            assumed_context: None,
            last_now_playing_uri: None,
            playlist_busy: false,
            quit_requested: false,
            scroll_lock: None,
            scroll_from_trackpad: false,
            scroll_history: egui::util::History::new(2..16, 0.1),
            scroll_accum: egui::Vec2::ZERO,
            glide: None,
            glide_at: None,
            scroll_last_event: None,
            scroll_lift_announced: false,
            autoscroll: crate::autoscroll::Autoscroll::default(),
            motion: crate::motion::Motion::default(),
            selection: None,
            drawn_rows: None,
            rows_held: false,
            table_sorts: session
                .sorts
                .iter()
                .filter_map(|(page, sort)| Some((Page::decode(page)?, *sort)))
                .collect(),
            user_names: HashMap::new(),
            user_names_revision: 0,
            recent_contexts: session.recent_contexts.clone(),
            resume_context: session.last_context.clone(),
            resume_track: session.last_track.clone(),
            resume_position_ms: session.last_position_ms,
            resume_context_track: session.last_context_track.clone(),
            resume_queue: session.last_added_queue.clone(),
            local_context: None,
            local_context_at: None,
            manual_queue: Vec::new(),
            queue_add_clicks: Vec::new(),
            update: None,
            last_update_check: None,
            update_checking: false,
            winamp: crate::winamp::WinampState::new(session.winamp_pos, tap, eq),
            player_bar_analyser: crate::vis::WideAnalyser::default(),
        };
        app.local.volume = app.settings.volume;
        // The queue as it was at close, shown until something plays; then
        // the engine's is the queue (rule 9).
        if session.last_track.is_some() {
            app.set_remembered_queue(session.last_queue_rows, session.last_added_queue.len());
        }
        // What was played here is on disk and needs nothing from the
        // network, so the tab has rows before the server has answered.
        app.rebuild_recents();
        app
    }

    /// Watches the queue control clients fill and keeps the now-playing
    /// snapshot they read fresh.
    pub fn set_remote_control(&mut self, guard: &crate::single_instance::Guard) {
        self.control_commands = Some(guard.commands());
        self.control_now_playing = Some(guard.now_playing_slot());
    }

    /// Settles the mode the main window opens in, on what eframe is about to
    /// make it from. The mini player's window has no mode to settle.
    ///
    /// eframe restores the full screen fullscreen lyrics left behind when the
    /// app closed in them, without the lyrics. The mode they came from is
    /// known. Otherwise, away from macOS's full-screen button, it was an
    /// ordinary window: on Windows only fullscreen lyrics make the main
    /// window full screen, and on Linux a compositor's would come back with
    /// no title bar and nothing in the app to leave it.
    ///
    /// Settled before the window exists, because macOS drops a request to
    /// leave full screen that comes while the window is still entering it.
    pub fn opening_mode(&mut self) -> Option<eframe::WindowBuilderHook> {
        // Fullscreen lyrics still on, in a window back from the tray, keep it.
        if self.settings.winamp_window || self.lyrics_fullscreen.is_some() {
            return None;
        }
        let lyrics_left = self.session_lyrics_fullscreen_from.take();
        Some(Box::new(move |window| match lyrics_left {
            _ if window.fullscreen != Some(true) => window,
            Some(mode) => window
                .with_fullscreen(mode.fullscreen)
                .with_maximized(mode.maximized),
            None => window.with_fullscreen(!STARTS_WINDOWED),
        }))
    }

    /// Per-window setup: fonts, icons, loaders, theme. Called every time a
    /// window is (re)created around this long-lived application state.
    pub fn attach(&mut self, ctx: &egui::Context) {
        theme::install(ctx);
        ctx.add_bytes_loader(std::sync::Arc::new(self.backend.art().clone()));
        ctx.add_image_loader(std::sync::Arc::new(self.backend.art().scaler()));
        // The covers the last window's egui held are gone with it.
        self.backend.art().forget_textures();
        ctx.set_theme(self.theme_preference());
        self.applied_dark = None;
        self.forget_skin_textures();
        #[cfg(target_os = "linux")]
        if self.settings.winamp_window {
            crate::hyprland::bare_skin_windows();
        } else {
            crate::hyprland::keep_borders();
        }
        self.window_hidden = false;
        self.hide_intent = false;
        self.wants_show = false;
        self.switch_intent = false;
        self.winamp_level_reassert = 0;
        // egui's memory went with the last window, the scroll position with it.
        self.restore_scroll = self.page_scroll.clone();
        // Nothing of the notch card's is carried from one event loop into
        // the next; the next pass makes a fresh one if it is still wanted.
        crate::notch::shutdown();
        // A new window starts titled "Fastsonic"; name the playing song
        // again rather than trust what the replaced window was told.
        self.window_title.clear();
        // Each window applies the Dock setting again on its first pass.
        #[cfg(target_os = "macos")]
        {
            self.dock_icon_shown = None;
        }
        // A window is here, so a start in the tray's wait for a panel is over.
        self.tray_wait = None;
        #[cfg(target_os = "macos")]
        let hidden_start = std::mem::take(&mut self.hidden_start);
        #[cfg(not(target_os = "macos"))]
        let hidden_start = false;
        if let Some(tray) = &mut self.tray {
            // A start in the menu bar leaves the app where the login put it,
            // in the background.
            tray.attach(!hidden_start);
        }
        if hidden_start {
            self.actions.push(Action::HideWindow);
        }
        if self.settings.winamp_window {
            // The mini player sizes itself; the big window's geometry
            // waits here for its return. eframe may have restored the big
            // window's fullscreen/maximized state before creating this one.
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
            if let Some(pos) = self.winamp.restore_pos
                && crate::window::can_restore(pos, ctx.pixels_per_point())
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(
                    pos[0], pos[1],
                )));
            }
            // Re-assert the on-top level over the
            // first frames, once the window is mapped, because the level set
            // at creation does not stick on X11.
            if self.settings.winamp_on_top && self.window_level_supported {
                self.winamp_level_reassert = 3;
            }
            return;
        }
        // A wheel notch scrolls as far as it does in Chrome: egui's 40
        // points a line is a third of that on Linux, and Windows follows the
        // system's lines a notch; a trackpad that reports points is
        // unaffected (#32).
        let step = crate::window::wheel_step();
        ctx.options_mut(|options| options.input_options.line_scroll_speed = step);
    }

    /// Gives the main window the size and place the session remembers, on
    /// its first pass, after the check that a monitor shows where eframe put
    /// it. A window closed in fullscreen lyrics starts from the corner of
    /// the screen it filled, which that check may move it out of.
    pub fn restore_geometry(&mut self, ctx: &egui::Context) {
        if self.settings.winamp_window {
            return;
        }
        // The session's geometry describes an ordinary window; applying it to
        // one that opened maximized or full screen would restore it down.
        let filling_the_screen =
            ctx.input(|input| crate::window::fills_the_screen(input.viewport()));
        if let Some(size) = self.session_window_size.take()
            && !filling_the_screen
            && let Some([width, height]) = crate::window::usable_size(size)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(width, height)));
        }
        // If the saved position is off-screen, leave the window where eframe put it.
        if let Some(pos) = self.session_window_pos.take()
            && !filling_the_screen
            && crate::window::can_restore(pos, ctx.pixels_per_point())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(
                pos[0], pos[1],
            )));
        }
    }

    /// The textures of the skin and its pane belong to the last window.
    fn forget_skin_textures(&mut self) {
        self.winamp.forget_textures();
        #[cfg(feature = "milkdrop")]
        if let Some(stream) = &mut self.milkdrop_pane {
            stream.forget_texture();
        }
    }

    /// The window is gone but the process stays: audio, the tray, and the
    /// media controls keep running until Show or Quit.
    pub fn window_gone(&mut self) {
        // The Winamp window went with it; it comes back where it was.
        self.winamp.remember_position();
        self.forget_skin_textures();
        self.window_hidden = true;
        self.hide_intent = false;
        self.wants_show = false;
        if let Some(tray) = &mut self.tray {
            tray.hidden();
        }
        crate::notch::shutdown();
    }

    /// Whether closing the window keeps the app in the tray rather than
    /// quitting.
    pub fn hides_to_tray(&self) -> bool {
        self.tray.as_ref().is_some_and(TrayService::is_shown)
            && self.settings.keep_playing_in_background
    }

    /// A start at login in the tray (`--start-hidden`). Without a tray, or
    /// with "Keep music playing when the window closes" off, closing the
    /// window would quit, so nothing could bring a hidden one back: the
    /// window opens instead, and the answer is `false`.
    ///
    /// On Linux and Windows the app then runs without a window from the
    /// start, and a tray no panel shows yet gets `TRAY_WAIT` to appear.
    /// macOS needs a window to launch the app at all, so the first one is
    /// made unseen and closes itself to the menu bar on its first pass.
    pub fn start_hidden(&mut self) -> bool {
        if self.tray.is_none() || !self.settings.keep_playing_in_background {
            log::info!("starting with the window: nothing would keep Fastsonic in the tray");
            return false;
        }
        self.begin_hidden_start(Instant::now());
        true
    }

    fn begin_hidden_start(&mut self, now: Instant) {
        #[cfg(target_os = "macos")]
        {
            self.hidden_start = true;
        }
        #[cfg(not(target_os = "macos"))]
        {
            self.window_hidden = true;
        }
        if !self.tray.as_ref().is_some_and(TrayService::is_shown) {
            self.tray_wait = Some(now + TRAY_WAIT);
        }
    }

    /// Whether the first window is the unseen one a start in the menu bar
    /// launches the app with (macOS).
    pub fn starts_hidden(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.hidden_start
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    /// Ends a start in the tray's wait for a panel: a panel showing the
    /// tray item keeps the window hidden, and none by the deadline shows
    /// it.
    fn check_tray_wait(&mut self, now: Instant, tray_shown: bool) {
        let Some(deadline) = self.tray_wait else {
            return;
        };
        if tray_shown {
            self.tray_wait = None;
        } else if now >= deadline {
            log::info!("no panel showed the tray item; showing the window");
            self.tray_wait = None;
            self.wants_show = true;
        }
    }

    /// Reads and changes the real login registration from now on, starting
    /// with a read for the Settings row; the answer comes from the
    /// backend's runtime.
    pub fn use_login_registration(&mut self) {
        self.autostart_live = true;
        self.refresh_autostart();
    }

    /// Reads the login registration again, so a change made in the system's
    /// own settings shows, unless a change of ours is on its way.
    pub fn refresh_autostart(&mut self) {
        let request = self.autostart.read();
        self.send_autostart(request);
    }

    fn send_autostart(&mut self, request: Option<crate::autostart::Request>) {
        if let Some(request) = request
            && self.autostart_live
        {
            self.backend.send(Command::Autostart(request));
        }
    }

    /// Takes the registration's answer, then sends the person's newer pick
    /// if one came while it was on its way.
    fn on_autostart(
        &mut self,
        request: crate::autostart::Request,
        result: Result<crate::autostart::State, String>,
    ) {
        let answered = self.autostart.answered(request, result);
        if let Some(error) = answered.failed {
            log::warn!("couldn't change how Fastsonic starts at login: {error}");
            self.toast_error("Couldn't change how Fastsonic starts with your computer.");
        }
        self.send_autostart(answered.next);
    }

    // ---- derived state -----------------------------------------------------

    pub fn page(&self) -> &Page {
        &self.history[self.history_index]
    }

    pub fn is_connected(&self) -> bool {
        matches!(self.auth, AuthStatus::Connected { .. })
    }

    pub fn user_id(&self) -> Option<&str> {
        self.user.as_ref().map(|user| user.id.as_str())
    }

    pub fn is_saved(&self, uri: &str) -> Option<bool> {
        self.saved.get(uri).copied()
    }

    /// Context shown as playing, including pending local play requests.
    pub fn playing_context_uri(&self) -> Option<String> {
        let live = self.local_context.clone();
        if let Some(assumed) = &self.assumed_context {
            let held = assumed.at.elapsed() < ASSUMED_CONTEXT_HOLD;
            // A filtered or sorted context plays as plain tracks and will not
            // report a context URI. Keep the assumed URI unless contradicted.
            let contradicted = live.as_deref().is_some_and(|uri| uri != assumed.uri);
            if held || (!contradicted && self.believed_playing()) {
                return (!assumed.uri.is_empty()).then(|| assumed.uri.clone());
            }
        }
        live
    }

    /// The row the album is on under `playing`, when there is one to
    /// remember: a song queued by hand plays over the album and leaves it
    /// where it was (rule 3), and rule 9's restore needs the place as well
    /// as the song.
    ///
    /// `None` unless the engine's queue and the player agree on what is
    /// playing — a snapshot published for the track before this one would
    /// otherwise remember the album a row behind — and `None` when the
    /// album's row is the song playing, which is the ordinary case and
    /// needs nothing remembered.
    fn context_row_under(&self, playing: &str) -> Option<String> {
        let current = self
            .queue
            .currently_playing
            .as_ref()
            .map(|item| item.uri().to_string())?;
        if current != playing {
            return None;
        }
        self.local_context_at.clone().filter(|at| at != playing)
    }

    /// Track shown as current, including a recent unconfirmed play request.
    pub fn current_track_uri(&self) -> Option<String> {
        if let Some((uri, at)) = &self.intent_track
            && at.elapsed() < PLAYBACK_HOLD
        {
            return Some(uri.clone());
        }
        self.now_playing().map(|now| now.uri)
    }

    /// Whether a row holding `uri` may show as the current song. A song
    /// started from a row marks that row alone in its own list; other copies
    /// of the song there are ordinary rows. Anywhere else, and once the
    /// remembered row no longer holds the song, every copy shows it, except
    /// in a playlist other than the one playing: the song is not playing
    /// from there (#1106).
    pub fn row_is_played_copy(&self, context: &RowContext, index: usize, uri: &str) -> bool {
        if let RowContext::Context { uri: list_uri, .. }
        | RowContext::View {
            context_uri: list_uri,
            ..
        } = context
            && util::uri_kind(list_uri) == Some("playlist")
            && self
                .playing_context_uri()
                .is_some_and(|playing| playing != *list_uri)
        {
            return false;
        }
        let Some(played) = self.played_row.as_ref().filter(|played| played.uri == uri) else {
            return true;
        };
        let applies = match context {
            RowContext::Context {
                uri: context_uri, ..
            } => {
                !played.view
                    && played.context == *context_uri
                    && self.context_row_holds(context_uri, played.index, uri) != Some(false)
            }
            RowContext::View {
                uris, context_uri, ..
            } => {
                played.view
                    && played.context == *context_uri
                    && uris
                        .get(played.index as usize)
                        .is_some_and(|held| held == uri)
            }
            RowContext::Uris(_) | RowContext::Queue => false,
        };
        !applies || played.index as usize == index
    }

    /// Whether the loaded playlist or Liked Songs row at `position` holds
    /// `uri`; `None` when that playlist row is not loaded or the context is
    /// neither. Liked Songs rows, and an artist's among them, move as songs
    /// are starred and unstarred elsewhere, and a row past the end has moved
    /// up: the list holds each song once, so marking every copy marks the one
    /// row.
    fn context_row_holds(&self, context_uri: &str, position: u32, uri: &str) -> Option<bool> {
        if context_uri == COLLECTION_URI {
            let row = self.library.liked.items.get(position as usize);
            return Some(row.is_some_and(|row| row.track.uri == uri));
        }
        if let Some(artist) = convert::id_of(context_uri, Kind::ArtistLiked) {
            let row = self.liked_songs_by(artist).nth(position as usize);
            return Some(row.is_some_and(|row| row.track.uri == uri));
        }
        let id = convert::id_of(context_uri, Kind::Playlist)?;
        let row = self
            .playlist_pages
            .get(id)?
            .items
            .items
            .get(position as usize)?;
        Some(row.playable().is_some_and(|item| item.uri() == uri))
    }

    /// The position to start a playlist row at, when its song sits in the
    /// loaded rows more than once: named by song alone, the engine starts
    /// the first copy. The rows are the playlist's entries in the server's
    /// order, so a row's index is its position there, and the engine checks
    /// that the position still holds the song before it starts there.
    fn repeated_row_position(&self, context_uri: &str, uri: &str, index: u32) -> Option<u32> {
        let id = convert::id_of(context_uri, Kind::Playlist)?;
        let rows = &self.playlist_pages.get(id)?.items.items;
        let holds = |row: &crate::api::models::PlaylistItem| {
            row.playable().is_some_and(|item| item.uri() == uri)
        };
        let repeated = rows.iter().filter(|row| holds(row)).count() > 1;
        (repeated && rows.get(index as usize).is_some_and(holds)).then_some(index)
    }

    /// Playback state shown by the UI, including a recent local request.
    pub fn believed_playing(&self) -> bool {
        if let Some((playing, at)) = self.optimistic_playing
            && at.elapsed() < PLAYBACK_HOLD
        {
            return playing;
        }
        self.now_playing().is_some_and(|now| now.playing)
    }

    pub fn playing_context_shuffle(&self) -> bool {
        self.shuffle_wanted
    }

    /// Where the playing songs come from, for the queue's header. A context
    /// whose details have not loaded is still named by kind and can open.
    pub fn playing_from(&self) -> Option<PlayingFrom> {
        let context = self.playing_context_uri()?;
        if context == COLLECTION_URI {
            return Some(PlayingFrom {
                name: "Liked Songs".into(),
                page: Page::LikedSongs,
            });
        }
        if let Some(artist) = convert::id_of(&context, Kind::ArtistLiked) {
            return Some(PlayingFrom {
                name: self.liked_title_by(artist),
                page: Page::ArtistLikedSongs(artist.into()),
            });
        }
        if let Some(seed) = convert::radio_seed(&context) {
            return Some(PlayingFrom {
                name: self.radio_name(&seed).unwrap_or_else(|| "Radio".into()),
                page: Page::Radio(seed),
            });
        }
        let kind = util::uri_kind(&context)?;
        let id = util::uri_id(&context)?.to_string();
        let (name, page) = match kind {
            "playlist" => {
                let name = self
                    .library
                    .playlists
                    .get()
                    .and_then(|list| list.iter().find(|playlist| playlist.id == id))
                    .map(|playlist| playlist.name.clone())
                    .or_else(|| {
                        self.playlist_pages
                            .get(&id)
                            .and_then(|page| page.playlist.get())
                            .map(|playlist| playlist.name.clone())
                    })
                    .unwrap_or_else(|| "Playlist".into());
                (name, Page::Playlist(id))
            }
            "album" => {
                let name = self
                    .album_pages
                    .get(&id)
                    .and_then(|page| page.album.get())
                    .map(|album| album.name.clone())
                    .or_else(|| {
                        self.now_playing()
                            .filter(|now| now.album_id.as_deref() == Some(id.as_str()))
                            .map(|now| now.album_name)
                    })
                    .unwrap_or_else(|| "Album".into());
                (name, Page::Album(id))
            }
            "artist" => {
                let name = self
                    .artist_pages
                    .get(&id)
                    .and_then(|page| page.artist.get())
                    .map(|artist| artist.name.clone())
                    .or_else(|| {
                        self.now_playing().and_then(|now| {
                            now.artists
                                .into_iter()
                                .find(|artist| artist.id.as_deref() == Some(id.as_str()))
                                .map(|artist| artist.name)
                        })
                    })
                    .unwrap_or_else(|| "Artist".into());
                (name, Page::Artist(id))
            }
            _ => return None,
        };
        Some(PlayingFrom { name, page })
    }

    /// Current item for menus, using cached track details when available.
    pub fn now_playing_item(&self) -> Option<PlayableItem> {
        let now = self.now_playing()?;
        if let Some(track) = now.id.as_deref().and_then(|id| self.track_cache.get(id)) {
            return Some(PlayableItem::Track(track.clone()));
        }
        // The album and art go along, so a playlist row added from the
        // player bar shows them before the server returns the song.
        let images = [(&now.art_small, 64), (&now.art_url, 640)]
            .into_iter()
            .filter_map(|(url, width)| {
                Some(Image {
                    url: url.clone()?,
                    width: Some(width),
                    height: Some(width),
                })
            })
            .collect();
        Some(PlayableItem::Track(Track {
            id: now.id.clone(),
            uri: now.uri.clone(),
            name: now.title.clone(),
            artists: now.artists.clone(),
            album: Some(Album {
                uri: now
                    .album_id
                    .as_deref()
                    .map(crate::api::subsonic::convert::album_uri)
                    .unwrap_or_default(),
                id: now.album_id.clone().unwrap_or_default(),
                name: now.album_name.clone(),
                images,
                ..Album::default()
            }),
            duration_ms: now.duration_ms,
            ..Track::default()
        }))
    }

    pub fn now_playing(&self) -> Option<NowPlaying> {
        if let Some(now) = &self.frame_now {
            return Some(now.clone());
        }
        self.now_playing_live().or_else(|| self.resume_preview())
    }

    fn refresh_frame_now(&mut self) {
        self.frame_now = self.now_playing_live().or_else(|| self.resume_preview());
    }

    /// What a device is actually playing, here or elsewhere.
    fn now_playing_live(&self) -> Option<NowPlaying> {
        if self.local.is_active() {
            let track = self.local.track.as_ref()?;
            let cached = track
                .uri
                .rsplit(':')
                .next()
                .and_then(|id| self.track_cache.get(id));
            let artists = cached
                .map(|cached| cached.artists.clone())
                .unwrap_or_else(|| {
                    track
                        .artists
                        .iter()
                        .map(|name| ArtistRef {
                            id: None,
                            name: name.clone(),
                            uri: None,
                        })
                        .collect()
                });
            let playing = match self.optimistic_playing {
                Some((playing, at)) if at.elapsed() < PLAYBACK_HOLD => playing,
                _ => self.local.playback == Playback::Playing,
            };
            return Some(NowPlaying {
                uri: track.uri.clone(),
                id: util::uri_id(&track.uri).map(str::to_string),
                title: track.title.clone(),
                subtitle: track.artist_names(),
                artists,
                album_name: track.album.clone(),
                album_id: cached.and_then(Track::album_id),
                art_url: track.art_url.clone(),
                art_small: track
                    .art_small_url
                    .clone()
                    .or_else(|| track.art_url.clone()),
                duration_ms: track.duration_ms,
                position_ms: self.shown_position(track.duration_ms),
                playing,
                loading: self.local.playback == Playback::Loading,
                shuffle: self.shuffle_wanted,
                repeat: self.local.repeat,
                volume_percent: volume_to_percent(self.local.volume),
                can_control: true,
                resuming: false,
            });
        }
        None
    }

    /// Where the song is, as far as the interface can tell: the place a seek
    /// asked for until the engine has carried it out, and the engine's own
    /// report otherwise.
    fn shown_position(&self, duration_ms: u32) -> u32 {
        match &self.held_seek {
            Some(held) if held.at.elapsed() < PLAYBACK_HOLD => {
                let since = if self.local.playback == Playback::Playing {
                    held.at.elapsed().as_millis() as u32
                } else {
                    0
                };
                held.position_ms
                    .saturating_add(since)
                    .min(duration_ms.max(held.position_ms))
            }
            _ => self.local.position_now(),
        }
    }

    /// Lets go of a held seek once the engine has answered every one asked
    /// for, or has moved on to something the seek no longer applies to.
    fn settle_held_seek(&mut self, state: &LocalState) {
        let Some(held) = &mut self.held_seek else {
            return;
        };
        let answered = state.seek_sequence.wrapping_sub(self.local.seek_sequence);
        held.unanswered = held.unanswered.saturating_sub(answered);
        let uri = |state: &LocalState| state.track.as_ref().map(|track| track.uri.clone());
        let moved_on = state.track_sequence != self.local.track_sequence
            || uri(state) != uri(&self.local)
            || state.playback == Playback::Stopped
            || state.error.is_some();
        if held.unanswered == 0 || moved_on || held.at.elapsed() >= PLAYBACK_HOLD {
            self.held_seek = None;
        }
    }

    /// Last session's track, shown paused when no device is playing, and as
    /// playing while the play that resumes it waits for the engine.
    fn resume_preview(&self) -> Option<NowPlaying> {
        let uri = self.resume_track.as_deref()?;
        let track = self.track_cache.get(util::uri_id(uri)?)?;
        Some(NowPlaying {
            uri: uri.to_string(),
            id: track.id.clone(),
            title: track.name.clone(),
            subtitle: track.artist_names(),
            artists: track.artists.clone(),
            album_name: track
                .album
                .as_ref()
                .map(|album| album.name.clone())
                .unwrap_or_default(),
            album_id: track.album_id(),
            art_url: track.image(640).map(str::to_string),
            art_small: track.image(64).map(str::to_string),
            duration_ms: track.duration_ms,
            position_ms: self.resume_position_ms.min(track.duration_ms),
            playing: self.held_play_starts_with(uri),
            loading: false,
            shuffle: self.shuffle_wanted,
            repeat: self.local_repeat(),
            volume_percent: volume_to_percent(self.local.volume),
            can_control: true,
            resuming: true,
        })
    }

    /// The play request for `key` (a context or track URI) is still waiting
    /// for the backend to react.
    pub fn play_pending(&self, key: &str) -> bool {
        self.pending_fresh() && self.pending_play_keys.iter().any(|k| k == key)
    }

    pub fn set_user_name(&mut self, id: String, name: Option<String>) {
        if self.user_names.get(&id) != Some(&name) {
            self.user_names.insert(id, name);
            self.user_names_revision = self.user_names_revision.wrapping_add(1);
        }
    }

    pub fn any_play_pending(&self) -> bool {
        self.pending_fresh() && !self.pending_play_keys.is_empty()
    }

    /// Whether a play waits for the engine to connect.
    pub(crate) fn play_held(&self) -> bool {
        self.queued_play.is_some()
    }

    fn held_play_starts_with(&self, uri: &str) -> bool {
        self.play_held()
            && self
                .intent_track
                .as_ref()
                .is_some_and(|(intent, _)| intent == uri)
    }

    /// Whether there is something for Pause to stop: a song playing, or a
    /// play waiting for the engine, whichever song the player shows. Play
    /// has nothing to add to either.
    fn playing_or_held(&self) -> bool {
        self.play_held() || self.now_playing().is_some_and(|now| now.playing)
    }

    fn pending_fresh(&self) -> bool {
        // A request queued behind a connecting engine stays pending for as
        // long as the engine may take; an ordinary request times out fast.
        self.queued_play.is_some()
            || self
                .pending_play_at
                .is_some_and(|at| at.elapsed() < Duration::from_secs(8))
    }

    fn set_play_pending(&mut self, keys: Vec<String>) {
        self.pending_play_keys = keys;
        self.pending_play_at = Some(Instant::now());
    }

    fn clear_play_pending(&mut self) {
        self.pending_play_keys.clear();
        self.pending_play_at = None;
    }

    /// Drops a play still waiting for the engine, with what was shown for
    /// it, so nothing starts when the engine connects. Whether one waited.
    fn cancel_queued_play(&mut self) -> bool {
        if self.queued_play.take().is_none() {
            return false;
        }
        self.intent_track = None;
        self.assumed_context = None;
        self.clear_play_pending();
        true
    }

    /// The colour to tint the interface with, from the playing art.
    pub fn now_playing_tint(&self) -> Option<Color32> {
        if !self.settings.accent_from_art {
            return None;
        }
        let now = self.now_playing()?;
        let url = now.art_small.or(now.art_url)?;
        self.accents.get(&url).copied()
    }

    /// The playing art's colours, the accent first, for the visualizer.
    pub fn now_playing_palette(&self) -> Option<&[[u8; 3]]> {
        if !self.settings.accent_from_art {
            return None;
        }
        let now = self.now_playing()?;
        let url = now.art_small.or(now.art_url)?;
        self.art_palettes.get(&url).map(Vec::as_slice)
    }

    pub fn tint_for(&mut self, url: Option<&str>) -> Option<Color32> {
        let url = url?;
        if let Some(color) = self.accents.get(url) {
            return Some(*color);
        }
        // Pages ask every frame: a cover found to have no colour is not read
        // again, and one that could not be read waits before the next try,
        // longer each time, and is given up on after a few.
        if self.accent_missing.contains(url)
            || self.accent_failed.get(url).is_some_and(|failed| {
                failed.failures >= ACCENT_READS || Instant::now() < failed.retry_at
            })
        {
            return None;
        }
        if self.accent_pending.insert(url.to_string()) {
            self.backend.send(Command::Accent {
                url: url.to_string(),
            });
        }
        None
    }

    /// The colour of the cover that `url`'s took the place of, until its
    /// own is known.
    pub(crate) fn replaced_tint(&self, url: &str) -> Option<Color32> {
        if self.accent_missing.contains(url) {
            return None;
        }
        let replaced = self.backend.art().replaced_cover(url)?;
        self.accents.get(&replaced).copied()
    }

    /// How long until the next read of a cover whose colour could not be
    /// read is due, so a frame comes for it even while the window is idle.
    fn next_accent_retry(&self, now: Instant) -> Option<Duration> {
        self.accent_failed
            .values()
            .filter(|failed| failed.failures < ACCENT_READS && failed.retry_at > now)
            .map(|failed| failed.retry_at - now)
            .min()
    }

    /// The system says the network is back: covers that could not be read
    /// while it was gone can be read now.
    fn on_network_restored(&mut self) {
        self.accent_failed.clear();
    }

    /// A playlist as a list already on screen described it, for its page to
    /// show while its own details load.
    pub fn known_playlist(&self, id: &str) -> Option<&Playlist> {
        self.library
            .playlists
            .get()
            .and_then(|playlists| playlists.iter().find(|playlist| playlist.id == id))
            .or_else(|| {
                self.search
                    .results
                    .get()
                    .and_then(|results| results.playlists.as_ref())
                    .and_then(|playlists| playlists.items.iter().find(|playlist| playlist.id == id))
            })
    }

    /// An album as a list already on screen described it, or as one of its
    /// songs did, for its page to show while its own details load.
    pub fn known_album(&self, id: &str) -> Option<&Album> {
        self.library
            .albums
            .items
            .iter()
            .find(|saved| saved.album.id == id)
            .map(|saved| &saved.album)
            .or_else(|| {
                let results = self.search.results.get()?;
                results
                    .albums
                    .as_ref()
                    .and_then(|albums| listed_album(&albums.items, id))
                    .or_else(|| album_of(results.tracks.iter().flat_map(|page| &page.items), id))
            })
            .or_else(|| {
                [
                    &self.home.newest_albums,
                    &self.home.frequent_albums,
                    &self.home.random_albums,
                ]
                .into_iter()
                .find_map(|albums| albums.get().and_then(|albums| listed_album(albums, id)))
            })
            .or_else(|| {
                self.artist_pages.values().find_map(|page| {
                    page.albums
                        .values()
                        .find_map(|list| listed_album(&list.items, id))
                })
            })
            .or_else(|| {
                album_of(
                    self.library.liked.items.iter().map(|saved| &saved.track),
                    id,
                )
            })
            .or_else(|| {
                self.playlist_pages.values().find_map(|page| {
                    let tracks = page
                        .items
                        .items
                        .iter()
                        .filter_map(|item| match item.playable() {
                            Some(PlayableItem::Track(track)) => Some(track),
                            _ => None,
                        });
                    album_of(tracks, id)
                })
            })
            .or_else(|| {
                let played = self.home.recently_played.get()?;
                album_of(played.iter().map(|history| &history.track), id)
            })
            .or_else(|| {
                [&self.home.top_tracks, &self.home.top_songs]
                    .into_iter()
                    .find_map(|tracks| album_of(tracks.get()?, id))
            })
    }

    /// An artist as a list already on screen described them, for their page
    /// to show while its own details load.
    pub fn known_artist(&self, id: &str) -> Option<&Artist> {
        self.library
            .artists
            .items
            .iter()
            .find(|artist| artist.id == id)
            .or_else(|| {
                self.search
                    .results
                    .get()
                    .and_then(|results| results.artists.as_ref())
                    .and_then(|artists| artists.items.iter().find(|artist| artist.id == id))
            })
            .or_else(|| {
                self.home
                    .top_artists
                    .get()
                    .and_then(|artists| artists.iter().find(|artist| artist.id == id))
            })
            .or_else(|| {
                self.artist_pages.values().find_map(|page| {
                    page.related
                        .get()
                        .and_then(|artists| artists.iter().find(|artist| artist.id == id))
                })
            })
    }

    // ---- frame ---------------------------------------------------------------

    fn handle_events(&mut self) {
        let events = self.backend.poll();
        self.handle_backend_events(events);
    }

    fn handle_backend_events(&mut self, events: Vec<Event>) {
        for event in events {
            // Offline, as in demo mode, only colours read from cover art
            // and what the disk answers come through: the backend still
            // reads, clears and opens those there.
            if self.offline
                && !matches!(
                    event,
                    Event::PlaylistCoverChosen { .. }
                        | Event::Accent { .. }
                        | Event::StorageMeasured { .. }
                        | Event::AudioCacheCleared(_)
                        | Event::FolderNotOpened { .. }
                )
            {
                continue;
            }
            match event {
                Event::Auth(status) => self.handle_auth(status),
                Event::Playback(status) => self.handle_playback(status),
                Event::Local(state) => self.handle_local(*state),
                Event::Api(response) => self.handle_api(*response),
                Event::Accent { url, palette } => {
                    self.accent_pending.remove(&url);
                    match palette {
                        Ok(palette) => {
                            self.accent_failed.remove(&url);
                            if let Some(&color) = palette.first() {
                                let tint = self.palette.tint_from_art(color);
                                self.art_palettes.insert(url.clone(), palette);
                                self.accents.insert(url, tint);
                            } else {
                                self.accents.remove(&url);
                                self.accent_missing.insert(url);
                            }
                        }
                        Err(_) => {
                            let failed = self.accent_failed.entry(url).or_insert(AccentFailure {
                                failures: 0,
                                retry_at: Instant::now(),
                            });
                            failed.failures += 1;
                            failed.retry_at =
                                Instant::now() + ACCENT_RETRY * 2u32.pow(failed.failures - 1);
                        }
                    }
                }
                Event::Error(message) => self.toast_error(message),
                Event::Lyrics { uri, result } => {
                    if self.lyrics_uri.as_deref() == Some(uri.as_str()) {
                        self.lyrics = match result {
                            Ok(found) => Loadable::Loaded(found),
                            Err(error) => self.lyrics_failed(error, Instant::now()),
                        };
                    }
                }
                Event::PlaylistCache {
                    account_id,
                    id,
                    snapshot,
                    items,
                } => {
                    if self.account_id.as_deref() != Some(account_id.as_str()) {
                        continue;
                    }
                    // A heart changes without its playlist changing, so the
                    // saved ones only stand in for those not known yet.
                    for (uri, flag) in starred_flags(&items) {
                        self.saved.entry(uri).or_insert(flag);
                    }
                    self.load_generation += 1;
                    // Counted down from the top, where no list's own is.
                    let revision = u64::MAX - self.load_generation;
                    if let Some(page) = self.playlist_pages.get_mut(&id) {
                        page.pending_cache = Some(SavedPlaylist::new(snapshot, items, revision));
                    }
                    self.try_adopt_playlist_cache(&id);
                }
                Event::PlaylistCoverChosen { generation, result } => {
                    if let Some(editor) = self.playlist_editor(generation) {
                        editor.choosing = false;
                        match result {
                            Ok(Some(upload)) => {
                                editor.change = CoverChange::Upload(upload);
                                editor.error = None;
                            }
                            Ok(None) => {}
                            Err(error) => editor.error = Some(error),
                        }
                    }
                }
                Event::KnownServer {
                    navidrome,
                    server,
                    username,
                    headers,
                    account,
                } => {
                    self.navidrome = navidrome;
                    self.server = server;
                    self.server_user = username;
                    self.server_headers = headers.to_text();
                    self.account_id = Some(account);
                }
                Event::Queue(queue) => self.handle_queue(*queue),
                Event::Autostart { request, result } => self.on_autostart(request, result),
                Event::StorageMeasured { generation, sizes } => {
                    self.storage_usage
                        .measured(generation, sizes, Instant::now());
                }
                Event::AudioCacheCleared(result) => {
                    self.clearing_audio_cache = false;
                    self.storage_usage.invalidate();
                    match result {
                        Ok(bytes) => self.toast(format!(
                            "Cleared {} of audio",
                            crate::storage::format_bytes(bytes)
                        )),
                        Err(error) => {
                            self.toast_error(format!("Couldn't clear the audio cache: {error}"));
                        }
                    }
                }
                Event::FolderNotOpened { folder, error } => {
                    self.toast_error(format!("Couldn't open {}: {error}", folder.display()));
                }
                Event::UpdateChecked { manual, result } => {
                    self.update_checking = false;
                    match result {
                        Ok(Some(notice)) => {
                            if manual || self.update.as_ref() != Some(&notice) {
                                self.toast(format!("Fastsonic {} is available", notice.version));
                            }
                            self.update = Some(notice);
                        }
                        Ok(None) => {
                            self.update = None;
                            if manual {
                                self.toast("Fastsonic is up to date");
                            } else {
                                log::debug!("this is the newest release");
                            }
                        }
                        Err(error) if manual => {
                            self.toast_error(format!("Couldn't check for updates: {error}"));
                        }
                        Err(error) => {
                            log::debug!("could not check for a newer release: {error}");
                        }
                    }
                }
            }
        }
    }

    fn handle_auth(&mut self, status: AuthStatus) {
        match &status {
            AuthStatus::Connected { .. } => {
                self.sign_in_url = None;
                self.reset_data();
                self.load_playlists();
                self.ensure_loaded(self.page().clone());
            }
            AuthStatus::SignedOut => {
                self.navidrome = false;
                self.sign_in_url = None;
                self.user = None;
                self.local = LocalState::default();
                self.local_ready = false;
                self.local_playback = LocalPlayback::Unavailable;
                self.reset_data();
            }
            AuthStatus::Failed(message) => {
                self.sign_in_url = None;
                self.toast_error(message.clone());
            }
            _ => {}
        }
        self.auth = status;
    }

    fn handle_playback(&mut self, status: LocalPlayback) {
        match &status {
            LocalPlayback::Ready => {
                self.local_ready = true;
                // The engine starts at off. The saved mode goes ahead of any
                // play, so the first song already repeats as it did.
                let repeat = self.local_repeat();
                if repeat != RepeatMode::Off {
                    self.backend.player(PlayerCommand::Repeat(repeat));
                }
                self.replay_queued_play();
            }
            LocalPlayback::Unavailable => {
                self.local_ready = false;
            }
            LocalPlayback::Failed(message) => {
                self.local_ready = false;
                self.cancel_queued_play();
                self.toast_error(format!("Local playback: {message}"));
            }
            LocalPlayback::Connecting => {}
        }
        self.local_playback = status;
    }

    fn reset_data(&mut self) {
        if matches!(
            self.dialog,
            Some(Dialog::EditPlaylist(_) | Dialog::Palette { .. })
        ) {
            self.dialog = None;
        }
        self.library = Library {
            generation: self.library.generation + 1,
            playlists_generation: self.library.playlists_generation + 1,
            ..Library::default()
        };
        self.home = HomeData::default();
        self.playlist_pages.clear();
        self.playlist_edits.clear();
        self.song_playlists.clear();
        self.awaited_covers = playlist_cover::AwaitedCovers::default();
        self.album_pages.clear();
        self.artist_pages.clear();
        self.radio_pages.clear();
        self.saved.clear();
        self.saved_pending.clear();
        self.queue = Queue::default();
        self.queued_len = 0;
        self.queue_is_live = false;
        self.queue_names.clear();
        self.manual_queue.clear();
        self.local_context = None;
        self.local_context_at = None;
        self.search.results = Loadable::NotLoaded;
        self.search.committed.clear();
        self.search.committed_run = None;
        self.search.typed_entry = None;
        self.search.more = None;
        self.search.more_error = None;
        self.table_rows.clear();
        self.liked_count = None;
        self.liked_outdated = false;
        self.page_used.clear();
        self.track_used.clear();
        // Who listens belongs to the account that asked; an answer still on
        // its way is dropped.
        self.listeners = Loadable::NotLoaded;
        self.listeners_in_flight = false;
        self.listeners_fetched_at = None;
        self.listeners_generation += 1;
        self.played_here.clear();
    }

    /// Drop table-row caches whose pages are gone, and cap what remains.
    pub fn retain_table_rows(&mut self, current: &Page) {
        const MAX_TABLE_ROW_CACHES: usize = 2;
        self.table_rows.retain(|page, _| {
            page == current
                || match page {
                    Page::Playlist(id) => self.playlist_pages.contains_key(id),
                    Page::Album(id) => self.album_pages.contains_key(id),
                    Page::Radio(seed) => self.radio_pages.contains_key(seed),
                    Page::ArtistLikedSongs(id) => self.artist_pages.contains_key(id),
                    Page::LikedSongs | Page::TopSongs => true,
                    _ => false,
                }
        });
        if self.table_rows.len() <= MAX_TABLE_ROW_CACHES {
            return;
        }
        let mut keep = HashSet::from([current.clone()]);
        if let Some(page) = self.history.get(self.history_index) {
            keep.insert(page.clone());
        }
        if self.history_index > 0
            && let Some(page) = self.history.get(self.history_index - 1)
        {
            keep.insert(page.clone());
        }
        self.table_rows.retain(|page, _| keep.contains(page));
        while self.table_rows.len() > MAX_TABLE_ROW_CACHES {
            let drop = self
                .table_rows
                .keys()
                .find(|page| *page != current)
                .cloned();
            match drop {
                Some(page) => {
                    self.table_rows.remove(&page);
                }
                None => break,
            }
        }
    }

    pub fn table_rows_retained_bytes(&self) -> usize {
        self.table_rows
            .values()
            .map(TableRowsCache::retained_bytes)
            .sum()
    }

    /// The engine's queue, in the vocabulary the queue panel reads.
    ///
    /// With no Connect there is nothing to reconcile against and nothing to
    /// poll: what the engine says is the queue *is* the queue. It answers a
    /// command on the audio thread before any request goes out, and the
    /// answer wakes the frame that draws it — which is rule 8, and why
    /// nothing here is optimistic.
    ///
    /// Demo mode publishes one of these itself, having no engine to run.
    pub(crate) fn handle_queue(&mut self, snapshot: crate::engine::QueueSnapshot) {
        self.queue = Queue {
            currently_playing: snapshot.current.as_ref().map(|row| self.queue_row(row)),
            queue: snapshot.rows().map(|row| self.queue_row(row)).collect(),
        };
        self.queued_len = snapshot.queued.len();
        self.queue_is_live = true;
        // What the engine is playing from, and where the album has got to
        // underneath a queued song. Nothing else knows either: the app can
        // assume a context, but only the engine holds one (rule 9).
        self.local_context = snapshot.context_uri.clone();
        self.local_context_at = snapshot.context_at.clone();
        // The queue carries the starred flag with each song, so the hearts
        // in the panel need no request of their own.
        let mut flags = starred_flags(&self.queue.queue);
        flags.extend(starred_flags(self.queue.currently_playing.iter()));
        self.note_saved(flags);
        let manual: Vec<String> = snapshot.queued.iter().map(|row| row.uri.clone()).collect();
        if manual != self.manual_queue {
            self.manual_queue = manual;
            self.session_dirty = true;
        }
        // A name is only owed while the row it belongs to has none — or
        // while the ask that carried it is new enough that this snapshot
        // may have been published before the engine had heard it.
        if !self.queue_names.is_empty() {
            let mut keep: std::collections::HashSet<String> = snapshot
                .queued
                .iter()
                .chain(snapshot.upcoming.iter())
                .filter(|row| row.track.is_none())
                .map(|row| row.uri.clone())
                .collect();
            keep.extend(
                self.queue_add_clicks
                    .iter()
                    .filter(|(_, at)| at.elapsed() < QUEUE_ADD_DEBOUNCE)
                    .map(|(uri, _)| uri.clone()),
            );
            self.queue_names.retain(|uri, _| keep.contains(uri));
        }
    }

    /// One queue row as a track. A row the engine has not been able to
    /// describe yet keeps the name the click that queued it knew, or the
    /// one a page already loaded knows, so that Add to queue shows a song
    /// rather than a blank line for the moment before the server answers.
    fn queue_row(&self, row: &crate::engine::QueueRow) -> PlayableItem {
        if row.track.is_some() {
            return queue_row_item(row);
        }
        if let Some(track) = util::uri_id(&row.uri).and_then(|id| self.track_cache.get(id)) {
            return PlayableItem::Track(track.clone());
        }
        PlayableItem::Track(Track {
            id: convert::id_of(&row.uri, Kind::Track).map(str::to_string),
            uri: row.uri.clone(),
            name: self.queue_names.get(&row.uri).cloned().unwrap_or_default(),
            ..Track::default()
        })
    }

    /// Signs in with what the form holds. The password goes to the backend
    /// once and is dropped here the moment it does; an empty one means "try
    /// the credential already stored", which is how a server that was
    /// unreachable at startup is retried. Extra headers that do not read as
    /// headers stop it here, with the password still in its box.
    fn sign_in(&mut self) {
        let headers = match ServerHeaders::parse(&self.server_headers).and_then(|headers| {
            crate::api::subsonic::headers::check_transport(&self.server, &headers)?;
            Ok(headers)
        }) {
            Ok(headers) => headers,
            Err(message) => {
                self.auth = AuthStatus::Failed(message);
                self.server_headers_open = true;
                return;
            }
        };
        let password = std::mem::take(&mut self.server_password);
        self.backend
            .send(Command::SignIn(Box::new(crate::backend::SignInRequest {
                server: self.server.trim().to_string(),
                username: self.server_user.trim().to_string(),
                password: (!password.is_empty()).then_some(password),
                headers,
            })));
    }

    /// What the engine says it is doing. Demo mode sends one of these too,
    /// for the same reason it publishes a queue.
    pub(crate) fn handle_local(&mut self, state: LocalState) {
        // Another start, the same song's included, is another play to count.
        if state.track_sequence != self.local.track_sequence {
            self.listening = None;
        }
        let track_changed = state.track != self.local.track;
        let reconnected = state.connected && !self.local.connected;
        if state.shuffle != self.local.shuffle
            && self
                .shuffle_set_at
                .is_none_or(|at| at.elapsed() > Duration::from_secs(5))
        {
            // Accept shuffle changes made by another client.
            self.shuffle_wanted = state.shuffle;
        }
        // The engine ends Repeat One when a song is chosen by hand. An
        // engine with no song has only its starting mode to say.
        if state.track.is_some() && state.repeat != self.repeat_wanted {
            self.repeat_wanted = state.repeat;
            self.session_dirty = true;
        }
        if state.playback != self.local.playback {
            self.optimistic_playing = None;
            if matches!(state.playback, Playback::Playing | Playback::Loading) {
                self.clear_play_pending();
            }
        }
        if state.track != self.local.track {
            self.clear_play_pending();
            if let (Some(track), Some((intent, _))) = (&state.track, &self.intent_track)
                && track.uri == *intent
            {
                // The engine confirmed the requested track.
                self.intent_track = None;
            }
        }
        self.settle_held_seek(&state);
        let held_volume = self.held_local_volume(state.volume);
        if held_volume.is_none() && state.volume != self.settings.volume {
            self.settings.volume = state.volume;
            self.settings_dirty = true;
        }
        if state.seek_sequence != self.local.seek_sequence
            && let Some(controls) = &self.media_controls
        {
            controls.seeked(state.position_ms);
        }
        if let Some(error) = &state.error
            && self.local.error.as_deref() != Some(error.as_str())
        {
            self.toast_error(error.clone());
        }
        self.local = state;
        if let Some(volume) = held_volume {
            self.local.volume = volume;
        }
        if track_changed {
            // The song carries its own starred flag, so the heart in the
            // player bar is answered by the song that just started.
            if let Some(track) = &self.local.track
                && let Some(flag) = track.starred
            {
                let uri = track.uri.clone();
                self.note_saved(vec![(uri, flag)]);
            }
            self.on_now_playing_changed();
        }
        if reconnected {
            self.replay_queued_play();
            // Retry names requested before the session connected.
            let unresolved: Vec<String> = self
                .user_names
                .iter()
                .filter(|(_, name)| name.is_none())
                .map(|(id, _)| id.clone())
                .collect();
            for id in &unresolved {
                self.user_names.remove(id);
            }
            self.request_user_names(unresolved);
        }
    }

    /// Loads details for the remembered track before playback starts.
    fn request_resume_track(&mut self) {
        if self.now_playing_live().is_some() {
            return;
        }
        let Some(uri) = self.resume_track.clone() else {
            return;
        };
        // Only a song has a song endpoint; anything else the preview skips.
        let Some(id) = convert::id_of(&uri, Kind::Track).map(str::to_string) else {
            return;
        };
        if self.track_cache.contains_key(&id) {
            self.track_used.insert(id, Instant::now());
            return;
        }
        if !self.track_requests.insert(id.clone()) {
            return;
        }
        self.backend.api(ApiRequest::Track { id });
    }

    /// Whether the player bar shows the remembered track without live playback.
    fn resume_only(&self) -> bool {
        self.resume_track.is_some() && self.now_playing_live().is_none()
    }

    /// Loads the remembered context so Previous and Next work before playback.
    fn ensure_resume_context_loaded(&mut self) {
        if !self.resume_only() {
            return;
        }
        let Some(context) = self.resume_context.clone() else {
            return;
        };
        if self.context_track_uris(&context).is_some() {
            return;
        }
        if let Some(page) = Page::decode(&Self::context_page(&context)) {
            self.ensure_loaded(page);
        }
    }

    /// Encodes a context as a value accepted by `Page::decode`.
    fn context_page(context_uri: &str) -> String {
        if context_uri.ends_with(":collection") {
            return "liked".to_owned();
        }
        match (util::uri_kind(context_uri), util::uri_id(context_uri)) {
            (Some(kind), Some(id)) => format!("{kind}:{id}"),
            _ => String::new(),
        }
    }

    /// Moves the paused remembered track within its context without playing.
    /// Returns `false` when the context is unavailable.
    fn step_resume(&mut self, forward: bool) -> bool {
        let Some(context) = self.resume_context.clone() else {
            return false;
        };
        let Some(uris) = self.context_track_uris(&context) else {
            return false;
        };
        let current = self.resume_track.clone().unwrap_or_default();
        let next = if self.shuffle_wanted && forward {
            // Preserve shuffle behavior before playback resumes.
            let choices: Vec<&String> = uris.iter().filter(|uri| **uri != current).collect();
            if choices.is_empty() {
                return false;
            }
            choices[rand::random_range(0..choices.len())].clone()
        } else {
            let Some(index) = uris.iter().position(|uri| *uri == current) else {
                return false;
            };
            let last = uris.len() - 1;
            let target = match (forward, index) {
                (true, i) if i == last => 0,
                (true, i) => i + 1,
                // As in the engine, the first song has none before it, so it
                // starts again, unless something repeats: that steps back to
                // the last, as Repeat All does.
                (false, 0) if self.repeat_wanted == RepeatMode::Off => 0,
                (false, 0) => last,
                (false, i) => i - 1,
            };
            uris[target].clone()
        };
        self.cache_track_from_context(&context, &next);
        self.resume_track = Some(next);
        // Another song chosen by hand, as the engine counts Next and
        // Previous: Repeat One becomes Repeat All.
        if self.repeat_wanted == RepeatMode::Track {
            self.repeat_wanted = RepeatMode::Context;
        }
        // The song stepped to is the context's own row, so the album is on
        // it: whatever queued song was remembered over the top of it has
        // been stepped past (rule 3).
        self.resume_context_track = None;
        self.resume_position_ms = 0;
        self.session_dirty = true;
        true
    }

    /// Caches track details from a loaded context for immediate display.
    fn cache_track_from_context(&mut self, context_uri: &str, uri: &str) {
        let Some(id) = util::uri_id(uri) else {
            return;
        };
        if self.track_cache.contains_key(id) {
            self.track_used.insert(id.to_owned(), Instant::now());
            return;
        }
        let found = if let Some(pid) = convert::id_of(context_uri, Kind::Playlist) {
            self.playlist_pages.get(pid).and_then(|page| {
                page.items
                    .items
                    .iter()
                    .find_map(|item| match item.playable() {
                        Some(PlayableItem::Track(track)) if track.uri == uri => Some(track.clone()),
                        _ => None,
                    })
            })
        } else if let Some(aid) = convert::id_of(context_uri, Kind::Album) {
            self.album_pages.get(aid).and_then(|page| {
                page.tracks
                    .items
                    .iter()
                    .find(|track| track.uri == uri)
                    .cloned()
            })
        } else if context_uri == COLLECTION_URI
            || convert::id_of(context_uri, Kind::ArtistLiked).is_some()
        {
            self.library
                .liked
                .items
                .iter()
                .find(|item| item.track.uri == uri)
                .map(|item| item.track.clone())
        } else {
            None
        };
        if let Some(track) = found {
            self.track_cache.insert(id.to_owned(), track);
            self.track_used.insert(id.to_owned(), Instant::now());
        }
    }

    fn on_now_playing_changed(&mut self) {
        let Some(now) = self.now_playing() else {
            return;
        };
        // Do not reset the saved position for a resume preview.
        if now.resuming {
            return;
        }
        if self.last_now_playing_uri.as_deref() == Some(now.uri.as_str()) {
            return;
        }
        // Rule 9: the songs owed to the queue go out with the play that
        // resumes the remembered track (`resume_last`). Anything else
        // playing first means the session was not resumed, and they are
        // owed to nobody — the engine's queue is the queue from here.
        if !self.resume_queue.is_empty() {
            self.resume_queue.clear();
            self.session_dirty = true;
        }
        self.last_now_playing_uri = Some(now.uri.clone());
        // A new track is a new resume point.
        self.session_dirty = true;
        self.resume_context = self.playing_context_uri();
        self.resume_track = Some(now.uri.clone());
        self.resume_context_track = self.context_row_under(&now.uri);
        self.resume_position_ms = 0;
        if let Some(id) = &now.id
            && !self.track_cache.contains_key(id)
            && self.track_requests.insert(id.clone())
        {
            self.backend.api(ApiRequest::Track { id: id.clone() });
        }
        if let Some(url) = now.art_small.or(now.art_url) {
            self.tint_for(Some(&url));
        }
        // Full screen shows the lyrics without the panel's flag while the
        // queue column is open there; a new song must bring its own.
        if self.show_lyrics_panel || self.lyrics_fullscreen.is_some() {
            self.request_lyrics();
        }
    }

    /// Whether the Listening activity panel is on screen, which is the only
    /// time it asks the server anything.
    fn listeners_shown(&self) -> bool {
        self.show_listeners_panel
            && self.is_connected()
            && !self.window_hidden
            && !self.settings.winamp_window
            && self.lyrics_fullscreen.is_none()
    }

    /// Asks again every `LISTENERS_POLL` while the panel is shown, counted
    /// from the last answer, and never with an answer still on its way.
    fn poll_listeners(&mut self, ctx: &egui::Context) {
        if !self.listeners_shown() || self.listeners_in_flight {
            return;
        }
        match self.listeners_fetched_at.map(|at| at.elapsed()) {
            Some(elapsed) if elapsed < LISTENERS_POLL => {
                ctx.request_repaint_after(LISTENERS_POLL - elapsed);
            }
            _ => self.refresh_listeners(),
        }
    }

    /// Asks the server who is listening, unless an answer is on its way. The
    /// panel keeps showing the last answer meanwhile.
    fn refresh_listeners(&mut self) {
        if self.listeners_in_flight {
            return;
        }
        self.note_played_here();
        if self.offline {
            if !matches!(self.listeners, Loadable::Loaded(_)) {
                self.listeners = Loadable::Loaded(Vec::new());
            }
            return;
        }
        self.listeners_in_flight = true;
        if !matches!(self.listeners, Loadable::Loaded(_)) {
            self.listeners = Loadable::Loading;
        }
        self.backend.api(ApiRequest::NowPlaying {
            generation: self.listeners_generation,
        });
    }

    /// Remembers the song shown as playing here, so the server's report of
    /// it is known for this app's own.
    fn note_played_here(&mut self) {
        let Some(id) = self.now_playing().and_then(|now| now.id) else {
            return;
        };
        if self.played_here.last() == Some(&id) {
            return;
        }
        self.played_here.retain(|known| *known != id);
        self.played_here.push(id);
        let extra = self
            .played_here
            .len()
            .saturating_sub(crate::listeners::OWN_SONGS);
        self.played_here.drain(..extra);
    }

    /// Everyone but this app. A failed refresh keeps the people already
    /// shown; only a first read that fails says so.
    fn receive_listeners(
        &mut self,
        generation: u64,
        result: crate::backend::ApiResult<Vec<crate::listeners::Listener>>,
    ) {
        if generation != self.listeners_generation {
            return;
        }
        self.listeners_in_flight = false;
        self.listeners_fetched_at = Some(Instant::now());
        match result {
            Ok(listeners) => {
                self.note_played_here();
                let me = self.user.as_ref().map(|user| user.id.as_str());
                self.listeners =
                    Loadable::Loaded(crate::listeners::others(listeners, me, &self.played_here));
            }
            Err(error) => {
                log::debug!("the server did not say who is listening: {error}");
                if !matches!(self.listeners, Loadable::Loaded(_)) {
                    self.listeners = Loadable::Failed(error.to_string());
                }
            }
        }
    }

    /// LRCLIB's outages come in short bursts, so a failure stays "looking"
    /// and is asked again a few times before it is shown.
    fn lyrics_failed(
        &mut self,
        error: String,
        now: Instant,
    ) -> Loadable<Option<crate::lyrics::Lyrics>> {
        let Some(wait) = LYRICS_RETRIES.get(self.lyrics_retries) else {
            return Loadable::Failed(error);
        };
        self.lyrics_retries += 1;
        self.lyrics_retry_at = Some(now + *wait);
        Loadable::Loading
    }

    /// Asks again once the wait is over, if the song is still the one waiting.
    fn retry_lyrics_when_due(&mut self, now: Instant) {
        if self.lyrics_retry_at.is_none_or(|at| now < at) {
            return;
        }
        self.lyrics_retry_at = None;
        self.lyrics = Loadable::NotLoaded;
        self.request_lyrics();
    }

    /// Asks for the playing track's lyrics unless they are here or on the way.
    pub fn request_lyrics(&mut self) {
        let Some(now) = self.now_playing() else {
            return;
        };
        if self.lyrics_uri.as_deref() == Some(now.uri.as_str())
            && !matches!(self.lyrics, Loadable::NotLoaded | Loadable::Failed(_))
        {
            return;
        }
        if self.lyrics_uri.as_deref() != Some(now.uri.as_str()) {
            self.lyrics_retries = 0;
            self.lyrics_retry_at = None;
        }
        self.lyrics_uri = Some(now.uri.clone());
        self.lyrics_following = true;
        self.lyrics_line_shown = None;
        if self.offline {
            self.lyrics = Loadable::Loaded(None);
            return;
        }
        self.lyrics = Loadable::Loading;
        self.backend.send(Command::Lyrics(Box::new(LyricsRequest {
            uri: now.uri,
            query: crate::lyrics::Query {
                artist: now
                    .artists
                    .first()
                    .map(|artist| artist.name.clone())
                    .unwrap_or_default(),
                title: now.title,
                album: now.album_name,
                duration_ms: now.duration_ms,
            },
        })));
    }

    /// Pushes the Winamp window's always-on-top level to the live window.
    fn push_winamp_level(&self, ctx: &egui::Context) {
        if self.window_level_supported
            && let Some(level) =
                winamp_on_top_level(self.settings.winamp_window, self.settings.winamp_on_top)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(level));
        }
    }

    fn tick(&mut self, ctx: &egui::Context) {
        self.poll_custom_themes(ctx);
        let now = Instant::now();
        if self.winamp_level_reassert > 0 {
            self.winamp_level_reassert -= 1;
            self.push_winamp_level(ctx);
            // The window can be idle right after opening, so drive the next
            // frame to make sure the re-assert actually runs.
            if self.winamp_level_reassert > 0 {
                ctx.request_repaint();
            }
        }
        // The zoom is the main window's: a pass without a window, or in the
        // mini player at its own scale, neither applies nor saves it. Each
        // new main window takes the saved zoom; Ctrl+plus/minus is
        // remembered for the next start.
        let main_window = !self.window_hidden && !self.settings.winamp_window;
        if main_window && let Some(zoom) = crate::window::keep_zoom(ctx, self.settings.zoom) {
            self.settings.zoom = zoom;
            self.settings_dirty = true;
        }
        self.toasts
            .retain(|toast| toast.created.elapsed() < TOAST_LIFETIME);
        // The chosen row stays marked only while its song is the current
        // one; a later return to that song may be another copy.
        if self
            .played_row
            .as_ref()
            .is_some_and(|played| self.current_track_uri().as_ref() != Some(&played.uri))
        {
            self.played_row = None;
        }

        // Not on a metered connection or without internet: the check waits
        // for a connection that will do, and checking by hand still works.
        if self.settings.check_for_updates
            && !self.offline
            && !self.downloads_wait()
            && self
                .last_update_check
                .is_none_or(|at| at.elapsed() >= crate::updates::CHECK_INTERVAL)
        {
            self.check_for_updates(false);
        }

        if self.is_connected() && !self.offline {
            self.request_resume_track();
            self.ensure_resume_context_loaded();
        }

        self.poll_listeners(ctx);
        self.poll_open_playlist(ctx, now);
        self.poll_awaited_covers(ctx, now);

        if let Some(typed) = self.search.typed_at {
            if typed.elapsed() >= SEARCH_DEBOUNCE {
                self.search.typed_at = None;
                let query = self.search.query.trim().to_string();
                self.run_typed_search(query);
            } else {
                ctx.request_repaint_after(SEARCH_DEBOUNCE - typed.elapsed());
            }
        }

        if self.last_eviction.elapsed() > Duration::from_secs(20) {
            self.last_eviction = now;
            self.backend.art().evict(ctx);
            self.evict_stale_pages();
        }
        self.sync_skin(ctx);
        self.retry_lyrics_when_due(Instant::now());
        if let Some(at) = self.lyrics_retry_at {
            ctx.request_repaint_after(at.saturating_duration_since(Instant::now()));
        }
        if let Some(wait) = self.next_accent_retry(Instant::now()) {
            ctx.request_repaint_after(wait);
        }
        if self.settings_dirty && self.last_settings_save.elapsed() > Duration::from_secs(2) {
            self.save_settings();
        }
        // The resume point moves while music plays, and nothing else marks
        // the session for saving then. Refresh it now and again so a session
        // that ends without a goodbye (a power cut, a crash) resumes close by.
        if self.now_playing().is_some_and(|now| now.playing)
            && self.last_session_save.elapsed() > SESSION_REFRESH
        {
            self.session_dirty = true;
        }
        if self.session_dirty && self.last_session_save.elapsed() > Duration::from_secs(2) {
            self.save_session();
        }
    }

    /// Loads and applies the skin selected in settings.
    /// On failure, restores the active skin setting to avoid repeated retries.
    fn sync_skin(&mut self, ctx: &egui::Context) {
        if self.settings.winamp_window
            && !self.winamp.is_loading()
            && self.winamp.worn != self.settings.skin
        {
            match self.settings.skin.clone() {
                None => self.winamp.wear(None, crate::skin::Skin::builtin()),
                Some(name) => self.winamp.load(name, &self.dirs.skins_dir(), ctx),
            }
        }
        // The skin on screen was rewritten on disk: read it again.
        if self.winamp.worn_rewritten(self.settings.winamp_window, ctx)
            && let Some(name) = self.winamp.worn.clone()
        {
            self.winamp.load(name, &self.dirs.skins_dir(), ctx);
        }
        if let Some(loaded) = self.winamp.poll() {
            self.skin_loaded(loaded, ctx);
        }
        self.run_wmp_skin(ctx);
        self.winamp.poll_choices();
        // Random needs the list before the mini player is first opened.
        if self.settings.random_skin && !self.winamp.choices_known() {
            self.winamp.refresh_choices(&self.dirs.skins_dir(), ctx);
        }
        let fetched = self.winamp.presets.poll();
        if let Some(fetched) = fetched {
            match fetched {
                Ok(count) => {
                    self.toast(format!("Added {count} MilkDrop presets"));
                    // Restart the child so it loads the new preset list.
                    #[cfg(feature = "milkdrop")]
                    if let Some(host) = self.milkdrop_host.as_mut()
                        && host.is_running()
                    {
                        host.close();
                    }
                    // A pane that found none starts now.
                    #[cfg(feature = "milkdrop")]
                    if let Some(stream) = &mut self.milkdrop_pane {
                        stream.presets_arrived();
                    }
                }
                Err(error) => self.toast_error(format!("Couldn't fetch presets: {error}")),
            }
        }
    }

    /// Syncs MilkDrop settings and receives window state and commands.
    #[cfg(feature = "milkdrop")]
    fn sync_milkdrop(&mut self, ctx: &egui::Context) {
        let presets = self.dirs.milkdrop_dir();
        let open = self.plain_milkdrop_wanted();
        let size = self.settings.milkdrop_size;
        let pos = self.milkdrop_pos;
        let fullscreen = self.settings.milkdrop_fullscreen;
        let fps = crate::power::milkdrop_fps(self.power.conditions(), self.settings.milkdrop_fps);
        let seconds = self.settings.milkdrop_seconds;
        let scale = self.settings.milkdrop_scale.max(1);
        // Track metadata shown when the song changes.
        let song = self.now_playing().filter(|now| !now.resuming).map(|now| {
            // Title, artist, and album.
            vec![
                now.title.clone(),
                now.subtitle.clone(),
                now.album_name.clone(),
            ]
        });
        if self.milkdrop_host.is_none() {
            let tap = std::sync::Arc::clone(&self.winamp.tap);
            self.milkdrop_host = Some(crate::milkdrop::host::Host::new(tap));
        }
        let poll = {
            let host = self.milkdrop_host.as_mut().expect("the host was just made");
            if open {
                if !host.is_running() {
                    host.open(&presets, size, pos, fullscreen, fps, seconds, scale);
                }
                host.update(fps, seconds, scale);
                host.song(song);
            } else if host.is_running() {
                host.close();
            }
            host.poll()
        };
        if poll.closed {
            self.settings.milkdrop_open = false;
            self.mark_settings_dirty();
        }
        if let Some(size) = poll.size
            && self.settings.milkdrop_size != size
        {
            self.settings.milkdrop_size = size;
            self.mark_settings_dirty();
        }
        if let Some(pos) = poll.pos {
            self.milkdrop_pos = Some(pos);
        }
        for command in poll.commands {
            self.milkdrop_command(&command);
        }
        if let Some(hz) = poll.screen_hz {
            self.learn_screen_hz(hz);
        }
        // Poll the child while the main window is otherwise idle.
        if self.settings.milkdrop_open {
            ctx.request_repaint_after(std::time::Duration::from_millis(300));
        }
    }

    /// Whether MilkDrop is showing in the Winamp frame: open, beside a
    /// classic skin's mini player.
    pub fn milkdrop_framed(&self) -> bool {
        self.settings.milkdrop_open && self.settings.winamp_window && self.winamp.skin.wmp.is_none()
    }

    /// Puts the demo in full screen lyrics with MilkDrop behind them.
    #[cfg(feature = "demo")]
    pub fn demo_lyrics_milkdrop(&mut self, milkdrop: bool) {
        self.milkdrop_backdrop = milkdrop;
        self.lyrics_fullscreen = Some(false);
        self.show_lyrics_panel = true;
    }

    /// A first use has nothing to draw but the idle preset, which hardly
    /// answers the music; the packs are fetched in the background and the
    /// picture fills up on its own.
    #[cfg(feature = "milkdrop")]
    fn fetch_presets_if_none(&mut self, ctx: &egui::Context) {
        let folder = self.dirs.milkdrop_dir();
        if self.winamp.presets.downloading().is_none() && !crate::milkdrop::has_presets(&folder) {
            self.winamp.presets.download_missing(folder, ctx.clone());
            self.toast("Downloading MilkDrop preset packs");
        }
    }

    /// Whether MilkDrop has the whole window, past its first frame.
    pub fn immersive(&self) -> bool {
        self.immersive.is_some_and(|mode| mode.showing)
    }

    /// The first frame is in: the rest of the view may go. Until then it
    /// stays, so a MilkDrop that cannot draw changes nothing.
    pub fn immersive_arrived(&mut self) {
        if let Some(mode) = &mut self.immersive {
            mode.showing = true;
        }
    }

    /// Whether immersive mode's controls show: the pointer moved within the
    /// last few seconds. Moves them on, and says when to look again.
    pub fn immersive_controls(&mut self, moved: bool, now: f64) -> Option<f64> {
        const SHOWN_FOR: f64 = 3.0;
        let mode = self.immersive.as_mut()?;
        if moved {
            mode.controls_until = now + SHOWN_FOR;
        }
        (now < mode.controls_until).then_some(mode.controls_until - now)
    }

    /// Everything back as it was, the backdrop included.
    fn end_immersive(&mut self) {
        if let Some(mode) = self.immersive.take() {
            self.milkdrop_backdrop = mode.backdrop_was;
        }
    }

    /// Whether the plain MilkDrop window should be open. Not beside a classic
    /// skin, whose panel has it; not on a trip to full screen from a skin,
    /// which took it along; and not while MilkDrop is behind the lyrics. One
    /// child draws at a time, and the window comes back when that ends.
    fn plain_milkdrop_wanted(&self) -> bool {
        self.settings.milkdrop_open
            && !self.milkdrop_framed()
            && !self.skin_return
            && !self.milkdrop_behind_lyrics()
    }

    /// Whether full screen lyrics want MilkDrop behind them.
    pub fn milkdrop_behind_lyrics(&self) -> bool {
        self.milkdrop_backdrop && self.lyrics_fullscreen.is_some()
    }

    /// MilkDrop's picture for a pane this many physical pixels big. Called
    /// from drawing; see `milkdrop::pane::Stream::show`.
    #[cfg(feature = "milkdrop")]
    pub fn milkdrop_picture(
        &mut self,
        ctx: &egui::Context,
        pixels: [f32; 2],
    ) -> crate::milkdrop::pane::Picture {
        let side = if self.milkdrop_behind_lyrics() {
            crate::milkdrop::frames::FULL_SCREEN_SIDE
        } else {
            crate::milkdrop::frames::PANE_SIDE
        };
        let scale = self.settings.milkdrop_scale;
        let tap = &self.winamp.tap;
        self.milkdrop_pane
            .get_or_insert_with(|| crate::milkdrop::pane::Stream::new(std::sync::Arc::clone(tap)))
            .show(ctx, pixels, scale, side)
    }

    /// Has the picture answer `picture`, whatever a child would.
    #[cfg(all(test, feature = "milkdrop"))]
    pub fn answer_milkdrop(&mut self, picture: crate::milkdrop::pane::Picture) {
        let tap = &self.winamp.tap;
        self.milkdrop_pane
            .get_or_insert_with(|| crate::milkdrop::pane::Stream::new(std::sync::Arc::clone(tap)))
            .answer = Some(picture);
    }

    /// How bright MilkDrop's picture is, from 0 to 1.
    #[cfg(feature = "milkdrop")]
    pub fn milkdrop_glow(&self) -> f32 {
        self.milkdrop_pane
            .as_ref()
            .map_or(0.0, crate::milkdrop::pane::Stream::glow)
    }

    /// Starts and stops the pane's child, and hands it the settings. A pane
    /// just opened, in a skin or behind the lyrics, fetches the preset packs
    /// when there are none, as MilkDrop's own window does: without them the
    /// pane would keep its bars until MilkDrop had been opened elsewhere.
    #[cfg(feature = "milkdrop")]
    fn sync_milkdrop_pane(&mut self, ctx: &egui::Context) {
        if self
            .milkdrop_pane
            .as_mut()
            .is_some_and(crate::milkdrop::pane::Stream::take_opened)
        {
            self.fetch_presets_if_none(ctx);
        }
        let fps = self.milkdrop_pane_fps();
        let seconds = self.settings.milkdrop_seconds;
        let presets = self.dirs.milkdrop_dir();
        #[cfg(feature = "demo")]
        if self.winamp.demo_sounding {
            self.winamp.tap.push(&crate::demo::demo_sound(), 1.0);
        }
        // Behind the lyrics the picture holds still with the music. Anywhere
        // else it is a visualizer like the others, and they keep moving.
        let frozen =
            self.milkdrop_behind_lyrics() && !self.now_playing().is_some_and(|now| now.playing);
        if let Some(stream) = &mut self.milkdrop_pane {
            stream.tick(&presets, fps, seconds, frozen);
        }
    }

    /// How fast the pane's child draws, up to what is worth copying between
    /// processes: the visualizers' rate for a skin's pane, which is one of
    /// them, and MilkDrop's own for its window, which has its own focus. It
    /// stops by itself once nobody can see the pane.
    #[cfg(feature = "milkdrop")]
    pub fn milkdrop_pane_fps(&self) -> u32 {
        let rate = if self.milkdrop_framed() || self.milkdrop_behind_lyrics() {
            Some(crate::power::milkdrop_fps(
                self.power.conditions(),
                self.settings.milkdrop_fps,
            ))
        } else {
            self.visualiser_fps()
        };
        match rate {
            None | Some(0) => crate::milkdrop::DEFAULT_FPS,
            Some(rate) => rate.min(crate::milkdrop::DEFAULT_FPS),
        }
    }

    /// How many frames a second the player bar's and mini player's
    /// visualizers draw now, from the user's rate and the power budget;
    /// `None` draws none.
    pub fn visualiser_fps(&self) -> Option<u32> {
        crate::power::visualiser_fps(
            self.budget,
            self.power.conditions(),
            self.settings.visualizer_fps,
        )
    }

    /// The screen rate the visualizers' frame-rate dial offers: the one
    /// showing the main window, or the one MilkDrop last saw until that
    /// has said; 0 while neither is known.
    pub fn visualiser_screen_hz(&self) -> u32 {
        match self.screen_hz {
            0 => self.settings.milkdrop_screen_hz,
            hz => hz,
        }
    }

    /// Records the MilkDrop screen refresh rate and uses it as the initial FPS.
    /// Later screen changes do not override a configured FPS, and an answer
    /// that is no rate, such as Windows's "hardware default", is ignored.
    #[cfg(feature = "milkdrop")]
    fn learn_screen_hz(&mut self, hz: u32) {
        if !crate::milkdrop::is_screen_rate(hz) || self.settings.milkdrop_screen_hz == hz {
            return;
        }
        let first = self.settings.milkdrop_screen_hz == 0
            && self.settings.milkdrop_fps == crate::milkdrop::DEFAULT_FPS;
        self.settings.milkdrop_screen_hz = hz;
        if first {
            self.settings.milkdrop_fps = hz;
        }
        self.mark_settings_dirty();
    }

    /// Applies playback commands received from the MilkDrop window.
    #[cfg(feature = "milkdrop")]
    fn milkdrop_command(&mut self, command: &str) {
        match command {
            "previous" => self.actions.push(Action::Previous),
            "next" => self.actions.push(Action::Next),
            "play-pause" => self.actions.push(Action::TogglePlay),
            "mute" => self.actions.push(Action::ToggleMute),
            "save-toggle" => {
                if let Some(now) = self.now_playing() {
                    self.actions.push(Action::ToggleSaved(now.uri));
                }
            }
            "shuffle" => self.actions.push(Action::ToggleShuffle),
            "volume-up" => self.actions.push(Action::VolumeBy(5)),
            "volume-down" => self.actions.push(Action::VolumeBy(-5)),
            _ => {}
        }
    }

    /// Creates a config folder if needed and opens it in the file manager.
    /// The backend does it, because on Linux the launcher can wait until the
    /// file manager quits, and the window would freeze until then.
    fn open_folder(&self, folder: std::path::PathBuf) {
        self.backend.send(Command::OpenFolder(folder));
    }

    /// Muting here is remembering the volume and setting it to zero.
    fn volume_is_muted(&self) -> bool {
        self.volume_before_mute.is_some()
    }

    /// What a Windows Media Player skin sees of the player right now.
    fn wmp_deck(&self) -> crate::skin::wmp::deck::Deck {
        use crate::skin::wmp::deck::{Deck, PlayState, Song};
        let now = self.now_playing();
        let song = now.as_ref().map(|now| Song {
            title: now.title.clone(),
            artist: now
                .artists
                .iter()
                .map(|artist| artist.name.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            album: now.album_name.clone(),
            uri: now.uri.clone(),
            duration_s: f64::from(now.duration_ms) / 1000.0,
        });
        let state = match &now {
            Some(now) if now.loading => PlayState::Buffering,
            Some(_) if self.playing_or_held() => PlayState::Playing,
            Some(now) if now.position_ms > 0 && !now.resuming => PlayState::Paused,
            _ => PlayState::Stopped,
        };
        let mut queue: Vec<Song> = song.iter().cloned().collect();
        queue.extend(self.queue.queue.iter().map(|item| Song {
            title: item.name().to_owned(),
            artist: item.subtitle(),
            album: String::new(),
            uri: item.uri().to_owned(),
            duration_s: f64::from(item.duration_ms()) / 1000.0,
        }));
        let presets = crate::eq::PRESETS
            .iter()
            .map(|preset| preset.name.to_owned())
            .collect();
        Deck {
            state,
            position_s: now
                .as_ref()
                .map_or(0.0, |now| f64::from(now.position_ms) / 1000.0),
            bitrate: 320_000,
            // A dragged slider's level is the one shown.
            volume: self.volume_preview.map_or_else(
                || {
                    now.as_ref().map_or_else(
                        || crate::app::volume_to_percent(self.local.volume),
                        |now| now.volume_percent,
                    )
                },
                |fraction| (fraction * 100.0).round() as u8,
            ),
            mute: self.volume_is_muted(),
            balance: (self.settings.balance * 100.0).round() as i32,
            shuffle: now.as_ref().is_some_and(|now| now.shuffle),
            repeat: now
                .as_ref()
                .is_some_and(|now| now.repeat != crate::engine::RepeatMode::Off),
            can_control: now.as_ref().is_none_or(|now| now.can_control),
            playing: song.as_ref().map(|_| 0),
            song,
            queue,
            eq_on: self.settings.eq_on,
            eq_bands: self.settings.eq_bands_db,
            eq_preamp: self.settings.eq_preamp_db,
            eq_presets: presets,
            eq_preset: None,
            effect: match self.settings.vis {
                crate::settings::VisMode::Bars => 0,
                crate::settings::VisMode::Scope => 1,
                crate::settings::VisMode::Off => 2,
            },
        }
    }

    /// Runs the worn Windows Media Player skin for this frame: starts it,
    /// or stops it if it came off, and does what it asks.
    pub(crate) fn run_wmp_skin(&mut self, ctx: &egui::Context) {
        // A trip to full screen comes back to the skin as it was.
        let wearing = (self.settings.winamp_window || self.skin_return)
            .then(|| self.winamp.skin.wmp.clone())
            .flatten();
        // Off, or a different skin on: this one's views get to save their
        // state under its own name.
        let same = |runtime: &crate::skin::wmp::runtime::Runtime| {
            wearing
                .as_ref()
                .is_some_and(|wmp| std::sync::Arc::ptr_eq(wmp, &runtime.wmp))
        };
        if !self.winamp.runtime.as_ref().is_none_or(same)
            && let Some(mut runtime) = self.winamp.runtime.take()
        {
            runtime.shut_down();
            self.save_skin_preferences(&mut runtime);
            // The same skin read again: its new views start from what the
            // old ones stored, up to their onclose handlers, not from the
            // file as it was read before they closed.
            if self.winamp.worn.as_deref() == Some(runtime.name.as_str()) {
                self.winamp
                    .set_skin_preferences(runtime.shared.prefs.clone());
            }
        }
        let Some(wmp) = wearing else {
            return;
        };
        let deck = self.wmp_deck();
        if self.winamp.runtime.is_none() {
            let context = ctx.clone();
            let measure: std::sync::Arc<crate::skin::wmp::paint::Measure> =
                std::sync::Arc::new(move |text: &str, size, bold, mono| {
                    let font = if mono {
                        egui::FontId::monospace(size)
                    } else if bold {
                        crate::theme::bold(size)
                    } else {
                        crate::theme::regular(size)
                    };
                    context.fonts_mut(|fonts| {
                        fonts
                            .layout_no_wrap(text.to_owned(), font, egui::Color32::WHITE)
                            .size()
                            .x
                    })
                });
            let wake = ctx.clone();
            let preferences = self.winamp.take_skin_preferences();
            self.winamp.runtime = Some(crate::skin::wmp::runtime::Runtime::new(
                self.winamp.worn.clone().unwrap_or_default(),
                wmp,
                deck.clone(),
                preferences,
                measure,
                move || wake.request_repaint(),
            ));
            if let Some(runtime) = &mut self.winamp.runtime {
                runtime.await_window();
            }
            #[cfg(feature = "demo")]
            for script in std::mem::take(&mut self.winamp.demo_scripts) {
                if let Some(runtime) = &mut self.winamp.runtime
                    && let Some(at) = runtime.primary()
                {
                    let key = runtime.views[at].state.key;
                    runtime.run_script(key, &script, std::time::Instant::now());
                }
            }
        }
        let Some(mut runtime) = self.winamp.runtime.take() else {
            return;
        };
        let commands = runtime.tick(deck, std::time::Instant::now());
        for command in commands {
            self.wmp_command(command, &runtime.shared.deck);
        }
        self.save_skin_preferences(&mut runtime);
        if let Some(wake) = runtime.next_wake(std::time::Instant::now()) {
            ctx.request_repaint_after(wake);
        }
        self.winamp.runtime = Some(runtime);
    }

    /// Saves what the running skin stored with `theme.savePreference`.
    fn save_skin_preferences(&mut self, runtime: &mut crate::skin::wmp::runtime::Runtime) {
        if !std::mem::take(&mut runtime.shared.prefs_changed) {
            return;
        }
        let path = crate::winamp::skin_preferences_path(&self.dirs.skins_dir(), &runtime.name);
        match serde_json::to_vec_pretty(&runtime.shared.prefs) {
            Ok(bytes) => self
                .files
                .write(&path, bytes, crate::file_writer::Access::Default),
            Err(error) => log::warn!("could not encode the skin's preferences: {error}"),
        }
    }

    /// Turns what a skin asks into what the rest of the app understands.
    fn wmp_command(
        &mut self,
        command: crate::skin::wmp::deck::Command,
        deck: &crate::skin::wmp::deck::Deck,
    ) {
        use crate::skin::wmp::deck::Command;
        let playing = self.playing_or_held();
        match command {
            Command::Play if !playing => self.actions.push(Action::TogglePlay),
            Command::Pause if playing => self.actions.push(Action::TogglePlay),
            Command::Play | Command::Pause => {}
            Command::Stop => {
                if playing {
                    self.actions.push(Action::TogglePlay);
                }
                self.actions.push(Action::Seek(0));
            }
            Command::Next => self.actions.push(Action::Next),
            Command::Previous => self.actions.push(Action::Previous),
            Command::Seek(position) => self.actions.push(Action::Seek(position)),
            Command::SeekBy(by) => self.actions.push(Action::SeekBy(by)),
            Command::SetVolume(volume) => {
                self.volume_preview = None;
                self.actions.push(Action::SetVolume(volume));
            }
            Command::PreviewVolume(volume) => {
                self.volume_preview = Some(f32::from(volume) / 100.0);
                self.actions.push(Action::PreviewVolume(volume));
            }
            Command::SetMute(mute) => {
                if self.volume_is_muted() != mute {
                    self.actions.push(Action::ToggleMute);
                }
            }
            Command::SetBalance(balance) => {
                self.actions
                    .push(Action::SetBalance(balance as f32 / 100.0));
            }
            Command::SetShuffle(on) => self.actions.push(Action::SetShuffle(on)),
            Command::SetRepeat(on) => self.actions.push(Action::SetRepeat(if on {
                crate::engine::RepeatMode::Context
            } else {
                crate::engine::RepeatMode::Off
            })),
            Command::PlayQueued(row) => {
                // The first row is what is on already.
                if row > 0
                    && let Some(song) = deck.queue.get(row)
                {
                    self.actions.push(Action::PlayFromRow {
                        context: crate::model::RowContext::Queue,
                        uri: song.uri.clone(),
                        index: (row - 1) as u32,
                    });
                }
            }
            Command::SetEqBand(band, gain) => {
                self.actions
                    .push(Action::SetEqBand(band, gain.clamp(-12.0, 12.0)));
            }
            Command::SetEqPreamp(gain) => self.actions.push(Action::SetEqPreamp(gain)),
            Command::SetEqOn(on) => {
                if self.settings.eq_on != on {
                    self.actions.push(Action::ToggleEq);
                }
            }
            Command::SetEqPreset(preset) => self.actions.push(Action::ApplyEqPreset(preset)),
            Command::ResetEq => {
                for band in 0..10 {
                    self.actions.push(Action::SetEqBand(band, 0.0));
                }
            }
            Command::Effect(by) => {
                // With MilkDrop showing, a skin's Next moves through presets.
                #[cfg(feature = "milkdrop")]
                if self
                    .milkdrop_pane
                    .as_ref()
                    .is_some_and(|stream| stream.step(by))
                {
                    return;
                }
                #[cfg(not(feature = "milkdrop"))]
                let _ = by;
                self.actions.push(Action::CycleVisualiser);
            }
            Command::BackToMain => {
                if self.settings.winamp_window {
                    self.actions.push(Action::ToggleWinampWindow);
                }
            }
        }
    }

    /// Applies a loaded skin. Installed files become the selected skin.
    fn skin_loaded(&mut self, loaded: crate::winamp::Loaded, ctx: &egui::Context) {
        match loaded.result {
            Ok(skin) => {
                self.winamp.set_skin_preferences(loaded.preferences);
                self.winamp
                    .wear(Some(loaded.name.clone()), std::sync::Arc::new(skin));
                self.winamp.watch_worn(loaded.file);
                if loaded.installed {
                    self.toast(format!("Added {} skin", crate::winamp::label(&loaded.name)));
                    self.winamp.list_choices(&self.dirs.skins_dir(), ctx);
                    self.settings.skin = Some(loaded.name);
                    self.settings_dirty = true;
                }
            }
            Err(error) => {
                self.toast_error(format!("{}: {error}", crate::winamp::label(&loaded.name)));
                // Only if the setting still names this skin: one chosen
                // while it was being read again stays chosen.
                if !loaded.installed && self.settings.skin.as_deref() == Some(loaded.name.as_str())
                {
                    self.settings.skin = self.winamp.worn.clone();
                    self.settings_dirty = true;
                }
            }
        }
    }

    /// Sends equalizer settings to the player and marks them for saving.
    fn push_eq(&mut self) {
        if let Ok(mut shared) = self.winamp.eq.lock() {
            *shared = eq_settings(&self.settings);
        }
        self.settings_dirty = true;
    }

    /// Note that a setting changed, so the file is saved shortly.
    pub fn mark_settings_dirty(&mut self) {
        self.settings_dirty = true;
    }

    /// Note that the restorable session changed, so it is saved shortly.
    pub fn note_session_change(&mut self) {
        self.session_dirty = true;
    }

    fn save_settings(&mut self) {
        self.settings_dirty = false;
        self.last_settings_save = Instant::now();
        if self.offline {
            // Demo data must never overwrite the person's real preferences.
            return;
        }
        if let Some(text) = self.settings.encode() {
            self.files.write(
                &self.dirs.settings_file(),
                text,
                crate::file_writer::Access::Default,
            );
        }
    }

    /// Lists the themes folder off this thread: at launch, when Settings
    /// opens and when the Theme picker opens. Building the app or a window
    /// never reads it.
    pub fn load_custom_themes(&mut self) {
        // The saved choices are read first: the one palette, and Follow
        // system's light and dark ones.
        let selected = self
            .settings
            .custom_theme
            .clone()
            .into_iter()
            .chain(self.settings.theme_pair.filenames());
        self.custom_themes
            .start(self.dirs.themes_dir(), selected, &self.waker);
    }

    /// Takes a finished listing, and with it the chosen palettes' colours
    /// when their files changed.
    pub(crate) fn poll_custom_themes(&mut self, ctx: &egui::Context) {
        if !self.custom_themes.poll() {
            return;
        }
        // The choices as they are now, never the ones the scan started with.
        if let Some(filename) = &self.settings.custom_theme
            && let Some(theme) = self.custom_themes.find(filename)
            && self.settings.custom_theme_cache.as_ref() != Some(theme)
        {
            self.settings.custom_theme_cache = Some(theme.clone());
            self.mark_settings_dirty();
            ctx.set_theme(self.theme_preference());
        }
        if self.settings.theme_pair.refresh(&self.custom_themes) {
            self.mark_settings_dirty();
        }
    }

    /// Whether egui draws light or dark: the chosen palette's base, or the
    /// built-in choice.
    fn theme_preference(&self) -> egui::ThemePreference {
        match self.settings.cached_palette() {
            Some(palette) if palette.dark => egui::ThemePreference::Dark,
            Some(_) => egui::ThemePreference::Light,
            None => match self.settings.theme {
                ThemeChoice::Dark => egui::ThemePreference::Dark,
                ThemeChoice::Light => egui::ThemePreference::Light,
                ThemeChoice::System => egui::ThemePreference::System,
            },
        }
    }

    fn apply_theme(&mut self, ctx: &egui::Context) {
        #[cfg(target_os = "linux")]
        if let Some(dark) = self
            .system_appearance
            .as_ref()
            .and_then(crate::appearance::SystemAppearance::dark)
        {
            let theme = if dark {
                egui::Theme::Dark
            } else {
                egui::Theme::Light
            };
            if ctx.options(|options| options.fallback_theme) != theme {
                ctx.options_mut(|options| options.fallback_theme = theme);
            }
        }
        let dark = ctx.theme() == egui::Theme::Dark;
        let palette = self.settings.palette_for(dark).unwrap_or_else(|| {
            if dark {
                Palette::dark()
            } else {
                Palette::light()
            }
        });
        if self.applied_dark != Some(dark) || self.palette != palette {
            self.palette = palette;
            theme::apply(ctx, &self.palette);
            self.applied_dark = Some(dark);
            self.accents.clear();
            self.accent_pending.clear();
            self.accent_missing.clear();
            self.accent_failed.clear();
        }
    }

    /// The Dock menu's playback items, read with or without a window.
    #[cfg(target_os = "macos")]
    fn handle_dock_menu(&mut self) {
        use crate::mac_menu::MenuCommand;
        for command in crate::mac_menu::drain_dock_commands() {
            match command {
                MenuCommand::PlayPause => self.actions.push(Action::TogglePlay),
                MenuCommand::Next => self.actions.push(Action::Next),
                MenuCommand::Previous => self.actions.push(Action::Previous),
                _ => {}
            }
        }
    }

    /// Clicks on the MacBook notch's card, read with or without a window.
    fn handle_notch_commands(&mut self) {
        for command in self.notch.drain() {
            self.actions.push(command.action());
        }
    }

    fn handle_tray(&mut self) {
        let Some(commands) = self.tray.as_ref().map(TrayService::drain_commands) else {
            return;
        };
        for command in commands {
            match command {
                TrayCommand::Show => self.actions.push(Action::ShowWindow),
                TrayCommand::ShowHide => self.actions.push(if self.window_hidden {
                    Action::ShowWindow
                } else {
                    Action::HideWindow
                }),
                TrayCommand::MainWindow => {
                    let action = self.open_main_window();
                    self.actions.push(action);
                }
                TrayCommand::PlayPause => self.actions.push(Action::TogglePlay),
                TrayCommand::Next => self.actions.push(Action::Next),
                TrayCommand::Previous => self.actions.push(Action::Previous),
                TrayCommand::Quit => self.actions.push(Action::Quit),
            }
        }
    }

    /// The tray's Open main window: shows the main window, from the mini
    /// player too, whether its window is open or closed to the tray.
    fn open_main_window(&mut self) -> Action {
        if !self.settings.winamp_window {
            Action::ShowWindow
        } else if self.window_hidden {
            // Closed to the tray: the next window is the main one.
            self.settings.winamp_window = false;
            self.settings_dirty = true;
            Action::ShowWindow
        } else {
            Action::ToggleWinampWindow
        }
    }

    fn handle_control_commands(&mut self) {
        let Some(queue) = &self.control_commands else {
            return;
        };
        let commands: Vec<ControlCommand> =
            std::mem::take(&mut *queue.lock().unwrap_or_else(|p| p.into_inner()));
        for command in commands {
            let playing = self.playing_or_held();
            let action = match command {
                ControlCommand::Show => Some(Action::ShowWindow),
                ControlCommand::PlayPause => Some(Action::TogglePlay),
                ControlCommand::Play => (!playing).then_some(Action::TogglePlay),
                ControlCommand::Pause => playing.then_some(Action::TogglePlay),
                ControlCommand::Next => Some(Action::Next),
                ControlCommand::Previous => Some(Action::Previous),
                ControlCommand::SeekBy(offset) => Some(Action::SeekBy(offset)),
                ControlCommand::VolumeBy(delta) => Some(Action::VolumeBy(delta)),
                ControlCommand::SetVolume(volume) => Some(Action::SetVolume(volume.min(100))),
                ControlCommand::ToggleMute => Some(Action::ToggleMute),
                ControlCommand::ToggleShuffle => Some(Action::ToggleShuffle),
                ControlCommand::CycleRepeat => Some(Action::CycleRepeat),
                ControlCommand::SetShuffle(shuffle) => Some(Action::SetShuffle(shuffle)),
                ControlCommand::SetRepeat(mode) => Some(Action::SetRepeat(mode)),
                ControlCommand::SeekTo(position) => Some(Action::Seek(position)),
                // Nothing playing is nothing to save, so the verb is a
                // no-op rather than an error the client has to handle.
                ControlCommand::ToggleSaved => {
                    self.now_playing().map(|now| Action::ToggleSaved(now.uri))
                }
                ControlCommand::PlayUri(uri) => Some(Action::PlayContext {
                    uri,
                    offset_uri: None,
                    offset_index: None,
                }),
                ControlCommand::PlaySearch { kind, query } => {
                    Some(Action::PlaySearch { kind, query })
                }
            };
            if let Some(action) = action {
                self.actions.push(action);
            }
        }
    }

    fn handle_media_commands(&mut self) {
        let Some(commands) = self
            .media_controls
            .as_ref()
            .map(MediaService::drain_commands)
        else {
            return;
        };
        for command in commands {
            let playing = self.playing_or_held();
            let action = match command {
                MediaCommand::Play => (!playing).then_some(Action::TogglePlay),
                MediaCommand::Pause | MediaCommand::Stop => playing.then_some(Action::TogglePlay),
                MediaCommand::PlayPause => Some(Action::TogglePlay),
                MediaCommand::Next => Some(Action::Next),
                MediaCommand::Previous => Some(Action::Previous),
                MediaCommand::SeekBy(offset) => Some(Action::SeekBy(offset)),
                MediaCommand::SetPosition {
                    track_uri,
                    position_ms,
                } => self
                    .now_playing()
                    .filter(|now| now.uri == track_uri)
                    .map(|_| Action::Seek(position_ms)),
                MediaCommand::SetVolume(volume) => Some(Action::SetVolume(
                    (volume.clamp(0.0, 1.0) * 100.0).round() as u8,
                )),
                MediaCommand::SetShuffle(shuffle) => Some(Action::SetShuffle(shuffle)),
                MediaCommand::SetRepeat(mode) => Some(Action::SetRepeat(mode)),
                MediaCommand::OpenUri(uri) => Some(Action::PlayContext {
                    uri,
                    offset_uri: None,
                    offset_index: None,
                }),
                MediaCommand::Raise => Some(Action::ShowWindow),
                MediaCommand::Quit => Some(Action::Quit),
            };
            if let Some(action) = action {
                self.actions.push(action);
            }
        }
    }

    /// The downloaded file for `url`, once the art cache has it.
    ///
    /// The media controls are handed a file rather than the URL, so the disk
    /// is asked until the download lands and the answer remembered after
    /// that; see `media_native::file_url` for why a URL will not do. The
    /// player bar only ever draws the small cover, so on a miss the full-size
    /// artwork is fetched here -- the one request the controls add.
    fn media_art_file(&mut self, ctx: &egui::Context, url: &str) -> Option<PathBuf> {
        if let Some((known, file)) = &self.media_art
            && known == url
        {
            return Some(file.clone());
        }
        match self.backend.art().cached_file(url) {
            Some(file) => {
                self.media_art = Some((url.to_owned(), file.clone()));
                Some(file)
            }
            // On a metered connection the controls go without the large
            // cover rather than download one for every song.
            None => {
                if !self.metered() {
                    self.backend.art().prefetch(ctx, url);
                }
                None
            }
        }
    }

    pub fn thumb_state(&self, dark: bool) -> crate::thumbbar::ThumbState {
        let now = self.now_playing();
        crate::thumbbar::ThumbState {
            has_track: now.is_some(),
            playing: self.playing_or_held(),
            can_control: now.as_ref().is_some_and(|now| now.can_control),
            dark,
        }
    }

    fn sync_media_controls(&mut self, ctx: &egui::Context) {
        let art_file = self
            .now_playing()
            .and_then(|now| now.art_url)
            .and_then(|url| self.media_art_file(ctx, &url));
        let playing = self.playing_or_held();
        let state = match self.now_playing() {
            Some(now) => MediaState {
                playback: if playing {
                    Playback::Playing
                } else if now.loading {
                    Playback::Loading
                } else {
                    Playback::Paused
                },
                track: Some(MediaTrack {
                    uri: now.uri.clone(),
                    title: now.title.clone(),
                    artists: now
                        .artists
                        .iter()
                        .map(|artist| artist.name.clone())
                        .collect(),
                    album: now.album_name.clone(),
                    art_url: now.art_url.clone(),
                    art_file,
                    duration_ms: now.duration_ms,
                }),
                position_ms: now.position_ms,
                volume: f64::from(now.volume_percent) / 100.0,
                shuffle: now.shuffle,
                repeat: now.repeat,
                can_control: now.can_control,
            },
            None => MediaState::default(),
        };
        if let Some(controls) = &mut self.media_controls {
            controls.update(state);
        }
        if let Some(tray) = &mut self.tray {
            tray.set_playing(playing);
            // Changes the item only when the setting did.
            tray.set_icon_colour(self.settings.tray_icon);
        }
        #[cfg(target_os = "macos")]
        crate::mac_menu::set_playing(playing);
        if let Some(slot) = &self.control_now_playing {
            let snapshot = self.control_snapshot();
            *slot.lock().unwrap_or_else(|p| p.into_inner()) = snapshot;
        }
    }

    /// One line for the control channel's `nowplaying` verb: tab-separated
    /// `state, title, artists, album, position_ms, duration_ms, volume,
    /// shuffle, repeat, art_url, saved, device`, or
    /// [`crate::single_instance::NOTHING_PLAYING`].
    ///
    /// The last three are what a Stream Deck key needs and a media key does
    /// not: something to draw, whether the heart is filled, and where the
    /// sound is coming out. They are appended rather than woven in, so a
    /// script written against the older nine fields still reads correctly.
    fn control_snapshot(&self) -> String {
        let Some(now) = self.now_playing() else {
            return crate::single_instance::NOTHING_PLAYING.to_owned();
        };
        let state = if now.playing { "playing" } else { "paused" };
        // Not every track has been looked up yet; say so rather than
        // claiming an unsaved track the client would draw as a hollow heart
        // and then watch fill in a moment later.
        let saved = match self.is_saved(&now.uri) {
            Some(true) => "yes",
            Some(false) => "no",
            None => "unknown",
        };
        let device = "this computer";
        // Tabs separate the fields, so a tab inside one would shift the rest.
        // This runs every frame, and titles almost never contain one, so the
        // usual answer borrows rather than allocating a copy per field.
        fn clean(text: &str) -> std::borrow::Cow<'_, str> {
            match text.contains('\t') {
                true => std::borrow::Cow::Owned(text.replace('\t', " ")),
                false => std::borrow::Cow::Borrowed(text),
            }
        }
        format!(
            "{state}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{saved}\t{}",
            clean(&now.title),
            clean(&now.subtitle),
            clean(&now.album_name),
            now.position_ms,
            now.duration_ms,
            now.volume_percent,
            if now.shuffle { "on" } else { "off" },
            now.repeat.api_name(),
            clean(now.art_url.as_deref().unwrap_or_default()),
            clean(device),
        )
    }

    // ---- loading ---------------------------------------------------------------

    fn load_playlists(&mut self) {
        if self.library.playlists.is_loading() {
            return;
        }
        self.library.playlists = Loadable::Loading;
        self.library.playlists_next = None;
        self.library.playlists_generation += 1;
        self.backend.api(ApiRequest::MyPlaylists {
            offset: 0,
            generation: self.library.playlists_generation,
        });
    }

    pub fn ensure_loaded(&mut self, page: Page) {
        if !self.is_connected() {
            return;
        }
        match page {
            Page::Home => self.load_home(false),
            Page::TopSongs => self.load_top_songs(false),
            Page::Search => {}
            Page::LikedSongs | Page::ArtistLikedSongs(_) => {
                if !self.library.liked.loaded_once {
                    self.load_more(Page::LikedSongs);
                }
            }
            Page::Albums => {
                if !self.library.albums.loaded_once {
                    self.load_more(Page::Albums);
                }
            }
            Page::Artists => {
                if !self.library.artists.loaded_once {
                    self.load_more(Page::Artists);
                }
            }
            Page::Playlist(id) => {
                let needs_generation = self
                    .playlist_pages
                    .get(&id)
                    .is_none_or(|page| page.generation == 0);
                if needs_generation {
                    self.load_generation += 1;
                    self.playlist_pages
                        .entry(id.clone())
                        .or_default()
                        .generation = self.load_generation;
                }
                let page = self.playlist_pages.entry(id.clone()).or_default();
                let generation = page.generation;
                if page.playlist.needs_load() {
                    page.playlist = Loadable::Loading;
                    self.backend.api(ApiRequest::Playlist {
                        id: id.clone(),
                        generation,
                    });
                }
                if !page.items.loaded_once && page.items.can_load_more() && page.pending_writes == 0
                {
                    page.items.loading = true;
                    self.backend.api(ApiRequest::PlaylistItems {
                        id: id.clone(),
                        offset: 0,
                        generation,
                    });
                    // The disk may hold the whole list already. It shows
                    // until the server answers, and is adopted only if the
                    // backend snapshot still matches.
                    self.backend
                        .send(Command::LoadPlaylistCache { id: id.clone() });
                }
            }
            Page::Album(id) => {
                if !self.album_pages.contains_key(&id) {
                    self.load_generation = self.load_generation.wrapping_add(1);
                    self.album_pages.insert(
                        id.clone(),
                        AlbumPage {
                            generation: self.load_generation,
                            ..Default::default()
                        },
                    );
                }
                let page = self.album_pages.entry(id.clone()).or_default();
                if page.album.needs_load() {
                    page.album = Loadable::Loading;
                    self.backend.api(ApiRequest::Album { id: id.clone() });
                }
            }
            Page::Artist(id) => {
                let page = self.artist_pages.entry(id.clone()).or_default();
                if page.artist.needs_load() {
                    page.artist = Loadable::Loading;
                    self.backend.api(ApiRequest::Artist { id: id.clone() });
                }
                let filter = page.filter;
                self.load_artist_albums(&id, filter);
                if page_related_needs_load(&self.artist_pages, &id) {
                    if let Some(page) = self.artist_pages.get_mut(&id) {
                        page.related = Loadable::Loading;
                    }
                    self.backend
                        .api(ApiRequest::RelatedArtists { id: id.clone() });
                }
            }
            Page::Radio(seed) => self.load_radio(&seed),
            // The queue page has nothing to load: the engine's last word
            // on the queue is already here.
            Page::Queue => {}
            Page::Settings => self.refresh_autostart(),
        }
    }

    fn load_artist_albums(&mut self, id: &str, filter: DiscographyFilter) {
        let Some(page) = self.artist_pages.get_mut(id) else {
            return;
        };
        let list = page.albums.entry(filter.groups().to_string()).or_default();
        if !list.loaded_once && list.can_load_more() {
            list.loading = true;
            self.backend.api(ApiRequest::ArtistAlbums {
                id: id.to_string(),
                groups: filter.groups().to_string(),
                offset: 0,
            });
        }
    }

    fn load_home(&mut self, force: bool) {
        if self.home.requested
            && !force
            && self
                .home
                .loaded_at
                .is_some_and(|at| at.elapsed() < Duration::from_secs(600))
        {
            return;
        }
        self.home.requested = true;
        self.home.loaded_at = Some(Instant::now());
        self.home.generation += 1;
        let generation = self.home.generation;
        if self.home.recently_played.get().is_none() {
            self.home.recently_played = Loadable::Loading;
        }
        if self.home.top_artists.get().is_none() {
            self.home.top_artists = Loadable::Loading;
        }
        if self.home.top_tracks.get().is_none() {
            self.home.top_tracks = Loadable::Loading;
        }
        self.backend.api(ApiRequest::RecentlyPlayed {
            who: RecentsFor::Home,
            generation,
            before: None,
            limit: HOME_RECENTS,
        });
        self.backend.api(ApiRequest::TopArtists { generation });
        self.backend.api(ApiRequest::TopTracks {
            offset: 0,
            full: false,
            generation,
        });
        for shelf in ALBUM_SHELVES {
            if self.home.shelf_mut(shelf).get().is_none() {
                *self.home.shelf_mut(shelf) = Loadable::Loading;
            }
            self.backend
                .api(ApiRequest::AlbumShelf { shelf, generation });
        }
    }

    fn load_top_songs(&mut self, force: bool) {
        if self.home.top_songs_loading || (!force && self.home.top_songs_complete) {
            return;
        }
        self.home.top_songs = Loadable::Loading;
        self.home.top_songs_loading = true;
        self.home.top_songs_complete = false;
        self.home.top_songs_generation += 1;
        self.backend.api(ApiRequest::TopTracks {
            offset: 0,
            full: true,
            generation: self.home.top_songs_generation,
        });
    }

    pub fn load_recents(&mut self, force: bool) {
        if self.recents.loading {
            return;
        }
        if self.recents.complete && !force {
            return;
        }
        if force {
            self.recents.reset();
        }
        self.recents.loading = true;
        self.recents.error = None;
        self.recents_generation = self.recents_generation.wrapping_add(1);
        let generation = self.recents_generation;
        // This endpoint paginates backwards, so its continuation cursor is
        // named `before`.
        let before = self.recents.after.clone();
        self.backend.api(ApiRequest::RecentlyPlayed {
            who: RecentsFor::Panel,
            generation,
            before,
            limit: RECENTS_PAGE,
        });
    }

    pub fn load_more_recents(&mut self) {
        if !self.recents.can_load_more() {
            return;
        }
        self.load_recents(false);
    }

    pub fn reload_recents(&mut self) {
        self.load_recents(true);
    }

    pub fn load_more(&mut self, page: Page) {
        match page {
            Page::LikedSongs | Page::ArtistLikedSongs(_) => {
                let list = &mut self.library.liked;
                if let Some(offset) = list.next_offset.filter(|_| list.can_load_more()) {
                    list.loading = true;
                    self.backend.api(ApiRequest::SavedTracks {
                        offset,
                        generation: self.library.generation,
                    });
                }
            }
            Page::Albums => {
                let list = &mut self.library.albums;
                if let Some(offset) = list.next_offset.filter(|_| list.can_load_more()) {
                    list.loading = true;
                    self.backend.api(ApiRequest::SavedAlbums {
                        offset,
                        generation: self.library.generation,
                    });
                }
            }
            Page::Artists => {
                let list = &mut self.library.artists;
                if list.can_load_more() {
                    list.loading = true;
                    self.backend.api(ApiRequest::FollowedArtists {
                        after: list.after.clone(),
                        generation: self.library.generation,
                    });
                }
            }
            Page::Playlist(id) => {
                if let Some(page) = self
                    .playlist_pages
                    .get_mut(&id)
                    .filter(|page| page.pending_writes == 0)
                {
                    let list = &mut page.items;
                    if let Some(offset) = list.next_offset.filter(|_| list.can_load_more()) {
                        list.loading = true;
                        self.backend.api(ApiRequest::PlaylistItems {
                            id,
                            offset,
                            generation: page.generation,
                        });
                    }
                }
            }
            Page::Album(id) => {
                if let Some(page) = self.album_pages.get_mut(&id) {
                    let list = &mut page.tracks;
                    if let Some(offset) = list.next_offset.filter(|_| list.can_load_more()) {
                        list.loading = true;
                        self.backend.api(ApiRequest::AlbumTracks { id, offset });
                    }
                }
            }
            Page::Home => {
                if let Some(offset) = self.library.playlists_next.take() {
                    self.backend.api(ApiRequest::MyPlaylists {
                        offset,
                        generation: self.library.playlists_generation,
                    });
                }
            }
            Page::Search => self.load_more_search(),
            _ => {}
        }
    }

    /// The next page of the kind the search page is filtered to, when one
    /// may be asked for: the committed search has answered, no page is on
    /// its way and none has failed. All shows the first set only.
    pub(crate) fn can_load_more_search(&self) -> Option<(SearchFilter, u32)> {
        let search = &self.search;
        if search.more.is_some()
            || search.more_error.is_some()
            || search.results_serial != search.serial
        {
            return None;
        }
        let offset = search.results.get()?.next_offset(search.filter)?;
        Some((search.filter, offset))
    }

    fn load_more_search(&mut self) {
        let Some((filter, offset)) = self.can_load_more_search() else {
            return;
        };
        self.search.more = Some((filter, offset));
        self.backend.api(ApiRequest::SearchMore {
            query: self.search.committed.clone(),
            filter,
            offset,
            serial: self.search.serial,
        });
    }

    fn reload(&mut self, page: Page) {
        match &page {
            Page::Home => self.load_home(true),
            Page::TopSongs => self.load_top_songs(true),
            Page::LikedSongs => self.library.liked.reset(),
            Page::Albums => self.library.albums.reset(),
            Page::Artists => self.library.artists.reset(),
            Page::Playlist(id) => {
                if let Some(playlist) = self.playlist_pages.get_mut(id) {
                    // The last edit's answer reloads the rows; a read sent
                    // now could undo the edits on screen.
                    if playlist.pending_writes > 0 {
                        return;
                    }
                    self.load_generation += 1;
                    playlist.generation = self.load_generation;
                    playlist.items.loading = true;
                    playlist.cache_complete = false;
                    // Retrying a list that never came leaves the saved songs
                    // up, as Refresh does the rows it reads again.
                    if playlist.items.total.is_some() {
                        playlist.pending_cache = None;
                    }
                    playlist.checked_at = None;
                    self.backend.api(ApiRequest::Playlist {
                        id: id.clone(),
                        generation: playlist.generation,
                    });
                    self.backend.api(ApiRequest::PlaylistItems {
                        id: id.clone(),
                        offset: 0,
                        generation: playlist.generation,
                    });
                    return;
                }
            }
            Page::Album(id) => {
                self.album_pages.remove(id);
            }
            Page::Artist(id) => {
                self.artist_pages.remove(id);
            }
            // What loaded before the failure stays, and the rest is asked for.
            Page::ArtistLikedSongs(_) => {}
            Page::Radio(seed) => {
                // A new mix replaces the songs on screen when it arrives.
                if self.refresh_radio(seed) {
                    return;
                }
                self.radio_pages.remove(seed);
            }
            // The queue page has nothing to throw away and reload: the
            // engine is the only thing that knows what the queue is.
            _ => {}
        }
        self.load_opened(page);
    }

    /// Rule 5: a chosen row of Next up plays at once, and the rows above
    /// it go with it, as if Next had been pressed down to it. The rows
    /// below stay and the context carries on underneath them.
    ///
    /// One command does it. The old remote path needed a skip per row;
    /// the engine counts the rows the way the panel draws them, so the
    /// index is all it needs — and it publishes the new queue before it
    /// opens the track, which is where the panel's immediacy comes from.
    fn play_queue_item(&mut self, index: usize, uri: String) {
        // A row played from the queue never goes through `play_request`,
        // but it is as much a choice as one that does.
        self.supersede_play_search();
        if self.resume_only() {
            // Nothing is playing and the rows on show are the remembered
            // ones, which the engine has never heard of: play them as a
            // plain list.
            let uris: Vec<String> = self
                .queue
                .queue
                .iter()
                .map(|item| item.uri().to_string())
                .collect();
            if uris.is_empty() {
                return;
            }
            let (uris, index) = cap_uris(&uris, index as u32);
            self.play_request(PlayRequest::tracks(uris).starting_at_index(index), false);
            return;
        }
        // The click names a song; if the rows shifted under the pointer,
        // the song wins over the row number.
        let row = match self.queue.queue.get(index) {
            Some(item) if item.uri() == uri => Some(index),
            _ => self.queue.queue.iter().position(|item| item.uri() == uri),
        };
        let Some(row) = row else {
            return;
        };
        self.intent_track = Some((uri.clone(), Instant::now()));
        self.set_play_pending(vec![uri]);
        self.optimistic_playing = Some((true, Instant::now()));
        self.backend.player(PlayerCommand::PlayQueued(row));
    }

    /// How many leading rows of Next up are songs queued by hand, so the
    /// view can give them their own section. The engine draws the line;
    /// before anything has played it is where the remembered queue left
    /// it (rule 9).
    pub fn queued_rows_len(&self) -> usize {
        self.queued_len.min(self.queue.queue.len())
    }

    /// The rows a closed session left, shown before anything plays, of
    /// which the first `queued` were queued by hand (rule 9). They are not
    /// live: no engine is holding them, so there is nothing to ask to
    /// clear. `App::new` restores them from the session file; demo mode,
    /// which has no session file, fabricates the same thing.
    pub(crate) fn set_remembered_queue(&mut self, rows: Vec<PlayableItem>, queued: usize) {
        self.queued_len = queued.min(rows.len());
        self.queue = Queue {
            currently_playing: None,
            queue: rows,
        };
        self.queue_is_live = false;
    }

    /// Whether there is a "Playing next" section to empty. Rule 7: the
    /// trash button shows while there is something of yours to remove —
    /// which needs no playback, only a queue the engine is holding. The
    /// remembered queue from the last session is not one the engine has
    /// heard of, so there is nothing there to ask it to clear.
    pub fn can_clear_queue(&self) -> bool {
        self.queue_is_live && self.queued_rows_len() > 0
    }

    /// Whether "Playing next" takes drops at a position (rule 10): only a
    /// queue the engine is holding can be rewritten.
    pub fn queue_takes_positions(&self) -> bool {
        self.queue_is_live
    }

    /// Whether the queue row at `index` is a song you queued that the
    /// engine can take out (rule 11). Next up plays from the album, and the
    /// remembered queue of a closed session is not the engine's.
    pub fn can_remove_from_queue(&self, index: usize) -> bool {
        self.queue_is_live && index < self.queued_rows_len()
    }

    /// Rule 11: the engine takes the rows out and the panel draws its
    /// answer, as it does for a move.
    fn remove_from_queue(&mut self, rows: Vec<(usize, String)>) {
        let rows: Vec<(usize, String)> = rows
            .into_iter()
            .filter(|(index, _)| self.can_remove_from_queue(*index))
            .collect();
        if !rows.is_empty() {
            self.backend.player(PlayerCommand::RemoveQueued(rows));
        }
    }

    /// Rule 7: Clear empties the songs queued by hand and leaves the
    /// context's own rows alone. The engine does the emptying; the panel
    /// redraws from the queue it publishes for it.
    fn clear_queue(&mut self) {
        self.queue_add_clicks.clear();
        self.queue_names.clear();
        self.backend.player(PlayerCommand::ClearQueue);
        self.toast("Queue cleared");
    }

    /// Current and upcoming track URIs, deduplicated in playback order.
    pub fn queue_playlist_uris(&self) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        let mut uris = Vec::new();
        let rows = self
            .now_playing()
            .map(|now| now.uri)
            .into_iter()
            .chain(self.queue.queue.iter().map(|item| item.uri().to_string()));
        for uri in rows {
            if seen.insert(uri.clone()) {
                uris.push(uri);
            }
        }
        uris
    }

    /// Name for a playlist created from the queue.
    pub fn queue_playlist_name(&self) -> String {
        let today = jiff::Zoned::now().strftime("%Y-%m-%d").to_string();
        format!("Queue {today}")
    }

    /// Saves the queue as a new playlist.
    fn save_queue_as_playlist(&mut self) {
        let uris = self.queue_playlist_uris();
        if uris.is_empty() {
            return;
        }
        let name = self.queue_playlist_name();
        self.actions.push(Action::CreatePlaylist {
            name,
            public: false,
            add_uris: uris,
        });
    }

    fn run_search(&mut self, query: String) {
        if query.is_empty() {
            self.search.results = Loadable::NotLoaded;
            self.search.committed.clear();
            self.search.more = None;
            self.search.more_error = None;
            return;
        }
        if query == self.search.committed && !self.search.results.needs_load() {
            return;
        }
        self.search.serial += 1;
        self.search.committed = query.clone();
        self.search.committed_run = None;
        // A page still loading for the previous query is ignored when it
        // answers.
        self.search.more = None;
        self.search.more_error = None;
        if self.search.results.get().is_none() {
            self.search.results = Loadable::Loading;
        }
        self.backend.api(ApiRequest::Search {
            query,
            serial: self.search.serial,
        });
    }

    /// A search the debounce started while the user may still be typing.
    fn run_typed_search(&mut self, query: String) {
        let serial = self.search.serial;
        self.run_search(query);
        if self.search.serial != serial {
            self.search.committed_run = Some((self.search.edit_run, true));
        }
    }

    /// Enter: searches for what the field holds and ends its run of
    /// typing. The answer, even one already on its way, may still replace
    /// a prefix the run recorded, but nothing typed later replaces it.
    fn submit_typed_search(&mut self, query: String) {
        let run = self.search.edit_run;
        self.search.edit_run += 1;
        let serial = self.search.serial;
        self.run_search(query);
        if self.search.serial != serial
            || self
                .search
                .committed_run
                .is_some_and(|(committed, _)| committed == run)
        {
            self.search.committed_run = Some((run, false));
        }
    }

    /// Records a query that found results. While typing, a pause commits
    /// each prefix in turn, so a query that extends or shortens the one the
    /// same run recorded takes its place instead of adding another. Only an
    /// entry the run itself added is replaced.
    fn remember_search(&mut self, query: &str) {
        let query = query.trim();
        if let Some((run, typing)) = self.search.committed_run {
            if let Some((entry_run, entry)) = self.search.typed_entry.take()
                && entry_run == run
                && (query.starts_with(entry.as_str()) || entry.starts_with(query))
                && self.settings.search_history.first() == Some(&entry)
            {
                self.settings.search_history.remove(0);
            }
            let added = !self
                .settings
                .search_history
                .iter()
                .any(|entry| entry == query);
            self.search.typed_entry = (typing && added).then(|| (run, query.to_string()));
        }
        self.settings.remember_search(query);
        self.settings_dirty = true;
    }

    /// Resolves user IDs that do not have a cached display name.
    pub fn request_user_names(&mut self, ids: Vec<String>) {
        // A Subsonic playlist carries its owner's name rather than an id to
        // resolve, so there is nothing to ask anybody. The map is kept
        // because the interface reads through it.
        for id in ids {
            self.user_names.entry(id.clone()).or_insert(Some(id));
        }
    }

    /// Remembers the starred flags an answer stated.
    ///
    /// This is what a `Contains` request used to ask for. The server puts
    /// `starred` on every song, album and artist it sends, so a page that
    /// has its rows already knows which hearts are filled and asks for
    /// nothing (`01-api-mapping.md`, P4.2).
    ///
    /// A heart the user just clicked is still in flight, and an answer that
    /// left the server before the click must not undo it — the
    /// optimistic-UI rule in `AGENTS.md` — so a URI with a change pending
    /// keeps what is on screen.
    fn note_saved(&mut self, flags: Vec<(String, bool)>) {
        for (uri, flag) in flags {
            if self.saved_pending.contains_key(&uri) {
                continue;
            }
            self.saved.insert(uri, flag);
        }
    }

    // ---- api responses -------------------------------------------------------

    fn handle_api(&mut self, response: ApiResponse) {
        match response {
            ApiResponse::Me(result) => match result {
                Ok(user) => {
                    self.user = Some(user);
                    let page = self.page().clone();
                    self.load_opened(page);
                    if let Some(_now) = self.now_playing() {}
                }
                Err(error) => {
                    if error.is_auth() {
                        self.auth = AuthStatus::Failed(error.sign_in_lost());
                    } else {
                        self.toast_error(format!("Couldn't load your profile: {error}"));
                    }
                }
            },
            ApiResponse::RecentlyPlayed {
                who,
                generation,
                limit,
                result,
            } => match who {
                RecentsFor::Home => {
                    if generation != self.home.generation {
                        return;
                    }
                    if let Ok(page) = &result {
                        self.note_recent_contexts(&page.items);
                    }
                    let items = result
                        .as_ref()
                        .map(|page| page.items.clone())
                        .map_err(|error| error.to_string());
                    self.home.recently_played.refresh(items);
                }
                RecentsFor::Panel => {
                    if generation != self.recents_generation {
                        return;
                    }
                    self.recents.loading = false;
                    self.recents.loaded_once = true;
                    match result {
                        Ok(page) => self.absorb_recents(page, limit),
                        Err(error) => self.recents.error = Some(error.to_string()),
                    }
                }
            },
            ApiResponse::TopTracks {
                offset,
                full,
                generation,
                result,
            } => {
                if full {
                    if generation != self.home.top_songs_generation {
                        return;
                    }
                    match result {
                        Ok(page) => {
                            let received = page.items.len() as u32;
                            let tracks = page.items;
                            let flags = starred_flags(&tracks);
                            self.note_saved(flags);
                            if offset == 0 {
                                self.home.top_songs = Loadable::Loaded(tracks);
                            } else if let Some(current) = self.home.top_songs.get_mut() {
                                current.extend(tracks);
                            }
                            if page.next.is_some() && received > 0 && offset + received < 100 {
                                self.backend.api(ApiRequest::TopTracks {
                                    offset: offset + received,
                                    full: true,
                                    generation,
                                });
                            } else {
                                self.home.top_songs_loading = false;
                                self.home.top_songs_complete = true;
                            }
                        }
                        Err(error) => {
                            self.home.top_songs.refresh(Err::<Vec<Track>, _>(error));
                            self.home.top_songs_loading = false;
                        }
                    }
                } else if generation == self.home.generation
                    && let Ok(page) = result
                {
                    let tracks = page.items;
                    let flags = starred_flags(&tracks);
                    self.note_saved(flags);
                    self.home.top_tracks = Loadable::Loaded(tracks);
                } else if generation == self.home.generation
                    && offset == 0
                    && let Err(error) = result
                    && self.home.top_tracks.get().is_none()
                {
                    self.home.top_tracks = Loadable::Failed(error.to_string());
                }
            }
            ApiResponse::TopArtists { generation, result } => {
                if generation != self.home.generation {
                    return;
                }
                self.home.top_artists.refresh(result);
            }
            ApiResponse::AlbumShelf {
                shelf,
                generation,
                result,
            } => {
                if generation != self.home.generation {
                    return;
                }
                if let Ok(albums) = &result {
                    let flags = starred_flags(albums);
                    self.note_saved(flags);
                }
                self.home.shelf_mut(shelf).refresh(result);
            }
            ApiResponse::MyPlaylists { generation, .. }
                if generation != self.library.playlists_generation => {}
            ApiResponse::SavedTracks { generation, .. }
            | ApiResponse::SavedAlbums { generation, .. }
            | ApiResponse::FollowedArtists { generation, .. }
            | ApiResponse::AlbumSongs { generation, .. }
                if generation != self.library.generation => {}
            ApiResponse::MyPlaylists { offset, result, .. } => match result {
                Ok(page) => {
                    let next_offset = page.next_offset();
                    match &mut self.library.playlists {
                        Loadable::Loaded(existing) if offset > 0 => existing.extend(page.items),
                        slot => *slot = Loadable::Loaded(page.items),
                    }
                    self.library.playlists_next = next_offset;
                    if next_offset.is_some() {
                        self.load_more(Page::Home);
                    }
                    if let Some(playlists) = self.library.playlists.get() {
                        for playlist in playlists {
                            self.saved.insert(playlist.uri.clone(), true);
                        }
                    }
                }
                Err(error) => {
                    if offset == 0 {
                        self.library.playlists = Loadable::Failed(error.to_string());
                    } else {
                        self.toast_error(format!("Couldn't load more playlists: {error}"));
                    }
                }
            },
            ApiResponse::Playlist {
                id,
                generation,
                result,
            } => {
                // The read of its first rows has the details as well, and may
                // have been faster.
                if self.playlist_pages.get(&id).is_none_or(|page| {
                    page.generation != generation
                        || page.details_saved_at == Some(generation)
                        || page.playlist.get().is_some() && !page.items.loading
                }) {
                    return;
                }
                match result {
                    Ok(playlist) => self.take_playlist_details(playlist, generation),
                    Err(error) => {
                        if let Some(page) = self.playlist_pages.get_mut(&id) {
                            page.playlist.refresh(Err(error));
                        }
                    }
                }
            }
            ApiResponse::PlaylistItems {
                id,
                offset,
                generation,
                details,
                result,
            } => {
                if self
                    .playlist_pages
                    .get(&id)
                    .is_none_or(|page| page.generation != generation)
                {
                    return;
                }
                // Read before an edit that is still on its way: the rows on
                // screen are newer, and the edit's answer reloads them.
                if let Some(page) = self
                    .playlist_pages
                    .get_mut(&id)
                    .filter(|page| page.pending_writes > 0)
                {
                    page.items.loading = false;
                    return;
                }
                // Only with the rows they belong to, or a check would find
                // nothing to read.
                let page = &self.playlist_pages[&id];
                if let Some(details) = details
                    && !page.cache_complete
                    && page.details_saved_at != Some(generation)
                {
                    self.take_playlist_details(details, generation);
                }
                let mut flags = Vec::new();
                let mut adders: Vec<String> = Vec::new();
                if let Some(page) = self.playlist_pages.get_mut(&id) {
                    match result {
                        // A page in flight from before the list was taken
                        // whole, from the disk or a check. The disk's copy
                        // may hold older hearts.
                        Ok(items) if page.cache_complete => flags = starred_flags(&items.items),
                        Err(_) if page.cache_complete => {}
                        Ok(items) => {
                            flags = starred_flags(&items.items);
                            adders = items
                                .items
                                .iter()
                                .filter_map(|item| item.added_by.as_ref()?.id.clone())
                                .filter(|id| !id.is_empty())
                                .collect();
                            page.contributors.extend(adders.iter().cloned());
                            page.items.absorb(offset, items);
                            // The rows load from the top, and songs a friend
                            // added often sit at the end; look there once.
                            if !page.tail_checked {
                                page.tail_checked = true;
                                let loaded = page.items.items.len() as u32;
                                if let Some(total) =
                                    page.items.total.filter(|total| *total > loaded)
                                {
                                    self.backend.api(ApiRequest::PlaylistSample {
                                        id: id.clone(),
                                        offset: total.saturating_sub(PLAYLIST_PAGE_SIZE),
                                        generation,
                                    });
                                }
                            }
                        }
                        Err(error) => page.items.fail(friendly_page_error(&error)),
                    }
                }
                self.note_saved(flags);
                self.request_user_names(adders);
                self.settle_saved_playlist(&id);
                self.settle_playlist_edits(&id);
                if self
                    .playlist_pages
                    .get(&id)
                    .is_some_and(|page| page.items.is_complete() && !page.cache_complete)
                {
                    self.store_whole_playlist(&id);
                }
                // A sorted table means the whole list, not the loaded part.
                if self.table_sorts.contains_key(&Page::Playlist(id.clone())) {
                    self.load_more(Page::Playlist(id));
                }
            }
            ApiResponse::PlaylistSample {
                id,
                generation,
                result,
            } => {
                if self
                    .playlist_pages
                    .get(&id)
                    .is_none_or(|page| page.generation != generation || page.pending_writes > 0)
                {
                    return;
                }
                let mut adders: Vec<String> = Vec::new();
                if let Ok(items) = result
                    && let Some(page) = self.playlist_pages.get_mut(&id)
                {
                    adders = items
                        .items
                        .iter()
                        .filter_map(|item| item.added_by.as_ref()?.id.clone())
                        .filter(|id| !id.is_empty())
                        .collect();
                    page.contributors.extend(adders.iter().cloned());
                }
                self.request_user_names(adders);
            }
            ApiResponse::PlaylistHolds { id, uri, result } => {
                // Only the look that still waits for it: an edit since then
                // knows better than this read.
                if uri == self.song_playlists_uri && self.song_playlists.get(&id) == Some(&None) {
                    match result {
                        Ok(holds) => {
                            self.song_playlists.insert(id, Some(holds));
                        }
                        Err(error) => {
                            log::debug!("couldn't look for a song in a playlist: {error}");
                            self.song_playlists.remove(&id);
                        }
                    }
                }
            }
            ApiResponse::CoverRechecked { url, changed } => self.cover_rechecked(&url, changed),
            ApiResponse::ListedPlaylists { generation, result } => {
                self.playlists_listed(generation, result);
            }
            ApiResponse::WholePlaylist {
                id,
                generation,
                result,
            } => self.playlist_reread(&id, generation, result),
            ApiResponse::PlaylistCreated(result) => {
                self.playlist_busy = false;
                match result {
                    Ok(playlist) => {
                        self.toast(format!("Created {}", playlist.name));
                        if let Some(playlists) = self.library.playlists.get_mut() {
                            playlists.insert(0, playlist.clone());
                        }
                        self.saved.insert(playlist.uri.clone(), true);
                        if let Some(Dialog::CreatePlaylist { add_uris, .. }) = self.dialog.take()
                            && !add_uris.is_empty()
                        {
                            // The page counts the songs on their way, so it
                            // reads its rows once they are in: a read sent
                            // now could miss them and still land last.
                            self.playlist_pages.entry(playlist.id.clone()).or_default();
                            self.send_playlist_write(ApiRequest::AddToPlaylist {
                                playlist_id: playlist.id.clone(),
                                playlist_name: playlist.name.clone(),
                                uris: add_uris,
                                position: None,
                            });
                        }
                        self.open(Page::Playlist(playlist.id));
                    }
                    Err(error) => {
                        self.toast_error(format!("Couldn't create the playlist: {error}"))
                    }
                }
            }
            ApiResponse::PlaylistCover { generation, result } => {
                if let Some(editor) = self.playlist_editor(generation) {
                    editor.uploaded = match result {
                        Ok(Some(uploaded)) => Loadable::Loaded(uploaded),
                        Ok(None) | Err(crate::api::subsonic::NativeError::NotNavidrome) => {
                            Loadable::NotLoaded
                        }
                        Err(error) => Loadable::Failed(error.cover_message()),
                    };
                }
            }
            ApiResponse::PlaylistUpdated { generation, result } => {
                self.playlist_updated(generation, result);
            }
            ApiResponse::PlaylistItemsChanged {
                id,
                message,
                result,
            } => {
                self.playlist_busy = false;
                // Rows are read again only once every edit has its answer;
                // until then a read could come from between them.
                let settled = self.playlist_pages.get_mut(&id).is_none_or(|page| {
                    page.pending_writes = page.pending_writes.saturating_sub(1);
                    page.pending_writes == 0
                });
                // Not every answer says which version the playlist is now.
                // The one from before is not it, and must not be what the
                // songs on the disk are held against.
                if let Some(page) = self.playlist_pages.get_mut(&id)
                    && let Some(playlist) = page.playlist.get_mut()
                {
                    playlist.snapshot_id = result.as_ref().ok().cloned().flatten();
                }
                // One that failed may have changed something all the same.
                if settled {
                    self.await_playlist_cover(&id);
                }
                match result {
                    Ok(snapshot) => {
                        if !message.is_empty() {
                            self.toast(message);
                        }
                        if settled {
                            self.retire_playlist_reads(&id);
                        }
                        if matches!(self.page(), Page::Playlist(current) if *current == id) {
                            self.ensure_loaded(Page::Playlist(id.clone()));
                        }
                        if let Some(playlists) = self.library.playlists.get_mut() {
                            for playlist in playlists.iter_mut().filter(|p| p.id == id) {
                                playlist.snapshot_id = snapshot.clone();
                            }
                        }
                    }
                    Err(error) => {
                        self.toast_error(format!("Playlist change failed: {error}"));
                        // What it holds is the server's to say again.
                        self.playlist_edits.remove(&id);
                        if settled {
                            self.retire_playlist_reads(&id);
                            if let Some(page) = self.playlist_pages.get_mut(&id) {
                                page.contributors.clear();
                            }
                            self.ensure_loaded(Page::Playlist(id));
                        }
                    }
                }
            }
            ApiResponse::PlaylistDeleted { id, result } => match result {
                Ok(()) => {
                    self.saved.remove(&convert::uri(Kind::Playlist, &id));
                    self.awaited_covers.forget(&id);
                    self.toast("Playlist deleted");
                    self.load_playlists();
                    if matches!(self.page(), Page::Playlist(current) if *current == id) {
                        self.open(Page::Home);
                    }
                }
                Err(error) => {
                    self.toast_error(format!("Couldn't delete the playlist: {error}"));
                    self.load_playlists();
                }
            },
            ApiResponse::SavedTracks { offset, result, .. } => {
                let list = &mut self.library.liked;
                let outdated = std::mem::take(&mut self.liked_outdated);
                match result {
                    _ if outdated => list.loading = false,
                    Ok(page) => {
                        let starred = |item: &SavedTrack| (item.track.uri.clone(), true);
                        let flags = page.items.iter().map(starred).collect();
                        list.absorb(offset, page);
                        self.note_saved(flags);
                    }
                    Err(error) => return list.fail(error.to_string()),
                }
                if self.every_liked_song_wanted() || (outdated && *self.page() == Page::LikedSongs)
                {
                    self.load_more(Page::LikedSongs);
                }
            }
            ApiResponse::SavedAlbums { offset, result, .. } => match result {
                Ok(page) => {
                    for item in &page.items {
                        self.saved.insert(item.album.uri.clone(), true);
                    }
                    self.library.albums.absorb(offset, page);
                }
                Err(error) => self.library.albums.fail(error.to_string()),
            },
            ApiResponse::FollowedArtists { after, result, .. } => {
                let list = &mut self.library.artists;
                list.loading = false;
                list.loaded_once = true;
                match result {
                    Ok(page) => {
                        if after.is_none() {
                            list.items.clear();
                        }
                        let received = page.items.len();
                        for artist in &page.items {
                            self.saved.insert(artist.uri.clone(), true);
                        }
                        list.items.extend(page.items);
                        let next = page.cursors.and_then(|cursors| cursors.after);
                        list.complete = next.is_none() || received == 0;
                        list.after = next;
                        list.error = None;
                    }
                    Err(error) => list.error = Some(error.to_string()),
                }
            }
            ApiResponse::SavedChanged {
                uris,
                saved,
                done,
                result,
            } => {
                // What each was before the click, or since the answer to an
                // earlier one.
                let mut before: HashMap<&String, Option<bool>> = HashMap::new();
                for uri in &uris {
                    before.entry(uri).or_insert_with(|| {
                        let pending = self.saved_pending.remove(uri);
                        pending.unwrap_or_else(|| self.saved.get(uri).copied())
                    });
                }
                // They change one at a time, so the ones before a failure
                // stay changed. A song named twice is one star, and is only
                // looked at once.
                let (changed, left) = uris.split_at(done.min(uris.len()));
                let mut liked = 0;
                let mut new_likes = Vec::new();
                for uri in changed {
                    let Some(before) = before.remove(uri) else {
                        continue;
                    };
                    self.saved.insert(uri.clone(), saved);
                    match util::uri_kind(uri) {
                        Some("track") => {
                            if before != Some(saved) {
                                liked += if saved { 1 } else { -1 };
                            }
                            self.liked_outdated |= self.library.liked.loading;
                            if saved {
                                new_likes.push(uri);
                            } else {
                                self.library.liked.retain(|item| item.track.uri != *uri);
                            }
                        }
                        Some("album") => self.library.albums.reset(),
                        Some("artist") => self.library.artists.reset(),
                        _ => {}
                    }
                }
                for uri in left {
                    if let Some(before) = before.remove(uri) {
                        self.saved.insert(uri.clone(), before.unwrap_or(!saved));
                    }
                }
                let total = self.library.liked.total;
                let total = total.map(|total| total.saturating_add_signed(liked));
                self.list_new_likes(&new_likes);
                self.library.liked.total = total;
                match result {
                    Ok(()) => {
                        let message =
                            match (uris.first().and_then(|uri| util::uri_kind(uri)), saved) {
                                (Some("track"), true) => "Added to Liked Songs",
                                (Some("track"), false) => "Removed from Liked Songs",
                                (Some("artist"), true) => "Artist added to Your Library",
                                (Some("artist"), false) => "Artist removed from Your Library",
                                (_, true) => "Saved to Your Library",
                                (_, false) => "Removed from Your Library",
                            };
                        self.toast(message);
                    }
                    Err(error) => {
                        self.toast_error(format!("Couldn't update your library: {error}"));
                    }
                }
            }
            ApiResponse::Search {
                query,
                serial,
                result,
            } => {
                if serial != self.search.serial || query != self.search.committed {
                    return;
                }
                if let Ok(results) = &result {
                    self.note_saved(search_starred_flags(results));
                    self.remember_search(&query);
                    self.search.results_serial = serial;
                }
                self.search.results.refresh(result);
            }
            ApiResponse::SearchMore {
                query,
                filter,
                offset,
                serial,
                result,
            } => {
                if serial != self.search.serial
                    || query != self.search.committed
                    || self.search.more != Some((filter, offset))
                {
                    return;
                }
                self.search.more = None;
                match result {
                    Ok(more) => {
                        self.note_saved(search_starred_flags(&more));
                        if let Some(results) = self.search.results.get_mut()
                            && results.next_offset(filter) == Some(offset)
                        {
                            results.append(filter, more);
                        }
                    }
                    Err(error) => self.search.more_error = Some(error.to_string()),
                }
            }
            ApiResponse::PlaySearch {
                query,
                serial,
                result,
            } => {
                if serial != self.play_search_serial {
                    // Superseded by a newer search or by something the
                    // listener played meanwhile.
                    return;
                }
                match result {
                    Ok(Some(uri)) => self.actions.push(Action::PlaySearchMatch { uri, serial }),
                    Ok(None) => self.toast(format!(
                        "Nothing on your server matches \u{201c}{query}\u{201d}"
                    )),
                    Err(error) => self.toast_error(format!(
                        "Couldn't search for \u{201c}{query}\u{201d}: {error}"
                    )),
                }
            }
            ApiResponse::Artist { id, result } => {
                if let Ok(artist) = &result {
                    if let Some(image) = pick_image(&artist.images, 64) {
                        self.tint_for(Some(image));
                    }
                    if let Some(page) = self.artist_pages.get_mut(&id)
                        && page.top_tracks.needs_load()
                    {
                        page.top_tracks = Loadable::Loading;
                        self.backend
                            .api(ApiRequest::ArtistTopTracks { id: id.clone() });
                    }
                }
                if let Some(page) = self.artist_pages.get_mut(&id) {
                    page.artist = Loadable::from_result(result);
                }
            }
            ApiResponse::ArtistTopTracks { id, result } => {
                if let Ok(tracks) = &result {
                    let flags = starred_flags(tracks);
                    self.note_saved(flags);
                }
                if let Some(page) = self.artist_pages.get_mut(&id) {
                    page.top_tracks = Loadable::from_result(result);
                }
            }
            ApiResponse::ArtistAlbums {
                id,
                groups,
                offset,
                result,
            } => {
                if let Some(page) = self.artist_pages.get_mut(&id) {
                    let list = page.albums.entry(groups).or_default();
                    match result {
                        Ok(albums) => list.absorb(offset, albums),
                        Err(error) => list.fail(error.to_string()),
                    }
                }
            }
            ApiResponse::RelatedArtists { id, result } => {
                if let Some(page) = self.artist_pages.get_mut(&id) {
                    page.related = Loadable::from_result(result);
                }
            }
            ApiResponse::Album { id, result } => {
                let mut flags = Vec::new();
                if let Ok(album) = &result
                    && let Some(image) = pick_image(&album.images, 64)
                {
                    self.tint_for(Some(image));
                }
                if let Some(page) = self.album_pages.get_mut(&id) {
                    match result {
                        Ok(mut album) => {
                            if let Some(tracks) = album.tracks.take() {
                                flags = starred_flags(&tracks.items);
                                page.tracks.absorb(0, tracks);
                            }
                            flags.extend(starred_flags(std::slice::from_ref(&album)));
                            page.album = Loadable::Loaded(album);
                            if !page.tracks.loaded_once {
                                page.tracks.loading = true;
                                self.backend.api(ApiRequest::AlbumTracks { id, offset: 0 });
                            }
                        }
                        Err(error) => page.album = Loadable::Failed(error.to_string()),
                    }
                }
                self.note_saved(flags);
            }
            ApiResponse::AlbumSongs { target, result, .. } => match result {
                Ok(songs) => {
                    self.note_saved(starred_flags(&songs));
                    self.add_album_songs(target, songs);
                }
                Err(error) => {
                    self.toast_error(format!("Couldn't load the album's songs: {error}"));
                }
            },
            ApiResponse::AlbumTracks { id, offset, result } => {
                let mut flags = Vec::new();
                if let Some(page) = self.album_pages.get_mut(&id) {
                    match result {
                        Ok(tracks) => {
                            flags = starred_flags(&tracks.items);
                            page.tracks.absorb(offset, tracks);
                        }
                        Err(error) => page.tracks.fail(error.to_string()),
                    }
                }
                self.note_saved(flags);
                // A sorted table means the whole list, not the loaded part.
                if self.table_sorts.contains_key(&Page::Album(id.clone())) {
                    self.load_more(Page::Album(id));
                }
            }
            ApiResponse::Radio {
                seed,
                generation,
                result,
            } => self.receive_radio(&seed, generation, result),
            ApiResponse::NowPlaying { generation, result } => {
                self.receive_listeners(generation, result)
            }
            ApiResponse::Track { id, result } => {
                self.track_requests.remove(&id);
                if let Ok(track) = result {
                    let flags = starred_flags(std::slice::from_ref(&track));
                    self.note_saved(flags);
                    self.track_cache.insert(id.clone(), track);
                    self.track_used.insert(id, Instant::now());
                }
            }
        }
    }

    // ---- navigation ------------------------------------------------------------

    pub fn open(&mut self, page: Page) {
        if page == Page::Settings {
            // Palette files added or edited since are listed by the time
            // the Theme picker is reached.
            self.load_custom_themes();
        }
        self.page_used.insert(page.clone(), Instant::now());
        if *self.page() == page {
            self.load_opened(page.clone());
            self.retain_table_rows(&page);
            return;
        }
        self.history.truncate(self.history_index + 1);
        self.history.push(page.clone());
        if self.history.len() > 60 {
            self.history.remove(0);
        }
        self.history_index = self.history.len() - 1;
        self.load_opened(page.clone());
        self.retain_table_rows(&page);
        self.evict_stale_pages();
    }

    /// Drops page caches past their caps, least recently used first,
    /// keeping the open page, the playing context, and every playlist while
    /// an edit to one is on its way. Song details are an LRU of 800 that
    /// keeps the playing song. Table rows of dropped pages go with them.
    fn evict_stale_pages(&mut self) {
        const MAX_PLAYLIST_PAGES: usize = 12;
        const MAX_ALBUM_PAGES: usize = 16;
        const MAX_ARTIST_PAGES: usize = 10;
        const MAX_RADIO_PAGES: usize = 6;
        const MAX_TRACK_CACHE: usize = 800;

        let mut protected: HashSet<Page> = HashSet::new();
        protected.insert(self.page().clone());
        if let Page::ArtistLikedSongs(id) = self.page() {
            protected.insert(Page::Artist(id.clone()));
        }
        if let Some(uri) = self.playing_context_uri() {
            match convert::parse_uri(&uri) {
                Some((Kind::Playlist, id)) => protected.insert(Page::Playlist(id.into())),
                Some((Kind::Album, id)) => protected.insert(Page::Album(id.into())),
                Some((Kind::Artist | Kind::ArtistLiked, id)) => {
                    protected.insert(Page::Artist(id.into()))
                }
                _ => convert::radio_seed(&uri)
                    .is_some_and(|seed| protected.insert(Page::Radio(seed))),
            };
        }
        if self.playlist_busy {
            protected.extend(self.playlist_pages.keys().cloned().map(Page::Playlist));
        }
        evict_lru_map(
            &mut self.playlist_pages,
            &self.page_used,
            |id| Page::Playlist(id.to_string()),
            &protected,
            MAX_PLAYLIST_PAGES,
        );
        evict_lru_map(
            &mut self.album_pages,
            &self.page_used,
            |id| Page::Album(id.to_string()),
            &protected,
            MAX_ALBUM_PAGES,
        );
        evict_lru_map(
            &mut self.artist_pages,
            &self.page_used,
            |id| Page::Artist(id.to_string()),
            &protected,
            MAX_ARTIST_PAGES,
        );
        evict_lru_map(
            &mut self.radio_pages,
            &self.page_used,
            |seed| Page::Radio(seed.to_string()),
            &protected,
            MAX_RADIO_PAGES,
        );
        self.page_used.retain(|page, _| match page {
            Page::Playlist(id) => self.playlist_pages.contains_key(id),
            Page::Album(id) => self.album_pages.contains_key(id),
            Page::Artist(id) | Page::ArtistLikedSongs(id) => self.artist_pages.contains_key(id),
            Page::Radio(seed) => self.radio_pages.contains_key(seed),
            _ => true,
        });
        if self.track_cache.len() > MAX_TRACK_CACHE {
            let playing = self.now_playing().and_then(|now| now.id);
            let overflow = self.track_cache.len() - MAX_TRACK_CACHE;
            let mut victims: Vec<(Option<Instant>, String)> = self
                .track_cache
                .keys()
                .filter(|id| playing.as_ref() != Some(*id))
                .map(|id| (self.track_used.get(id).copied(), id.clone()))
                .collect();
            victims.sort();
            for (_, id) in victims.into_iter().take(overflow) {
                self.track_cache.remove(&id);
                self.track_used.remove(&id);
            }
        }
        let current = self.page().clone();
        self.retain_table_rows(&current);
    }

    pub fn can_go_back(&self) -> bool {
        self.history_index > 0
    }

    pub fn can_go_forward(&self) -> bool {
        self.history_index + 1 < self.history.len()
    }

    // ---- playback --------------------------------------------------------------

    /// Remembers `uri` as the most recently played context, for the
    /// sidebar's order.
    fn note_recent_context(&mut self, uri: &str) {
        self.session_dirty = true;
        // Parsed, not searched: a radio's URI names its seed's kind too.
        if !matches!(
            convert::parse_uri(uri),
            Some((Kind::Playlist | Kind::Album | Kind::Collection, _))
        ) {
            return;
        }
        self.recent_contexts.retain(|held| held != uri);
        self.recent_contexts.insert(0, uri.to_string());
        self.recent_contexts.truncate(60);
    }

    /// Notes every context in a page of play history, oldest first, so
    /// the newest ends up at the front of the sidebar's order.
    fn note_recent_contexts(&mut self, history: &[crate::api::models::PlayHistory]) {
        let contexts: Vec<String> = history
            .iter()
            .rev()
            .filter_map(|play| play.context.as_ref().map(|context| context.uri.clone()))
            .collect();
        for context in contexts {
            self.note_recent_context(&context);
        }
    }

    /// Merges local and server history for the Recent tab.
    pub(crate) fn rebuild_recents(&mut self) {
        self.recents_view = crate::history::merged(self.plays.plays(), &self.recents.items).into();
    }

    /// Adds a page of play history to the Recents tab.
    ///
    /// Repeated plays remain separate. Only identical track-and-time entries
    /// are deduplicated across page boundaries.
    ///
    /// The server paginates backwards; a short page ends the list.
    fn absorb_recents(
        &mut self,
        page: crate::api::models::CursorPage<crate::api::models::PlayHistory>,
        limit: u32,
    ) {
        self.note_recent_contexts(&page.items);
        self.recents.error = None;
        let short_page = (page.items.len() as u32) < limit;
        let cursor = page.cursors.as_ref().and_then(|c| c.before.clone());
        let mut seen: std::collections::HashSet<(String, Option<String>)> = self
            .recents
            .items
            .iter()
            .map(|play| (play.track.uri.clone(), play.played_at.clone()))
            .collect();
        let fresh: Vec<crate::api::models::PlayHistory> = page
            .items
            .into_iter()
            .filter(|play| seen.insert((play.track.uri.clone(), play.played_at.clone())))
            .collect();
        let flags = starred_flags(&fresh);
        self.recents.items.extend(fresh);
        match cursor {
            Some(cursor) if !short_page => self.recents.after = Some(cursor),
            _ => {
                self.recents.complete = true;
                self.recents.after = None;
            }
        }
        self.note_saved(flags);
        self.rebuild_recents();
    }

    /// Loaded track URIs for a context, in display order.
    fn context_track_uris(&self, context_uri: &str) -> Option<Vec<String>> {
        let uris: Vec<String> = if let Some(id) = convert::id_of(context_uri, Kind::Playlist) {
            self.playlist_pages
                .get(id)?
                .items
                .items
                .iter()
                .filter_map(|item| item.playable())
                .map(|item| item.uri().to_string())
                .collect()
        } else if let Some(id) = convert::id_of(context_uri, Kind::Album) {
            self.album_pages
                .get(id)?
                .tracks
                .items
                .iter()
                .map(|track| track.uri.clone())
                .collect()
        } else if context_uri == COLLECTION_URI {
            self.library
                .liked
                .items
                .iter()
                .map(|item| item.track.uri.clone())
                .collect()
        } else {
            let id = convert::id_of(context_uri, Kind::ArtistLiked)?;
            self.liked_songs_by(id)
                .map(|item| item.track.uri.clone())
                .collect()
        };
        (!uris.is_empty()).then_some(uris)
    }

    fn random_track_in(&self, context_uri: &str) -> Option<String> {
        let uris = self.context_track_uris(context_uri)?;
        Some(uris[rand::random_range(0..uris.len())].clone())
    }

    /// Where a shuffled play of `context_uri` begins, as an offset by
    /// track URI: a random one of the rows the app holds. When it holds none,
    /// the engine receives no offset and chooses from the context itself.
    fn shuffle_start(&self, context_uri: &str) -> (Option<String>, Option<u32>) {
        if let Some(uri) = self.random_track_in(context_uri) {
            return (Some(uri), None);
        }
        (None, None)
    }

    /// With `shuffle_first`, shuffle is turned on before playback starts,
    /// in one ordered exchange: two independent requests race, and shuffle
    /// sometimes lost.
    fn play_request(&mut self, request: PlayRequest, shuffle_first: bool) {
        // Whatever starts now outranks a play-search still in flight.
        self.supersede_play_search();
        // A play from a row names its row again after this.
        self.played_row = None;
        self.start_play(request, shuffle_first);
    }

    /// A playback choice made now: a play-search still in flight must not
    /// undo it when it answers.
    fn supersede_play_search(&mut self) {
        self.play_search_serial = self.play_search_serial.wrapping_add(1);
    }

    /// Replays a play that waited for the engine. It keeps the precedence
    /// it took when it was asked for, so a play-search sent while it waited
    /// still plays its match.
    fn replay_queued_play(&mut self) {
        if let Some(request) = self.queued_play.take() {
            self.start_play(request, false);
        }
    }

    fn start_play(&mut self, request: PlayRequest, shuffle_first: bool) {
        // Shuffle applies across contexts until disabled. A selected row still
        // starts first; otherwise choose a random starting track.
        let mut request = request;
        if shuffle_first {
            self.shuffle_wanted = true;
            self.shuffle_set_at = Some(Instant::now());
        }
        let shuffle = shuffle_first || self.shuffle_wanted;
        if shuffle
            && request.offset_uri.is_none()
            && request.offset_position.is_none()
            && request.uris.is_empty()
            && let Some(context) = request.context_uri.clone()
        {
            (request.offset_uri, request.offset_position) = self.shuffle_start(&context);
        }
        let mut keys: Vec<String> = Vec::new();
        if let Some(context) = &request.context_uri {
            keys.push(context.clone());
        }
        if let Some(offset) = &request.offset_uri {
            keys.push(offset.clone());
        }
        match request.offset_position {
            // The play starts at a chosen row; only that row is starting.
            Some(position) => {
                if let Some(uri) = request.uris.get(position as usize) {
                    keys.push(uri.clone());
                }
            }
            // No chosen row: the list starts at its first song.
            None if request.offset_uri.is_none() => {
                if let Some(first) = request.uris.first() {
                    keys.push(first.clone());
                }
            }
            None => {}
        }
        // A resumed session starts at the album's row (`offset_uri`) with a
        // queued song playing over it, and the song is what the player bar
        // owes the moment Play is pressed.
        if let Some(current) = &request.restore_current {
            keys.insert(0, current.clone());
        }
        self.intent_track = keys
            .iter()
            .find(|key| convert::id_of(key, Kind::Track).is_some())
            .cloned()
            .map(|uri| (uri, Instant::now()));
        self.set_play_pending(keys);
        if let Some(context) = request.context_uri.clone() {
            self.note_recent_context(&context);
        }
        // Show a context as playing at once, or clear the previous context for
        // a plain track list. The engine's state catches up behind it.
        self.assumed_context = Some(AssumedContext {
            uri: request.context_uri.clone().unwrap_or_default(),
            shuffle: shuffle.then_some(true),
            at: Instant::now(),
        });
        if let Some(context) = request.context_uri.clone() {
            self.check_played_playlist(&context);
        }
        if !self.local.connected {
            self.queued_play = Some(request);
            return;
        }
        self.queued_play = None;
        // Rule 9: the songs owed to the queue go out with this play, once.
        if !request.restore_queued.is_empty() {
            self.resume_queue.clear();
            self.session_dirty = true;
        }
        let load = local_load(&request, shuffle);
        self.local_list = load.context_uri.is_none().then(|| load.uris.clone());
        let shuffle_after = shuffle && load.shuffle.is_none() && !load.uris.is_empty();
        self.backend.player(PlayerCommand::Load(load));
        if shuffle_after {
            self.backend.player(PlayerCommand::Shuffle(true));
        }
        self.optimistic_playing = Some((true, Instant::now()));
    }

    /// Settles what becomes of a playlist's saved songs after the server
    /// said something about it, once nothing acts on them on screen.
    fn settle_saved_playlist(&mut self, id: &str) {
        let shown = matches!(self.page(), Page::Playlist(open) if open == id);
        if !(shown && self.rows_held)
            && let Some(saved) = self.try_adopt_playlist_cache(id)
        {
            self.keep_picked_songs(id, &saved.rows);
        }
    }

    /// Adopt a playlist's disk cache once both it and the live playlist
    /// are here, the backend snapshot still matches and the cache holds as
    /// many songs as the server counts. Any other is never taken for the
    /// list: it is let go, and answered here, once the server's rows are in.
    fn try_adopt_playlist_cache(&mut self, id: &str) -> Option<SavedPlaylist> {
        let page = self.playlist_pages.get_mut(id)?;
        // A cache read before an edit still on its way is older than the
        // rows on screen.
        if page.pending_writes > 0 {
            return page.pending_cache.take();
        }
        let playlist = page.playlist.get()?;
        let saved = page.pending_cache.take()?;
        // `changed` moves with every edit, but only to the second; a cache
        // with the wrong number of songs cannot be the list. A playlist
        // changed since makes the cache history, and the live request
        // establishes the rows and their order.
        if playlist.snapshot_id.as_ref() == Some(&saved.snapshot)
            && playlist.track_total() as usize == saved.rows.len()
            && !page.items.is_complete()
            && !page.cache_complete
        {
            let key = Page::Playlist(id.to_string());
            let picked = self.picked_places(&key);
            self.take_whole_playlist(id, saved.rows);
            if let Some(picked) = picked {
                // The rows are in the places they had.
                self.pick_rows(&key, MOVED_ROWS, picked);
            }
            None
        } else if page.items.total.is_none() {
            page.pending_cache = Some(saved);
            None
        } else {
            Some(saved)
        }
    }

    /// Takes a playlist's whole list as its rows, with nothing of it left to
    /// read.
    fn take_whole_playlist(&mut self, id: &str, items: Vec<crate::api::models::PlaylistItem>) {
        let Some(page) = self.playlist_pages.get_mut(id) else {
            return;
        };
        let adders: Vec<String> = items
            .iter()
            .filter_map(|item| item.added_by.as_ref()?.id.clone())
            .filter(|id| !id.is_empty())
            .collect();
        page.contributors.extend(adders.iter().cloned());
        page.items.set_cached(items);
        page.cache_complete = true;
        self.request_user_names(adders);
        self.settle_playlist_edits(id);
    }

    /// Remembers a playlist's whole list on disk, under its snapshot.
    fn store_whole_playlist(&self, id: &str) {
        if let Some(page) = self.playlist_pages.get(id)
            && let Some(snapshot) = page
                .playlist
                .get()
                .and_then(|playlist| playlist.snapshot_id.clone())
        {
            self.backend.send(Command::StorePlaylistCache {
                id: id.to_string(),
                snapshot,
                items: page.items.items.clone(),
            });
        }
    }

    /// Play what was playing when the app last closed, with the queue that
    /// was underneath it. `false` when nothing is known to resume.
    ///
    /// Rule 9: the songs queued by hand travel with this play rather than
    /// being added once it has started, so the engine's first answer is the
    /// whole queue and the panel never draws a resumed session short. They
    /// stay owed until it goes out: a play waiting for the engine can be
    /// paused, or the app closed, before it starts.
    fn resume_last(&mut self) -> bool {
        let Some(track) = self.resume_track.clone() else {
            return false;
        };
        let mut request = match self.resume_context.clone() {
            // A radio was the songs it showed, which did not outlive the
            // session: the song plays on alone, still the radio's.
            Some(context) if convert::radio_seed(&context).is_some() => PlayRequest {
                context_uri: Some(context),
                ..PlayRequest::tracks(vec![track])
            },
            Some(context) => {
                // The album goes back to the row it was on, which is not
                // the remembered track when a queued song was playing over
                // the top of it.
                let at = self
                    .resume_context_track
                    .clone()
                    .filter(|at| *at != track)
                    .unwrap_or_else(|| track.clone());
                let mut request = PlayRequest::context(context).starting_at_uri(at.clone());
                if at != track {
                    request.restore_current = Some(track);
                }
                request
            }
            None => PlayRequest::tracks(vec![track]),
        };
        request.restore_queued = self.resume_queue.clone();
        request.restore_repeat = Some(self.local_repeat());
        request.position_ms = self.resume_position_ms;
        self.play_request(request, false);
        true
    }

    fn toggle_play(&mut self) {
        // A play waiting for the engine counts as playing, so a press while
        // it waits pauses it. The engine has no song yet to pause as well.
        if self.cancel_queued_play() {
            return;
        }
        let playing = self.now_playing().map(|now| now.playing);
        if self.local.is_active() {
            self.backend.player(PlayerCommand::Toggle);
        } else {
            if !self.resume_last() {
                self.toast("Pick something to play");
            }
            return;
        }
        if let Some(playing) = playing {
            self.optimistic_playing = Some((!playing, Instant::now()));
        }
    }

    fn seek(&mut self, position_ms: u32) {
        // Dragging the bar under the remembered song moves the point a press
        // of play will resume from; there is no stream to seek yet.
        if self.now_playing_live().is_none() && self.resume_track.is_some() {
            self.resume_position_ms = position_ms;
            self.session_dirty = true;
            return;
        }
        let unanswered = self
            .held_seek
            .as_ref()
            .filter(|held| held.at.elapsed() < PLAYBACK_HOLD)
            .map_or(0, |held| held.unanswered);
        self.held_seek = Some(HeldSeek {
            position_ms,
            at: Instant::now(),
            unanswered: unanswered + 1,
        });
        self.backend.player(PlayerCommand::Seek(position_ms));
    }

    /// The volume this side set that the engine has yet to confirm, if the
    /// hold is still good. Clears itself once the engine agrees or it expires.
    fn held_local_volume(&mut self, reported: u16) -> Option<u16> {
        match self.pending_local_volume {
            Some((volume, at)) if volume != reported && at.elapsed() < OPTIMISTIC_HOLD => {
                Some(volume)
            }
            _ => {
                self.pending_local_volume = None;
                None
            }
        }
    }

    /// `settle` is false while the slider is still moving: the level is heard
    /// at once, and the engine is told where it ended up on release.
    fn set_volume(&mut self, percent: u8, settle: bool) {
        let percent = percent.min(100);
        let volume = percent_to_volume(percent);
        self.local.volume = volume;
        self.pending_local_volume = Some((volume, Instant::now()));
        if self.settings.volume != volume {
            self.settings.volume = volume;
            self.settings_dirty = true;
        }
        self.backend.player(if settle {
            PlayerCommand::Volume(volume)
        } else {
            PlayerCommand::VolumePreview(volume)
        });
    }

    fn set_shuffle(&mut self, shuffle: bool) {
        self.shuffle_wanted = shuffle;
        self.shuffle_set_at = Some(Instant::now());
        self.session_dirty = true;
        if let Some(assumed) = &mut self.assumed_context {
            assumed.shuffle = Some(shuffle);
        }
        self.local.shuffle = shuffle;
        self.backend.player(PlayerCommand::Shuffle(shuffle));
    }

    /// The repeat mode playback follows: the engine's once it has a song,
    /// until then the one the last run saved.
    fn local_repeat(&self) -> RepeatMode {
        if self.local.track.is_some() {
            self.local.repeat
        } else {
            self.repeat_wanted
        }
    }

    fn set_repeat(&mut self, mode: RepeatMode) {
        self.local.repeat = mode;
        self.repeat_wanted = mode;
        self.session_dirty = true;
        self.backend.player(PlayerCommand::Repeat(mode));
    }

    /// Adds a row to Next up immediately, before the context's upcoming rows.
    fn add_to_queue(&mut self, uri: String, label: String) {
        if self.queued_moments_ago(&uri) {
            return;
        }
        self.queue_one(uri, label, true);
    }

    /// Whether `uri` was queued so recently that asking again is the same
    /// click arriving twice. One double-click is one wish; two separate
    /// asks are two rows.
    fn queued_moments_ago(&mut self, uri: &str) -> bool {
        self.queue_add_clicks
            .retain(|(_, at)| at.elapsed() < QUEUE_ADD_DEBOUNCE);
        self.queue_add_clicks
            .iter()
            .any(|(clicked, _)| clicked == uri)
    }

    /// Rule 2: one song, or an album, playlist or artist as its songs,
    /// queued after what was queued before it and ahead of the playing
    /// album's own rows. The engine puts it there and says so; all this
    /// owes is the ask, the name to draw until the server describes the
    /// row, and one toast.
    ///
    /// `announce` is false when a batch should produce one toast.
    fn queue_one(&mut self, uri: String, label: String, announce: bool) {
        if convert::parse_uri(&uri).is_none() {
            return;
        }
        self.queue_add_clicks.push((uri.clone(), Instant::now()));
        // An album's rows arrive with their songs; only a lone song needs a
        // name to draw until the server describes it.
        if !label.is_empty() && convert::id_of(&uri, Kind::Track).is_some() {
            self.queue_names.insert(uri.clone(), label.clone());
        }
        if announce {
            self.toast(format!("{label} added to queue"));
        }
        self.backend.player(PlayerCommand::AddToQueue(uri));
    }

    /// Stars or unstars songs, albums or artists, in this order.
    fn set_saved(&mut self, uris: Vec<String>, saved: bool) {
        if uris.is_empty() {
            return;
        }
        for uri in &uris {
            let before = self.saved.insert(uri.clone(), saved);
            // Held until the server answers, so that a page loading underneath
            // cannot draw the flag the click just changed (see `note_saved`).
            self.saved_pending.entry(uri.clone()).or_insert(before);
        }
        self.backend.api(ApiRequest::SetSaved { uris, saved });
    }

    /// Adds a dropped album's songs where it was dropped. They are read
    /// whole first, unless its page already holds them all, so that a part
    /// of an album is never added as if it were the album.
    fn add_album(&mut self, album: &DragAlbum, target: AlbumTarget) {
        if let Some(page) = self.album_pages.get(&album.id)
            && page.tracks.is_complete()
        {
            let songs = page.tracks.items.clone();
            self.add_album_songs(target, songs);
            return;
        }
        self.backend.api(ApiRequest::AlbumSongs {
            id: album.id.clone(),
            target,
            generation: self.library.generation,
        });
        self.toast(format!("Adding {}…", album.title));
    }

    /// The songs of a dropped album go where they would have gone picked
    /// together, in the album's order, and dropped there.
    fn add_album_songs(&mut self, target: AlbumTarget, songs: Vec<Track>) {
        if songs.is_empty() {
            self.toast_error("The album has no songs to add");
            return;
        }
        match target {
            AlbumTarget::Playlist { id, name, position } => {
                let items = songs.into_iter().map(PlayableItem::Track).collect();
                self.add_to_playlist(id, name, position, items);
            }
            AlbumTarget::LikedSongs => {
                let uris = songs.into_iter().map(|song| song.uri).collect();
                self.set_saved(uris, true);
            }
        }
    }

    /// Adds songs to a playlist: before the row at `position`, where its page
    /// shows them at once, or else at its end.
    fn add_to_playlist(
        &mut self,
        playlist_id: String,
        playlist_name: String,
        position: Option<u32>,
        items: Vec<PlayableItem>,
    ) {
        if items.is_empty() {
            return;
        }
        let uris = items.iter().map(|item| item.uri().to_string()).collect();
        if let Some(position) = position
            && let Some(page) = self.playlist_pages.get_mut(&playlist_id)
        {
            page.items.insert(
                position as usize,
                items
                    .into_iter()
                    .map(|item| crate::api::models::PlaylistItem {
                        item: Some(item),
                        ..Default::default()
                    }),
            );
        }
        self.playlist_busy = true;
        self.send_playlist_write(ApiRequest::AddToPlaylist {
            playlist_id,
            playlist_name,
            uris,
            position,
        });
    }

    // ---- actions -----------------------------------------------------------------

    fn apply_actions(&mut self, ctx: &egui::Context) {
        self.frame_now = None;
        let mut actions = std::mem::take(&mut self.actions);
        while !actions.is_empty() {
            for action in actions.drain(..) {
                self.apply(action, ctx);
            }
            actions = std::mem::take(&mut self.actions);
        }
    }

    fn leave_lyrics_fullscreen(&mut self, ctx: &egui::Context) {
        self.end_immersive();
        if let Some(was_fullscreen) = self.lyrics_fullscreen.take() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(was_fullscreen));
            if self.lyrics_restore_maximized {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
            }
            self.lyrics_fullscreen_restoring = Some(was_fullscreen);
            self.lyrics_fullscreen_seen = false;
            self.lyrics_line_shown = None;
            if std::mem::take(&mut self.skin_return) {
                self.milkdrop_backdrop = self.settings.lyrics_milkdrop;
                self.keep_skin = true;
                self.actions.push(Action::ToggleWinampWindow);
            }
        }
    }

    pub(crate) fn apply(&mut self, action: Action, ctx: &egui::Context) {
        if matches!(
            &action,
            Action::Open(_)
                | Action::OpenSongRadio { .. }
                | Action::OpenUri(_)
                | Action::OpenUrl(_)
                | Action::FocusSearch
                | Action::Search(_)
                | Action::Back
                | Action::Forward
                | Action::SignOut
                | Action::ToggleWinampWindow
                | Action::ToggleListenersPanel
        ) {
            // Whether by one of its rows or past it, the listener has gone
            // somewhere, which is all the palette was open for.
            if crate::ui::palette::is_open(self) {
                self.dialog = None;
            }
            // Not ToggleQueuePanel: in full-screen lyrics it opens and closes
            // the queue column instead of leaving the view.
            // These all ask for a window of their own, so a trip from a skin
            // ends here rather than going back.
            if self.lyrics_fullscreen.is_some() && std::mem::take(&mut self.skin_return) {
                self.milkdrop_backdrop = self.settings.lyrics_milkdrop;
                self.keep_skin = matches!(action, Action::ToggleWinampWindow);
            }
            self.leave_lyrics_fullscreen(ctx);
        }
        // Pausing or skipping while a play-search is in flight is a newer
        // choice; seeking and volume leave the search to play its match.
        if matches!(
            &action,
            Action::TogglePlay | Action::Next | Action::Previous
        ) {
            self.supersede_play_search();
        }
        match action {
            Action::Open(page) => self.open(page),
            Action::OpenSongRadio { uri, track } => self.open_song_radio(&uri, &track),
            Action::PrepareTint(url) => {
                if self.settings.accent_from_art {
                    self.tint_for(Some(&url));
                }
            }
            Action::OpenUri(uri) => {
                if let Some(page) = Page::from_uri(&uri) {
                    self.open(page);
                }
            }
            Action::Back => {
                if self.can_go_back() {
                    self.history_index -= 1;
                    let page = self.page().clone();
                    self.load_opened(page.clone());
                    self.retain_table_rows(&page);
                }
            }
            Action::Forward => {
                if self.can_go_forward() {
                    self.history_index += 1;
                    let page = self.page().clone();
                    self.load_opened(page.clone());
                    self.retain_table_rows(&page);
                }
            }
            Action::PlayContext {
                uri,
                offset_uri,
                offset_index,
            } => {
                let mut request = PlayRequest::context(uri);
                request.offset_uri = offset_uri;
                request.offset_position = offset_index;
                self.play_request(request, false);
            }
            // Answered by the search's response, which plays the match.
            // Taking the serial here, not when the command arrives, keeps
            // a play queued before it from superseding it.
            Action::PlaySearch { kind, query } => {
                self.supersede_play_search();
                self.backend.api(ApiRequest::PlaySearch {
                    kind,
                    query,
                    serial: self.play_search_serial,
                });
            }
            Action::PlaySearchMatch { uri, serial } => {
                if serial == self.play_search_serial {
                    self.play_request(PlayRequest::context(uri), false);
                }
            }
            Action::PlayUris { uris, index } => {
                if uris.is_empty() {
                    return;
                }
                let (uris, index) = cap_uris(&uris, index);
                let request = PlayRequest::tracks(uris).starting_at_index(index);
                self.play_request(request, false);
            }
            Action::PlayFromRow {
                context,
                uri,
                index,
            } => match context {
                RowContext::Context {
                    uri: context_uri, ..
                } => {
                    let mut request =
                        PlayRequest::context(context_uri.clone()).starting_at_uri(uri.clone());
                    // A song in the playlist more than once starts at the
                    // chosen copy; by song alone the first would start.
                    request.offset_position = self.repeated_row_position(&context_uri, &uri, index);
                    self.play_request(request, false);
                    self.played_row = Some(PlayedRow {
                        context: context_uri,
                        view: false,
                        index,
                        uri,
                    });
                }
                RowContext::Uris(uris) => {
                    let index = offset_of(uris.as_ref(), &uri, index);
                    let (uris, index) = cap_uris(uris.as_ref(), index);
                    let request = PlayRequest::tracks(uris).starting_at_index(index);
                    self.play_request(request, false);
                }
                RowContext::Queue => self.play_queue_item(index as usize, uri),
                RowContext::View {
                    uris, context_uri, ..
                } => {
                    // The header's Play names no song. With shuffle on it
                    // starts at a random row, as a whole context does in
                    // `shuffle_start`; a clicked row still plays first.
                    let shuffled_start = uri.is_empty() && self.shuffle_wanted && !uris.is_empty();
                    let index = if shuffled_start {
                        rand::random_range(0..uris.len()) as u32
                    } else {
                        index
                    };
                    let played = uris.get(index as usize).cloned().map(|uri| PlayedRow {
                        context: context_uri.clone(),
                        view: true,
                        index,
                        uri,
                    });
                    let (uris, index) = if shuffled_start {
                        // Any row may start, with a full list around it.
                        cap_uris_around(uris.as_ref(), index)
                    } else {
                        cap_uris(uris.as_ref(), index)
                    };
                    let mut request = PlayRequest::tracks(uris).starting_at_index(index);
                    // A radio is only ever the songs it showed, so the
                    // engine is handed both and names the radio itself.
                    let radio = convert::radio_seed(&context_uri).is_some();
                    if radio {
                        request.context_uri = Some(context_uri.clone());
                    }
                    self.play_request(request, false);
                    self.played_row = played;
                    if !radio {
                        self.check_played_playlist(&context_uri);
                        self.note_recent_context(&context_uri);
                        self.assumed_context = Some(AssumedContext {
                            uri: context_uri,
                            shuffle: None,
                            at: Instant::now(),
                        });
                    }
                }
            },
            Action::ShufflePlay(uri) => {
                // The random starting song is picked in `play_request`,
                // which every shuffled play goes through.
                self.play_request(PlayRequest::context(uri), true);
            }
            Action::TogglePlay => self.toggle_play(),
            Action::Next if self.resume_only() => {
                self.step_resume(true);
            }
            // Rule 4: the top row is gone the moment Next is pressed. The
            // engine takes it off the queue and publishes before it opens
            // the track, so nothing here has to guess at it.
            Action::Next => self.backend.player(PlayerCommand::Next),
            // Previous restarts after three seconds and otherwise steps back,
            // matching librespot.
            Action::Previous if self.resume_only() => {
                if self.resume_position_ms > RESTART_BEFORE_PREVIOUS {
                    self.resume_position_ms = 0;
                    self.session_dirty = true;
                } else {
                    self.step_resume(false);
                }
            }
            Action::Previous => {
                // A play request names the song it expects so the row moves
                // before the engine reports. Previous has no song to name;
                // discard that expectation, or a play followed straight away
                // by Previous leaves the marker on the song it asked for.
                self.intent_track = None;
                self.backend.player(PlayerCommand::Previous)
            }
            Action::Seek(position_ms) => self.seek(position_ms),
            Action::SeekBy(offset) => {
                if let Some(now) = self.now_playing() {
                    let target = (i64::from(now.position_ms) + offset)
                        .clamp(0, i64::from(now.duration_ms))
                        as u32;
                    self.seek(target);
                }
            }
            Action::SetVolume(percent) => {
                self.volume_before_mute = None;
                self.set_volume(percent, true);
            }
            Action::PreviewVolume(percent) => self.set_volume(percent, false),
            Action::VolumeBy(delta) => {
                if let Some(now) = self.now_playing() {
                    let next =
                        (i16::from(now.volume_percent) + i16::from(delta)).clamp(0, 100) as u8;
                    self.volume_before_mute = None;
                    self.set_volume(next, true);
                } else if self.is_connected() {
                    let current = volume_to_percent(self.local.volume);
                    let next = (i16::from(current) + i16::from(delta)).clamp(0, 100) as u8;
                    self.set_volume(next, true);
                }
            }
            Action::ToggleMute => {
                let current = self
                    .now_playing()
                    .map(|now| now.volume_percent)
                    .unwrap_or_else(|| volume_to_percent(self.local.volume));
                if current == 0 {
                    let restore = self.volume_before_mute.take().unwrap_or(50).max(5);
                    self.set_volume(restore, true);
                } else {
                    self.volume_before_mute = Some(current);
                    self.set_volume(0, true);
                }
            }
            Action::ToggleShuffle => {
                let shuffle = self.now_playing().is_some_and(|now| now.shuffle);
                self.set_shuffle(!shuffle);
            }
            Action::SetShuffle(shuffle) => self.set_shuffle(shuffle),
            Action::CycleRepeat => {
                let mode = self
                    .now_playing()
                    .map_or_else(|| self.local_repeat(), |now| now.repeat);
                self.set_repeat(mode.next());
            }
            Action::SetRepeat(mode) => self.set_repeat(mode),
            Action::SetSleepTimer(timer) => self.backend.player(PlayerCommand::Sleep(timer)),
            Action::AddToQueue { uri, label } => self.add_to_queue(uri, label),
            Action::QueueMany { songs } => {
                // Each picked row is its own ask, so a song picked twice is
                // queued twice. Only an add from an earlier click can make
                // one of them a repeat, so decide that before adding any.
                let repeats: Vec<bool> = songs
                    .iter()
                    .map(|(uri, _)| self.queued_moments_ago(uri))
                    .collect();
                let mut count = 0;
                for ((uri, label), repeat) in songs.into_iter().zip(repeats) {
                    if !repeat {
                        self.queue_one(uri, label, false);
                        count += 1;
                    }
                }
                if count > 0 {
                    self.toast(match count {
                        1 => "1 song added to queue".to_string(),
                        count => format!("{count} songs added to queue"),
                    });
                }
            }
            // Play next is a drop above the first row of Playing next. The
            // queue a closed session left takes no position, so before
            // anything plays it just queues, as a drop there does (rule 10).
            Action::PlayNext { items } if self.queue_takes_positions() => {
                self.apply(Action::InsertInQueue { items, at: 0 }, ctx);
            }
            Action::PlayNext { items } => {
                let songs = items
                    .iter()
                    .map(|item| (item.uri().to_string(), item.name().to_string()))
                    .collect();
                self.apply(Action::QueueMany { songs }, ctx);
            }
            Action::MoveInQueue { from, to, uri } => {
                self.backend
                    .player(PlayerCommand::MoveQueued { from, to, uri });
            }
            Action::RemoveFromQueue { rows } => self.remove_from_queue(rows),
            Action::InsertInQueue { items, at } => {
                let songs: Vec<&PlayableItem> = items
                    .iter()
                    .filter(|item| convert::id_of(item.uri(), Kind::Track).is_some())
                    .collect();
                for item in &songs {
                    self.queue_names
                        .insert(item.uri().to_string(), item.name().to_string());
                }
                if !songs.is_empty() {
                    self.toast(match songs.len() {
                        1 => format!("{} added to queue", songs[0].name()),
                        count => format!("{count} songs added to queue"),
                    });
                    self.backend.player(PlayerCommand::InsertQueued {
                        uris: songs.iter().map(|item| item.uri().to_string()).collect(),
                        at,
                    });
                }
            }
            Action::SetSavedMany { uris, saved } => self.set_saved(uris, saved),
            Action::ToggleSaved(uri) => {
                let saved = self.saved.get(&uri).copied().unwrap_or(false);
                self.set_saved(vec![uri], !saved);
            }
            Action::AddToPlaylist {
                playlist_id,
                playlist_name,
                uris,
            } => {
                self.playlist_busy = true;
                self.send_playlist_write(ApiRequest::AddToPlaylist {
                    playlist_id,
                    playlist_name,
                    uris,
                    position: None,
                });
            }
            Action::FindInPlaylists(uri) => self.find_in_playlists(uri),
            Action::UpdatePlaylists { uri, add, remove } => {
                for playlist_id in remove {
                    let removal = Action::RemoveFromPlaylist {
                        playlist_id,
                        uris: vec![uri.clone()],
                        positions: Vec::new(),
                    };
                    self.apply(removal, ctx);
                }
                for (playlist_id, playlist_name) in add {
                    let addition = Action::AddToPlaylist {
                        playlist_id,
                        playlist_name,
                        uris: vec![uri.clone()],
                    };
                    self.apply(addition, ctx);
                }
            }
            Action::RemoveFromPlaylist {
                playlist_id,
                uris,
                positions,
            } => {
                let snapshot_id = self
                    .playlist_pages
                    .get(&playlist_id)
                    .and_then(|page| page.playlist.get())
                    .and_then(|playlist| playlist.snapshot_id.clone());
                let rows = self
                    .repeated_rows_to_remove(&playlist_id, &uris, &positions)
                    .unwrap_or_default();
                if let Some(page) = self.playlist_pages.get_mut(&playlist_id) {
                    if rows.is_empty() {
                        page.items.retain(|item| {
                            item.playable().is_none_or(|playable| {
                                !uris.iter().any(|uri| uri == playable.uri())
                            })
                        });
                    } else {
                        let mut doomed: Vec<usize> =
                            rows.iter().map(|row| row.position as usize).collect();
                        doomed.sort_unstable_by(|a, b| b.cmp(a));
                        doomed.dedup();
                        for position in doomed {
                            page.items.items.remove(position);
                        }
                        page.items.revision = page.items.revision.wrapping_add(1);
                    }
                }
                self.playlist_busy = true;
                self.send_playlist_write(ApiRequest::RemoveFromPlaylist {
                    playlist_id,
                    uris,
                    rows,
                    snapshot_id,
                });
            }
            Action::MoveInPlaylist {
                playlist_id,
                rows,
                to,
            } => {
                let Some(page) = self.playlist_pages.get_mut(&playlist_id) else {
                    return;
                };
                let picked = crate::api::models::PickedRow::all_at(&page.items.items, &rows);
                let rows: Vec<usize> = rows.iter().map(|row| *row as usize).collect();
                // Dropped where they already are, they are left alone, and
                // so is the server.
                if !page.items.move_together(&rows, to as usize) {
                    return;
                }
                let snapshot_id = page
                    .playlist
                    .get()
                    .and_then(|playlist| playlist.snapshot_id.clone());
                self.playlist_busy = true;
                self.send_playlist_write(ApiRequest::ReorderPlaylist {
                    playlist_id,
                    rows: picked,
                    insert_before: to,
                    snapshot_id,
                });
            }
            Action::InsertInPlaylist {
                playlist_id,
                position,
                items,
            } => {
                let Some(name) = self
                    .playlist_pages
                    .get(&playlist_id)
                    .and_then(|page| page.playlist.get())
                    .filter(|playlist| self.can_edit_playlist(playlist))
                    .map(|playlist| playlist.name.clone())
                else {
                    return;
                };
                self.add_to_playlist(playlist_id, name, Some(position), items);
            }
            Action::AddAlbum { album, target } => self.add_album(&album, target),
            Action::ShowDialog(Dialog::EditPlaylist(editor)) => self.open_playlist_editor(editor),
            Action::ShowDialog(Dialog::Palette { query }) => {
                crate::ui::palette::open(self, ctx, query);
            }
            Action::ShowDialog(dialog) => self.dialog = Some(dialog),
            Action::CloseDialog => {
                if !matches!(&self.dialog, Some(Dialog::EditPlaylist(editor)) if editor.saving) {
                    self.dialog = None;
                }
            }
            Action::CreatePlaylist {
                name,
                public,
                add_uris,
            } => {
                self.playlist_busy = true;
                self.dialog = Some(Dialog::CreatePlaylist {
                    name: name.clone(),
                    public,
                    add_uris,
                });
                self.backend.api(ApiRequest::CreatePlaylist {
                    name,
                    public,
                    description: String::new(),
                });
            }
            Action::ChoosePlaylistCover(path) => {
                if let Some(Dialog::EditPlaylist(editor)) = &mut self.dialog
                    && editor.uploaded.get().is_some()
                    && !editor.choosing
                    && !editor.saving
                {
                    editor.choosing = true;
                    self.backend.send(Command::ChoosePlaylistCover {
                        ctx: ctx.clone(),
                        generation: editor.generation,
                        path,
                    });
                }
            }
            Action::ResetPlaylistCover => {
                if let Some(Dialog::EditPlaylist(editor)) = &mut self.dialog
                    && !editor.choosing
                    && !editor.saving
                {
                    editor.change = match editor.change {
                        CoverChange::Unchanged if editor.uploaded == Loadable::Loaded(true) => {
                            CoverChange::UseDefault
                        }
                        _ => CoverChange::Unchanged,
                    };
                    editor.error = None;
                }
            }
            Action::UpdatePlaylist => self.save_playlist_editor(),
            Action::DeletePlaylist(id) => {
                self.dialog = None;
                self.saved.remove(&convert::uri(Kind::Playlist, &id));
                if let Some(playlists) = self.library.playlists.get_mut() {
                    playlists.retain(|playlist| playlist.id != id);
                }
                self.backend.api(ApiRequest::DeletePlaylist { id });
            }
            Action::ClearQueue => self.clear_queue(),
            Action::SaveQueueAsPlaylist => self.save_queue_as_playlist(),
            Action::SaveRadio(seed) => self.save_radio(&seed),
            Action::CopyLink(uri) => {
                ctx.copy_text(uri);
                self.toast("Link copied");
            }
            Action::CopyText(text) => {
                if !text.is_empty() {
                    ctx.copy_text(text);
                    self.toast("Copied");
                }
            }
            Action::CopySongs(uris) => {
                if !uris.is_empty() {
                    // One link a line, in the platform's own line breaks.
                    let newline = if cfg!(windows) { "\r\n" } else { "\n" };
                    ctx.copy_text(uris.join(newline));
                    self.toast(match uris.len() {
                        1 => "Link copied".to_string(),
                        count => format!("{count} links copied"),
                    });
                }
            }
            Action::PasteSongs { playlist_id, text } => self.paste_songs(playlist_id, &text),
            Action::Search(query) => {
                // Enter submits what was typed; a recent search starts
                // afresh.
                let typed = query == self.search.query;
                self.search.query = query.clone();
                self.search.typed_at = None;
                self.open(Page::Search);
                if typed {
                    self.submit_typed_search(query.trim().to_string());
                } else {
                    self.search.edit_run += 1;
                    self.run_search(query.trim().to_string());
                }
            }
            Action::EndSearchRun => self.search.edit_run += 1,
            Action::ForgetSearch(query) => {
                self.settings.search_history.retain(|entry| entry != &query);
                self.settings_dirty = true;
            }
            Action::SetSearchFilter(filter) => self.search.filter = filter,
            Action::FocusSearch => {
                self.search.focus_requested = true;
                if !matches!(self.page(), Page::Search) {
                    self.open(Page::Search);
                }
            }
            Action::LoadMore(page) => self.load_more(page),
            Action::LoadMoreRecents => self.load_more_recents(),
            Action::ReloadRecents => self.reload_recents(),
            Action::SetQueueTab(tab) => {
                self.queue_tab = tab;
                self.session_dirty = true;
                if tab == QueueTab::Recents
                    && self.recents.items.is_empty()
                    && !self.recents.loading
                {
                    self.load_recents(false);
                }
            }
            Action::LoadMoreArtistAlbums(id) => {
                let Some(page) = self.artist_pages.get_mut(&id) else {
                    return;
                };
                let groups = page.filter.groups().to_string();
                let list = page.albums.entry(groups.clone()).or_default();
                if let Some(offset) = list.next_offset.filter(|_| list.can_load_more()) {
                    list.loading = true;
                    self.backend
                        .api(ApiRequest::ArtistAlbums { id, groups, offset });
                }
            }
            Action::SetDiscographyFilter { artist_id, filter } => {
                if let Some(page) = self.artist_pages.get_mut(&artist_id) {
                    page.filter = filter;
                }
                self.load_artist_albums(&artist_id, filter);
            }
            Action::ToggleShowAllTop(id) => {
                if let Some(page) = self.artist_pages.get_mut(&id) {
                    page.show_all_top = !page.show_all_top;
                }
            }
            Action::Reload(page) => self.reload(page),
            Action::SignIn => self.sign_in(),
            Action::CancelSignIn => {
                self.backend.send(Command::CancelSignIn);
                self.auth = AuthStatus::SignedOut;
            }
            Action::SignOut => {
                self.backend.send(Command::SignOut);
                // They were the signed-out server's, and must not go with
                // the next one typed in.
                self.server_headers.clear();
                self.server_headers_open = false;
                self.show_listeners_panel = false;
                self.history = vec![Page::Home];
                self.history_index = 0;
            }
            Action::ToggleSidebar => {
                self.settings.sidebar_visible = !self.settings.sidebar_visible;
                self.settings_dirty = true;
            }
            Action::ToggleQueuePanel => {
                self.show_queue_panel = !self.show_queue_panel;
                if self.show_queue_panel {
                    self.show_lyrics_panel = false;
                    self.show_listeners_panel = false;
                }
            }
            Action::ToggleLyricsPanel => {
                self.leave_lyrics_fullscreen(ctx);
                self.show_lyrics_panel = !self.show_lyrics_panel;
                if self.show_lyrics_panel {
                    self.show_queue_panel = false;
                    self.show_listeners_panel = false;
                    self.lyrics_following = true;
                    self.lyrics_line_shown = None;
                    self.request_lyrics();
                }
            }
            Action::ToggleListenersPanel => {
                self.show_listeners_panel = !self.show_listeners_panel;
                if self.show_listeners_panel {
                    self.show_queue_panel = false;
                    self.show_lyrics_panel = false;
                    self.refresh_listeners();
                }
            }
            Action::SetLyricsFullscreen(fullscreen) => {
                if fullscreen && self.lyrics_fullscreen.is_none() {
                    self.lyrics_fullscreen =
                        Some(self.lyrics_fullscreen_restoring.take().unwrap_or_else(|| {
                            ctx.input(|input| input.viewport().fullscreen.unwrap_or(false))
                        }));
                    #[cfg(windows)]
                    {
                        self.lyrics_restore_maximized |= self.lyrics_fullscreen == Some(false)
                            && ctx.input(|input| input.viewport().maximized.unwrap_or(false));
                        if self.lyrics_restore_maximized {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
                        }
                    }
                    self.lyrics_fullscreen_seen = false;
                    self.show_listeners_panel = false;
                    // An open queue becomes the full-screen queue column, and
                    // the lyrics panel yields to it, so leaving full screen
                    // never shows both.
                    if !self.show_queue_panel {
                        self.show_lyrics_panel = true;
                    }
                    self.lyrics_following = true;
                    self.lyrics_line_shown = None;
                    self.request_lyrics();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
                } else if !fullscreen {
                    self.leave_lyrics_fullscreen(ctx);
                }
            }
            Action::LyricsLineShown(position) => {
                if self.lyrics_fullscreen.is_some() {
                    self.lyrics_line_shown = Some(position);
                }
            }
            Action::FollowLyrics => {
                self.lyrics_following = true;
                self.lyrics_line_shown = None;
            }
            Action::PauseLyricsFollow => self.lyrics_following = false,
            Action::RetryLyrics => {
                self.lyrics_retries = 0;
                self.request_lyrics();
            }
            Action::CheckForUpdates => self.check_for_updates(true),
            Action::SetLibrarySort { shelf, sort } => {
                if sort.supports(shelf) {
                    self.settings.library_sort.insert(shelf, sort);
                    // Choosing an order again retries a page that failed.
                    match shelf {
                        crate::settings::LibraryShelf::Albums => self.library.albums.error = None,
                        crate::settings::LibraryShelf::Artists => {
                            self.library.artists.error = None;
                        }
                        crate::settings::LibraryShelf::Playlists => {}
                    }
                    self.mark_settings_dirty();
                }
            }
            Action::SetLibraryByYou(by_you) => {
                self.settings.library_by_you = by_you;
                self.mark_settings_dirty();
            }
            Action::SetLibraryGrid(grid) => {
                self.settings.sidebar_grid = grid;
                self.mark_settings_dirty();
            }
            Action::ArrangeLibrary {
                pinned,
                playlist_order,
            } => {
                self.settings.liked_songs_pinned = pinned
                    .iter()
                    .any(|key| key == crate::settings::LIKED_SONGS_KEY);
                self.settings.pinned_contexts = pinned;
                if let Some(order) = playlist_order {
                    self.settings.sidebar_order = order;
                    self.settings.library_sort.insert(
                        crate::settings::LibraryShelf::Playlists,
                        crate::settings::LibrarySort::Local,
                    );
                }
                // Pins live in their own list; the saved order holds the rest.
                self.settings
                    .sidebar_order
                    .retain(|key| !self.settings.pinned_contexts.contains(key));
                self.mark_settings_dirty();
            }
            Action::SettingsChanged => {
                self.settings_dirty = true;
                ctx.set_theme(self.theme_preference());
            }
            Action::SetTheme(choice) => {
                self.settings.theme = choice;
                self.settings.custom_theme = None;
                self.settings.custom_theme_cache = None;
                self.mark_settings_dirty();
                ctx.set_theme(self.theme_preference());
                self.apply_theme(ctx);
            }
            Action::SetCustomTheme(filename) => {
                // Only a palette that was read can be shown; the choice
                // never leaves the app without usable colours.
                if let Some(theme) = self.custom_themes.find(&filename) {
                    self.settings.custom_theme_cache = Some(theme.clone());
                    self.settings.custom_theme = Some(filename);
                    self.mark_settings_dirty();
                    ctx.set_theme(self.theme_preference());
                    self.apply_theme(ctx);
                }
            }
            Action::SetPairTheme { dark, filename } => {
                // Only a palette that was read can be chosen; a file that is
                // no longer listed changes nothing.
                let listed = filename
                    .as_deref()
                    .map(|filename| self.custom_themes.find(filename));
                if listed.is_none_or(|theme| theme.is_some())
                    && self.settings.theme_pair.set(dark, listed.flatten())
                {
                    self.mark_settings_dirty();
                    self.apply_theme(ctx);
                }
            }
            Action::ReloadThemes => self.load_custom_themes(),
            Action::OpenThemesFolder => self.open_folder(self.dirs.themes_dir()),
            Action::SetStartWithComputer(start) => {
                let request = self.autostart.choose(start);
                self.send_autostart(request);
            }
            Action::RestartEngine => {
                self.save_settings();
                let config = engine_config(
                    &self.settings,
                    std::sync::Arc::clone(&self.winamp.tap),
                    std::sync::Arc::clone(&self.winamp.eq),
                    self.audio_cache.clone(),
                );
                self.backend.send(Command::RestartEngine(config));
                // The queue lives in the engine and this replaces it, but
                // the new engine is handed the old one's queue before it is
                // told anything else (rule 9, `Worker::restart_engine`), so
                // the rows on show stay true and a click on one still
                // counts the rows the engine has.
                if self.local_ready {
                    self.toast("Restarting local playback");
                }
            }
            Action::ShowWindow => {
                if self.window_hidden {
                    // No window exists; the outer loop creates one.
                    self.wants_show = true;
                } else {
                    crate::window::raise_window(ctx);
                }
            }
            Action::HideWindow => {
                if self.tray.is_some() {
                    self.hide_intent = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            Action::OpenUrl(url) => {
                // Open links off the UI thread with the platform-specific
                // launcher used elsewhere in the app.
                std::thread::spawn(move || {
                    if let Err(error) = crate::opener::open(&url) {
                        log::warn!("unable to open {url}: {error}");
                    }
                });
            }
            Action::ClearPlayHistory => {
                self.storage_usage.invalidate();
                self.plays.clear();
                self.save_plays();
                self.rebuild_recents();
                self.toast("Play history cleared".to_string());
            }
            Action::ClearArtCache => {
                self.storage_usage.invalidate();
                match self.backend.art().clear_disk_cache() {
                    Ok(bytes) => {
                        ctx.forget_all_images();
                        // The media controls hold a path into what was just
                        // deleted; forget it, or the next sync hands the
                        // system a file that is no longer there.
                        self.media_art = None;
                        self.toast(format!(
                            "Cleared {} of artwork",
                            crate::storage::format_bytes(bytes)
                        ));
                    }
                    Err(error) => self.toast_error(format!("Couldn't clear artwork: {error}")),
                }
            }
            // Through the cache when it is on, so its budget keeps count;
            // when it is off, what an earlier run left in its folder.
            Action::ClearAudioCache => {
                if !self.clearing_audio_cache {
                    self.clearing_audio_cache = true;
                    self.backend
                        .send(Command::ClearAudioCache(self.audio_cache.clone()));
                }
            }
            Action::MeasureStorage => {
                let now = Instant::now();
                if let Some(generation) = self.storage_usage.due(now) {
                    self.backend.send(Command::MeasureStorage { generation });
                }
                ctx.request_repaint_after(self.storage_usage.refresh_in(now));
            }
            Action::WmpInput {
                view,
                input,
                modifiers,
            } => {
                if let Some(runtime) = &mut self.winamp.runtime {
                    runtime.input(view, input, modifiers, std::time::Instant::now());
                }
            }
            Action::ToggleWinampWindow => {
                // One window at a time: this one closes and the loop in
                // `main` opens the other kind where each was last.
                let keep_skin = std::mem::take(&mut self.keep_skin);
                if self.settings.winamp_window {
                    self.winamp.remember_position();
                } else if self.settings.random_skin && !keep_skin {
                    self.winamp.poll_choices();
                    self.winamp.refresh_choices(&self.dirs.skins_dir(), ctx);
                    // Until the first listing is back the skin stays as it is.
                    if self.winamp.choices_known() {
                        let candidates: Vec<Option<String>> = std::iter::once(None)
                            .chain(
                                self.winamp
                                    .choices
                                    .iter()
                                    .map(|choice| Some(choice.name.clone())),
                            )
                            .collect();
                        self.settings.skin = crate::winamp::pick_another(
                            &candidates,
                            &self.settings.skin,
                            &mut rand::rng(),
                        );
                    }
                }
                self.session_window_size = self.last_window_size.or(self.session_window_size);
                self.session_window_pos = self.last_window_pos.or(self.session_window_pos);
                self.settings.winamp_window = !self.settings.winamp_window;
                self.settings_dirty = true;
                self.switch_intent = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Action::SetCustomTitlebar(custom) => {
                if self.settings.custom_titlebar != custom {
                    self.settings.custom_titlebar = custom;
                    crate::window::set_custom_titlebar(custom);
                    self.settings_dirty = true;
                    if !self.settings.winamp_window {
                        // Decorations are fixed at creation. Replace only the
                        // native window, keeping the page and playback.
                        self.switch_intent = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            }
            Action::SetSkin(name) => {
                self.settings.skin = name;
                self.settings.random_skin = false;
                self.settings_dirty = true;
            }
            Action::SetRandomSkin(random) => {
                self.settings.random_skin = random;
                self.settings_dirty = true;
            }
            Action::InstallSkin(path) => {
                self.winamp.install(path, &self.dirs.skins_dir(), ctx);
            }
            Action::SetSkinScale(scale) => {
                self.settings.skin_scale = Some(scale);
                self.settings_dirty = true;
            }
            Action::ToggleWinampOnTop => {
                if self.window_level_supported {
                    self.settings.winamp_on_top = !self.settings.winamp_on_top;
                    self.settings_dirty = true;
                    // The window level is set at creation, so push the new
                    // level to the live window.
                    self.push_winamp_level(ctx);
                }
            }
            Action::SetWinampTaskbar(visible) => {
                if self.settings.winamp_show_taskbar != visible {
                    self.settings.winamp_show_taskbar = visible;
                    self.settings_dirty = true;
                    if self.settings.winamp_window {
                        // This window attribute is fixed at creation. Keep
                        // the visible mini player, its position, and playback
                        // while replacing only its native window.
                        self.winamp.remember_position();
                        self.switch_intent = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            }
            Action::ToggleWinampPlaylist => {
                self.settings.playlist_open = !self.settings.playlist_open;
                self.settings_dirty = true;
            }
            Action::SetPlaylistHeight(height) => {
                self.settings.playlist_height = height.clamp(
                    crate::skin::layout::PLAYLIST_MIN_HEIGHT,
                    crate::skin::layout::PLAYLIST_MAX_HEIGHT,
                );
                self.settings_dirty = true;
            }
            Action::ToggleWinampEq => {
                self.settings.eq_open = !self.settings.eq_open;
                self.settings_dirty = true;
            }
            Action::ToggleEq => {
                self.settings.eq_on = !self.settings.eq_on;
                self.push_eq();
            }
            Action::SetEqBand(band, gain_db) => {
                if let Some(slot) = self.settings.eq_bands_db.get_mut(band) {
                    *slot = gain_db.clamp(-crate::eq::RANGE_DB, crate::eq::RANGE_DB);
                    self.push_eq();
                }
            }
            Action::SetEqPreamp(gain_db) => {
                self.settings.eq_preamp_db =
                    gain_db.clamp(-crate::eq::RANGE_DB, crate::eq::RANGE_DB);
                self.push_eq();
            }
            Action::ApplyEqPreset(index) => {
                if let Some(preset) = crate::eq::PRESETS.get(index) {
                    self.settings.eq_bands_db = preset.bands_db;
                    self.settings.eq_on = true;
                    self.push_eq();
                }
            }
            Action::ApplyUserEqPreset(name) => {
                if let Some(preset) = self
                    .settings
                    .eq_user_presets
                    .iter()
                    .find(|preset| preset.name == name)
                {
                    // A preset edited by hand in settings.json stays within
                    // what the equalizer can do.
                    let range = crate::eq::RANGE_DB;
                    self.settings.eq_preamp_db = preset.preamp_db.clamp(-range, range);
                    self.settings.eq_bands_db =
                        preset.bands_db.map(|band| band.clamp(-range, range));
                    self.settings.eq_on = true;
                    self.push_eq();
                }
            }
            Action::SaveEqPreset(name) => {
                let name = name.trim();
                if !name.is_empty() {
                    let preset = crate::settings::UserEqPreset {
                        name: name.to_string(),
                        preamp_db: self.settings.eq_preamp_db,
                        bands_db: self.settings.eq_bands_db,
                    };
                    match self
                        .settings
                        .eq_user_presets
                        .iter_mut()
                        .find(|saved| saved.name == name)
                    {
                        Some(saved) => *saved = preset,
                        None => self.settings.eq_user_presets.push(preset),
                    }
                    self.mark_settings_dirty();
                }
            }
            Action::DeleteEqPreset(name) => {
                self.settings
                    .eq_user_presets
                    .retain(|preset| preset.name != name);
                self.mark_settings_dirty();
            }
            Action::SetBalance(balance) => {
                self.settings.balance = balance.clamp(-1.0, 1.0);
                self.push_eq();
            }
            Action::ToggleMono => {
                self.settings.mono = !self.settings.mono;
                self.push_eq();
            }
            Action::ToggleWinampShade => {
                self.settings.winamp_shaded = !self.settings.winamp_shaded;
                self.settings_dirty = true;
            }
            Action::ToggleWinampPlaylistShade => {
                self.settings.playlist_shaded = !self.settings.playlist_shaded;
                self.settings_dirty = true;
            }
            Action::ToggleWinampEqShade => {
                self.settings.eq_shaded = !self.settings.eq_shaded;
                self.settings_dirty = true;
            }
            // The same request the window's own close button makes, so the
            // close-to-tray setting decides what follows.
            Action::CloseWindow => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Action::CycleVisualiser => {
                self.settings.vis = self.settings.vis.next();
                self.settings_dirty = true;
                self.winamp.analyser.reset();
            }
            Action::CyclePlayerBarVis => {
                self.settings.player_bar_vis = self.settings.player_bar_vis.next();
                self.settings_dirty = true;
            }
            Action::SetVisualiser(mode) => {
                if self.settings.vis != mode {
                    self.settings.vis = mode;
                    self.settings_dirty = true;
                    self.winamp.analyser.reset();
                }
            }
            Action::OpenSkinsFolder => self.open_folder(self.dirs.skins_dir()),
            Action::ToggleWinampMilkdrop => {
                self.settings.milkdrop_open = !self.settings.milkdrop_open;
                self.settings_dirty = true;
                #[cfg(feature = "milkdrop")]
                if self.settings.milkdrop_open {
                    self.fetch_presets_if_none(ctx);
                }
            }
            Action::MilkdropEffect(by) => {
                #[cfg(feature = "milkdrop")]
                if let Some(stream) = &self.milkdrop_pane {
                    stream.step(by);
                }
                #[cfg(not(feature = "milkdrop"))]
                let _ = by;
            }
            Action::MilkdropFullscreen => {
                if self.skin_return || self.lyrics_fullscreen.is_some() {
                    return;
                }
                self.milkdrop_backdrop = true;
                if self.settings.winamp_window {
                    // One window at a time: the mini player's goes, the main
                    // one comes, and full screen follows as it arrives.
                    self.skin_return = true;
                    self.lyrics_after_switch = true;
                    self.actions.push(Action::ToggleWinampWindow);
                } else {
                    self.actions.push(Action::SetLyricsFullscreen(true));
                }
            }
            Action::EnterImmersive => {
                if self.lyrics_fullscreen.is_some() && self.immersive.is_none() {
                    self.immersive = Some(Immersive {
                        backdrop_was: self.milkdrop_backdrop,
                        showing: false,
                        controls_until: 0.0,
                    });
                    self.milkdrop_backdrop = true;
                    #[cfg(feature = "milkdrop")]
                    self.fetch_presets_if_none(ctx);
                }
            }
            Action::LeaveImmersive => self.end_immersive(),
            Action::ToggleLyricsMilkdrop => {
                // Off is a choice of its own, and there is nothing left to be
                // immersed in; the mode's memory of the backdrop goes with it.
                self.immersive = None;
                self.milkdrop_backdrop = !self.milkdrop_backdrop;
                if !self.skin_return {
                    self.settings.lyrics_milkdrop = self.milkdrop_backdrop;
                    self.mark_settings_dirty();
                }
            }
            Action::SetMilkdropPanel(height) => {
                self.settings.milkdrop_panel_height = height;
                self.mark_settings_dirty();
            }
            Action::SetMilkdropSeconds(seconds) => {
                self.settings.milkdrop_seconds = seconds.clamp(1, 3600);
                self.settings_dirty = true;
            }
            Action::SetMilkdropFps(fps) => {
                self.settings.milkdrop_fps = if fps == 0 {
                    0
                } else {
                    fps.clamp(
                        *crate::milkdrop::FPS_RANGE.start(),
                        *crate::milkdrop::FPS_RANGE.end(),
                    )
                };
                self.settings_dirty = true;
            }
            Action::SetMilkdropScale(scale) => {
                self.settings.milkdrop_scale = scale.clamp(1, 4);
                self.settings_dirty = true;
            }
            Action::OpenMilkdropFolder => self.open_folder(self.dirs.milkdrop_dir()),
            Action::DownloadMilkdropPack(index) => {
                if let Some(pack) = crate::milkdrop::PACKS.get(index) {
                    self.winamp
                        .presets
                        .download(pack, self.dirs.milkdrop_dir(), ctx.clone());
                    self.toast(format!("Downloading {} presets", pack.name));
                }
            }
            Action::Quit => {
                self.quit_requested = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    pub fn toast(&mut self, message: impl Into<String>) {
        self.toasts.push(Toast {
            message: message.into(),
            kind: ToastKind::Info,
            created: Instant::now(),
        });
        self.toasts.truncate(4);
    }

    pub fn toast_error(&mut self, message: impl Into<String>) {
        let message = message.into();
        log::warn!("{message}");
        if self.toasts.last().is_some_and(|toast| {
            toast.kind == ToastKind::Error
                && toast.message == message
                && toast.created.elapsed() < TOAST_DEDUPE
        }) {
            return;
        }
        self.toasts.push(Toast {
            message,
            kind: ToastKind::Error,
            created: Instant::now(),
        });
    }

    fn check_for_updates(&mut self, manual: bool) {
        if self.update_checking || self.offline {
            return;
        }
        self.update_checking = true;
        self.last_update_check = Some(Instant::now());
        self.backend.send(Command::CheckForUpdates { manual });
    }

    /// Selected row indices for `page`.
    pub fn picked_rows(&self, page: &Page) -> Option<&std::collections::BTreeSet<usize>> {
        self.selection
            .as_ref()
            .filter(|(owner, _, _)| owner == page)
            .map(|(_, _, selection)| &selection.rows)
            .filter(|rows| !rows.is_empty())
    }

    /// Clears selection when the page's rows or order change.
    pub fn keep_picked_rows_for(&mut self, page: &Page, view: &str) {
        let stale = self
            .selection
            .as_ref()
            .is_some_and(|(owner, seen, _)| owner == page && seen != view);
        if stale {
            self.selection = None;
        }
    }

    /// Picks the songs a playlist's refresh moved, whose selection holds
    /// their places in the list, where the table shows them now: `visible`
    /// is the place each row shows.
    pub fn find_moved_rows(&mut self, page: &Page, view: &str, visible: &[usize]) {
        let Some((_, _, moved)) = self
            .selection
            .take_if(|(owner, seen, _)| owner == page && seen == crate::model::MOVED_ROWS)
        else {
            return;
        };
        let rows = (0..visible.len())
            .filter(|row| moved.rows.contains(&visible[*row]))
            .collect();
        self.pick_rows(page, view, rows);
    }

    /// Applies a single, toggle, or range row selection.
    ///
    /// `len` bounds ranges if rows changed after the anchor was set.
    pub fn pick_row(&mut self, page: &Page, view: &str, row: usize, pick: RowPick, len: usize) {
        let mut selection = match self.selection.take() {
            Some((owner, seen, selection)) if owner == *page && seen == view => selection,
            _ => RowSelection::default(),
        };
        match pick {
            RowPick::Only => {
                // Clicking the sole selected row clears the selection.
                let only_this = selection.rows.len() == 1 && selection.rows.contains(&row);
                selection.rows.clear();
                if only_this {
                    selection.anchor = None;
                } else {
                    selection.rows.insert(row);
                    selection.anchor = Some(row);
                }
            }
            RowPick::Toggle => {
                if !selection.rows.remove(&row) {
                    selection.rows.insert(row);
                }
                selection.anchor = Some(row);
            }
            RowPick::Range => {
                // Without an anchor, shift-click selects only this row.
                let anchor = selection.anchor.unwrap_or(row);
                let (from, to) = if anchor <= row {
                    (anchor, row)
                } else {
                    (row, anchor)
                };
                selection.rows.clear();
                selection.rows.extend((from..=to).filter(|row| *row < len));
                selection.anchor = Some(anchor);
            }
        }
        if selection.rows.is_empty() {
            self.selection = None;
        } else {
            self.selection = Some((page.clone(), view.to_string(), selection));
        }
    }

    /// Replaces the selection with `rows`, anchored at the first.
    pub fn pick_rows(&mut self, page: &Page, view: &str, rows: std::collections::BTreeSet<usize>) {
        let Some(&first) = rows.first() else {
            self.selection = None;
            return;
        };
        self.selection = Some((
            page.clone(),
            view.to_string(),
            RowSelection {
                rows,
                anchor: Some(first),
            },
        ));
    }

    /// Adds the songs on a pasted clipboard to a playlist: the links Copy
    /// puts there, one a line. Anything that is not a song of this server's
    /// is left out.
    fn paste_songs(&mut self, playlist_id: String, text: &str) {
        let uris = pasted_songs(text);
        if uris.is_empty() {
            self.toast_error("There are no song links to paste. Copy songs from a list first.");
            return;
        }
        let playlist_name = self
            .library
            .playlists
            .get()
            .and_then(|list| list.iter().find(|playlist| playlist.id == playlist_id))
            .or_else(|| self.playlist_pages.get(&playlist_id)?.playlist.get())
            .map(|playlist| playlist.name.clone())
            .unwrap_or_default();
        self.actions.push(Action::AddToPlaylist {
            playlist_id,
            playlist_name,
            uris,
        });
    }

    /// Clears the current row selection.
    pub fn clear_picked_rows(&mut self) {
        self.selection = None;
    }

    /// The playing playlist as a row context, when the now-playing track
    /// comes from a playlist the account may edit. The player bar menu
    /// uses this so removal matches a row's URI-based entry; moves need
    /// a row index and stay in the playlist view.
    /// Sends an edit of a playlist's songs, counting it against the page so
    /// that no read of the rows is asked for or taken until it is answered.
    /// The picked rows to remove one by one, when the removal includes a
    /// song the loaded rows hold more than once: by song, every copy would
    /// go. Only when every picked position is known and holds its song.
    fn repeated_rows_to_remove(
        &self,
        playlist_id: &str,
        uris: &[String],
        positions: &[u32],
    ) -> Option<Vec<crate::api::models::PickedRow>> {
        let rows = &self.playlist_pages.get(playlist_id)?.items.items;
        if positions.is_empty() || positions.len() != uris.len() {
            return None;
        }
        let holds = |row: &crate::api::models::PlaylistItem, uri: &str| {
            row.playable().is_some_and(|item| item.uri() == uri)
        };
        let repeated = uris
            .iter()
            .any(|uri| rows.iter().filter(|row| holds(row, uri)).count() > 1);
        if !repeated {
            return None;
        }
        uris.iter()
            .zip(positions)
            .map(|(uri, &position)| {
                let row = rows.get(position as usize)?;
                holds(row, uri).then(|| crate::api::models::PickedRow {
                    uri: uri.clone(),
                    position,
                    copy: rows[..position as usize]
                        .iter()
                        .filter(|row| holds(row, uri))
                        .count() as u32,
                })
            })
            .collect()
    }

    fn send_playlist_write(&mut self, request: ApiRequest) {
        match &request {
            ApiRequest::AddToPlaylist {
                playlist_id, uris, ..
            } => {
                let edits = self.playlist_edits.entry(playlist_id.clone()).or_default();
                for uri in uris {
                    edits.insert(uri.clone(), true);
                }
            }
            // By song, every copy goes; picked rows may leave another copy,
            // which only the rows can tell.
            ApiRequest::RemoveFromPlaylist {
                playlist_id,
                uris,
                rows,
                ..
            } => {
                let edits = self.playlist_edits.entry(playlist_id.clone()).or_default();
                for uri in uris {
                    if rows.is_empty() {
                        edits.insert(uri.clone(), false);
                    } else {
                        edits.remove(uri);
                    }
                }
                if edits.is_empty() {
                    self.playlist_edits.remove(playlist_id);
                }
            }
            _ => {}
        }
        if let ApiRequest::AddToPlaylist { playlist_id, .. }
        | ApiRequest::RemoveFromPlaylist { playlist_id, .. }
        | ApiRequest::ReorderPlaylist { playlist_id, .. } = &request
        {
            // What was found there, or is being looked for, is from before.
            self.song_playlists.remove(playlist_id);
            if let Some(page) = self.playlist_pages.get_mut(playlist_id) {
                page.pending_writes += 1;
            }
        }
        self.backend.api(request);
    }

    /// Marks a playlist's rows to be read again, once its last edit is
    /// answered. The rows on screen already show the edits, so they stay
    /// until the server's copy replaces them. A read sent before the edits
    /// may still be on its way without them; it belongs to the generation
    /// before this one, so it counts for nothing whenever it lands.
    fn retire_playlist_reads(&mut self, id: &str) {
        let Some(page) = self.playlist_pages.get_mut(id) else {
            return;
        };
        self.load_generation += 1;
        page.generation = self.load_generation;
        if page.playlist.is_loading() {
            page.playlist = Loadable::NotLoaded;
        }
        page.items.reload();
        page.tail_checked = false;
        page.cache_complete = false;
        page.pending_cache = None;
        page.checked_at = None;
    }

    /// Whether this account may change the playlist's songs.
    pub fn can_edit_playlist(&self, playlist: &crate::api::models::Playlist) -> bool {
        self.user_id()
            .is_some_and(|user| playlist.owned_by(user) || playlist.collaborative)
    }

    pub fn editable_context_playlist(&self) -> Option<RowContext> {
        let user_id = self.user_id()?;
        let uri = self.playing_context_uri()?;
        let id = convert::id_of(&uri, Kind::Playlist)?.to_string();
        let playlist = self
            .library
            .playlists
            .get()
            .and_then(|list| list.iter().find(|playlist| playlist.id == id))
            .or_else(|| self.playlist_pages.get(&id)?.playlist.get())?;
        if !(playlist.owned_by(user_id) || playlist.collaborative) {
            return None;
        }
        Some(RowContext::Context {
            editable_playlist: Some((id, playlist.snapshot_id.clone())),
            uri,
        })
    }

    /// Looks for a song in the playlists that may hold it for all this
    /// client knows, the one playing first. Each has to be read whole, so one
    /// look stops after a number of them, and the next goes on.
    fn find_in_playlists(&mut self, uri: String) {
        if self.song_playlists_uri != uri {
            self.song_playlists.clear();
            self.song_playlists_uri.clone_from(&uri);
        }
        let mut unread: Vec<String> = self
            .editable_playlists()
            .into_iter()
            .map(|(id, _)| id)
            .filter(|id| {
                !self.song_playlists.contains_key(id) && self.playlist_holds(id, &uri).is_none()
            })
            .collect();
        let playing = self.playing_context_uri();
        unread.sort_by_key(|id| Some(convert::uri(Kind::Playlist, id)) != playing);
        for id in unread.into_iter().take(SONG_PLAYLIST_READS) {
            self.song_playlists.insert(id.clone(), None);
            self.backend.api(ApiRequest::PlaylistHolds {
                id,
                uri: uri.clone(),
            });
        }
    }

    /// Whether the playlist holds the song: as this client last changed it,
    /// or else as its loaded rows say, or as a look for the song found. A
    /// song found in the rows is there even when they are partial; not
    /// finding it says so only when every row is held. `None` when that
    /// cannot be told without reading it.
    pub fn playlist_holds(&self, playlist_id: &str, uri: &str) -> Option<bool> {
        if let Some(held) = self
            .playlist_edits
            .get(playlist_id)
            .and_then(|edits| edits.get(uri))
        {
            return Some(*held);
        }
        if let Some(page) = self.playlist_pages.get(playlist_id) {
            let found = page
                .items
                .items
                .iter()
                .any(|row| row.playable().is_some_and(|item| item.uri() == uri));
            if found || page.items.is_complete() || page.cache_complete {
                return Some(found);
            }
        }
        if uri != self.song_playlists_uri {
            return None;
        }
        self.song_playlists.get(playlist_id).copied().flatten()
    }

    /// Forgets this client's edits to a playlist that its rows, now read in
    /// full with no edit on its way, agree with. One they contradict stays:
    /// those rows may have been read before the edit landed.
    fn settle_playlist_edits(&mut self, playlist_id: &str) {
        let Some(page) = self.playlist_pages.get(playlist_id) else {
            return;
        };
        if page.pending_writes > 0 || !(page.items.is_complete() || page.cache_complete) {
            return;
        }
        let rows = &page.items.items;
        let Some(edits) = self.playlist_edits.get_mut(playlist_id) else {
            return;
        };
        edits.retain(|uri, held| {
            let found = rows
                .iter()
                .any(|row| row.playable().is_some_and(|item| item.uri() == uri));
            found != *held
        });
        if edits.is_empty() {
            self.playlist_edits.remove(playlist_id);
        }
    }

    pub fn editable_playlists(&self) -> Vec<(String, String)> {
        let Some(user_id) = self.user_id() else {
            return Vec::new();
        };
        self.library
            .playlists
            .get()
            .map(|playlists| {
                playlists
                    .iter()
                    .filter(|playlist| playlist.owned_by(user_id) || playlist.collaborative)
                    .map(|playlist| (playlist.id.clone(), playlist.name.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }
}

impl App {
    /// Runs background work with or without a main window.
    pub fn background_frame(&mut self, ctx: &egui::Context) {
        if self.autoscroll.cancel_if_unfocused(ctx) {
            self.glide = None;
            self.scroll_lock = None;
        }
        self.handle_control_commands();
        self.rows_held = self.rows_in_use(ctx);
        self.handle_events();
        self.handle_media_commands();
        self.sync_motion(ctx);
        self.sync_power(ctx);
        self.handle_tray();
        let tray_shown = self.tray.as_ref().is_some_and(TrayService::is_shown);
        self.check_tray_wait(Instant::now(), tray_shown);
        #[cfg(target_os = "macos")]
        self.handle_dock_menu();
        self.handle_notch_commands();
        self.tick(ctx);
        self.note_listening();
        // MilkDrop runs in a child process and can outlive the main window.
        // Poll it before applying actions because its keys produce actions.
        #[cfg(feature = "milkdrop")]
        {
            self.sync_milkdrop(ctx);
            self.sync_milkdrop_pane(ctx);
        }
        self.apply_actions(ctx);
        self.sync_media_controls(ctx);
        self.sync_window_title(ctx);
        #[cfg(target_os = "macos")]
        self.sync_notch(ctx);
        #[cfg(target_os = "macos")]
        self.sync_dock_icon(ctx);
        let close_requested = ctx.input(|input| input.viewport().close_requested());
        self.note_close_request(close_requested, self.hides_to_tray());
        self.schedule_next_pass(ctx);
    }

    /// Whether the app launches into the Dock: the item that is the way
    /// back to a closed window is made with the first window, so whether
    /// there will be one is what counts here.
    #[cfg(target_os = "macos")]
    pub fn shows_in_dock_at_launch(&self) -> bool {
        crate::mac_dock::shows_in_dock(self.settings.mac_show_in_dock, self.tray.is_some())
    }

    /// Puts Fastsonic in the Dock or takes it out, as Settings asks, on a
    /// window's first pass and whenever the setting changes.
    #[cfg(target_os = "macos")]
    fn sync_dock_icon(&mut self, ctx: &egui::Context) {
        let shown =
            crate::mac_dock::shows_in_dock(self.settings.mac_show_in_dock, self.tray.is_some());
        let applied = self.dock_icon_shown.replace(shown);
        if applied == Some(shown) {
            return;
        }
        // The switch activates the app again; asking for the focus too
        // keeps this window the key one when the setting changed in it.
        if crate::mac_dock::set_dock_icon_visible(shown) && applied.is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
    }

    /// Follows the desktop's wish for less motion, which egui's easing and
    /// the views' own animations then honour. A window reopened from the
    /// tray has a new context, which is told even when nothing changed.
    fn sync_motion(&mut self, ctx: &egui::Context) {
        #[cfg(target_os = "linux")]
        let desktop = self
            .system_appearance
            .as_ref()
            .and_then(crate::appearance::SystemAppearance::animations);
        #[cfg(not(target_os = "linux"))]
        let desktop = None;
        if self.motion.refresh(Instant::now(), desktop) {
            log::debug!("reduce motion: {}", self.motion.reduced());
        }
        if crate::motion::reduced(ctx) != self.motion.reduced() {
            crate::motion::apply(ctx, self.motion.reduced());
        }
    }

    /// Keeps the MacBook notch's card showing what plays, while Fastsonic
    /// is in the background: closed to the tray, minimized, or behind
    /// another app.
    #[cfg(target_os = "macos")]
    fn sync_notch(&mut self, ctx: &egui::Context) {
        if !self.settings.mac_notch_widget {
            crate::notch::sync(&self.notch, false, true, None);
            return;
        }
        let window_background = self.window_hidden
            || ctx.input(|input| {
                input.viewport().minimized.unwrap_or(false)
                    || !input.viewport().focused.unwrap_or(true)
            });
        let track = self.now_playing().map(|now| {
            let art_path = now
                .art_url
                .as_deref()
                .or(now.art_small.as_deref())
                .and_then(|url| self.media_art_file(ctx, url));
            let accent = self.now_playing_tint().unwrap_or(self.palette.accent);
            crate::notch::NotchTrack {
                saved: self.is_saved(&now.uri).unwrap_or(false),
                uri: now.uri,
                title: now.title,
                artist: now.subtitle,
                playing: now.playing,
                duration_ms: now.duration_ms,
                position_ms: now.position_ms,
                art_path,
                shuffle: now.shuffle,
                repeat: now.repeat,
                accent: [accent.r(), accent.g(), accent.b()],
            }
        });
        crate::notch::sync(&self.notch, true, window_background, track.as_ref());
    }

    /// Closing the window keeps the process running in the tray when the
    /// tray is shown and the setting asks for it.
    ///
    /// This runs with the logic, not the drawing: eframe runs only the logic
    /// of a minimised window, and a close decided while drawing let closing a
    /// minimised window quit the app instead.
    fn note_close_request(&mut self, close_requested: bool, hides_to_tray: bool) {
        if close_requested && !self.quit_requested && !self.switch_intent && hides_to_tray {
            self.hide_intent = true;
        }
    }

    /// Whether the system reports the connection as metered or charged by
    /// use, so automatic downloads and fetching ahead wait.
    pub(crate) fn metered(&self) -> bool {
        self.power.conditions().metered
    }

    /// Whether automatic downloads wait: on a metered connection, or while
    /// the system reports no way to the internet, where the daily check
    /// would only fail. That report counts only where the app follows it
    /// (macOS).
    fn downloads_wait(&self) -> bool {
        let conditions = self.power.conditions();
        conditions.metered || (self.follows_reachability && !conditions.online)
    }

    /// Follows the system's power and session state: works out the budget
    /// for drawing, keeps playback out of App Nap, and saves before the
    /// system sleeps or the session ends.
    fn sync_power(&mut self, ctx: &egui::Context) {
        let shown =
            !self.window_hidden && !ctx.input(|input| input.viewport().minimized.unwrap_or(false));
        let focused = ctx.input(|input| input.viewport().focused.unwrap_or(true));
        let conditions = self.power.conditions();
        if conditions.online && !self.network_online {
            self.on_network_restored();
        }
        self.network_online = conditions.online;
        let budget = crate::power::budget(conditions, shown, focused);
        if budget != self.budget {
            log::debug!("budget: {budget:?}");
            self.budget = budget;
            self.power
                .set_background(budget == crate::power::Budget::Background);
        }
        if crate::power::playback_needs_activity(&self.local) {
            self.playback_activity
                .get_or_insert_with(|| crate::power::Activity::begin("Playing music"));
            let power = &self.power;
            self.keep_awake
                .get_or_insert_with(|| power.keep_awake("Playing music"));
        } else {
            self.playback_activity = None;
            self.keep_awake = None;
        }
        for event in self.power.events() {
            use crate::power::Event;
            match event {
                Event::Suspending(ack) | Event::EndingSession(ack) => {
                    self.save_state();
                    self.save_plays();
                    // The system may stop for good after this: the writes
                    // reach the disk before it is told to go ahead, within
                    // the time the system is held for.
                    self.files.flush(SUSPEND_FLUSH_TIMEOUT);
                    ack.done();
                }
                Event::Resumed => {}
            }
        }
    }

    /// Asks for the next pass that playback, pending plays and polling need.
    ///
    /// This runs with the logic, not the drawing: eframe skips drawing a
    /// hidden, minimised or occluded window but still runs its logic, so
    /// a hidden window keeps polling and keeps media controls current.
    fn schedule_next_pass(&self, ctx: &egui::Context) {
        if let Some(due) = self.next_pass() {
            ctx.request_repaint_after(due);
        }
    }

    /// The soonest that playback or a pending play needs the logic to run
    /// again, if either does.
    fn next_pass(&self) -> Option<Duration> {
        let playing = self
            .now_playing()
            .is_some_and(|now| now.playing)
            .then_some(Duration::from_millis(250));
        let pending = self
            .any_play_pending()
            .then_some(Duration::from_millis(120));
        [playing, pending].into_iter().flatten().min()
    }

    /// How long the tray loop may sleep after this pass: until the next
    /// pass is due, and never longer than `HEADLESS_SLEEP`. MilkDrop's
    /// window outlives the main one and is looked at every
    /// `HEADLESS_TICK`. Tray clicks, media keys and backend events wake
    /// the loop at once.
    pub fn headless_wait(&self) -> Duration {
        if self.settings.milkdrop_open {
            return HEADLESS_TICK;
        }
        self.next_pass()
            .map_or(HEADLESS_SLEEP, |due| due.min(HEADLESS_SLEEP))
    }

    /// Records a track after enough active listening time.
    ///
    /// Paused time and seeking do not count. Each track is recorded once.
    fn note_listening(&mut self) {
        let Some(now) = self.now_playing() else {
            self.listening = None;
            return;
        };
        // A resume preview is not a new play.
        if now.resuming {
            self.listening = None;
            return;
        }
        let listening = match &mut self.listening {
            Some(held) if held.uri == now.uri => held,
            _ => {
                self.listening = Some(Listening {
                    uri: now.uri.clone(),
                    listened: std::time::Duration::ZERO,
                    playing_since: now.playing.then(Instant::now),
                    recorded: false,
                });
                return;
            }
        };
        match (now.playing, listening.playing_since) {
            // Add the completed interval when playback pauses.
            (false, Some(since)) => {
                listening.listened += since.elapsed();
                listening.playing_since = None;
            }
            (true, None) => listening.playing_since = Some(Instant::now()),
            _ => {}
        }
        if listening.recorded {
            return;
        }
        let listened = listening.listened
            + listening
                .playing_since
                .map(|since| since.elapsed())
                .unwrap_or_default();
        if listened < crate::history::counts_after(now.duration_ms) {
            return;
        }
        listening.recorded = true;
        self.plays
            .record(crate::history::played_track(&now), jiff::Timestamp::now());
        self.save_plays();
        self.rebuild_recents();
    }

    /// Writes the play history, unless this is demo mode: sample data must
    /// never land in the real file, the same rule `save_settings` follows.
    fn save_plays(&mut self) {
        if self.offline {
            return;
        }
        self.plays.save(&self.files, &self.dirs.history_file());
    }

    /// Keeps the current track in the window and taskbar title (#94).
    fn sync_window_title(&mut self, ctx: &egui::Context) {
        let title = match self.now_playing().filter(|now| now.playing) {
            Some(now) if now.subtitle.is_empty() => format!("{} - Fastsonic", now.title),
            Some(now) => format!("{} - {}", now.subtitle, now.title),
            None => "Fastsonic".to_string(),
        };
        if title != self.window_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }
    }

    pub fn frame_ui(&mut self, ui: &mut egui::Ui) {
        // The native close can take another frame. Settings already describe
        // the replacement window, but drawing it here would resize this one
        // before eframe saves its geometry. attach clears the switch intent
        // only once the replacement exists.
        if self.switch_intent {
            return;
        }
        let ctx = ui.ctx().clone();
        let ctx = &ctx;
        // Taken before the toasts are drawn, so the ages their next frame is
        // planned from are never later than the ones they were drawn at: a
        // slow frame cannot leave a fade unfinished until the next one.
        let drawn_from = Instant::now();
        self.refresh_frame_now();
        self.apply_theme(ctx);
        let autoscroll_on = crate::autoscroll::enabled(self.settings.middle_click_autoscroll);
        self.autoscroll.begin(ctx, autoscroll_on);
        if self.autoscroll.active() {
            self.glide = None;
            self.scroll_lock = None;
            ctx.input_mut(|input| input.smooth_scroll_delta = egui::Vec2::ZERO);
        } else {
            self.lock_scroll_axis(ctx);
        }
        if self.lyrics_fullscreen_restoring.is_some()
            && self.lyrics_fullscreen_restoring == ctx.input(|input| input.viewport().fullscreen)
            && (!self.lyrics_restore_maximized
                || ctx.input(|input| input.viewport().maximized == Some(true)))
        {
            self.lyrics_fullscreen_restoring = None;
            self.lyrics_restore_maximized = false;
        }
        if self.lyrics_fullscreen.is_some() {
            if ctx.input(|input| input.viewport().fullscreen.unwrap_or(false)) {
                self.lyrics_fullscreen_seen = true;
            } else if self.lyrics_fullscreen_seen {
                self.leave_lyrics_fullscreen(ctx);
            }
        }
        // Switch to the main window when sign-in is required.
        let needs_sign_in = !(self.is_connected() && self.user.is_some())
            && !matches!(self.auth, AuthStatus::Connecting | AuthStatus::Starting)
            && !(self.is_connected() && self.user.is_none());
        if self.settings.winamp_window && needs_sign_in && !self.switch_intent {
            self.actions.push(Action::ToggleWinampWindow);
        }
        if self.lyrics_after_switch && !self.settings.winamp_window && !self.switch_intent {
            self.lyrics_after_switch = false;
            self.actions.push(Action::SetLyricsFullscreen(true));
        }
        if self.settings.winamp_window {
            crate::ui::winamp::show(self, ui);
        } else {
            crate::ui::show(self, ui);
        }
        self.apply_actions(ctx);
        let autoscroll = self.autoscroll.finish(
            ctx,
            crate::autoscroll::enabled(self.settings.middle_click_autoscroll),
        );
        if autoscroll.scrolling {
            self.glide = None;
            self.scroll_lock = None;
        }
        if autoscroll.stop_following_lyrics {
            self.lyrics_following = false;
        }
        if let Some(offset) = autoscroll.playlist_scroll {
            self.winamp.playlist_scroll = offset;
        }
        self.refresh_frame_now();
        self.sync_media_controls(ctx);

        if !self.settings.winamp_window
            && !self.switch_intent
            && self.lyrics_fullscreen.is_none()
            && self.lyrics_fullscreen_restoring.is_none()
        {
            if let Some(rect) = ctx.input(|input| input.viewport().inner_rect) {
                self.last_window_size = Some([rect.width(), rect.height()]);
            }
            if let Some(rect) = ctx.input(|input| input.viewport().outer_rect) {
                self.last_window_pos = Some([rect.min.x, rect.min.y]);
            }
        }
        #[cfg(windows)]
        self.refit_undersized_window(ctx);

        let ages = self.toasts.iter().map(|toast| {
            drawn_from
                .saturating_duration_since(toast.created)
                .as_secs_f32()
        });
        // The mini player shows the latest toast as plain text, unfaded.
        // A fade's frames come at the visualizers' frame rate, and none
        // while nobody can see the window.
        match crate::ui::toast_wake(ages, self.settings.winamp_window) {
            Some(Duration::ZERO) => theme::visualiser_frame(ctx, self.visualiser_fps()),
            Some(wait) => theme::repaint_after(ctx, wait),
            None => {}
        }
        self.frame_now = None;
    }

    /// Gives the main window back its minimum size when the system has left
    /// it far under it, as Windows does when the monitor it was on goes
    /// away. Once for each size the system leaves it at, so a window the
    /// system keeps that small is not asked again every frame. Not for the
    /// mini player, which sizes itself, nor a window that is minimized,
    /// maximized, full screen or switching to the other one. Tiling window
    /// managers elsewhere may hold a window under its minimum on purpose.
    #[cfg(any(windows, test))]
    fn refit_undersized_window(&mut self, ctx: &egui::Context) {
        if self.window_hidden
            || self.switch_intent
            || self.settings.winamp_window
            || self.lyrics_fullscreen.is_some()
            || self.lyrics_fullscreen_restoring.is_some()
            || crate::window::fixed_size()
        {
            return;
        }
        let refit = ctx.input(|input| {
            let viewport = input.viewport();
            let placed = viewport.minimized == Some(true)
                || viewport.maximized == Some(true)
                || viewport.fullscreen == Some(true);
            let inner = viewport.inner_rect?.size();
            (!placed).then_some(inner)
        });
        let id = egui::Id::new("refit-undersized-window");
        let Some(inner) = refit else {
            return;
        };
        let Some(size) = crate::window::refit_size(inner, ctx.zoom_factor()) else {
            ctx.data_mut(|data| data.remove::<egui::Vec2>(id));
            return;
        };
        if ctx.data(|data| data.get_temp::<egui::Vec2>(id)) == Some(inner) {
            return;
        }
        ctx.data_mut(|data| data.insert_temp(id, inner));
        log::info!(
            "the main window was left at {} by {} points, under its minimum; resizing it",
            inner.x.round(),
            inner.y.round()
        );
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
    }

    /// How soon the window asks for another frame while signed in.
    ///
    /// API polling already uses 20s during local playback. This only changes
    /// the UI deadline. While a track is playing, the 250ms progress refresh
    /// still wins, so the saving is idle-local frames: 4s -> 20s, 80% fewer
    /// wakeups when paused on this device.
    /// Locks each scroll gesture to one axis.
    ///
    /// Trackpads report small cross-axis deltas. Choose from the first movement
    /// and hold that axis until the gesture ends.
    fn lock_scroll_axis(&mut self, ctx: &egui::Context) {
        let options = ctx.options(|options| options.input_options);
        let (raw, from_trackpad, ended, announced, forced_axis) = ctx.input(|input| {
            let mut sum = egui::Vec2::ZERO;
            let mut pointish = false;
            let mut ended = false;
            let mut announced = false;
            let mut forced_axis = None;
            for event in &input.events {
                if let egui::Event::MouseWheel {
                    unit,
                    delta,
                    phase,
                    modifiers,
                } = event
                {
                    // egui applies scroll modifiers before producing smooth
                    // deltas. Lock and measure momentum in that same direction.
                    let horizontal = modifiers.matches_any(options.horizontal_scroll_modifier);
                    let vertical = modifiers.matches_any(options.vertical_scroll_modifier);
                    forced_axis = match (horizontal, vertical) {
                        (true, false) => Some(ScrollAxis::Horizontal),
                        (false, true) => Some(ScrollAxis::Vertical),
                        _ => None,
                    };
                    sum += match forced_axis {
                        Some(ScrollAxis::Horizontal) => egui::vec2(delta.x + delta.y, 0.0),
                        Some(ScrollAxis::Vertical) => egui::vec2(0.0, delta.x + delta.y),
                        None => *delta,
                    };
                    pointish |= *unit == egui::MouseWheelUnit::Point;
                    ended |= matches!(phase, egui::TouchPhase::End | egui::TouchPhase::Cancel);
                    announced |= *phase != egui::TouchPhase::Move;
                }
            }
            (sum, pointish, ended, announced, forced_axis)
        });
        self.scroll_lift_announced |= announced;
        // Gestures are timed on the input clock: a slow frame delays the
        // events it would have carried, and wall time would take that wait
        // for the fingers lifting.
        let now = ctx.input(|input| input.time);
        // A discarded pass runs the frame again without its events; only the
        // first may end a gesture or move the glide on.
        let first_pass = ctx.current_pass_index() == 0;
        if raw != egui::Vec2::ZERO {
            self.scroll_from_trackpad = from_trackpad;
        }
        // Linux touchpad point deltas need scaling. Wheel deltas are already
        // scaled, and macOS point deltas need no adjustment.
        let trackpad_here = cfg!(target_os = "linux") && self.scroll_from_trackpad;
        if trackpad_here {
            ctx.input_mut(|input| input.smooth_scroll_delta *= TRACKPAD_SCALE);
        }
        // Add decaying momentum to Linux touchpad scrolling. Track the final
        // 100 ms of movement to estimate release velocity.
        if trackpad_here && raw != egui::Vec2::ZERO {
            self.glide = None;
            self.scroll_accum += raw * TRACKPAD_SCALE;
            self.scroll_history.add(now, self.scroll_accum);
            self.scroll_last_event = Some(now);
            // Wayland announces the lift; where nothing does, the quiet-gap
            // check below needs a frame to run in.
            ctx.request_repaint_after(Duration::from_millis(60));
        } else if raw != egui::Vec2::ZERO || ctx.input(|input| input.pointer.any_down()) {
            // Wheel input or a press stops touchpad momentum.
            self.glide = None;
            self.scroll_history.clear();
            self.scroll_last_event = None;
        }
        // Where the platform never says when fingers lift, a quiet gap is
        // taken for one. Where it does, fingers resting on the pad are not.
        let quiet = !self.scroll_lift_announced
            && self
                .scroll_last_event
                .is_some_and(|at| now - at > SCROLL_GESTURE_GAP);
        let pointer = ctx.input(|input| input.pointer.latest_pos());
        if first_pass && (ended || quiet) {
            // Only movement just before the lift carries on: fingers that
            // stopped and rested first leave nothing to glide on.
            let rested = ended
                && self
                    .scroll_history
                    .iter()
                    .last()
                    .is_some_and(|(time, _)| now - time > GLIDE_REST);
            let mut velocity = if rested {
                egui::Vec2::ZERO
            } else {
                self.scroll_history.velocity().unwrap_or(egui::Vec2::ZERO)
            };
            if let Some((axis, _)) = self.scroll_lock {
                match axis {
                    ScrollAxis::Horizontal => velocity.y = 0.0,
                    ScrollAxis::Vertical => velocity.x = 0.0,
                }
            }
            self.glide = (velocity.length() > GLIDE_START).then_some(velocity);
            self.glide_at = pointer;
            self.scroll_history.clear();
            self.scroll_accum = egui::Vec2::ZERO;
            self.scroll_last_event = None;
        } else if self.glide.is_some() && drifted(self.glide_at, pointer) {
            // egui scrolls whatever is under the pointer, so a glide that
            // outlived a move would carry on in another pane.
            self.glide = None;
        }
        if let Some(velocity) = self.glide {
            if raw == egui::Vec2::ZERO && first_pass {
                let dt = ctx.input(|input| input.stable_dt).clamp(0.001, 0.05);
                ctx.input_mut(|input| input.smooth_scroll_delta += velocity * dt);
                let slower = velocity * (-dt / GLIDE_DECAY).exp();
                self.glide = (slower.length() > GLIDE_STOP).then_some(slower);
            }
            ctx.request_repaint();
        }
        let moved = raw != egui::Vec2::ZERO;
        // Separate wheel notches may change direction immediately, including
        // when Shift is pressed or released. Only trackpad gestures hold it.
        let held = forced_axis.or_else(|| {
            self.scroll_lock
                .filter(|(_, at)| now - *at < SCROLL_GESTURE_GAP && (!moved || from_trackpad))
                .map(|(axis, _)| axis)
        });
        let axis = match held {
            Some(axis) => axis,
            None if moved && raw.x.abs() > raw.y.abs() * 1.2 => ScrollAxis::Horizontal,
            None if moved => ScrollAxis::Vertical,
            None => {
                self.scroll_lock = None;
                return;
            }
        };
        if moved {
            self.scroll_lock = Some((axis, now));
        }
        ctx.input_mut(|input| match axis {
            ScrollAxis::Horizontal => input.smooth_scroll_delta.y = 0.0,
            ScrollAxis::Vertical => input.smooth_scroll_delta.x = 0.0,
        });
    }

    /// Persist state when a window closes (to the tray or for good).
    pub fn save_state(&mut self) {
        self.save_settings();
        self.save_session();
    }

    /// Write the restorable session: page, recents, resume point, sorts.
    fn save_session(&mut self) {
        self.session_dirty = false;
        self.last_session_save = Instant::now();
        // A resume preview is the remembered session drawn, not a playing
        // one: reading it back would overwrite what it was drawn from and
        // lose the album the track came out of.
        if let Some(now) = self.now_playing().filter(|now| !now.resuming) {
            // A paused song from a sorted view has no context to report, but
            // its playlist is still what it plays from (#1013).
            let same_song = self.resume_track.as_deref() == Some(now.uri.as_str());
            self.resume_context = self
                .playing_context_uri()
                .or_else(|| self.resume_context.clone().filter(|_| same_song));
            self.resume_track = Some(now.uri.clone());
            self.resume_context_track = self.context_row_under(&now.uri);
            self.resume_position_ms = now.position_ms;
        }
        if !self.offline {
            let session = SessionState {
                last_page: Some(self.page().encode()),
                recent_contexts: self.recent_contexts.clone(),
                last_context: self.resume_context.clone(),
                last_track: self.resume_track.clone(),
                last_context_track: self.resume_context_track.clone(),
                last_position_ms: self.resume_position_ms,
                last_added_queue: if self.resume_queue.is_empty() {
                    self.manual_queue.clone()
                } else {
                    // Never resumed this session; the owed queue carries over.
                    self.resume_queue.clone()
                },
                last_queue_rows: self.queue.queue.iter().take(30).cloned().collect(),
                shuffle_on: self.shuffle_wanted,
                repeat: self.local_repeat().api_name().into(),
                sorts: self
                    .table_sorts
                    .iter()
                    .map(|(page, sort)| (page.encode(), *sort))
                    .collect(),
                window_size: self.last_window_size.or(self.session_window_size),
                window_pos: self.last_window_pos.or(self.session_window_pos),
                queue_open: Some(self.show_queue_panel),
                queue_tab: Some(self.queue_tab.encode().to_string()),
                winamp_pos: self.winamp.last_pos.or(self.winamp.restore_pos),
                milkdrop_pos: self.milkdrop_pos,
                lyrics_fullscreen_from: self.lyrics_fullscreen.map(|fullscreen| {
                    crate::settings::WindowMode {
                        fullscreen,
                        maximized: self.lyrics_restore_maximized,
                    }
                }),
            };
            if let Some(text) = session.encode() {
                self.files.write(
                    &self.dirs.session_file(),
                    text,
                    crate::file_writer::Access::Default,
                );
            }
        }
    }

    /// Waits, for a bounded time, until every handed-over file write is on
    /// the disk. Exit calls it; nothing else should. A timeout is logged.
    pub fn flush_files(&self) -> bool {
        self.files.flush(crate::file_writer::FLUSH_TIMEOUT)
    }

    /// Final teardown at real quit.
    pub fn shutdown(&mut self) {
        crate::notch::shutdown();
        // Quit on a trip from a skin: the next start opens the mini player,
        // not the main window the trip borrowed.
        if std::mem::take(&mut self.skin_return) {
            self.settings.winamp_window = true;
            self.settings_dirty = true;
        }
        self.save_state();
        self.flush_files();
        self.backend.shutdown();
    }
}

/// The engine as the settings describe it.
///
/// The audio cache is passed in rather than opened here: it is shared with
/// the prefetch that opens the next track on the runtime, and it must
/// survive the engine being replaced — rebuilding it would throw the index
/// away and rescan the disk (P3.6).
pub fn engine_config(
    settings: &Settings,
    tap: std::sync::Arc<crate::vis::AudioTap>,
    eq: crate::eq::SharedEq,
    cache: Option<std::sync::Arc<crate::engine::Cache>>,
) -> EngineConfig {
    EngineConfig {
        tap,
        eq,
        normalisation: settings.normalisation,
        buffer_ms: settings.audio_buffer_ms,
        audio_device: settings
            .audio_device
            .clone()
            .filter(|device| !device.trim().is_empty()),
        initial_volume: settings.volume,
        cache,
    }
}

/// The audio cache the settings ask for, or `None` when it is switched off.
pub fn audio_cache(
    dirs: &AppDirs,
    settings: &Settings,
) -> Option<std::sync::Arc<crate::engine::Cache>> {
    if !settings.audio_cache {
        return None;
    }
    let limit = settings.audio_cache_mb.max(64) * 1024 * 1024;
    match crate::engine::Cache::open(dirs.audio_cache_dir(), limit) {
        Ok(cache) => Some(cache),
        Err(error) => {
            log::warn!("the audio cache is unavailable: {error:#}");
            None
        }
    }
}

/// The equalizer as the settings describe it.
pub fn eq_settings(settings: &Settings) -> crate::eq::EqSettings {
    crate::eq::EqSettings {
        on: settings.eq_on,
        preamp_db: settings.eq_preamp_db,
        bands_db: settings.eq_bands_db,
        balance: settings.balance,
        mono: settings.mono,
    }
    .clamped()
}

pub fn volume_to_percent(volume: u16) -> u8 {
    ((u32::from(volume) * 100 + u32::from(u16::MAX) / 2) / u32::from(u16::MAX)) as u8
}

pub fn percent_to_volume(percent: u8) -> u16 {
    ((u32::from(percent.min(100)) * u32::from(u16::MAX)) / 100) as u16
}

/// The window level for the Winamp window's always-on-top setting. Shared by
/// window creation and the live window, so the mapping is owned in one place.
pub fn on_top_window_level(on_top: bool) -> egui::WindowLevel {
    if on_top {
        egui::WindowLevel::AlwaysOnTop
    } else {
        egui::WindowLevel::Normal
    }
}

/// The window level to push to the live window, or `None` when there is no
/// Winamp window to change. The big window (where Settings lives) keeps its
/// normal level, so toggling the setting there only takes effect once the
/// Winamp window opens.
fn winamp_on_top_level(winamp_window: bool, on_top: bool) -> Option<egui::WindowLevel> {
    winamp_window.then_some(on_top_window_level(on_top))
}

fn page_related_needs_load(pages: &HashMap<String, ArtistPage>, id: &str) -> bool {
    pages.get(id).is_some_and(|page| page.related.needs_load())
}

fn listed_album<'a>(albums: &'a [Album], id: &str) -> Option<&'a Album> {
    albums.iter().find(|album| album.id == id)
}

/// The album `id` as one of `tracks` describes it.
fn album_of<'a>(tracks: impl IntoIterator<Item = &'a Track>, id: &str) -> Option<&'a Album> {
    tracks
        .into_iter()
        .filter_map(|track| track.album.as_ref())
        .find(|album| album.id == id)
}

fn friendly_page_error(error: &crate::api::ApiError) -> String {
    if error.is_not_found() {
        return "The server no longer has this.".to_string();
    }
    error.to_string()
}

/// One queue row as the panel reads it. A row the server has not described
/// yet carries its URI and nothing else — the engine fills it in when the
/// answer arrives and pushes the queue again (P3.3).
fn queue_row_item(row: &crate::engine::QueueRow) -> PlayableItem {
    let Some(track) = &row.track else {
        return PlayableItem::Track(Track {
            uri: row.uri.clone(),
            ..Track::default()
        });
    };
    PlayableItem::Track(Track {
        id: crate::api::subsonic::convert::id_of(
            &row.uri,
            crate::api::subsonic::convert::Kind::Track,
        )
        .map(str::to_string),
        name: track.title.clone(),
        uri: row.uri.clone(),
        duration_ms: track.duration_ms,
        starred: track.starred,
        artists: track
            .artists
            .iter()
            .map(|name| ArtistRef {
                name: name.clone(),
                ..ArtistRef::default()
            })
            .collect(),
        album: Some(Album {
            name: track.album.clone(),
            images: track
                .art_url
                .iter()
                .chain(track.art_small_url.iter())
                .map(|url| Image {
                    url: url.clone(),
                    ..Image::default()
                })
                .collect(),
            ..Album::default()
        }),
        ..Track::default()
    })
}

/// What the engine is told to play. A single song goes as a context of
/// its own rather than a list of one: the engine resolves a track URI as a
/// context, the way one song from a search does here.
/// The starred flags an answer stated, ready for [`App::note_saved`].
///
/// Objects that did not carry the flag are skipped rather than counted as
/// unstarred: an album shell inside a song, or a list from an endpoint that
/// omits it, knows nothing about hearts.
fn starred_flags<'a, T: Starred + 'a>(
    items: impl IntoIterator<Item = &'a T>,
) -> Vec<(String, bool)> {
    items
        .into_iter()
        .filter_map(|item| {
            let (uri, flag) = item.starred_flag()?;
            (!uri.is_empty()).then(|| (uri.to_string(), flag))
        })
        .collect()
}

/// The stars a search answer carries, for its songs, albums and artists.
fn search_starred_flags(results: &SearchResults) -> Vec<(String, bool)> {
    let mut flags = starred_flags(results.tracks.iter().flat_map(|page| page.items.iter()));
    flags.extend(starred_flags(
        results.albums.iter().flat_map(|page| page.items.iter()),
    ));
    flags.extend(starred_flags(
        results.artists.iter().flat_map(|page| page.items.iter()),
    ));
    flags
}

fn local_load(request: &PlayRequest, shuffle: bool) -> LoadSpec {
    let single_song = request.context_uri.is_none()
        && request.uris.len() == 1
        && request.uris[0].contains(":track:");
    if single_song {
        return LoadSpec {
            context_uri: Some(request.uris[0].clone()),
            position_ms: request.position_ms,
            play: true,
            queued: request.restore_queued.clone(),
            repeat: request.restore_repeat,
            ..LoadSpec::default()
        };
    }
    // A plain track list must not load shuffled when a row was chosen:
    // librespot shuffles the list first and then cannot find the chosen
    // row in it, falls back to nowhere, and replays what was on. The list
    // loads straight and shuffle is switched on right after the load,
    // The chosen song plays first, then the rest shuffle.
    let chosen = request.offset_uri.is_some() || request.offset_position.is_some();
    let list = request.context_uri.is_none();
    LoadSpec {
        context_uri: request.context_uri.clone(),
        uris: request.uris.clone(),
        offset_uri: request.offset_uri.clone(),
        offset_index: request.offset_position,
        position_ms: request.position_ms,
        play: true,
        shuffle: (shuffle && !(list && chosen)).then_some(true),
        // Rule 9: a resumed session hands the engine its queue with the
        // play, so the panel is whole in the first snapshot it publishes.
        queued: request.restore_queued.clone(),
        current: request.restore_current.clone(),
        // Any other play is a song chosen by hand, which ends Repeat One.
        repeat: request.restore_repeat,
    }
}

/// Caps large track lists at 500 items starting from the selected row.
/// What a playlist edit changes, against the playlist the dialog was opened
/// from. Only those fields are sent: a description the dialog showed without
/// its markup is not written back stripped, and an edit that changed nothing
/// sends nothing. With the original unknown, everything is sent.
fn playlist_changes(
    original: Option<&crate::api::models::Playlist>,
    name: String,
    description: String,
    public: bool,
) -> (Option<String>, Option<String>, Option<bool>) {
    let Some(original) = original else {
        return (Some(name), Some(description), Some(public));
    };
    let shown = original
        .description
        .as_deref()
        .map(util::strip_html)
        .unwrap_or_default();
    (
        (name != original.name).then_some(name),
        (description != shown).then_some(description),
        (Some(public) != original.public).then_some(public),
    )
}

/// The songs in pasted text: one `sonic:track:` link a line, whatever the
/// line breaks.
fn pasted_songs(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| convert::id_of(line.trim(), Kind::Track))
        .map(convert::track_uri)
        .collect()
}

/// Keeps at most `cap` entries of `map`, dropping the least recently used
/// first; an entry never used counts as oldest, and `protected` pages stay.
fn evict_lru_map<V>(
    map: &mut HashMap<String, V>,
    used: &HashMap<Page, Instant>,
    page: impl Fn(&str) -> Page,
    protected: &HashSet<Page>,
    cap: usize,
) {
    if map.len() <= cap {
        return;
    }
    let overflow = map.len() - cap;
    let mut victims: Vec<(Option<Instant>, String)> = map
        .keys()
        .filter(|id| !protected.contains(&page(id)))
        .map(|id| (used.get(&page(id)).copied(), id.clone()))
        .collect();
    victims.sort();
    for (_, id) in victims.into_iter().take(overflow) {
        map.remove(&id);
    }
}

/// Where in `uris` a clicked row's song is. A row that plays a list of its
/// own, as each Recent row does, still hands over its place in the list on
/// screen; when that place holds another song, the song wins. A song that
/// appears twice keeps the occurrence the row points at.
fn offset_of(uris: &[String], uri: &str, index: u32) -> u32 {
    if uri.is_empty() || uris.get(index as usize).is_some_and(|held| held == uri) {
        return index;
    }
    uris.iter()
        .position(|held| held == uri)
        .map_or(index, |position| position as u32)
}

/// The most songs a plain track list hands the player.
const MAX_PLAYED_URIS: usize = 500;

/// Caps large track lists at 500 items starting from the selected row.
fn cap_uris(uris: &[String], index: u32) -> (Vec<String>, u32) {
    if uris.len() <= MAX_PLAYED_URIS {
        return (uris.to_vec(), index);
    }
    let start = (index as usize).min(uris.len().saturating_sub(1));
    let end = (start + MAX_PLAYED_URIS).min(uris.len());
    (uris[start..end].to_vec(), 0)
}

/// Caps large track lists at 500 items that include the selected row,
/// moving the window back near the end so it stays full.
fn cap_uris_around(uris: &[String], index: u32) -> (Vec<String>, u32) {
    let start = (index as usize).min(uris.len().saturating_sub(MAX_PLAYED_URIS));
    let end = (start + MAX_PLAYED_URIS).min(uris.len());
    (uris[start..end].to_vec(), index - start as u32)
}

/// Whether the pointer has left the spot a glide started at. One that left the
/// window has nothing under it to scroll, so its glide ends too.
fn drifted(from: Option<egui::Pos2>, to: Option<egui::Pos2>) -> bool {
    match (from, to) {
        (Some(from), Some(to)) => from.distance(to) > GLIDE_DRIFT,
        (from, to) => from != to,
    }
}

mod artist_liked;
mod playlist_cover;
mod playlist_editor;
mod playlist_refresh;
mod radio;

#[cfg(test)]
mod tests {
    use super::playlist_refresh::{PLAYLIST_CHECK, PLAYLIST_PLAY_CHECK};
    use super::*;

    #[test]
    fn a_partial_playlist_save_retries_only_the_cover() {
        let mut app = headless_app();
        app.backend.set_offline(true);
        app.navidrome = true;
        let ctx = egui::Context::default();
        let original = Playlist {
            name: "Mix".into(),
            public: Some(false),
            id: "p".into(),
            description: Some("<b>Loud</b> things".into()),
            ..Default::default()
        };
        app.library.playlists = Loadable::Loaded(vec![original.clone()]);
        app.playlist_pages.insert(
            original.id.clone(),
            PlaylistPage {
                generation: 1,
                playlist: Loadable::Loaded(original.clone()),
                ..Default::default()
            },
        );
        app.open_playlist_editor(Box::new(PlaylistEditor::new(&original)));
        let generation = app.load_generation;
        app.handle_api(ApiResponse::PlaylistCover {
            generation,
            result: Ok(Some(true)),
        });
        app.apply(Action::ResetPlaylistCover, &ctx);
        app.playlist_editor(generation).unwrap().name = "New mix".into();
        app.apply(Action::UpdatePlaylist, &ctx);
        app.apply(Action::CloseDialog, &ctx);
        assert!(app.playlist_editor(generation).unwrap().saving);
        assert!(
            matches!(app.backend.asked_api().last(), Some(ApiRequest::UpdatePlaylist {
            name: Some(name), description: None, public: None, cover: CoverChange::UseDefault, ..
        }) if name == "New mix")
        );
        app.handle_api(ApiResponse::PlaylistUpdated {
            generation,
            result: Err(crate::backend::PlaylistUpdateError::Cover(
                crate::api::subsonic::NativeError::Network("offline".into()),
            )),
        });
        assert_eq!(app.known_playlist("p").unwrap().name, "New mix");
        assert!(
            app.playlist_editor(generation)
                .unwrap()
                .error
                .as_deref()
                .unwrap()
                .contains("Details saved")
        );
        app.apply(Action::UpdatePlaylist, &ctx);
        assert!(matches!(
            app.backend.asked_api().as_slice(),
            [ApiRequest::UpdatePlaylist {
                name: None,
                description: None,
                public: None,
                cover: CoverChange::UseDefault,
                ..
            }]
        ));
        let images = convert::art_images_for("pl-new");
        app.handle_api(ApiResponse::PlaylistUpdated {
            generation,
            result: Ok(Some(Playlist {
                images: images.clone(),
                ..original.clone()
            })),
        });
        assert!(app.dialog.is_none());
        let saved = app.known_playlist("p").unwrap();
        assert_eq!(saved.name, "New mix");
        assert_eq!(saved.description.as_deref(), Some("<b>Loud</b> things"));
        assert_eq!(saved.images, images);
        app.handle_api(ApiResponse::Playlist {
            id: "p".into(),
            generation: 1,
            result: Ok(original),
        });
        assert_eq!(
            app.playlist_pages["p"].playlist.get().unwrap().images,
            images
        );
        app.backend.shutdown();
    }

    #[test]
    fn an_old_playlist_editor_cannot_answer_a_new_one() {
        let mut app = headless_app();
        app.backend.set_offline(true);
        let ctx = egui::Context::default();
        let open = |app: &mut App| {
            app.open_playlist_editor(Box::new(PlaylistEditor::new(&Playlist::default())));
            app.load_generation
        };
        let generation = open(&mut app);
        assert!(
            app.backend.asked_api().is_empty(),
            "plain Subsonic needs no lookup"
        );
        app.apply(Action::CloseDialog, &ctx);
        app.navidrome = true;
        let next = open(&mut app);
        app.handle_api(ApiResponse::PlaylistCover {
            generation,
            result: Ok(Some(true)),
        });
        app.handle_backend_events(vec![Event::PlaylistCoverChosen {
            generation,
            result: Err("a file from the previous editor".into()),
        }]);
        let editor = app.playlist_editor(next).unwrap();
        assert!(editor.uploaded.is_loading());
        assert!(editor.error.is_none());
        app.handle_api(ApiResponse::PlaylistCover {
            generation: next,
            result: Ok(None),
        });
        assert_eq!(
            app.playlist_editor(next).unwrap().uploaded,
            Loadable::NotLoaded
        );
        app.backend.shutdown();
    }

    #[test]
    fn a_playlist_edit_sends_only_what_changed() {
        let original = crate::api::models::Playlist {
            name: "Mix".into(),
            description: Some("<b>Loud</b> things".into()),
            public: Some(false),
            ..crate::api::models::Playlist::default()
        };
        let edit = |name: &str, description: &str, public| {
            playlist_changes(Some(&original), name.into(), description.into(), public)
        };
        assert_eq!(edit("Mix", "Loud things", false), (None, None, None));
        assert_eq!(
            edit("Mix 2", "Loud things", false),
            (Some("Mix 2".into()), None, None),
            "the description shown without markup is not written back"
        );
        assert_eq!(
            edit("Mix", "", true),
            (None, Some(String::new()), Some(true)),
            "clearing a description sends it, empty"
        );
        assert_eq!(
            playlist_changes(None, "Mix".into(), String::new(), false),
            (Some("Mix".into()), Some(String::new()), Some(false))
        );
    }

    /// Copied songs go to the clipboard one link a line, and pasting them
    /// into a playlist adds the songs whatever the line breaks, leaving out
    /// what is not a song.
    #[test]
    fn copied_songs_paste_into_a_playlist() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            app.apply(
                Action::CopySongs(vec!["sonic:track:a".into(), "sonic:track:b".into()]),
                ui.ctx(),
            );
        });
        output.textures_delta.clear();
        let newline = if cfg!(windows) { "\r\n" } else { "\n" };
        assert!(
            output
                .platform_output
                .commands
                .contains(&egui::OutputCommand::CopyText(format!(
                    "sonic:track:a{newline}sonic:track:b"
                )))
        );
        assert_eq!(
            pasted_songs("sonic:track:a\r\n  sonic:track:b \nhttps://example.com\nsonic:album:x\n"),
            ["sonic:track:a", "sonic:track:b"]
        );

        app.actions.clear();
        app.apply(
            Action::PasteSongs {
                playlist_id: "target".into(),
                text: "sonic:track:a\nsonic:track:a".into(),
            },
            &ctx,
        );
        assert!(matches!(app.actions.as_slice(),
            [Action::AddToPlaylist { playlist_id, uris, .. }]
                if playlist_id == "target" && uris == &["sonic:track:a", "sonic:track:a"]));
        app.actions.clear();
        let toasts = app.toasts.len();
        app.apply(
            Action::PasteSongs {
                playlist_id: "target".into(),
                text: "nothing useful".into(),
            },
            &ctx,
        );
        assert!(app.actions.is_empty());
        assert_eq!(app.toasts.len(), toasts + 1, "says why nothing was added");
        app.backend.shutdown();
    }

    /// A Recent row plays a list holding only its song but hands over its
    /// place in the whole tab, past the end of that list for every row but
    /// the top one.
    #[test]
    fn a_row_plays_the_song_it_names() {
        let uris = |ids: &[&str]| -> Vec<String> {
            ids.iter().map(|id| format!("sonic:track:{id}")).collect()
        };
        assert_eq!(offset_of(&uris(&["b"]), "sonic:track:b", 4), 0);
        assert_eq!(
            offset_of(&uris(&["a", "b", "a"]), "sonic:track:a", 2),
            2,
            "a repeated song keeps the occurrence clicked"
        );
        assert_eq!(offset_of(&uris(&["a", "b"]), "sonic:track:b", 0), 1);
        assert_eq!(offset_of(&uris(&["a", "b"]), "", 1), 1, "a header play");
        assert_eq!(offset_of(&uris(&["a"]), "sonic:track:z", 3), 3);
    }

    #[test]
    fn middle_clicking_a_playlist_row_autoscrolls_only_on_windows_by_default() {
        middle_click_a_playlist_row(false);
    }

    /// Switching to the mini player or the tray drops the window and egui's
    /// memory with it; the next window opens the page where it was.
    #[test]
    fn a_new_window_opens_settings_where_the_last_one_was() {
        let draw = |ctx: &egui::Context, app: &mut App| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 500.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| app.frame_ui(ui));
            output.textures_delta.clear();
        };
        let mut app = test_app("scroll-survives-the-window");
        let ctx = egui::Context::default();
        app.attach(&ctx);
        crate::demo::populate(&mut app);
        app.apply(Action::Open(Page::Settings), &ctx);
        app.page_scroll = Some((Page::Settings.encode(), 300.0));
        app.restore_scroll = app.page_scroll.clone();
        for _ in 0..3 {
            draw(&ctx, &mut app);
        }
        assert_eq!(app.page_scroll.as_ref().map(|at| at.1), Some(300.0));

        let ctx = egui::Context::default();
        app.attach(&ctx);
        for _ in 0..3 {
            draw(&ctx, &mut app);
        }
        assert_eq!(app.page_scroll.as_ref().map(|at| at.1), Some(300.0));
        app.backend.shutdown();
    }

    /// Windows leaves the main window far under its minimum when the monitor
    /// it was on goes away. The window asks for its minimum back, once for
    /// each size it is left at, and never as the mini player or while
    /// minimized.
    #[test]
    fn a_main_window_left_under_its_minimum_asks_for_it_back() {
        fn frame(
            ctx: &egui::Context,
            app: &mut App,
            size: egui::Vec2,
            minimized: bool,
        ) -> Vec<egui::Vec2> {
            let mut input = egui::RawInput::default();
            let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
            viewport.minimized = Some(minimized);
            viewport.inner_rect = Some(egui::Rect::from_min_size(egui::pos2(40.0, 40.0), size));
            let mut output = ctx.run_ui(input, |ui| app.refit_undersized_window(ui.ctx()));
            output.textures_delta.clear();
            output
                .viewport_output
                .remove(&egui::ViewportId::ROOT)
                .map(|viewport| viewport.commands)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|command| match command {
                    egui::ViewportCommand::InnerSize(size) => Some(size),
                    _ => None,
                })
                .collect()
        }
        let min = egui::Vec2::from(crate::window::MAIN_MIN_SIZE);
        let tiny = egui::vec2(247.0, 261.0);
        let mut app = headless_app();
        let ctx = egui::Context::default();
        assert_eq!(frame(&ctx, &mut app, egui::vec2(1240.0, 800.0), false), []);
        assert_eq!(frame(&ctx, &mut app, tiny, false), [min]);
        // The system keeps it there: asked once, not every frame.
        assert_eq!(frame(&ctx, &mut app, tiny, false), []);
        // Left that small again later, it asks again.
        assert_eq!(frame(&ctx, &mut app, min, false), []);
        assert_eq!(frame(&ctx, &mut app, tiny, false), [min]);

        let ctx = egui::Context::default();
        assert_eq!(frame(&ctx, &mut app, tiny, true), []);
        app.settings.winamp_window = true;
        assert_eq!(frame(&ctx, &mut app, tiny, false), []);
        app.backend.shutdown();
    }

    /// The minimums one frame asks for in a window `size` points large, on a
    /// monitor of `monitor` points at the scale `scale`.
    fn minimums_asked(
        ctx: &egui::Context,
        app: &mut App,
        size: egui::Vec2,
        scale: f32,
        monitor: egui::Vec2,
    ) -> (Vec<egui::Vec2>, egui::FullOutput) {
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..Default::default()
        };
        let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
        viewport.native_pixels_per_point = Some(scale);
        viewport.monitor_size = Some(monitor);
        let mut output = ctx.run_ui(input, |ui| app.frame_ui(ui));
        output.textures_delta.clear();
        let asked = output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .filter_map(|command| match command {
                egui::ViewportCommand::MinInnerSize(size) => Some(*size),
                _ => None,
            })
            .collect();
        (asked, output)
    }

    /// The window is held to its minimum in pixels, so another scale means
    /// asking again: a 760-point minimum set at 150% would keep the window
    /// 1140 points wide on a monitor at 100%. The first frame asks too, on
    /// the sign-in page as well.
    #[test]
    fn the_minimum_is_asked_for_again_at_another_scale() {
        for signed_in in [true, false] {
            let ctx = egui::Context::default();
            let mut app = test_app("minimum-scale");
            app.attach(&ctx);
            if signed_in {
                crate::demo::populate(&mut app);
            }
            let mut asked = |scale: f32, monitor: f32| {
                let size = egui::vec2(1064.0, 800.0);
                let monitor = egui::vec2(monitor, 1920.0);
                minimums_asked(&ctx, &mut app, size, scale, monitor).0
            };
            let base = egui::Vec2::from(crate::window::MAIN_MIN_SIZE);
            assert_eq!(asked(1.5, 1706.0), [base], "with no panel raising it");
            assert_eq!(asked(1.5, 1706.0), [], "once");
            assert_eq!(asked(1.0, 1080.0), [base], "on the 100% monitor");
            assert_eq!(asked(1.0, 1080.0), []);
            app.backend.shutdown();
        }
    }

    /// At the minimum a narrow monitor gives the window, beside the Library
    /// and the Queue, nothing in the top bar is drawn over anything else.
    #[test]
    fn the_top_bar_never_overlaps_at_the_minimum_a_narrow_monitor_allows() {
        use egui::accesskit::Role;
        // 1080 pixels at 100%, 125% and 150%, and a window tiled anywhere
        // in between.
        for (width, monitor) in [
            (956.0, 1080.0),
            (900.0, 1080.0),
            (848.0, 864.0),
            (800.0, 864.0),
            (760.0, 720.0),
        ] {
            for update in [false, true] {
                let ctx = egui::Context::default();
                ctx.enable_accesskit();
                let mut app = test_app("narrow-monitor-top-bar");
                app.attach(&ctx);
                crate::demo::populate(&mut app);
                app.search.query = "Bonobo".into();
                app.show_queue_panel = true;
                app.update = update.then(|| crate::updates::Release {
                    version: "9.9.9".into(),
                    url: "https://example.invalid/release".into(),
                });
                let mut tree = None;
                let mut minimum = None;
                for _ in 0..4 {
                    let (asked, output) = minimums_asked(
                        &ctx,
                        &mut app,
                        egui::vec2(width, 800.0),
                        1.0,
                        egui::vec2(monitor, 1536.0),
                    );
                    minimum = asked.last().map(|size| size.x).or(minimum);
                    tree = output.platform_output.accesskit_update;
                }
                assert!(
                    minimum.is_some_and(|minimum| minimum <= (monitor - 16.0_f32).max(760.0)),
                    "the window may be this narrow: {minimum:?}"
                );
                let panel = |id: &str| {
                    let state = egui::containers::panel::PanelState::load(&ctx, egui::Id::new(id));
                    f64::from(state.unwrap().size().x)
                };
                let page = panel("sidebar")..=f64::from(width) - panel("queue-panel");
                let bar =
                    f64::from(crate::theme::top_bar_height() + crate::theme::titlebar_inset(&ctx));
                let mut controls: Vec<_> = tree
                    .unwrap()
                    .nodes
                    .iter()
                    .filter(|(_, node)| {
                        matches!(
                            node.role(),
                            Role::Button | Role::TextInput | Role::SearchInput
                        )
                    })
                    .filter_map(|(_, node)| {
                        Some((node.label().unwrap_or_default().to_owned(), node.bounds()?))
                    })
                    .filter(|(_, at)| at.y1 <= bar && at.x0 >= *page.start() && at.x0 < *page.end())
                    .collect();
                controls.sort_by(|a, b| a.1.x0.total_cmp(&b.1.x0));
                assert!(controls.len() >= 4, "{controls:?}");
                assert!(
                    controls
                        .iter()
                        .any(|(label, _)| label == "What do you want to play?"),
                    "search stays: {controls:?}"
                );
                for pair in controls.windows(2) {
                    assert!(
                        pair[0].1.x1 <= pair[1].1.x0 + 0.5,
                        "{:?} is drawn over {:?} at {width}, update={update}",
                        pair[1],
                        pair[0]
                    );
                }
                let last = &controls.last().unwrap().1;
                assert!(last.x1 <= *page.end(), "the bar ends inside the page");
                app.backend.shutdown();
            }
        }
    }

    /// A narrow window takes width from the side panels before the top bar
    /// runs out of room, and the widths the listener chose come back once
    /// the window widens. With the Queue open, the window's minimum grows to
    /// the panels' least widths and the page's.
    #[test]
    fn side_panels_give_the_top_bar_its_room_and_keep_their_widths() {
        fn draw(ctx: &egui::Context, app: &mut App, width: f32) -> Vec<egui::ViewportCommand> {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 700.0),
                    )),
                    ..Default::default()
                },
                |ui| app.frame_ui(ui),
            );
            output.textures_delta.clear();
            output
                .viewport_output
                .remove(&egui::ViewportId::ROOT)
                .map(|viewport| viewport.commands)
                .unwrap_or_default()
        }
        let panel = |ctx: &egui::Context, id: &str| {
            egui::containers::panel::PanelState::load(ctx, egui::Id::new(id))
                .unwrap()
                .size()
                .x
        };
        let ctx = egui::Context::default();
        let mut app = test_app("panels-give-way");
        app.attach(&ctx);
        crate::demo::populate(&mut app);
        app.settings.sidebar_width = 400.0;
        app.settings.queue_width = 500.0;
        app.show_queue_panel = true;

        let mut commands = Vec::new();
        for _ in 0..3 {
            commands.extend(draw(&ctx, &mut app, 1000.0));
        }
        let least = crate::ui::topbar::least_width(&ctx);
        let sidebar = panel(&ctx, "sidebar");
        let queue = panel(&ctx, "queue-panel");
        assert!(
            sidebar + queue + least <= 1000.5,
            "the page keeps {} of the {least} points its bar needs",
            1000.0 - sidebar - queue
        );
        assert!(sidebar >= 210.0 && queue >= crate::theme::SIDE_PANEL_MIN_WIDTH);
        assert_eq!(app.settings.sidebar_width, 400.0);
        assert_eq!(app.settings.queue_width, 500.0);
        let min = (210.0 + crate::theme::SIDE_PANEL_MIN_WIDTH + least).round();
        assert!(
            commands.iter().any(|command| matches!(
                command,
                egui::ViewportCommand::MinInnerSize(size) if size.x == min
            )),
            "the window's minimum makes room for the Queue: {commands:?}"
        );

        for _ in 0..2 {
            draw(&ctx, &mut app, 1800.0);
        }
        assert_eq!(panel(&ctx, "sidebar"), 400.0);
        assert_eq!(panel(&ctx, "queue-panel"), 500.0);

        // Closing the Queue gives the window its usual minimum back.
        app.show_queue_panel = false;
        let commands = draw(&ctx, &mut app, 1800.0);
        assert!(commands.iter().any(|command| matches!(
            command,
            egui::ViewportCommand::MinInnerSize(size)
                if size.x == crate::window::MAIN_MIN_SIZE[0]
        )));
        app.backend.shutdown();
    }

    /// A saved equalizer preset keeps the preamp with the bands, replaces
    /// one of the same name, comes back exactly when chosen, turning the
    /// equalizer on, and can be deleted, leaving the sound as it is.
    #[test]
    fn saved_equalizer_presets_keep_their_preamp_and_bands() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        let correction = [1.2, 0.0, -1.9, -2.0, 0.0, 1.6, 1.6, 2.6, 0.0, -4.4];
        app.settings.eq_preamp_db = -3.0;
        app.settings.eq_bands_db = correction;
        app.apply(Action::SaveEqPreset("  AirPods ".into()), &ctx);
        app.apply(Action::SaveEqPreset("   ".into()), &ctx);
        assert_eq!(
            app.settings.eq_user_presets,
            [crate::settings::UserEqPreset {
                name: "AirPods".into(),
                preamp_db: -3.0,
                bands_db: correction,
            }]
        );

        app.apply(Action::ApplyEqPreset(0), &ctx);
        app.settings.eq_preamp_db = 0.0;
        app.settings.eq_on = false;
        app.apply(Action::ApplyUserEqPreset("AirPods".into()), &ctx);
        assert_eq!(app.settings.eq_bands_db, correction);
        assert_eq!(app.settings.eq_preamp_db, -3.0);
        assert!(app.settings.eq_on);
        assert_eq!(app.winamp.eq.lock().unwrap().bands_db, correction);

        app.settings.eq_preamp_db = -6.0;
        app.apply(Action::SaveEqPreset("AirPods".into()), &ctx);
        assert_eq!(
            app.settings.eq_user_presets.len(),
            1,
            "saved again in place"
        );
        assert_eq!(app.settings.eq_user_presets[0].preamp_db, -6.0);

        app.apply(Action::DeleteEqPreset("AirPods".into()), &ctx);
        assert!(app.settings.eq_user_presets.is_empty());
        assert_eq!(app.settings.eq_bands_db, correction, "the sound stays");
        app.backend.shutdown();
    }

    /// Q in full-screen lyrics opens and closes the queue column without
    /// leaving the view, and entering full screen keeps an open queue.
    #[test]
    fn queue_toggle_in_fullscreen_keeps_the_view() {
        let mut app = headless_app();
        let ctx = egui::Context::default();
        app.lyrics_fullscreen = Some(false);
        app.apply(Action::ToggleQueuePanel, &ctx);
        assert!(app.lyrics_fullscreen.is_some(), "Q stays in full screen");
        assert!(app.show_queue_panel, "Q opens the queue column");
        app.apply(Action::ToggleQueuePanel, &ctx);
        assert!(!app.show_queue_panel, "Q closes the queue column");
        assert!(
            app.lyrics_fullscreen.is_some(),
            "closing the column stays in full screen"
        );
        app.lyrics_fullscreen = None;
        app.show_queue_panel = true;
        app.apply(Action::SetLyricsFullscreen(true), &ctx);
        assert!(app.lyrics_fullscreen.is_some());
        assert!(
            app.show_queue_panel,
            "entering full screen keeps the open queue as its column"
        );
        app.backend.shutdown();
    }

    /// Entering full screen never leaves both side panels open: the queue
    /// wins when it is already showing, otherwise lyrics open.
    #[test]
    fn entering_fullscreen_keeps_a_single_panel() {
        let mut app = headless_app();
        let ctx = egui::Context::default();
        app.show_queue_panel = true;
        app.show_lyrics_panel = false;
        app.apply(Action::SetLyricsFullscreen(true), &ctx);
        assert!(app.show_queue_panel);
        assert!(
            !app.show_lyrics_panel,
            "an open queue keeps the lyrics panel closed"
        );
        app.lyrics_fullscreen = None;
        app.show_queue_panel = false;
        app.show_lyrics_panel = false;
        app.apply(Action::SetLyricsFullscreen(true), &ctx);
        assert!(
            app.show_lyrics_panel,
            "without a queue, entering still opens lyrics"
        );
        assert!(!app.show_queue_panel);
        app.backend.shutdown();
    }

    /// Narrowing the full-screen queue column survives leaving full screen:
    /// the returning side panel draws at the narrowed width instead of
    /// writing its remembered width back over the setting.
    #[test]
    fn leaving_fullscreen_keeps_the_narrowed_queue_width() {
        let mut app = headless_app();
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let panel = |app: &mut App, ctx: &egui::Context| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1600.0, 900.0),
                    )),
                    ..Default::default()
                },
                |ui| crate::ui::queue::side_panel(app, ui),
            );
            output.textures_delta.clear();
        };
        let stored_width = |ctx: &egui::Context| {
            egui::containers::panel::PanelState::load(ctx, egui::Id::new("queue-panel"))
                .map(|state| state.outer_rect.width())
                .unwrap_or(0.0)
        };
        panel(&mut app, &ctx);
        assert!(
            (app.settings.queue_width - 360.0).abs() < 1.0,
            "the panel opens at the default width"
        );
        assert!(
            (stored_width(&ctx) - 360.0).abs() < 1.0,
            "the panel draws at the default width"
        );
        // A full-screen drag narrows the shared width while the side panel
        // is hidden, so egui still remembers the old width here.
        app.settings.queue_width = 300.0;
        panel(&mut app, &ctx);
        assert!(
            (app.settings.queue_width - 300.0).abs() < 1.0,
            "the returning panel keeps the narrowed width"
        );
        assert!(
            (stored_width(&ctx) - 300.0).abs() < 1.0,
            "the returning panel draws at the narrowed width"
        );
        // Below the side panel's minimum the panel draws at its own minimum,
        // but the remembered width stays at the column's, so full screen
        // shows the narrowed column again.
        app.settings.queue_width = crate::ui::queue::FULLSCREEN_COLUMN_MIN;
        panel(&mut app, &ctx);
        assert!(
            (app.settings.queue_width - crate::ui::queue::FULLSCREEN_COLUMN_MIN).abs() < 1.0,
            "the returning panel keeps the column's width"
        );
        assert!(
            (stored_width(&ctx) - crate::theme::SIDE_PANEL_MIN_WIDTH).abs() < 1.0,
            "the panel draws at its own minimum"
        );
        app.backend.shutdown();
    }

    /// LRCLIB's outages come in short bursts: a failure is asked again a
    /// few times, further apart each time, before it shows. A click on the
    /// failure starts over, and so does the next song.
    #[test]
    fn a_busy_lyrics_service_is_asked_again_before_the_failure_shows() {
        let mut app = headless_app();
        app.local.track = Some(crate::engine::LocalTrack {
            uri: "sonic:track:a".into(),
            ..Default::default()
        });
        app.local.playback = Playback::Playing;
        app.request_lyrics();
        let mut now = Instant::now();
        for wait in LYRICS_RETRIES {
            app.lyrics = app.lyrics_failed("503".into(), now);
            assert!(matches!(app.lyrics, Loadable::Loading));
            app.retry_lyrics_when_due(now + wait - Duration::from_millis(1));
            assert!(app.lyrics_retry_at.is_some(), "not before its time");
            now += wait;
            app.retry_lyrics_when_due(now);
            assert!(app.lyrics_retry_at.is_none());
            assert!(matches!(app.lyrics, Loadable::Loading));
        }
        app.lyrics = app.lyrics_failed("503".into(), now);
        assert!(matches!(app.lyrics, Loadable::Failed(_)));
        assert!(app.lyrics_retry_at.is_none());
        app.apply(Action::RetryLyrics, &egui::Context::default());
        assert_eq!(app.lyrics_retries, 0, "a click starts over");
        app.lyrics = app.lyrics_failed("503".into(), now);
        assert!(app.lyrics_retry_at.is_some());
        app.local.track = Some(crate::engine::LocalTrack {
            uri: "sonic:track:b".into(),
            ..Default::default()
        });
        app.request_lyrics();
        assert!(app.lyrics_retry_at.is_none(), "the next song starts clean");
        assert_eq!(app.lyrics_retries, 0);
        app.backend.shutdown();
    }

    /// A new song asks for its lyrics while full screen shows the queue
    /// column: the lyrics panel's flag is off there, so asking only for
    /// the panel would leave the previous song's words up.
    #[test]
    fn a_new_song_asks_for_lyrics_with_the_fullscreen_queue_open() {
        let mut app = headless_app();
        let ctx = egui::Context::default();
        let song = |id: &str| crate::engine::LocalTrack {
            uri: crate::api::subsonic::convert::track_uri(id),
            ..Default::default()
        };
        app.local.track = Some(song("a"));
        app.local.playback = Playback::Playing;
        app.on_now_playing_changed();
        app.show_queue_panel = true;
        app.apply(Action::SetLyricsFullscreen(true), &ctx);
        assert!(
            !app.show_lyrics_panel,
            "the queue column leaves the lyrics panel closed"
        );
        app.local.track = Some(song("b"));
        app.on_now_playing_changed();
        assert_eq!(
            app.lyrics_uri,
            Some(crate::api::subsonic::convert::track_uri("b")),
            "full screen asks for the new song's lyrics"
        );
        app.backend.shutdown();
    }

    /// The full-screen column's drag starts from the drawn width: with 500
    /// saved, the column draws 380, and a 10 point drag inwards narrows it
    /// at once instead of being swallowed by the clamp.
    #[test]
    fn fullscreen_column_drag_starts_from_the_drawn_width() {
        use crate::ui::queue::{
            FULLSCREEN_COLUMN_MAX, FULLSCREEN_COLUMN_MIN, fullscreen_column_drag_width,
        };
        assert_eq!(fullscreen_column_drag_width(500.0, 10.0), 370.0);
        assert_eq!(
            fullscreen_column_drag_width(500.0, -10.0),
            FULLSCREEN_COLUMN_MAX
        );
        assert_eq!(fullscreen_column_drag_width(300.0, 10.0), 290.0);
        assert_eq!(
            fullscreen_column_drag_width(FULLSCREEN_COLUMN_MIN, 10.0),
            FULLSCREEN_COLUMN_MIN
        );
    }

    /// Full-screen lyrics show no sidebar or side panel, so the window stops
    /// asking for their room while they are up: a portrait screen narrower
    /// than that room must still hold the full-screen window. The panels'
    /// minimum comes back when full screen ends.
    #[test]
    fn full_screen_lyrics_drop_the_side_panels_minimum_width() {
        fn draw(ctx: &egui::Context, app: &mut App, fullscreen: bool) -> Option<f32> {
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 1700.0),
                )),
                ..Default::default()
            };
            input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .fullscreen = Some(fullscreen);
            let mut output = ctx.run_ui(input, |ui| app.frame_ui(ui));
            output.textures_delta.clear();
            output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .rev()
                .find_map(|command| match command {
                    egui::ViewportCommand::MinInnerSize(size) => Some(size.x),
                    _ => None,
                })
        }
        let ctx = egui::Context::default();
        let mut app = test_app("full-screen-lyrics-min-width");
        app.attach(&ctx);
        crate::demo::populate(&mut app);
        app.settings.sidebar_visible = true;
        app.show_lyrics_panel = true;

        let panels = draw(&ctx, &mut app, false).expect("the panels raise the minimum");
        assert!(panels > crate::window::MAIN_MIN_SIZE[0], "{panels}");

        app.actions.push(Action::SetLyricsFullscreen(true));
        draw(&ctx, &mut app, false);
        assert!(app.lyrics_fullscreen.is_some());
        assert_eq!(
            draw(&ctx, &mut app, true),
            Some(crate::window::MAIN_MIN_SIZE[0]),
            "full screen asks for no room for panels it does not show"
        );
        assert_eq!(draw(&ctx, &mut app, true), None, "sent once");

        app.actions.push(Action::SetLyricsFullscreen(false));
        draw(&ctx, &mut app, true);
        assert!(app.lyrics_fullscreen.is_none());
        assert_eq!(draw(&ctx, &mut app, false), Some(panels));
        app.backend.shutdown();
    }

    /// Linux autoscrolls once the listener turns it on; macOS never does.
    #[test]
    fn middle_clicking_a_playlist_row_autoscrolls_on_linux_when_chosen() {
        middle_click_a_playlist_row(true);
    }

    /// Middle-clicks a real playlist row, moves over the queue, and checks
    /// that the list scrolls exactly where autoscroll is on, and that the
    /// click never plays the row.
    fn middle_click_a_playlist_row(chosen: bool) {
        use egui::accesskit::Role;
        let on = crate::autoscroll::enabled(chosen);
        fn draw(
            ctx: &egui::Context,
            app: &mut App,
            time: u32,
            events: Vec<egui::Event>,
        ) -> egui::accesskit::TreeUpdate {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 800.0),
                    )),
                    time: Some(f64::from(time) / 60.0),
                    events,
                    ..Default::default()
                },
                |ui| app.frame_ui(ui),
            );
            output.textures_delta.clear();
            output.platform_output.accesskit_update.unwrap()
        }
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut app = test_app(if chosen {
            "autoscroll-playlist-row-chosen"
        } else {
            "autoscroll-playlist-row"
        });
        app.attach(&ctx);
        crate::demo::populate(&mut app);
        app.settings.middle_click_autoscroll = chosen;
        app.open(Page::Playlist("pl1".into()));
        app.show_queue_panel = true;
        let playing = app.now_playing().unwrap().uri.clone();
        draw(&ctx, &mut app, 0, vec![]);
        let tree = draw(&ctx, &mut app, 1, vec![]);
        let (id, node) = tree
            .nodes
            .iter()
            .find(|(_, node)| {
                node.role() == Role::Button
                    && node
                        .label()
                        .is_some_and(|label| label.starts_with("Play ") && label.contains(','))
                    && node.bounds().is_some_and(|rect| {
                        rect.x0 > 250.0
                            && rect.x0 < 700.0
                            && rect.width() > 400.0
                            && rect.y0 > 60.0
                            && rect.y1 < 700.0
                    })
            })
            .expect("a visible playlist row");
        let id = *id;
        let before = node.bounds().unwrap();
        let anchor = egui::pos2(before.x0 as f32 + 120.0, before.y0 as f32 + 12.0);
        draw(
            &ctx,
            &mut app,
            2,
            vec![
                egui::Event::PointerMoved(anchor),
                egui::Event::PointerButton {
                    pos: anchor,
                    button: egui::PointerButton::Middle,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        assert_eq!(
            app.autoscroll.active(),
            on,
            "only an enabled autoscroll arms the real row's scroll area"
        );
        draw(
            &ctx,
            &mut app,
            3,
            vec![egui::Event::PointerButton {
                pos: anchor,
                button: egui::PointerButton::Middle,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        for frame in 4..8 {
            draw(
                &ctx,
                &mut app,
                frame,
                vec![egui::Event::PointerMoved(egui::pos2(1100.0, 680.0))],
            );
        }
        let tree = draw(&ctx, &mut app, 8, vec![]);
        let after = tree
            .nodes
            .iter()
            .find(|(node_id, _)| *node_id == id)
            .expect("the same displayed occurrence")
            .1
            .bounds()
            .unwrap();
        if on {
            assert!(
                after.y0 < before.y0,
                "the playlist must scroll while the pointer is over Queue"
            );
        } else {
            assert_eq!(after.y0, before.y0, "middle-click must not move the list");
        }
        assert_eq!(app.now_playing().unwrap().uri, playing);
        assert_eq!(app.autoscroll.active(), on);
        app.backend.shutdown();
    }

    /// A press on a link or a button inside a row starts autoscroll like
    /// one on the row itself: none of them uses the middle button. So does a
    /// press on an album's card, cover or title, which the primary button
    /// can drag.
    #[test]
    fn middle_clicking_a_link_a_button_or_an_album_autoscrolls() {
        use egui::accesskit::Role;
        let on = crate::autoscroll::enabled(true);
        fn draw(
            ctx: &egui::Context,
            app: &mut App,
            time: u32,
            events: Vec<egui::Event>,
        ) -> egui::accesskit::TreeUpdate {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 800.0),
                    )),
                    time: Some(f64::from(time) / 60.0),
                    events,
                    ..Default::default()
                },
                |ui| app.frame_ui(ui),
            );
            output.textures_delta.clear();
            output.platform_output.accesskit_update.unwrap()
        }
        let playlist = Page::Playlist("pl1".into());
        let album = Page::Album("alb0".into());
        for (page, below, role, label) in [
            (&playlist, 300.0, Role::Link, "Bonobo"),
            (&playlist, 300.0, Role::Link, "Fragments"),
            (&playlist, 300.0, Role::Button, "Save to Liked Songs"),
            (&playlist, 300.0, Role::Button, "More"),
            (&album, 0.0, Role::Button, "Enlarge cover"),
            (&album, 0.0, Role::Label, "Fragments"),
            (
                &Page::Home,
                0.0,
                Role::Button,
                "Ritual, Floating Points • 2024",
            ),
        ] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut app = test_app("autoscroll-row-controls");
            app.attach(&ctx);
            crate::demo::populate(&mut app);
            app.settings.middle_click_autoscroll = true;
            app.open(page.clone());
            draw(&ctx, &mut app, 0, vec![]);
            let tree = draw(&ctx, &mut app, 1, vec![]);
            let control = tree
                .nodes
                .iter()
                .filter_map(|(_, node)| Some((node, node.bounds()?)))
                .find(|(node, rect)| {
                    node.role() == role
                        && node.label().or(node.value()) == Some(label)
                        && rect.x0 > 250.0
                        && rect.y0 > below
                        && rect.y1 < 650.0
                })
                .map(|(_, rect)| egui::pos2(rect.x0 as f32 + 4.0, (rect.y0 + rect.y1) as f32 / 2.0))
                .unwrap_or_else(|| panic!("a visible {role:?} {label:?} on {page:?}"));
            draw(&ctx, &mut app, 2, vec![egui::Event::PointerMoved(control)]);
            draw(
                &ctx,
                &mut app,
                3,
                vec![egui::Event::PointerButton {
                    pos: control,
                    button: egui::PointerButton::Middle,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            assert_eq!(
                app.autoscroll.active(),
                on,
                "{role:?} {label:?} on {page:?}"
            );
            app.backend.shutdown();
        }
    }

    #[test]
    fn autoscroll_updates_the_real_lyrics_and_skinned_playlist_without_changing_playback() {
        for (skinned, chosen) in [(false, false), (true, false), (false, true), (true, true)] {
            let on = crate::autoscroll::enabled(chosen);
            let ctx = egui::Context::default();
            let mut app = test_app(match (skinned, chosen) {
                (false, false) => "autoscroll-lyrics",
                (true, false) => "autoscroll-skin",
                (false, true) => "autoscroll-lyrics-chosen",
                (true, true) => "autoscroll-skin-chosen",
            });
            app.attach(&ctx);
            crate::demo::populate(&mut app);
            app.settings.middle_click_autoscroll = chosen;
            app.show_queue_panel = false;
            app.show_lyrics_panel = !skinned;
            app.settings.winamp_window = skinned;
            app.settings.playlist_open = skinned;
            app.settings.skin_scale = Some(2);
            app.queue.queue = app.queue.queue.iter().cycle().take(80).cloned().collect();
            app.lyrics_uri = app.now_playing().map(|now| now.uri);
            app.lyrics = Loadable::Loaded(Some(crate::lyrics::Lyrics {
                lines: (0..80)
                    .map(|i| crate::lyrics::Line {
                        at_ms: Some(i * 5000),
                        text: format!("Autoscroll lyric line {i}"),
                        ..Default::default()
                    })
                    .collect(),
                synced: true,
                instrumental: false,
            }));
            // Paused at the start, so following the sung line never moves
            // the lyrics on its own.
            app.local.playback = Playback::Paused;
            app.local.position_ms = 0;
            app.local.position_at = None;
            let playing = app.now_playing().unwrap().uri.clone();
            let mut frame = 0;
            let mut draw = |app: &mut App, events: Vec<egui::Event>| {
                frame += 1;
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            if skinned {
                                egui::vec2(550.0, 580.0)
                            } else {
                                egui::vec2(1280.0, 800.0)
                            },
                        )),
                        time: Some(f64::from(frame) / 60.0),
                        events,
                        ..Default::default()
                    },
                    |ui| app.frame_ui(ui),
                );
                output.textures_delta.clear();
            };
            draw(&mut app, vec![]);
            draw(&mut app, vec![]);
            let anchor = if skinned {
                ctx.read_response(egui::Id::new(("playlist-row", 0_usize)))
                    .unwrap()
                    .rect
                    .center()
            } else {
                egui::pos2(1120.0, 100.0)
            };
            let press = |button, pressed| egui::Event::PointerButton {
                pos: anchor,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            draw(
                &mut app,
                vec![
                    egui::Event::PointerMoved(anchor),
                    press(egui::PointerButton::Middle, true),
                ],
            );
            assert_eq!(
                app.autoscroll.active(),
                on,
                "real surface, skinned={skinned}"
            );
            if !skinned {
                assert_eq!(app.lyrics_following, !on);
            }
            draw(&mut app, vec![press(egui::PointerButton::Middle, false)]);
            for _ in 0..5 {
                draw(
                    &mut app,
                    vec![egui::Event::PointerMoved(anchor + egui::vec2(0.0, 120.0))],
                );
            }
            if skinned {
                if on {
                    assert!(app.winamp.playlist_scroll > 0);
                } else {
                    assert_eq!(app.winamp.playlist_scroll, 0);
                }
                assert!(
                    app.winamp.playlist_selection.is_empty(),
                    "middle-click must not select a row"
                );
            } else {
                assert_eq!(app.lyrics_following, !on);
            }
            assert_eq!(app.now_playing().unwrap().uri, playing);
            draw(&mut app, vec![press(egui::PointerButton::Primary, true)]);
            assert!(!app.autoscroll.active());
            draw(&mut app, vec![press(egui::PointerButton::Primary, false)]);
            if skinned {
                // After cancelling, a normal click selects the visible row.
                draw(&mut app, vec![egui::Event::PointerMoved(anchor)]);
                draw(&mut app, vec![press(egui::PointerButton::Primary, true)]);
                draw(&mut app, vec![press(egui::PointerButton::Primary, false)]);
                assert_eq!(
                    app.winamp.playlist_selection.len(),
                    1,
                    "ordinary row selection must still work after cancellation"
                );
            }
            app.backend.shutdown();
        }
    }

    #[test]
    fn shift_wheel_moves_the_shelf_without_scrolling_the_page() {
        let mut app = headless_app();
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut shelf_left = 0.0;
        let mut initial_left = 0.0;
        let mut page_offset = 0.0;
        for frame in 0..6 {
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600.0, 400.0),
                )),
                time: Some(frame as f64 / 60.0),
                ..Default::default()
            };
            input
                .events
                .push(egui::Event::PointerMoved(egui::pos2(100.0, 70.0)));
            if frame == 2 {
                input.events.push(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: egui::vec2(0.0, -3.0),
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::SHIFT,
                });
            }
            let mut output = ctx.run_ui(input, |ui| {
                app.lock_scroll_axis(ui.ctx());
                let page = egui::ScrollArea::vertical().show(ui, |ui| {
                    crate::ui::widgets::shelf(
                        ui,
                        &app.palette,
                        "wheel-test-shelf",
                        "Shelf",
                        |ui| {
                            shelf_left = ui.allocate_space(egui::vec2(1600.0, 100.0)).1.left();
                        },
                    );
                    ui.allocate_space(egui::vec2(100.0, 1200.0));
                });
                page_offset = page.state.offset.y;
            });
            output.textures_delta.clear();
            if frame == 0 {
                initial_left = shelf_left;
            }
        }
        assert!(shelf_left < initial_left, "Shift+wheel must move the shelf");
        assert_eq!(page_offset, 0.0, "the enclosing page must stay put");
    }

    /// A shelf of twelve real cards on a 600 by 400 point page, drawn a frame
    /// at a time.
    struct ShelfPage {
        app: App,
        ctx: egui::Context,
        frame: u32,
        /// Whether its cards are albums, which can be picked up.
        albums: bool,
        /// Blank page above the shelf.
        above: f32,
        /// All of the cards, on screen or off.
        cards: egui::Rect,
        /// The part of the page the shelf spans, from edge to edge.
        width: egui::Rangef,
        page_offset: f32,
        /// The arrows drawn, left to right, by the names a screen reader
        /// gives them.
        arrows: Vec<(String, egui::Rect)>,
        /// How many times a card was clicked.
        clicks: usize,
    }

    impl ShelfPage {
        fn new(above: f32) -> Self {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            theme::install(&ctx);
            let mut page = Self {
                app: headless_app(),
                ctx,
                frame: 0,
                albums: false,
                above,
                cards: egui::Rect::NOTHING,
                width: egui::Rangef::NOTHING,
                page_offset: 0.0,
                arrows: Vec::new(),
                clicks: 0,
            };
            page.draw(vec![]);
            page
        }

        fn draw(&mut self, events: Vec<egui::Event>) {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600.0, 400.0),
                )),
                time: Some(f64::from(self.frame) / 60.0),
                events,
                ..Default::default()
            };
            self.frame += 1;
            self.cards = egui::Rect::NOTHING;
            let mut output = self.ctx.clone().run_ui(input, |ui| {
                self.app.lock_scroll_axis(ui.ctx());
                let page = egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.add_space(self.above);
                    self.width = ui.available_rect_before_wrap().x_range();
                    let palette = self.app.palette;
                    crate::ui::widgets::shelf(ui, &palette, "test-shelf", "Shelf", |ui| {
                        for index in 0..12 {
                            let card = crate::ui::widgets::card(
                                ui,
                                &mut self.app,
                                None,
                                &format!("Card {index}"),
                                "Subtitle",
                                crate::ui::widgets::CardCover {
                                    draggable: self.albums,
                                    ..Default::default()
                                },
                            );
                            if self.albums {
                                crate::ui::widgets::carry_album(ui, &card.response, || DragAlbum {
                                    id: index.to_string(),
                                    title: String::new(),
                                    image: None,
                                });
                            }
                            self.cards |= card.response.rect;
                            self.clicks += usize::from(card.clicked);
                        }
                    });
                    let _ = ui.button("Below the shelf");
                    ui.allocate_space(egui::vec2(100.0, 1200.0));
                });
                self.page_offset = page.state.offset.y;
            });
            output.textures_delta.clear();
            let tree = output.platform_output.accesskit_update.unwrap();
            self.arrows = tree
                .nodes
                .iter()
                .filter_map(|(_, node)| {
                    let label = node.label()?;
                    let bounds = node.bounds()?;
                    label.starts_with("Scroll ").then(|| {
                        let rect = egui::Rect::from_min_max(
                            egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
                            egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
                        );
                        (label.to_string(), rect)
                    })
                })
                .collect();
            self.arrows
                .sort_by(|(_, a), (_, b)| a.left().total_cmp(&b.left()));
        }

        /// Draws `events`, then until whatever they started has settled, and
        /// says which arrows are left.
        fn settle(&mut self, events: Vec<egui::Event>) -> Vec<&str> {
            self.draw(events);
            for _ in 0..90 {
                self.draw(vec![]);
            }
            self.arrows.iter().map(|(name, _)| name.as_str()).collect()
        }

        /// Presses `button` at `from` and lets go at `to`, a step at a time.
        /// Says which album came along.
        fn drag(
            &mut self,
            button: egui::PointerButton,
            from: egui::Pos2,
            to: egui::Pos2,
        ) -> Option<String> {
            let press = |pos, pressed| egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            self.draw(vec![egui::Event::PointerMoved(from)]);
            self.draw(vec![press(from, true)]);
            for step in 1..=10 {
                let at = from.lerp(to, step as f32 / 10.0);
                self.draw(vec![egui::Event::PointerMoved(at)]);
            }
            let held = egui::DragAndDrop::payload::<DragAlbum>(&self.ctx);
            self.draw(vec![press(to, false)]);
            held.map(|album| album.id.clone())
        }

        /// The middle of the first card.
        fn first_card(&self) -> egui::Pos2 {
            self.cards.left_center() + egui::vec2(crate::ui::widgets::CARD_WIDTH / 2.0, 0.0)
        }
    }

    /// A shelf partly below the window still centres its arrow on the whole
    /// card.
    #[test]
    fn a_shelf_at_the_bottom_keeps_its_arrow_centred_on_the_row() {
        let mut page = ShelfPage::new(200.0);
        assert!(page.cards.bottom() > 400.0 && page.cards.center().y < 400.0);
        let over = egui::pos2(300.0, 350.0);
        assert_eq!(
            page.settle(vec![egui::Event::PointerMoved(over)]),
            ["Scroll right"]
        );
        let arrow = page.arrows[0].1;
        assert!(
            (arrow.center().y - page.cards.center().y).abs() < 1.0,
            "{arrow} against the cards at {}",
            page.cards
        );
    }

    /// At rest nothing covers a shelf's cards. The arrows come while the
    /// pointer is over the row or the keyboard is in it, only over an edge
    /// with more beyond it, and a trackpad scrolls the shelf all the same.
    #[test]
    fn a_shelfs_arrows_show_only_for_the_pointer_or_the_keyboard() {
        let mut page = ShelfPage::new(0.0);
        let start = page.cards;
        let none: [&str; 0] = [];
        assert_eq!(page.settle(vec![]), none, "nothing covers a shelf at rest");
        let over = egui::Event::PointerMoved(page.first_card());
        assert_eq!(page.settle(vec![over]), ["Scroll right"], "pointer over it");
        let away = egui::Event::PointerMoved(egui::pos2(300.0, 390.0));
        assert_eq!(page.settle(vec![away]), none, "pointer below it");

        let tab = egui::Event::Key {
            key: egui::Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        assert_eq!(page.settle(vec![tab]), ["Scroll right"], "keyboard in it");
        page.ctx.memory_mut(|memory| {
            let focused = memory.focused().expect("a card has the keyboard");
            memory.surrender_focus(focused);
        });
        assert_eq!(page.settle(vec![]), none, "keyboard gone");

        let swipe = |at: egui::Pos2, x: f32| {
            vec![
                egui::Event::PointerMoved(at),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(x, 0.0),
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        let over = page.first_card();
        assert_eq!(
            page.settle(swipe(over, -300.0)),
            ["Scroll left", "Scroll right"],
            "more both ways"
        );
        assert!(
            page.cards.left() < start.left() - 200.0,
            "a swipe scrolls it"
        );
        assert_eq!(
            page.settle(swipe(over, -3000.0)),
            ["Scroll left"],
            "at its end"
        );
        assert_eq!(page.page_offset, 0.0, "the page must stay put");
    }

    /// An arrow glides the shelf a page that way, and back.
    #[test]
    fn a_shelf_pages_with_the_arrows_over_its_edges() {
        let mut page = ShelfPage::new(0.0);
        let start = page.cards.left();
        let span = page.width.span();
        let mut click = |name: &str| {
            let over = page.first_card().y;
            let over = egui::pos2(page.width.center(), over);
            page.settle(vec![egui::Event::PointerMoved(over)]);
            let (_, arrow) = page
                .arrows
                .iter()
                .find(|(shown, _)| shown == name)
                .unwrap_or_else(|| panic!("no {name:?} among {:?}", page.arrows))
                .clone();
            let at = arrow.center();
            page.drag(egui::PointerButton::Primary, at, at);
            let gliding = page.cards.left();
            page.settle(vec![]);
            (gliding, page.cards.left())
        };

        let (gliding, paged) = click("Scroll right");
        assert_eq!(gliding, start, "it glides rather than jumps");
        assert!(
            (start - paged - span).abs() < 2.0,
            "a page on: moved {} of {span}",
            start - paged
        );
        let (_, back) = click("Scroll left");
        assert!(
            (back - start).abs() < 2.0,
            "a page back: {back} against {start}"
        );
    }

    /// Dragging a card scrolls its shelf, as on a touch screen, and leaves
    /// the page where it was. It opens nothing; a click still does.
    #[test]
    fn a_shelf_scrolls_when_its_cards_are_dragged() {
        let mut page = ShelfPage::new(0.0);
        let start = page.cards.left();
        let from = egui::pos2(page.width.center(), page.first_card().y);
        let to = from - egui::vec2(200.0, 40.0);
        page.drag(egui::PointerButton::Primary, from, to);
        assert!(
            start - page.cards.left() > 150.0,
            "dragging the cards must scroll the shelf: moved {}",
            start - page.cards.left()
        );
        assert_eq!(page.page_offset, 0.0, "the page must stay put");
        assert_eq!(page.clicks, 0, "a drag opens nothing");
        page.settle(vec![]);
        page.drag(egui::PointerButton::Primary, from, from);
        assert_eq!(page.clicks, 1, "a click still opens the card");
    }

    /// The same drag picks an album's card up instead, to be dropped on a
    /// playlist, and its shelf stays where it was.
    #[test]
    fn a_shelf_stays_when_an_album_card_is_picked_up() {
        let mut page = ShelfPage::new(0.0);
        page.albums = true;
        page.draw(vec![]);
        let start = page.cards.left();
        let from = page.first_card();
        let to = from + egui::vec2(200.0, 0.0);
        let primary = egui::PointerButton::Primary;
        assert_eq!(page.drag(primary, from, to).as_deref(), Some("0"));
        page.settle(vec![]);
        assert_eq!(page.cards.left(), start);
        assert_eq!(page.clicks, 0, "a drag opens nothing");
        assert_eq!(page.drag(primary, from, from), None);
        assert_eq!(page.clicks, 1, "a click still opens the album");
    }

    /// The middle button scrolls lists by itself on Windows and Linux, and
    /// the secondary one opens a card's menu; neither drags a shelf or picks
    /// an album up from it.
    #[test]
    fn only_the_primary_button_drags_a_shelf() {
        for button in [egui::PointerButton::Middle, egui::PointerButton::Secondary] {
            for albums in [false, true] {
                let mut page = ShelfPage::new(0.0);
                page.albums = albums;
                page.draw(vec![]);
                let start = page.cards.left();
                let from = egui::pos2(page.width.center(), page.first_card().y);
                let held = page.drag(button, from, from - egui::vec2(200.0, 0.0));
                assert_eq!(held, None, "{button:?}");
                page.settle(vec![]);
                assert_eq!(page.cards.left(), start, "{button:?}");
            }
        }
    }

    /// A window scrolls as far per wheel notch as Chrome does on its
    /// platform, not egui's 40 points a line everywhere.
    #[test]
    fn a_wheel_notch_scrolls_as_far_as_in_chrome() {
        let mut app = headless_app();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        let speed = ctx.options(|options| options.input_options.line_scroll_speed);
        app.backend.shutdown();
        assert_eq!(speed, crate::window::wheel_step());
    }

    #[test]
    fn wheel_notches_can_change_direction_without_waiting_for_a_gesture_gap() {
        let mut app = headless_app();
        let ctx = egui::Context::default();
        for (frame, (modifiers, delta, horizontal)) in [
            (egui::Modifiers::NONE, egui::vec2(0.0, -3.0), false),
            (egui::Modifiers::SHIFT, egui::vec2(0.0, -3.0), true),
            (egui::Modifiers::NONE, egui::vec2(0.0, -3.0), false),
            (egui::Modifiers::NONE, egui::vec2(-3.0, 0.0), true),
        ]
        .into_iter()
        .enumerate()
        {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    time: Some(frame as f64 / 60.0),
                    events: vec![egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Line,
                        delta,
                        phase: egui::TouchPhase::Move,
                        modifiers,
                    }],
                    ..Default::default()
                },
                |ui| {
                    app.lock_scroll_axis(ui.ctx());
                    let delta = ui.input(|input| input.smooth_scroll_delta);
                    if horizontal {
                        assert!(delta.x < 0.0, "horizontal notch {frame}: {delta:?}");
                        assert_eq!(delta.y, 0.0);
                    } else {
                        assert!(delta.y < 0.0, "vertical notch {frame}: {delta:?}");
                        assert_eq!(delta.x, 0.0);
                    }
                },
            );
            output.textures_delta.clear();
        }
    }

    /// A song started outside a playlist must turn off the playlist's
    /// sidebar light at once, even while the engine still reports the old
    /// context from before the click.
    #[test]
    fn a_plain_song_clears_the_sidebar_context() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        app.assumed_context = Some(AssumedContext {
            uri: "sonic:playlist:sidebar".into(),
            shuffle: None,
            at: Instant::now(),
        });
        app.local_context = Some("sonic:playlist:sidebar".into());

        app.apply(
            Action::PlayUris {
                uris: vec!["sonic:track:standalone".into()],
                index: 0,
            },
            &ctx,
        );

        assert_eq!(app.playing_context_uri(), None);
    }

    #[test]
    fn volume_conversions_round_trip() {
        assert_eq!(volume_to_percent(u16::MAX), 100);
        assert_eq!(volume_to_percent(0), 0);
        assert_eq!(volume_to_percent(percent_to_volume(70)), 70);
        assert_eq!(percent_to_volume(200), u16::MAX);
    }

    /// Toggling always-on-top pushes the matching level to the live Winamp
    /// window, so the change takes effect without recreating the window.
    #[test]
    fn the_winamp_window_follows_the_on_top_toggle_live() {
        assert_eq!(
            winamp_on_top_level(true, true),
            Some(egui::WindowLevel::AlwaysOnTop)
        );
        assert_eq!(
            winamp_on_top_level(true, false),
            Some(egui::WindowLevel::Normal)
        );
    }

    /// The setting lives in the big window's Settings page. Toggling it there
    /// must never force the big window on top, so no level command is sent.
    #[test]
    fn the_big_window_never_follows_the_on_top_toggle() {
        assert_eq!(winamp_on_top_level(false, true), None);
        assert_eq!(winamp_on_top_level(false, false), None);
    }

    /// The level set at window creation does not stick on X11, so opening the
    /// Winamp window with always-on-top saved must schedule a re-assert.
    #[test]
    fn opening_the_winamp_window_on_top_schedules_a_reassert() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        app.settings.winamp_window = true;
        app.settings.winamp_on_top = true;
        app.attach(&ctx);
        assert_eq!(app.winamp_level_reassert, 3);
    }

    /// The tray's Open main window leaves the mini player for the main
    /// window, whether the mini player is showing or closed to the tray.
    #[test]
    fn the_tray_opens_the_main_window_from_the_mini_player() {
        let mut app = headless_app();
        assert!(matches!(app.open_main_window(), Action::ShowWindow));
        app.settings.winamp_window = true;
        assert!(matches!(app.open_main_window(), Action::ToggleWinampWindow));
        app.window_hidden = true;
        assert!(matches!(app.open_main_window(), Action::ShowWindow));
        assert!(
            !app.settings.winamp_window,
            "the next window is the main one"
        );
    }

    /// Opening the Winamp window without always-on-top re-asserts nothing.
    #[test]
    fn opening_the_winamp_window_without_on_top_schedules_no_reassert() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        app.settings.winamp_window = true;
        app.settings.winamp_on_top = false;
        app.attach(&ctx);
        assert_eq!(app.winamp_level_reassert, 0);
    }

    #[test]
    fn unsupported_on_top_controls_keep_the_saved_preference_without_commands() {
        for saved in [false, true] {
            let ctx = egui::Context::default();
            let mut app = headless_app();
            app.settings.winamp_window = true;
            app.settings.winamp_on_top = saved;
            app.window_level_supported = false;
            app.attach(&ctx);
            assert_eq!(app.winamp_level_reassert, 0);
            app.settings_dirty = false;
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                app.apply(Action::ToggleWinampOnTop, ui.ctx());
                app.push_winamp_level(ui.ctx());
            });
            output.textures_delta.clear();
            assert_eq!(app.settings.winamp_on_top, saved);
            assert!(!app.settings_dirty);
            assert!(
                !output.viewport_output[&egui::ViewportId::ROOT]
                    .commands
                    .iter()
                    .any(|command| matches!(command, egui::ViewportCommand::WindowLevel(_)))
            );
        }
    }

    #[test]
    fn returning_to_the_mini_player_restores_its_position_and_shade() {
        let mut app = headless_app();
        app.settings.winamp_window = true;
        app.settings.winamp_shaded = true;
        app.winamp.last_pos = Some([300.0, 200.0]);
        app.last_window_size = Some([1024.0, 768.0]);
        app.last_window_pos = Some([100.0, 100.0]);

        let main_ctx = egui::Context::default();
        app.apply(Action::ToggleWinampWindow, &main_ctx);
        app.attach(&main_ctx);
        app.apply(Action::ToggleWinampWindow, &main_ctx);

        let mini_ctx = egui::Context::default();
        let mut output = mini_ctx.run_ui(Default::default(), |_ui| app.attach(&mini_ctx));
        output.textures_delta.clear();
        let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
        assert!(app.settings.winamp_window);
        assert!(app.settings.winamp_shaded);
        assert!(commands.contains(&egui::ViewportCommand::Fullscreen(false)));
        assert!(commands.contains(&egui::ViewportCommand::Maximized(false)));
        assert!(
            commands.contains(&egui::ViewportCommand::OuterPosition(egui::pos2(
                300.0, 200.0
            )))
        );
        assert_eq!(app.session_window_size, Some([1024.0, 768.0]));
        assert_eq!(app.session_window_pos, Some([100.0, 100.0]));
    }

    /// The song the last session ended on is shown, paused, at the position
    /// it stopped at, so a cold start does not look like an empty player.
    #[test]
    fn the_remembered_song_is_shown_paused_at_its_position() {
        use crate::api::models::{Album, ArtistRef, Track};
        let mut app = headless_app();
        app.resume_track = Some("sonic:track:abc".into());
        app.resume_position_ms = 19_566;
        assert!(
            app.now_playing().is_none(),
            "nothing to show until the song's details arrive"
        );
        app.track_cache.insert(
            "abc".into(),
            Track {
                id: Some("abc".into()),
                uri: "sonic:track:abc".into(),
                name: "Karma Police".into(),
                artists: vec![ArtistRef {
                    id: None,
                    name: "Radiohead".into(),
                    uri: None,
                }],
                album: Some(Album {
                    id: "ok".into(),
                    name: "OK Computer".into(),
                    ..Default::default()
                }),
                duration_ms: 264_000,
                ..Default::default()
            },
        );
        let now = app.now_playing().expect("the remembered song is shown");
        assert!(now.resuming);
        assert!(!now.playing, "it is shown paused, not played");
        assert_eq!(now.title, "Karma Police");
        assert_eq!(now.subtitle, "Radiohead");
        assert_eq!(now.album_name, "OK Computer");
        assert_eq!(now.duration_ms, 264_000);
        assert_eq!(
            now.position_ms, 19_566,
            "the bar sits where the listener left it, not at zero"
        );
    }

    /// Drawing the remembered song must not be mistaken for a song that
    /// started: that would rewind the very position it exists to show.
    #[test]
    fn showing_the_remembered_song_keeps_its_position() {
        use crate::api::models::Track;
        let mut app = headless_app();
        app.resume_track = Some("sonic:track:abc".into());
        app.resume_position_ms = 19_566;
        app.track_cache.insert(
            "abc".into(),
            Track {
                id: Some("abc".into()),
                uri: "sonic:track:abc".into(),
                duration_ms: 264_000,
                ..Default::default()
            },
        );
        app.on_now_playing_changed();
        assert_eq!(app.resume_position_ms, 19_566);
        app.save_session();
        app.flush_files();
        assert_eq!(
            app.resume_position_ms, 19_566,
            "closing again must not lose the position"
        );
    }

    /// Dragging the bar before pressing play moves where play will land.
    #[test]
    fn seeking_the_remembered_song_moves_the_resume_point() {
        let mut app = headless_app();
        app.resume_track = Some("sonic:track:abc".into());
        app.resume_position_ms = 19_566;
        app.seek(90_000);
        assert_eq!(app.resume_position_ms, 90_000);
    }

    /// Play resumes the remembered track at its saved position.
    #[test]
    fn pressing_play_on_a_cold_start_does_not_restart_the_song() {
        let mut app = headless_app();
        app.resume_context = Some("sonic:playlist:pl1".into());
        app.resume_track = Some("sonic:track:abc".into());
        app.resume_position_ms = 19_566;
        app.toggle_play();
        let request = app
            .queued_play
            .as_ref()
            .expect("the resumed play is held for the engine");
        assert_eq!(
            request.context_uri.as_deref(),
            Some("sonic:playlist:pl1"),
            "it resumes inside the playlist it was left in"
        );
        assert_eq!(request.offset_uri.as_deref(), Some("sonic:track:abc"));
        assert_eq!(
            request.position_ms, 19_566,
            "the song resumes where it stopped, not at zero"
        );
    }

    /// A media key can arrive before startup has reported that the saved
    /// local player is connecting. Its intent must survive that race.
    #[test]
    fn pressing_play_while_startup_connects_is_held_for_the_player() {
        let mut app = headless_app();
        app.local_ready = false;
        app.local_playback = LocalPlayback::Unavailable;
        app.auth = AuthStatus::Starting;
        app.settings.playback_authorized = true;
        app.resume_track = Some("sonic:track:abc".into());

        app.toggle_play();

        assert!(app.queued_play.is_some());
    }

    /// An app started with a song to resume and two songs owed to the queue,
    /// whose engine has not connected.
    fn waiting_to_resume() -> App {
        let mut app = headless_app();
        app.resume_context = Some("sonic:playlist:pl1".into());
        app.resume_track = Some("sonic:track:abc".into());
        app.resume_position_ms = 19_566;
        app.resume_queue = vec!["sonic:track:q1".into(), "sonic:track:q2".into()];
        app.track_cache.insert(
            "abc".into(),
            crate::api::models::Track {
                id: Some("abc".into()),
                uri: "sonic:track:abc".into(),
                duration_ms: 264_000,
                ..Default::default()
            },
        );
        app.backend.asked();
        app
    }

    /// The engine comes up, and what the app then asks of it.
    fn engine_connects(app: &mut App) -> Vec<PlayerCommand> {
        app.handle_local(LocalState {
            connected: true,
            ..Default::default()
        });
        app.handle_playback(LocalPlayback::Ready);
        app.backend.asked()
    }

    /// A play waiting for the engine shows as playing, with the pause button
    /// rather than the spinner, and Pause cancels it: the engine connecting
    /// later starts nothing.
    #[test]
    fn a_pause_cancels_a_play_waiting_for_the_engine() {
        use crate::ui::player_bar::transport_shows_spinner;
        let mut app = waiting_to_resume();
        assert!(!app.now_playing().unwrap().playing);

        app.toggle_play();
        let now = app.now_playing().expect("the remembered song is shown");
        assert!(app.play_held() && now.playing && now.resuming);
        assert!(!transport_shows_spinner(&app, Some(&now)));
        assert_eq!(app.playing_context_uri(), app.resume_context);

        app.toggle_play();
        let now = app.now_playing().expect("the remembered song is shown");
        assert!(!app.play_held() && !now.playing);
        assert!(!transport_shows_spinner(&app, Some(&now)));
        assert!(!app.any_play_pending());
        assert!(app.intent_track.is_none() && app.assumed_context.is_none());
        assert_eq!(app.resume_position_ms, 19_566, "it keeps its place");
        assert_eq!(engine_connects(&mut app), [], "nothing is left to start");
        app.backend.shutdown();
    }

    /// Rule 9: the saved queue is owed until a play carries it out. A play
    /// that waits for the engine has not, so it survives a pause and a second
    /// Play, and closing the app meanwhile saves it again.
    #[test]
    fn the_saved_queue_outlives_a_play_cancelled_before_the_engine_connects() {
        let mut app = waiting_to_resume();
        let owed = app.resume_queue.clone();
        app.toggle_play();
        app.save_session();
        app.flush_files();
        let saved = SessionState::load(&app.dirs.session_file());
        assert_eq!(saved.last_added_queue, owed, "closed while it waits");

        app.toggle_play();
        app.toggle_play();
        let asked = engine_connects(&mut app);
        let [PlayerCommand::Load(load)] = asked.as_slice() else {
            panic!("one load resumes the session: {asked:?}");
        };
        assert_eq!(load.queued, owed);
        assert!(app.resume_queue.is_empty(), "and it is owed only once");
        app.backend.shutdown();
    }

    /// Only a play held for the engine keeps the pause button. A song picked
    /// while the engine is up spins until the engine plays it.
    #[test]
    fn only_a_held_play_takes_the_spinner_away() {
        use crate::ui::player_bar::transport_shows_spinner;
        for connected in [true, false] {
            let mut app = headless_app();
            app.local.connected = connected;
            app.start_play(PlayRequest::tracks(vec!["sonic:track:a".into()]), false);
            assert_eq!(app.play_held(), !connected);
            assert_eq!(
                transport_shows_spinner(&app, app.now_playing().as_ref()),
                connected
            );
            app.backend.shutdown();
        }
    }

    /// Play and Pause asked for by name do what they say to a play that waits
    /// for the engine, even when the player shows another song or none: Pause
    /// cancels it, and Play leaves it waiting.
    #[test]
    fn a_play_command_never_cancels_a_waiting_play_and_a_pause_does() {
        let ctx = egui::Context::default();
        for mut app in [waiting_to_resume(), headless_app()] {
            let queue: std::sync::Arc<std::sync::Mutex<Vec<ControlCommand>>> = Default::default();
            app.control_commands = Some(std::sync::Arc::clone(&queue));
            let send = |app: &mut App, command| {
                queue.lock().expect("the queue").push(command);
                app.handle_control_commands();
                app.apply_actions(&ctx);
            };
            send(
                &mut app,
                ControlCommand::PlayUri("sonic:album:picked".into()),
            );
            assert!(app.play_held());
            assert!(
                app.now_playing().is_none_or(|now| !now.playing),
                "the remembered song is not the one that waits"
            );
            send(&mut app, ControlCommand::Play);
            assert!(app.play_held(), "Play leaves it waiting");
            assert!(app.thumb_state(true).playing, "with Pause on offer");
            send(&mut app, ControlCommand::Pause);
            assert!(!app.play_held(), "Pause cancels it");
            assert!(!app.thumb_state(true).playing);
            app.backend.shutdown();
        }
    }

    /// Previous and Next move a restored track without starting playback.
    #[test]
    fn the_transport_works_on_a_restored_song_without_playing_it() {
        use crate::api::models::{PlayableItem, PlaylistItem, Track};
        use crate::model::PagedList;
        let row = |uri: &str| PlaylistItem {
            item: Some(PlayableItem::Track(Track {
                id: Some(uri.rsplit(':').next().unwrap().into()),
                uri: uri.into(),
                name: uri.into(),
                ..Default::default()
            })),
            ..Default::default()
        };
        let ctx = egui::Context::default();
        let mut app = headless_app();
        app.playlist_pages.insert(
            "pl1".into(),
            PlaylistPage {
                items: PagedList {
                    items: vec![
                        row("sonic:track:one"),
                        row("sonic:track:two"),
                        row("sonic:track:three"),
                    ],
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        app.resume_context = Some("sonic:playlist:pl1".into());
        app.resume_track = Some("sonic:track:two".into());
        app.resume_position_ms = 19_566;
        assert!(app.resume_only(), "loaded and current, but not playing");

        // Next steps to the following song, at its start, still not playing.
        app.apply(Action::Next, &ctx);
        assert_eq!(app.resume_track.as_deref(), Some("sonic:track:three"));
        assert_eq!(app.resume_position_ms, 0);
        assert!(
            app.queued_play.is_none() && app.local_list.is_none(),
            "skipping must not start the restored song"
        );
        // Use loaded row details for immediate display.
        let now = app.now_playing().expect("the new song is shown");
        assert!(now.resuming && !now.playing);
        assert_eq!(now.uri, "sonic:track:three");

        // Previous steps back from the start of a song.
        app.apply(Action::Previous, &ctx);
        assert_eq!(app.resume_track.as_deref(), Some("sonic:track:two"));

        // Past the threshold, Previous restarts instead, as it does while
        // playing.
        app.resume_position_ms = 19_566;
        app.apply(Action::Previous, &ctx);
        assert_eq!(app.resume_track.as_deref(), Some("sonic:track:two"));
        assert_eq!(app.resume_position_ms, 0, "it restarts the song");

        // The first song has none before it: Previous starts it again.
        app.apply(Action::Previous, &ctx);
        assert_eq!(app.resume_track.as_deref(), Some("sonic:track:one"));
        app.resume_position_ms = 2_000;
        app.apply(Action::Previous, &ctx);
        assert_eq!(app.resume_track.as_deref(), Some("sonic:track:one"));
        assert_eq!(app.resume_position_ms, 0, "it restarts the first song");
        assert!(app.queued_play.is_none(), "and stays paused");

        // While the list repeats it steps back to the last song instead, and
        // so it does under Repeat One, which another song ends.
        for repeat in [RepeatMode::Context, RepeatMode::Track] {
            app.resume_track = Some("sonic:track:one".into());
            app.repeat_wanted = repeat;
            app.apply(Action::Previous, &ctx);
            assert_eq!(app.resume_track.as_deref(), Some("sonic:track:three"));
            assert_eq!(app.repeat_wanted, RepeatMode::Context);
        }

        // Next past the last song still wraps to the first.
        app.repeat_wanted = RepeatMode::Off;
        app.apply(Action::Next, &ctx);
        assert_eq!(app.resume_track.as_deref(), Some("sonic:track:one"));
        app.apply(Action::Next, &ctx);
        app.apply(Action::Next, &ctx);
        assert_eq!(app.resume_track.as_deref(), Some("sonic:track:three"));

        // Play starts the selected track in its playlist.
        app.apply(Action::TogglePlay, &ctx);
        let request = app.queued_play.as_ref().expect("play starts it");
        assert_eq!(
            request.context_uri.as_deref(),
            Some("sonic:playlist:pl1"),
            "the playlist it was left in is kept"
        );
        assert_eq!(request.offset_uri.as_deref(), Some("sonic:track:three"));
    }

    /// The repeat mode a restart saved is the one shown and the one the
    /// engine is given when it starts, until the engine has a song.
    #[test]
    fn repeat_survives_a_restart_until_the_engine_has_a_song() {
        let mut app = headless_app();
        app.repeat_wanted = RepeatMode::from_api(RepeatMode::Track.api_name());
        app.resume_track = Some("sonic:track:abc".into());
        assert_eq!(app.local_repeat(), RepeatMode::Track);
        app.backend.asked();
        app.handle_playback(LocalPlayback::Ready);
        assert_eq!(
            app.backend.asked(),
            [PlayerCommand::Repeat(RepeatMode::Track)],
            "the engine starts with the saved mode"
        );
        app.save_session();
        app.flush_files();
        let saved = SessionState::load(&app.dirs.session_file());
        assert_eq!(saved.repeat, "track", "and the next run saves it again");

        app.local.track = Some(crate::engine::LocalTrack::default());
        app.local.repeat = RepeatMode::Off;
        assert_eq!(
            app.local_repeat(),
            RepeatMode::Off,
            "once playing, the engine's mode is the one followed"
        );
        app.backend.shutdown();
    }

    /// Repeat chosen before anything plays is saved, and an engine that
    /// starts at off is told nothing.
    #[test]
    fn repeat_chosen_before_playing_is_saved() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        app.handle_playback(LocalPlayback::Ready);
        app.backend.asked();
        app.apply(Action::CycleRepeat, &ctx);
        assert_eq!(app.repeat_wanted, RepeatMode::Context);
        assert!(app.session_dirty);
        assert_eq!(
            app.backend.asked(),
            [PlayerCommand::Repeat(RepeatMode::Context)]
        );
        app.backend.shutdown();
    }

    /// Resuming the remembered song is no song chosen by hand: its load
    /// keeps Repeat One. Any other play leaves the engine to end it.
    #[test]
    fn resuming_keeps_repeat_one_and_another_play_does_not_ask_to() {
        let mut app = headless_app();
        app.local.connected = true;
        app.repeat_wanted = RepeatMode::Track;
        app.resume_track = Some("sonic:track:abc".into());
        app.backend.asked();
        assert!(app.resume_last());
        let asked = app.backend.asked();
        let [PlayerCommand::Load(load)] = asked.as_slice() else {
            panic!("one load resumes the session: {asked:?}");
        };
        assert_eq!(load.repeat, Some(RepeatMode::Track));

        app.play_request(PlayRequest::context("sonic:album:x"), false);
        let asked = app.backend.asked();
        let Some(PlayerCommand::Load(load)) = asked.first() else {
            panic!("a play is a load: {asked:?}");
        };
        assert_eq!(load.repeat, None, "the engine ends Repeat One itself");
        app.backend.shutdown();
    }

    /// Stepping the remembered song before anything plays is choosing
    /// another song too; restarting it is not.
    #[test]
    fn stepping_a_restored_song_ends_repeat_one() {
        use crate::api::models::{PlayableItem, PlaylistItem, Track};
        use crate::model::PagedList;
        let row = |uri: &str| PlaylistItem {
            item: Some(PlayableItem::Track(Track {
                uri: uri.into(),
                ..Default::default()
            })),
            ..Default::default()
        };
        let ctx = egui::Context::default();
        let mut app = headless_app();
        app.playlist_pages.insert(
            "pl1".into(),
            PlaylistPage {
                items: PagedList {
                    items: vec![row("sonic:track:one"), row("sonic:track:two")],
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        app.resume_context = Some("sonic:playlist:pl1".into());
        app.resume_track = Some("sonic:track:two".into());
        app.repeat_wanted = RepeatMode::Track;
        app.resume_position_ms = RESTART_BEFORE_PREVIOUS + 1_000;
        app.apply(Action::Previous, &ctx);
        assert_eq!(app.resume_track.as_deref(), Some("sonic:track:two"));
        assert_eq!(app.repeat_wanted, RepeatMode::Track, "a restart keeps it");
        app.apply(Action::Previous, &ctx);
        assert_eq!(app.resume_track.as_deref(), Some("sonic:track:one"));
        assert_eq!(app.repeat_wanted, RepeatMode::Context);
        assert_eq!(
            app.now_playing().map(|now| now.repeat),
            Some(RepeatMode::Context)
        );
        app.backend.shutdown();
    }

    /// The engine ending Repeat One is followed, and saved.
    #[test]
    fn the_engines_repeat_mode_is_followed_once_it_has_a_song() {
        let mut app = headless_app();
        app.repeat_wanted = RepeatMode::Track;
        app.handle_local(LocalState::default());
        assert_eq!(
            app.repeat_wanted,
            RepeatMode::Track,
            "an engine with no song only says it started at off"
        );
        app.handle_local(LocalState {
            track: Some(crate::engine::LocalTrack::default()),
            repeat: RepeatMode::Context,
            ..LocalState::default()
        });
        assert_eq!(app.repeat_wanted, RepeatMode::Context);
        assert!(app.session_dirty);
        app.backend.shutdown();
    }

    /// A restored session keeps shuffle enabled when skipping.
    #[test]
    fn skipping_a_restored_song_keeps_shuffle_on() {
        use crate::api::models::{PlayableItem, PlaylistItem, Track};
        use crate::model::PagedList;
        let row = |uri: &str| PlaylistItem {
            item: Some(PlayableItem::Track(Track {
                uri: uri.into(),
                ..Default::default()
            })),
            ..Default::default()
        };
        let ctx = egui::Context::default();
        let mut app = headless_app();
        app.playlist_pages.insert(
            "pl1".into(),
            PlaylistPage {
                items: PagedList {
                    items: vec![row("sonic:track:one"), row("sonic:track:two")],
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        app.resume_context = Some("sonic:playlist:pl1".into());
        app.resume_track = Some("sonic:track:one".into());
        app.shuffle_wanted = true;
        app.apply(Action::Next, &ctx);
        assert!(app.shuffle_wanted, "shuffle survives the skip");
        assert_eq!(
            app.resume_track.as_deref(),
            Some("sonic:track:two"),
            "a shuffled skip still lands on another song in the context"
        );
    }

    /// A playlist page holding these songs, in this order, under `id`.
    fn playlist_with_songs(app: &mut App, id: &str, uris: &[&str]) {
        use crate::api::models::{PlayableItem, PlaylistItem, Track};
        let row = |uri: &&str| PlaylistItem {
            item: Some(PlayableItem::Track(Track {
                id: Some(uri.rsplit(':').next().unwrap().into()),
                uri: (*uri).into(),
                name: (*uri).into(),
                ..Default::default()
            })),
            ..Default::default()
        };
        app.playlist_pages.insert(
            id.into(),
            PlaylistPage {
                items: crate::model::PagedList {
                    items: uris.iter().map(row).collect(),
                    total: Some(uris.len() as u32),
                    next_offset: None,
                    loaded_once: true,
                    ..Default::default()
                },
                ..Default::default()
            },
        );
    }

    fn played_playlist_row(app: &mut App, uri: &str, index: u32) -> PlayRequest {
        app.apply(
            Action::PlayFromRow {
                context: RowContext::Context {
                    uri: "sonic:playlist:pl".into(),
                    editable_playlist: None,
                },
                uri: uri.into(),
                index,
            },
            &egui::Context::default(),
        );
        app.queued_play.clone().expect("waiting for the engine")
    }

    /// The playing Liked Songs row keeps its marker when a song above it is
    /// unstarred and it moves up, the last row included, whose old place
    /// is then past the end.
    #[test]
    fn a_liked_row_keeps_showing_playing_after_a_song_above_it_is_unliked() {
        let mut app = headless_app();
        crate::demo::populate(&mut app);
        let liked = RowContext::Context {
            uri: COLLECTION_URI.into(),
            editable_playlist: None,
        };
        for last in [false, true] {
            let row = if last {
                app.library.liked.items.len() - 1
            } else {
                1
            };
            let song = app.library.liked.items[row].track.uri.clone();
            app.apply(
                Action::PlayFromRow {
                    context: liked.clone(),
                    uri: song.clone(),
                    index: row as u32,
                },
                &egui::Context::default(),
            );
            assert!(app.row_is_played_copy(&liked, row, &song));
            assert!(!app.row_is_played_copy(&liked, 0, &song));

            let rows = &mut app.library.liked;
            rows.items.remove(0);
            rows.revision = rows.revision.wrapping_add(1);
            assert!(app.row_is_played_copy(&liked, row - 1, &song));
        }
        app.backend.shutdown();
    }

    /// A song playing from one playlist is an ordinary row in another that
    /// also holds it (#1106). Outside playlists, and while nothing says where
    /// the song plays from, every copy still shows it.
    #[test]
    fn the_playing_song_marks_only_the_playlist_it_plays_from() {
        let mut app = headless_app();
        let song = "sonic:track:both";
        let playlist = |id: &str| RowContext::Context {
            uri: format!("sonic:playlist:{id}"),
            editable_playlist: None,
        };
        let view = RowContext::View {
            uris: std::sync::Arc::from([song.to_string()]),
            context_uri: "sonic:playlist:other".into(),
            editable_playlist: None,
        };
        let album = RowContext::Context {
            uri: "sonic:album:same".into(),
            editable_playlist: None,
        };
        assert!(app.row_is_played_copy(&playlist("other"), 3, song));

        app.assumed_context = Some(AssumedContext {
            uri: "sonic:playlist:source".into(),
            shuffle: None,
            at: Instant::now(),
        });

        assert!(app.row_is_played_copy(&playlist("source"), 0, song));
        assert!(!app.row_is_played_copy(&playlist("other"), 3, song));
        assert!(!app.row_is_played_copy(&view, 0, song));
        assert!(app.row_is_played_copy(&album, 0, song));
        assert!(app.row_is_played_copy(&RowContext::Uris(std::sync::Arc::from([])), 0, song));
        app.backend.shutdown();
    }

    /// Double-clicking the second copy of a song a playlist holds twice
    /// starts that copy, and only its row shows as playing and loading.
    #[test]
    fn the_second_copy_of_a_repeated_song_starts_there_and_alone_shows_playing() {
        let (twice, once) = ("sonic:track:twice", "sonic:track:once");
        let mut app = headless_app();
        playlist_with_songs(&mut app, "pl", &[once, twice, once, twice]);
        let request = played_playlist_row(&mut app, twice, 3);
        assert_eq!(request.offset_uri.as_deref(), Some(twice));
        assert_eq!(request.offset_position, Some(3));
        let load = local_load(&request, false);
        assert_eq!(
            (load.offset_uri.as_deref(), load.offset_index),
            (Some(twice), Some(3)),
            "the engine is told which copy, and checks it still holds the song"
        );
        assert_eq!(app.current_track_uri().as_deref(), Some(twice));
        let here = RowContext::Context {
            uri: "sonic:playlist:pl".into(),
            editable_playlist: None,
        };
        assert!(app.play_pending(twice));
        assert!(app.row_is_played_copy(&here, 3, twice));
        assert!(!app.row_is_played_copy(&here, 1, twice));
        // Another list holding the song still shows it as playing.
        let elsewhere = RowContext::Uris(std::sync::Arc::from([twice.to_string()]));
        assert!(app.row_is_played_copy(&elsewhere, 0, twice));

        // The first copy leaves the second an ordinary row.
        let request = played_playlist_row(&mut app, twice, 1);
        assert_eq!(request.offset_position, Some(1));
        assert!(app.row_is_played_copy(&here, 1, twice));
        assert!(!app.row_is_played_copy(&here, 3, twice));

        // A song held once starts by name, as it always has.
        playlist_with_songs(&mut app, "pl", &[once, twice]);
        let request = played_playlist_row(&mut app, twice, 1);
        assert_eq!(request.offset_position, None);
        app.backend.shutdown();
    }

    /// Opening the heart's checklist looks for the song in the playlists it
    /// is not known to be in or not, the playing one first and a bounded
    /// number at a time, and checks the ones that turn out to hold it. An
    /// edit made meanwhile outranks a read from before it.
    #[test]
    fn the_heart_checklist_finds_the_song_in_unread_playlists() {
        use crate::ui::widgets::{Mark, PlaylistChecks};

        let ctx = egui::Context::default();
        let mut app = headless_app();
        app.backend.set_offline(true);
        app.user = Some(User {
            id: "me".into(),
            ..Default::default()
        });
        let make = |id: String| Playlist {
            uri: convert::uri(Kind::Playlist, &id),
            owner: crate::api::models::Owner {
                id: Some("me".into()),
                ..Default::default()
            },
            id,
            ..Default::default()
        };
        let mut playlists: Vec<_> = (0..30).map(|n| make(format!("list{n}"))).collect();
        playlists.push(make("read".into()));
        playlists.push(make("playing".into()));
        app.library.playlists = Loadable::Loaded(playlists);
        playlist_with_songs(&mut app, "read", &["sonic:track:other"]);
        app.assumed_context = Some(AssumedContext {
            uri: "sonic:playlist:playing".into(),
            shuffle: None,
            at: Instant::now(),
        });
        let song = "sonic:track:wanted";
        let look = |app: &mut App| -> Vec<String> {
            app.apply(Action::FindInPlaylists(song.into()), &ctx);
            app.backend
                .asked_api()
                .into_iter()
                .filter_map(|request| match request {
                    ApiRequest::PlaylistHolds { id, uri } if uri == song => Some(id),
                    _ => None,
                })
                .collect()
        };
        let answer = |app: &mut App, id: &str, result| {
            app.handle_api(ApiResponse::PlaylistHolds {
                id: id.into(),
                uri: song.into(),
                result,
            });
        };
        let mut checks = PlaylistChecks::new(&app, song);
        assert!(checks.has_unknown());
        let first = look(&mut app);
        assert_eq!(first.len(), 20, "a bounded number at a time");
        assert_eq!(first[0], "playing");
        assert!(!first.contains(&"read".to_string()), "its rows say");
        answer(&mut app, "playing", Ok(true));
        answer(&mut app, "list0", Ok(false));
        let failed = crate::api::subsonic::ApiError::Network("offline".into());
        answer(&mut app, "list1", Err(failed));
        checks.learn(&app);
        assert_eq!(checks.mark("playing"), Mark::Checked);
        assert_eq!(checks.mark("list0"), Mark::Unchecked);
        assert_eq!(checks.mark("list1"), Mark::Unknown);
        assert_eq!(checks.mark("list2"), Mark::Unknown, "no answer yet");
        assert!(checks.changes(&app).is_none(), "nothing to do yet");

        // Added, and then a removal that fails: neither the read under way
        // nor the one answered before says what the playlists hold now.
        for id in ["list2", "list0"] {
            app.apply(
                Action::UpdatePlaylists {
                    uri: song.into(),
                    add: vec![(id.into(), id.into())],
                    remove: Vec::new(),
                },
                &ctx,
            );
        }
        answer(&mut app, "list2", Ok(false));
        assert_eq!(app.playlist_holds("list2", song), Some(true));
        for id in ["list2", "list0"] {
            app.handle_api(ApiResponse::PlaylistItemsChanged {
                id: id.into(),
                message: String::new(),
                result: Err(crate::api::subsonic::ApiError::NotSignedIn),
            });
            assert_eq!(app.playlist_holds(id, song), None);
        }

        // Looking again asks only about the ones not known, and goes on
        // where the first look stopped. Another song starts over.
        let again = look(&mut app);
        for id in ["list0", "list1", "list2", "list29"] {
            assert!(again.contains(&id.to_string()), "{id}");
        }
        assert!(!again.contains(&"playing".to_string()));
        assert!(look(&mut app).is_empty(), "every other is being read");
        assert_eq!(app.playlist_holds("playing", "sonic:track:other"), None);
        app.reset_data();
        assert_eq!(app.playlist_holds("playing", song), None, "signed out");
        app.backend.shutdown();
    }

    /// Done in the heart's checklist adds the song to each newly checked
    /// playlist and takes every copy out of each unchecked one, in one
    /// action. What it did shows at once, a read from before it cannot undo
    /// it, a full read that agrees settles it, and a failed write leaves
    /// the playlist to the server again.
    #[test]
    fn the_hearts_playlist_edits_hold_until_a_full_read_agrees() {
        let mut app = headless_app();
        app.backend.set_offline(true);
        let ctx = egui::Context::default();
        let song = "sonic:track:song";
        playlist_with_songs(&mut app, "mix", &[song, "sonic:track:other", song]);
        assert_eq!(app.playlist_holds("mix", song), Some(true));
        assert_eq!(app.playlist_holds("run", song), None, "never read");

        app.apply(
            Action::UpdatePlaylists {
                uri: song.into(),
                add: vec![("run".into(), "Run".into())],
                remove: vec!["mix".into()],
            },
            &ctx,
        );
        let asked: Vec<String> = app
            .backend
            .asked_api()
            .into_iter()
            .map(|request| match request {
                ApiRequest::RemoveFromPlaylist {
                    playlist_id,
                    uris,
                    rows,
                    ..
                } => {
                    assert_eq!(uris, [song]);
                    assert!(rows.is_empty(), "every copy goes");
                    format!("remove {playlist_id}")
                }
                ApiRequest::AddToPlaylist {
                    playlist_id, uris, ..
                } => {
                    assert_eq!(uris, [song]);
                    format!("add {playlist_id}")
                }
                _ => "other".into(),
            })
            .collect();
        assert_eq!(asked, ["remove mix", "add run"]);
        assert_eq!(app.playlist_holds("mix", song), Some(false));
        assert_eq!(app.playlist_holds("run", song), Some(true), "shown at once");

        let full_read = |app: &mut App, uris: &[&str]| {
            app.handle_api(ApiResponse::PlaylistItems {
                id: "mix".into(),
                offset: 0,
                generation: app.playlist_pages["mix"].generation,
                details: None,
                result: Ok(crate::api::models::Page {
                    items: uris
                        .iter()
                        .map(|uri| crate::api::models::PlaylistItem {
                            item: Some(PlayableItem::Track(Track {
                                uri: (*uri).into(),
                                ..Default::default()
                            })),
                            ..Default::default()
                        })
                        .collect(),
                    total: uris.len() as u32,
                    ..Default::default()
                }),
            });
        };
        app.handle_api(ApiResponse::PlaylistItemsChanged {
            id: "mix".into(),
            message: String::new(),
            result: Ok(Some("after".into())),
        });
        assert_eq!(app.playlist_holds("mix", song), Some(false));
        full_read(&mut app, &[song, "sonic:track:other"]);
        assert_eq!(
            app.playlist_holds("mix", song),
            Some(false),
            "a read from before the removal cannot undo it"
        );
        full_read(&mut app, &["sonic:track:other"]);
        assert!(!app.playlist_edits.contains_key("mix"), "the rows agree");
        assert_eq!(app.playlist_holds("mix", song), Some(false));

        app.handle_api(ApiResponse::PlaylistItemsChanged {
            id: "run".into(),
            message: String::new(),
            result: Err(crate::api::subsonic::ApiError::NotSignedIn),
        });
        assert_eq!(app.playlist_holds("run", song), None);

        app.apply(
            Action::UpdatePlaylists {
                uri: song.into(),
                add: vec![("run".into(), "Run".into())],
                remove: Vec::new(),
            },
            &ctx,
        );
        app.reset_data();
        assert_eq!(app.playlist_holds("run", song), None, "a new account");
        app.backend.shutdown();
    }

    fn remove_from_pl(
        app: &mut App,
        uris: &[&str],
        positions: Vec<u32>,
    ) -> Vec<crate::api::models::PickedRow> {
        app.apply(
            Action::RemoveFromPlaylist {
                playlist_id: "pl".into(),
                uris: uris.iter().map(|uri| uri.to_string()).collect(),
                positions,
            },
            &egui::Context::default(),
        );
        match app.backend.asked_api().as_slice() {
            [ApiRequest::RemoveFromPlaylist { rows, .. }] => rows.clone(),
            other => panic!("one removal, not {other:?}"),
        }
    }

    fn pl_rows(app: &App) -> Vec<String> {
        app.playlist_pages["pl"]
            .items
            .items
            .iter()
            .map(|row| row.playable().unwrap().uri().to_string())
            .collect()
    }

    /// Removing one copy of a song the list holds twice removes that row
    /// alone, on screen at once and on the server by its row, never by
    /// song, which would take every copy.
    #[test]
    fn removing_one_copy_of_a_repeated_song_keeps_the_other() {
        let (twice, keep) = ("sonic:track:twice", "sonic:track:keep");
        let mut app = headless_app();
        playlist_with_songs(&mut app, "pl", &[twice, keep, twice]);
        let rows = remove_from_pl(&mut app, &[twice], vec![2]);
        assert_eq!(pl_rows(&app), [twice, keep]);
        assert_eq!(
            rows,
            [crate::api::models::PickedRow {
                uri: twice.into(),
                position: 2,
                copy: 1,
            }]
        );
        app.backend.shutdown();
    }

    /// A song held once, or a removal whose rows are unknown or do not
    /// hold the song, keeps the removal by song.
    #[test]
    fn removing_without_a_repeated_known_row_still_removes_by_song() {
        let (once, twice) = ("sonic:track:once", "sonic:track:twice");
        for (uri, positions, left) in [
            (once, vec![0], vec![twice, twice]),
            (twice, vec![], vec![once]),
            (twice, vec![0], vec![once]),
        ] {
            let mut app = headless_app();
            playlist_with_songs(&mut app, "pl", &[once, twice, twice]);
            let rows = remove_from_pl(&mut app, &[uri], positions);
            assert_eq!(pl_rows(&app), left);
            assert!(rows.is_empty(), "removed by song");
            app.backend.shutdown();
        }
    }

    /// Once another song plays, no row is singled out any more: a later
    /// return to the song may be another copy.
    #[test]
    fn the_chosen_row_is_forgotten_when_its_song_stops_being_current() {
        let twice = "sonic:track:twice";
        let mut app = headless_app();
        playlist_with_songs(&mut app, "pl", &[twice, "sonic:track:b", twice]);
        played_playlist_row(&mut app, twice, 2);
        assert!(app.played_row.is_some());
        app.settings.check_for_updates = false;
        let ctx = egui::Context::default();
        let tick = |app: &mut App| {
            let mut output = ctx.run_ui(Default::default(), |ui| app.tick(ui.ctx()));
            output.textures_delta.clear();
        };
        tick(&mut app);
        assert!(
            app.played_row.is_some(),
            "its song is still the current one"
        );
        app.intent_track = Some(("sonic:track:b".into(), Instant::now()));
        tick(&mut app);
        assert!(app.played_row.is_none());
        app.backend.shutdown();
    }

    /// Rule 9: the songs queued when the app closed come back with the
    /// play that resumes the remembered song — one load, carrying the
    /// queue, in the order it was saved in.
    #[test]
    fn the_saved_queue_is_handed_back_with_its_remembered_song() {
        let mut app = headless_app();
        app.local.connected = true;
        app.resume_context = Some("sonic:album:x".into());
        app.resume_track = Some("sonic:track:abc".into());
        app.resume_queue = vec!["sonic:track:q1".into(), "sonic:track:q2".into()];
        app.backend.asked();
        assert!(app.resume_last(), "there is a session to resume");
        let asked = app.backend.asked();
        let [PlayerCommand::Load(load)] = asked.as_slice() else {
            panic!("one load resumes the session, not a load and a queue: {asked:?}");
        };
        assert_eq!(load.context_uri.as_deref(), Some("sonic:album:x"));
        assert_eq!(load.offset_uri.as_deref(), Some("sonic:track:abc"));
        assert_eq!(
            load.queued,
            vec!["sonic:track:q1", "sonic:track:q2"],
            "the queue comes back in the order it was saved in"
        );
        assert_eq!(load.current, None, "the remembered song is the album's row");
        assert_eq!(load.position_ms, 0);
        assert!(app.resume_queue.is_empty(), "and is owed only once");
    }

    /// Rule 9, and rule 3 underneath it: a session closed while a queued
    /// song played comes back with the song playing *and* the album where
    /// it was, rather than with the album moved to the queued song.
    #[test]
    fn a_queued_song_resumes_over_the_album_it_interrupted() {
        let mut app = headless_app();
        app.local.connected = true;
        app.resume_context = Some("sonic:album:x".into());
        app.resume_track = Some("sonic:track:q1".into());
        app.resume_context_track = Some("sonic:track:two".into());
        app.resume_queue = vec!["sonic:track:q2".into()];
        app.resume_position_ms = 42_000;
        app.backend.asked();
        assert!(app.resume_last());
        let asked = app.backend.asked();
        let [PlayerCommand::Load(load)] = asked.as_slice() else {
            panic!("one load resumes the session: {asked:?}");
        };
        assert_eq!(
            load.offset_uri.as_deref(),
            Some("sonic:track:two"),
            "the album goes back to the row it was on"
        );
        assert_eq!(
            load.current.as_deref(),
            Some("sonic:track:q1"),
            "and the queued song plays over the top of it"
        );
        assert_eq!(load.queued, vec!["sonic:track:q2"]);
        assert_eq!(load.position_ms, 42_000);
        assert_eq!(
            app.current_track_uri().as_deref(),
            Some("sonic:track:q1"),
            "the player bar owes the song, not the album row under it"
        );
    }

    /// Rule 9: the owed songs belong to the remembered track alone.
    /// Playing something else first lets them go rather than queueing them
    /// behind it.
    #[test]
    fn playing_something_else_first_lets_the_saved_queue_go() {
        let mut app = headless_app();
        app.resume_track = Some("sonic:track:abc".into());
        app.resume_queue = vec!["sonic:track:q1".into()];
        app.local.track = Some(crate::engine::LocalTrack {
            uri: "sonic:track:other".into(),
            ..Default::default()
        });
        app.local.playback = Playback::Playing;
        app.backend.asked();
        app.on_now_playing_changed();
        assert!(
            app.backend.asked().is_empty(),
            "a fresh start lets the saved queue go rather than queueing it \
             behind something else"
        );
        assert!(app.resume_queue.is_empty());
        assert!(app.session_dirty);
    }

    /// A selected list row loads without shuffle, then enables shuffle.
    #[test]
    fn a_chosen_row_in_a_list_never_loads_shuffled() {
        let request = PlayRequest::tracks(vec!["sonic:track:a".into(), "sonic:track:b".into()])
            .starting_at_index(1);
        let load = local_load(&request, true);
        assert_eq!(load.shuffle, None);
        assert_eq!(load.offset_index, Some(1));
        // Without a chosen row the list may shuffle from the start.
        let request = PlayRequest::tracks(vec!["sonic:track:a".into(), "sonic:track:b".into()]);
        assert_eq!(local_load(&request, true).shuffle, Some(true));
        // A context play keeps its shuffled load; the offset was already
        // picked to match.
        let request = PlayRequest::context("sonic:playlist:x").starting_at_uri("sonic:track:a");
        assert_eq!(local_load(&request, true).shuffle, Some(true));
    }

    // ---- the queue ------------------------------------------------------
    //
    // `docs/_reference/queue.md` is the contract, and since P3.3 the queue
    // itself is `src/engine/queue.rs` — rules 1 to 7 are the engine's, with
    // a test each beside the state machine that holds them up. What is
    // tested here is the other half: that the interface asks the engine for
    // the right thing, and draws what the engine answers rather than a
    // story of its own. Nothing about the queue is optimistic any more,
    // which is what rule 8 costs when the queue is a channel away instead
    // of a network away, and what retires rule 10.

    fn queued_song(uri: &str) -> crate::api::models::PlayableItem {
        crate::api::models::PlayableItem::Track(crate::api::models::Track {
            uri: uri.into(),
            ..Default::default()
        })
    }

    fn loaded_queue(current: &str, next: &[&str]) -> Queue {
        Queue {
            currently_playing: Some(queued_song(current)),
            queue: next.iter().map(|uri| queued_song(uri)).collect(),
        }
    }

    /// One row as the engine publishes it: described, the way a row of an
    /// album or a playlist is born.
    fn queue_row(uri: &str) -> crate::engine::QueueRow {
        crate::engine::QueueRow {
            uri: uri.into(),
            track: Some(crate::engine::LocalTrack {
                uri: uri.into(),
                title: uri.rsplit(':').next().unwrap_or_default().to_string(),
                ..Default::default()
            }),
        }
    }

    /// What the engine publishes: the song playing, the songs queued by
    /// hand, and what the album has left.
    fn snapshot(
        current: Option<&str>,
        queued: &[&str],
        upcoming: &[&str],
    ) -> crate::engine::QueueSnapshot {
        crate::engine::QueueSnapshot {
            current: current.map(queue_row),
            queued: queued.iter().copied().map(queue_row).collect(),
            upcoming: upcoming.iter().copied().map(queue_row).collect(),
            context_uri: Some("sonic:album:x".into()),
            context_at: current.map(str::to_string),
        }
    }

    fn queue_uris(app: &App) -> (Option<String>, Vec<String>) {
        (
            app.queue
                .currently_playing
                .as_ref()
                .map(|item| item.uri().to_string()),
            app.queue
                .queue
                .iter()
                .map(|item| item.uri().to_string())
                .collect(),
        )
    }

    /// Rules 1 and 3: the panel draws the play order — the songs you queued
    /// and then the album's — and the song playing is in neither list.
    #[test]
    fn the_engines_queue_is_the_one_the_panel_draws() {
        let mut app = headless_app();
        app.handle_queue(snapshot(
            Some("sonic:track:a"),
            &["sonic:track:q1", "sonic:track:q2"],
            &["sonic:track:ctx1", "sonic:track:ctx2"],
        ));
        let (current, next) = queue_uris(&app);
        assert_eq!(current.as_deref(), Some("sonic:track:a"));
        assert_eq!(
            next,
            vec![
                "sonic:track:q1",
                "sonic:track:q2",
                "sonic:track:ctx1",
                "sonic:track:ctx2",
            ],
            "your songs first, then the album's, which is the play order"
        );
        assert!(
            !next.contains(&"sonic:track:a".to_string()),
            "the song playing is never also a row that plays next"
        );
        assert_eq!(
            app.queued_rows_len(),
            2,
            "the line between the two sections is where the engine put it"
        );
        assert_eq!(
            app.manual_queue,
            vec!["sonic:track:q1", "sonic:track:q2"],
            "what the session file keeps is what you queued, nothing else"
        );
    }

    /// A play request names the song it expects, so the row moves before the
    /// engine reports it. Going back has no such song to name: the
    /// expectation has to go, or the marker stays on the one that was asked
    /// for. Upstream reached this through Next, which marks its queue head;
    /// here the queue is the engine's and only a play request marks anything.
    #[test]
    fn previous_discards_an_unconfirmed_play_marker() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        app.local.track = Some(crate::engine::LocalTrack {
            uri: "sonic:track:a".into(),
            ..Default::default()
        });
        app.local.playback = Playback::Playing;
        app.intent_track = Some(("sonic:track:b".into(), Instant::now()));
        assert_eq!(
            app.current_track_uri().as_deref(),
            Some("sonic:track:b"),
            "a play request marks the song it asked for"
        );

        app.apply(Action::Previous, &ctx);

        assert_eq!(
            app.current_track_uri().as_deref(),
            Some("sonic:track:a"),
            "Previous restores the engine's row instead of holding the marker"
        );
    }
    /// The section split is the engine's answer and not a guess made by
    /// matching songs: the same song can be in both halves.
    #[test]
    fn the_queued_section_ends_where_the_engine_says_it_does() {
        let mut app = headless_app();
        app.handle_queue(snapshot(
            Some("sonic:track:a"),
            &["sonic:track:b", "sonic:track:c"],
            &["sonic:track:ctx1", "sonic:track:c"],
        ));
        assert_eq!(
            app.queued_rows_len(),
            2,
            "the album's own copy of c is not one of yours"
        );
        app.handle_queue(snapshot(
            Some("sonic:track:a"),
            &[],
            &["sonic:track:ctx1", "sonic:track:c"],
        ));
        assert_eq!(app.queued_rows_len(), 0);
    }

    /// Rule 2: Add to queue asks the engine to queue the song, and asks it
    /// once per click. The engine decides where the row goes.
    #[test]
    fn add_to_queue_asks_the_engine_to_queue_the_song() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        app.backend.asked();
        app.apply(
            Action::AddToQueue {
                uri: "sonic:track:b".into(),
                label: "Bell".into(),
            },
            &ctx,
        );
        assert_eq!(
            app.backend.asked(),
            vec![PlayerCommand::AddToQueue("sonic:track:b".into())],
            "one click, one ask, and no request to anybody else"
        );
    }

    /// Add to queue on an album asks the engine for the album, which reads
    /// its songs and queues them in order. Before, the ask was dropped and
    /// the menu item did nothing.
    #[test]
    fn an_album_is_queued_through_the_engine() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        app.backend.asked();
        app.apply(
            Action::AddToQueue {
                uri: "sonic:album:al1".into(),
                label: "Ages".into(),
            },
            &ctx,
        );
        assert_eq!(
            app.backend.asked(),
            vec![PlayerCommand::AddToQueue("sonic:album:al1".into())]
        );
        assert!(!app.queue_names.contains_key("sonic:album:al1"));
        app.backend.shutdown();
    }

    /// A playlist can hold the same song twice. Picking both rows and
    /// choosing Add to queue is one ask for each row, so the song is queued
    /// twice, as the notification says; the same click arriving twice is
    /// still one ask.
    #[test]
    fn a_song_picked_twice_is_queued_twice() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        let add = Action::QueueMany {
            songs: vec![
                ("sonic:track:b".into(), "b".into()),
                ("sonic:track:c".into(), "c".into()),
                ("sonic:track:b".into(), "b".into()),
            ],
        };
        app.backend.asked();
        app.apply(add.clone(), &ctx);
        let toasts = app.toasts.len();
        app.apply(add, &ctx);
        assert_eq!(app.toasts.len(), toasts, "no second addition to announce");
        assert_eq!(
            app.backend.asked(),
            ["b", "c", "b"]
                .map(|id| PlayerCommand::AddToQueue(format!("sonic:track:{id}")))
                .to_vec(),
            "every picked row is queued, in order"
        );
        app.backend.shutdown();
    }

    /// Play next puts a song, or a selection in the order shown, ahead of
    /// the songs already queued, a repeated song as rows of its own, and
    /// leaves the playing song alone.
    #[test]
    fn play_next_puts_the_selection_first_in_its_order() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        app.handle_queue(snapshot(
            Some("sonic:track:a"),
            &["sonic:track:q1"],
            &["sonic:track:ctx"],
        ));
        app.backend.asked();
        app.apply(
            Action::PlayNext {
                items: ["sonic:track:b", "sonic:track:new", "sonic:track:b"]
                    .map(queued_song)
                    .to_vec(),
            },
            &ctx,
        );
        assert_eq!(
            app.backend.asked(),
            vec![PlayerCommand::InsertQueued {
                uris: vec![
                    "sonic:track:b".into(),
                    "sonic:track:new".into(),
                    "sonic:track:b".into(),
                ],
                at: 0,
            }],
            "one ask, at the top of Playing next, and nothing that restarts a song"
        );
        app.backend.shutdown();
    }

    /// The queue a closed session left is not the player's yet, so before
    /// anything plays Play next queues, as a drop there does (rule 10).
    #[test]
    fn play_next_before_anything_plays_just_queues() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        app.set_remembered_queue(vec![queued_song("sonic:track:q1")], 1);
        app.backend.asked();
        app.apply(
            Action::PlayNext {
                items: vec![queued_song("sonic:track:b")],
            },
            &ctx,
        );
        assert_eq!(
            app.backend.asked(),
            vec![PlayerCommand::AddToQueue("sonic:track:b".into())]
        );
        app.backend.shutdown();
    }

    /// Rule 2, the other half: a double-click counts once, two separate
    /// asks are two rows.
    #[test]
    fn a_double_click_is_one_row_and_two_asks_are_two() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        let add = Action::AddToQueue {
            uri: "sonic:track:b".into(),
            label: "Bell".into(),
        };
        app.backend.asked();
        app.apply(add.clone(), &ctx);
        app.apply(add.clone(), &ctx);
        assert_eq!(
            app.backend.asked(),
            vec![PlayerCommand::AddToQueue("sonic:track:b".into())],
            "the second half of a double-click is not a second wish"
        );
        // A later ask for the same song.
        for (_, at) in &mut app.queue_add_clicks {
            *at = Instant::now() - QUEUE_ADD_DEBOUNCE;
        }
        app.apply(add, &ctx);
        assert_eq!(
            app.backend.asked(),
            vec![PlayerCommand::AddToQueue("sonic:track:b".into())],
            "two asks are two rows"
        );
    }

    /// A row the server has not described yet still reads as the song that
    /// was queued: the name comes from the click that queued it.
    #[test]
    fn a_queued_row_shows_its_name_before_the_server_describes_it() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        app.apply(
            Action::AddToQueue {
                uri: "sonic:track:b".into(),
                label: "Bell".into(),
            },
            &ctx,
        );
        // The engine has the id and nothing else yet.
        app.handle_queue(crate::engine::QueueSnapshot {
            current: Some(queue_row("sonic:track:a")),
            queued: vec![crate::engine::QueueRow {
                uri: "sonic:track:b".into(),
                track: None,
            }],
            upcoming: Vec::new(),
            context_uri: None,
            context_at: None,
        });
        assert_eq!(
            app.queue.queue.first().map(|item| item.name()),
            Some("Bell"),
            "a nameless row is not a queue panel"
        );
        // Once it is described, the server's answer is what shows, and the
        // name the click carried is let go — a moment later, so that a
        // snapshot from before the ask cannot drop it early.
        app.handle_queue(snapshot(Some("sonic:track:a"), &["sonic:track:b"], &[]));
        assert_eq!(app.queue.queue.first().map(|item| item.name()), Some("b"));
        for (_, at) in &mut app.queue_add_clicks {
            *at = Instant::now() - QUEUE_ADD_DEBOUNCE;
        }
        app.handle_queue(snapshot(Some("sonic:track:a"), &["sonic:track:b"], &[]));
        assert!(app.queue_names.is_empty());
    }

    /// A positioned add is shown where it was dropped, keeps a partly
    /// loaded list's next page pointing past it, and asks the server for
    /// the same slot. A playlist this account cannot edit takes nothing.
    #[test]
    fn inserting_into_a_playlist_shows_the_song_and_sends_its_slot() {
        use crate::api::models::{PlaylistItem, Track};
        let ctx = egui::Context::default();
        let mut app = headless_app();
        app.user = Some(User {
            id: "me".into(),
            ..Default::default()
        });
        let song = |uri: &str| {
            PlayableItem::Track(Track {
                uri: uri.into(),
                ..Default::default()
            })
        };
        for (owner, editable) in [("me", true), ("someone-else", false)] {
            let mut page = PlaylistPage {
                playlist: Loadable::Loaded(crate::api::models::Playlist {
                    id: "p".into(),
                    name: "Mine".into(),
                    owner: crate::api::models::Owner {
                        id: Some(owner.into()),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
                ..Default::default()
            };
            page.items.absorb(
                0,
                crate::api::models::Page {
                    items: ["sonic:track:a", "sonic:track:b"]
                        .map(|uri| PlaylistItem {
                            item: Some(song(uri)),
                            ..Default::default()
                        })
                        .into(),
                    total: 5,
                    limit: 2,
                    next: Some("more".into()),
                    ..Default::default()
                },
            );
            app.playlist_pages.insert("p".into(), page);
            app.backend.asked_api();
            app.apply(
                Action::InsertInPlaylist {
                    playlist_id: "p".into(),
                    position: 1,
                    items: vec![song("sonic:track:new")],
                },
                &ctx,
            );
            let items = &app.playlist_pages["p"].items;
            let uris: Vec<&str> = items
                .items
                .iter()
                .filter_map(|row| row.playable().map(|item| item.uri()))
                .collect();
            if editable {
                assert_eq!(uris, ["sonic:track:a", "sonic:track:new", "sonic:track:b"]);
                assert_eq!(items.total, Some(6));
                assert_eq!(items.next_offset, Some(3));
                assert!(matches!(
                    app.backend.asked_api().as_slice(),
                    [ApiRequest::AddToPlaylist { position: Some(1), uris, .. }]
                        if uris == &["sonic:track:new"]
                ));
                // The server's answer reloads the list, and the rows stay
                // on screen until the reload replaces them.
                app.handle_api(ApiResponse::PlaylistItemsChanged {
                    id: "p".into(),
                    message: "Added to Mine".into(),
                    result: Ok(Some("after".into())),
                });
                let items = &app.playlist_pages["p"].items;
                assert_eq!(items.items.len(), 3, "the edit must not blank the list");
                assert!(items.refreshing && items.can_load_more());
            } else {
                assert_eq!(uris, ["sonic:track:a", "sonic:track:b"]);
                assert!(app.backend.asked_api().is_empty());
            }
        }
    }

    /// The songs of the album "al", as `getAlbum` lists them.
    fn album_songs(ids: &[&str]) -> Vec<Track> {
        let album = Album {
            id: "al".into(),
            name: "Meridian".into(),
            ..Default::default()
        };
        ids.iter()
            .map(|id| Track {
                id: Some(id.to_string()),
                uri: convert::track_uri(id),
                name: id.to_string(),
                album: Some(album.clone()),
                ..Default::default()
            })
            .collect()
    }

    fn dropped_album(target: AlbumTarget) -> Action {
        Action::AddAlbum {
            album: DragAlbum {
                id: "al".into(),
                title: "Meridian".into(),
                image: None,
            },
            target,
        }
    }

    /// The server's answer to the last of `asked`, a dropped album's songs.
    fn answer_album(
        app: &mut App,
        mut asked: Vec<ApiRequest>,
        result: crate::backend::ApiResult<Vec<Track>>,
    ) {
        let Some(ApiRequest::AlbumSongs {
            target, generation, ..
        }) = asked.pop()
        else {
            panic!("the album was not read");
        };
        app.handle_api(ApiResponse::AlbumSongs {
            target,
            generation,
            result,
        });
    }

    /// An album dropped on a playlist is read whole before any of it is
    /// added, so its songs go in together, in its order, at the slot; its
    /// page saves the reading when that already has them all. Dropped on the
    /// playlist's name instead, it goes to the end.
    #[test]
    fn a_dropped_album_goes_into_a_playlist_whole_and_in_order() {
        use crate::api::models::PlaylistItem;
        let ctx = egui::Context::default();
        let mut app = headless_app();
        let mut page = PlaylistPage::default();
        page.items.absorb(
            0,
            crate::api::models::Page {
                items: album_songs(&["x", "y"])
                    .into_iter()
                    .map(|song| PlaylistItem {
                        item: Some(PlayableItem::Track(song)),
                        ..Default::default()
                    })
                    .collect(),
                total: 2,
                ..Default::default()
            },
        );
        app.playlist_pages.insert("p".into(), page);
        // The album's page is open with part of its songs.
        let mut album = AlbumPage::default();
        album.tracks.absorb(
            0,
            crate::api::models::Page {
                items: album_songs(&["one"]),
                total: 3,
                limit: 1,
                next: Some("1".into()),
                ..Default::default()
            },
        );
        app.album_pages.insert("al".into(), album);
        let shown = |app: &App| -> Vec<String> {
            let items = &app.playlist_pages["p"].items.items;
            let names = items.iter().filter_map(PlaylistItem::playable);
            names.map(|item| item.name().to_string()).collect()
        };
        let playlist = |position| AlbumTarget::Playlist {
            id: "p".into(),
            name: "Mine".into(),
            position,
        };
        app.backend.asked_api();

        app.apply(dropped_album(playlist(Some(1))), &ctx);
        let asked = app.backend.asked_api();
        assert!(
            matches!(asked.as_slice(), [ApiRequest::AlbumSongs { id, .. }] if id == "al"),
            "{asked:?}"
        );
        assert_eq!(shown(&app), ["x", "y"], "nothing before the whole album");
        answer_album(&mut app, asked, Ok(album_songs(&["one", "two", "three"])));
        assert_eq!(shown(&app), ["x", "one", "two", "three", "y"]);
        let uris = ["one", "two", "three"].map(convert::track_uri);
        let added = |app: &App, at: Option<u32>| {
            let asked = app.backend.asked_api();
            assert!(
                matches!(
                    asked.as_slice(),
                    [ApiRequest::AddToPlaylist { playlist_id, uris: sent, position, .. }]
                        if playlist_id == "p" && *sent == uris && *position == at
                ),
                "{asked:?}"
            );
        };
        added(&app, Some(1));

        let tracks = &mut app.album_pages.get_mut("al").unwrap().tracks;
        tracks.set_cached(album_songs(&["one", "two", "three"]));
        app.apply(dropped_album(playlist(None)), &ctx);
        added(&app, None);
    }

    /// Nothing is added of an album that could not be read, or that has no
    /// songs, nor of one dropped before signing out.
    #[test]
    fn a_dropped_album_that_cannot_be_read_adds_nothing() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        let mut drop_and_answer = |result, sign_out: bool| {
            app.toasts.clear();
            app.apply(dropped_album(AlbumTarget::LikedSongs), &ctx);
            if sign_out {
                app.reset_data();
            }
            let asked = app.backend.asked_api();
            answer_album(&mut app, asked, result);
            assert!(app.backend.asked_api().is_empty());
            assert!(app.saved.is_empty());
            app.toasts
                .iter()
                .any(|toast| toast.kind == ToastKind::Error)
        };
        let failed = crate::api::subsonic::ApiError::Network("gone".into());
        assert!(drop_and_answer(Err(failed), false));
        assert!(drop_and_answer(Ok(vec![]), false));
        assert!(!drop_and_answer(Ok(album_songs(&["one"])), true));
    }

    /// An album dropped on Liked Songs is starred in its order, with its
    /// hearts at once. The total counts the songs that were not there yet.
    #[test]
    fn a_dropped_album_is_liked_in_order_and_counted_once() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        let mut album = AlbumPage::default();
        album
            .tracks
            .set_cached(album_songs(&["one", "two", "three"]));
        app.album_pages.insert("al".into(), album);
        let uris = ["one", "two", "three"].map(convert::track_uri);
        app.saved.insert(uris[1].clone(), true);
        app.library.liked.total = Some(10);
        app.library.liked.loaded_once = true;
        app.backend.asked_api();

        app.apply(dropped_album(AlbumTarget::LikedSongs), &ctx);
        assert!(uris.iter().all(|uri| app.is_saved(uri) == Some(true)));
        let asked = app.backend.asked_api();
        assert!(
            matches!(
                asked.as_slice(),
                [ApiRequest::SetSaved { uris: sent, saved: true }] if *sent == uris
            ),
            "{asked:?}"
        );
        // Dropped a second time before the first has its answer.
        app.apply(dropped_album(AlbumTarget::LikedSongs), &ctx);
        for _ in 0..2 {
            app.handle_api(ApiResponse::SavedChanged {
                uris: uris.to_vec(),
                saved: true,
                done: 3,
                result: Ok(()),
            });
            assert_eq!(app.library.liked.total, Some(12));
        }
        assert!(!app.library.liked.loaded_once, "the list is read again");
    }

    /// Songs are starred one at a time, so when one fails the songs before
    /// it are starred, and only the others go back to what they were.
    #[test]
    fn a_save_that_fails_part_way_keeps_the_songs_before_it() {
        let mut app = headless_app();
        let [one, two, three] = ["one", "two", "three"].map(convert::track_uri);
        app.saved.insert(three.clone(), true);
        app.library.liked.total = Some(10);
        let uris = vec![one.clone(), two.clone(), one.clone(), three.clone()];
        app.set_saved(uris.clone(), true);
        app.handle_api(ApiResponse::SavedChanged {
            uris,
            saved: true,
            done: 1,
            result: Err(crate::api::subsonic::ApiError::Network("gone".into())),
        });
        assert_eq!(app.is_saved(&one), Some(true), "starred before the failure");
        assert_eq!(app.is_saved(&two), Some(false));
        assert_eq!(app.is_saved(&three), Some(true), "liked all along");
        assert_eq!(app.library.liked.total, Some(11));
        assert!(
            app.toasts
                .last()
                .is_some_and(|toast| toast.kind == ToastKind::Error)
        );
        assert!(app.saved_pending.is_empty());
    }

    #[test]
    fn changing_mini_taskbar_visibility_recreates_only_an_open_mini_window() {
        let mut app = headless_app();
        let ctx = egui::Context::default();
        app.apply(Action::SetWinampTaskbar(false), &ctx);
        assert!(!app.settings.winamp_show_taskbar);
        assert!(!app.switch_intent, "settings do not close the main window");
        app.settings.winamp_window = true;
        app.local.track = Some(crate::engine::LocalTrack {
            uri: "sonic:track:continues".into(),
            ..Default::default()
        });
        app.local.playback = Playback::Playing;
        let closes = |output: &egui::FullOutput| {
            output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .any(|command| matches!(command, egui::ViewportCommand::Close))
        };
        let mut output = ctx.run_ui(egui::RawInput::default(), |_ui| {
            app.apply(Action::SetWinampTaskbar(true), &ctx);
        });
        output.textures_delta.clear();
        assert!(app.settings.winamp_window && app.switch_intent);
        assert!(!app.hide_intent && !app.quit_requested);
        assert!(closes(&output));
        assert_eq!(app.local.playback, Playback::Playing);
        assert_eq!(
            app.local.track.as_ref().unwrap().uri,
            "sonic:track:continues"
        );
        app.switch_intent = false;
        let mut output = ctx.run_ui(egui::RawInput::default(), |_ui| {
            app.apply(Action::SetWinampTaskbar(true), &ctx);
        });
        output.textures_delta.clear();
        assert!(!app.switch_intent);
        assert!(!closes(&output));
        app.apply(Action::ToggleWinampWindow, &ctx);
        assert!(
            !app.settings.winamp_window,
            "returning to the main interface remains available"
        );
    }

    #[test]
    fn thumbnail_transport_tracks_optimistic_pause_and_window_recreation() {
        use crate::thumbbar::{Icon, ThumbCommand, buttons};
        let mut app = headless_app();
        let ctx = egui::Context::default();
        assert!(!app.thumb_state(true).has_track);
        app.local.track = Some(crate::engine::LocalTrack {
            uri: "sonic:track:thumbnail".into(),
            ..Default::default()
        });
        app.local.playback = Playback::Playing;
        let state = app.thumb_state(true);
        assert!(state.has_track && state.playing && state.can_control);
        assert_eq!(buttons(&state)[1].icon, Icon::Pause);
        app.apply(ThumbCommand::PlayPause.action(&state).unwrap(), &ctx);
        assert_eq!(
            buttons(&app.thumb_state(true))[1].icon,
            Icon::Play,
            "pause updates before the engine answers"
        );
        app.window_gone();
        app.attach(&ctx);
        assert_eq!(buttons(&app.thumb_state(false))[1].icon, Icon::Play);
        assert!(!app.thumb_state(false).dark);
    }

    /// A sleep timer ends in the engine, with nothing asked for here. What
    /// shows or controls the playback then offers Play, even if Play was
    /// pressed a moment before: in the middle of a song after a countdown,
    /// and on the next song's start after the end of one.
    #[test]
    fn a_sleep_timer_that_ends_leaves_every_control_paused() {
        use crate::engine::SleepTimer;
        use crate::skin::wmp::deck::PlayState;
        let at = |playback, song: &str, position_ms, sleep| LocalState {
            connected: true,
            playback,
            track: Some(crate::engine::LocalTrack {
                uri: format!("sonic:track:{song}"),
                duration_ms: 60_000,
                ..Default::default()
            }),
            position_ms,
            sleep,
            ..Default::default()
        };
        let countdown = Some(SleepTimer::At(Instant::now()));
        for (timer, ended, skin) in [
            (countdown, ("a", 30_000), PlayState::Paused),
            // As a skin shows any song that waits at its start.
            (Some(SleepTimer::SongEnd), ("b", 0), PlayState::Stopped),
        ] {
            let mut app = headless_app();
            app.handle_local(at(Playback::Playing, "a", 30_000, timer));
            app.optimistic_playing = Some((true, Instant::now()));
            app.refresh_frame_now();
            assert!(app.thumb_state(true).playing);
            assert!(app.control_snapshot().starts_with("playing"));

            app.handle_local(at(Playback::Paused, ended.0, ended.1, None));
            app.refresh_frame_now();
            let now = app.now_playing().expect("the song that waits");
            assert!(now.uri.ends_with(ended.0) && now.position_ms == ended.1);
            assert!(!now.playing && !now.loading);
            assert!(!app.believed_playing());
            assert!(!app.thumb_state(true).playing);
            assert!(app.control_snapshot().starts_with("paused"));
            assert_eq!(app.wmp_deck().state, skin);
            app.backend.shutdown();
        }
    }

    /// Rule 4: Next asks the engine, which takes the top row off before it
    /// opens anything — so the interface has nothing to fake.
    #[test]
    fn next_asks_the_engine_and_leaves_the_queue_to_it() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        app.local.track = Some(crate::engine::LocalTrack {
            uri: "sonic:track:a".into(),
            ..Default::default()
        });
        app.local.playback = Playback::Playing;
        app.handle_queue(snapshot(
            Some("sonic:track:a"),
            &[],
            &["sonic:track:b", "sonic:track:c"],
        ));
        app.backend.asked();
        app.apply(Action::Next, &ctx);
        assert_eq!(app.backend.asked(), vec![PlayerCommand::Next]);
        // The engine's answer, which the next frame draws.
        app.handle_queue(snapshot(Some("sonic:track:b"), &[], &["sonic:track:c"]));
        let (current, next) = queue_uris(&app);
        assert_eq!(current.as_deref(), Some("sonic:track:b"));
        assert_eq!(next, vec!["sonic:track:c"]);
    }

    /// Rule 5: playing a row skips down to it, in one command. The rows
    /// above it go with it; the ones below stay.
    #[test]
    fn a_chosen_queue_row_asks_to_skip_down_to_it() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        app.local.track = Some(crate::engine::LocalTrack {
            uri: "sonic:track:a".into(),
            ..Default::default()
        });
        app.local.playback = Playback::Playing;
        app.handle_queue(snapshot(
            Some("sonic:track:a"),
            &["sonic:track:b", "sonic:track:c"],
            &["sonic:track:d"],
        ));
        app.backend.asked();
        app.apply(
            Action::PlayFromRow {
                context: RowContext::Queue,
                uri: "sonic:track:c".into(),
                index: 1,
            },
            &ctx,
        );
        assert_eq!(
            app.backend.asked(),
            vec![PlayerCommand::PlayQueued(1)],
            "one command, counting the rows as the panel draws them"
        );
        assert!(
            app.play_pending("sonic:track:c"),
            "the chosen row is marked as playing while the engine opens it"
        );
        // What the engine makes of it.
        app.handle_queue(snapshot(Some("sonic:track:c"), &[], &["sonic:track:d"]));
        let (current, next) = queue_uris(&app);
        assert_eq!(current.as_deref(), Some("sonic:track:c"));
        assert_eq!(next, vec!["sonic:track:d"], "the rows below stay");
    }

    /// The click names a song: when the rows have shifted under the
    /// pointer, the song wins over the row number.
    #[test]
    fn a_clicked_queue_row_is_found_by_its_song_when_rows_shifted() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        app.local.track = Some(crate::engine::LocalTrack {
            uri: "sonic:track:a".into(),
            ..Default::default()
        });
        app.local.playback = Playback::Playing;
        app.handle_queue(snapshot(
            Some("sonic:track:a"),
            &[],
            &["sonic:track:b", "sonic:track:c"],
        ));
        app.backend.asked();
        app.apply(
            Action::PlayFromRow {
                context: RowContext::Queue,
                uri: "sonic:track:c".into(),
                index: 0,
            },
            &ctx,
        );
        assert_eq!(app.backend.asked(), vec![PlayerCommand::PlayQueued(1)]);
    }

    /// A row that has already played by the time the click lands asks for
    /// nothing: the queue on show is about to be replaced anyway.
    #[test]
    fn a_click_on_a_row_that_has_gone_asks_for_nothing() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        app.local.track = Some(crate::engine::LocalTrack {
            uri: "sonic:track:a".into(),
            ..Default::default()
        });
        app.local.playback = Playback::Playing;
        app.handle_queue(snapshot(Some("sonic:track:a"), &[], &["sonic:track:b"]));
        app.backend.asked();
        app.apply(
            Action::PlayFromRow {
                context: RowContext::Queue,
                uri: "sonic:track:gone".into(),
                index: 3,
            },
            &ctx,
        );
        assert!(app.backend.asked().is_empty());
    }

    /// Rule 6: a new album changes the rows underneath and leaves the songs
    /// you queued on top of them.
    #[test]
    fn starting_a_new_album_keeps_the_songs_you_queued() {
        let mut app = headless_app();
        app.handle_queue(snapshot(
            Some("sonic:track:a"),
            &["sonic:track:q1"],
            &["sonic:track:ctx1"],
        ));
        app.handle_queue(snapshot(
            Some("sonic:track:new1"),
            &["sonic:track:q1"],
            &["sonic:track:new2"],
        ));
        let (_, next) = queue_uris(&app);
        assert_eq!(next, vec!["sonic:track:q1", "sonic:track:new2"]);
        assert_eq!(app.queued_rows_len(), 1, "your song still plays first");
    }

    /// Rule 7: Clear empties your section and asks for nothing else. The
    /// button only shows while there is a section to empty.
    #[test]
    fn clear_asks_for_your_own_rows_and_only_shows_with_some() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        app.local.track = Some(crate::engine::LocalTrack {
            uri: "sonic:track:a".into(),
            ..Default::default()
        });
        app.local.playback = Playback::Playing;
        app.handle_queue(snapshot(Some("sonic:track:a"), &[], &["sonic:track:ctx1"]));
        assert!(
            !app.can_clear_queue(),
            "with nothing of yours queued there is nothing to clear"
        );
        assert!(
            !headless_app().can_clear_queue(),
            "and the remembered queue is not one the engine could clear"
        );
        app.handle_queue(snapshot(
            Some("sonic:track:a"),
            &["sonic:track:b", "sonic:track:c"],
            &["sonic:track:c", "sonic:track:ctx1"],
        ));
        assert!(app.can_clear_queue());
        app.backend.asked();
        app.apply(Action::ClearQueue, &ctx);
        assert_eq!(app.backend.asked(), vec![PlayerCommand::ClearQueue]);
        // The engine's answer keeps the album's own copy of c.
        app.handle_queue(snapshot(
            Some("sonic:track:a"),
            &[],
            &["sonic:track:c", "sonic:track:ctx1"],
        ));
        let (_, next) = queue_uris(&app);
        assert_eq!(next, vec!["sonic:track:c", "sonic:track:ctx1"]);
        assert!(app.manual_queue.is_empty());
    }

    /// Rule 11: Remove from queue asks the engine for the chosen rows of
    /// Playing next and nothing else. A Next up row is not yours to remove,
    /// and the remembered queue is not the engine's to change.
    #[test]
    fn remove_from_queue_asks_for_your_own_rows_only() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        let rows = |pairs: &[(usize, &str)]| {
            pairs
                .iter()
                .map(|(row, uri)| (*row, uri.to_string()))
                .collect::<Vec<_>>()
        };
        app.set_remembered_queue(
            vec![
                queue_row_item(&queue_row("sonic:track:q1")),
                queue_row_item(&queue_row("sonic:track:c")),
            ],
            1,
        );
        assert!(!app.can_remove_from_queue(0));
        app.backend.asked();
        app.apply(
            Action::RemoveFromQueue {
                rows: rows(&[(0, "sonic:track:q1")]),
            },
            &ctx,
        );
        assert!(app.backend.asked().is_empty());

        app.handle_queue(snapshot(
            Some("sonic:track:a"),
            &["sonic:track:q1", "sonic:track:q2", "sonic:track:q1"],
            &["sonic:track:q1", "sonic:track:ctx1"],
        ));
        assert!(app.can_remove_from_queue(2));
        assert!(
            !app.can_remove_from_queue(3),
            "Next up plays from the album"
        );
        app.backend.asked();
        app.apply(
            Action::RemoveFromQueue {
                rows: rows(&[(2, "sonic:track:q1"), (3, "sonic:track:q1")]),
            },
            &ctx,
        );
        assert_eq!(
            app.backend.asked(),
            vec![PlayerCommand::RemoveQueued(rows(&[(2, "sonic:track:q1")]))]
        );
        // The panel draws the engine's answer, which it publishes before
        // the next frame.
        app.handle_queue(snapshot(
            Some("sonic:track:a"),
            &["sonic:track:q1", "sonic:track:q2"],
            &["sonic:track:q1", "sonic:track:ctx1"],
        ));
        let (_, next) = queue_uris(&app);
        assert_eq!(
            next,
            [
                "sonic:track:q1",
                "sonic:track:q2",
                "sonic:track:q1",
                "sonic:track:ctx1"
            ]
        );
        assert_eq!(app.queued_rows_len(), 2);
    }

    fn answer_search(app: &mut App, query: &str, serial: u64) {
        app.handle_api(ApiResponse::Search {
            query: query.into(),
            serial,
            result: Ok(crate::api::models::SearchResults::default()),
        });
    }

    /// A query the debounce committed after a pause, answered.
    fn typed_search(app: &mut App, query: &str) {
        app.search.query = query.into();
        app.run_typed_search(query.into());
        let serial = app.search.serial;
        answer_search(app, query, serial);
    }

    /// The field emptied, or its selection typed over.
    fn end_search_run(app: &mut App) {
        app.actions.push(Action::EndSearchRun);
        app.apply_actions(&egui::Context::default());
    }

    /// Enter in the search field.
    fn submit_search(app: &mut App, query: &str) {
        app.search.query = query.into();
        app.actions.push(Action::Search(query.into()));
        app.apply_actions(&egui::Context::default());
    }

    #[test]
    fn pauses_while_typing_record_only_the_final_query() {
        let mut app = headless_app();
        app.settings.search_history = vec!["older".into()];
        for query in ["ab", "abs", "absolut", "abso", "absolutely"] {
            typed_search(&mut app, query);
        }
        assert_eq!(app.settings.search_history, ["absolutely", "older"]);

        // Enter on a query whose typed search is still on its way ends the
        // run, and its answer still replaces the run's prefix.
        end_search_run(&mut app);
        app.settings.search_history.clear();
        typed_search(&mut app, "abs");
        app.search.query = "absolutely".into();
        app.run_typed_search("absolutely".into());
        let serial = app.search.serial;
        submit_search(&mut app, "absolutely");
        assert_eq!(app.search.serial, serial, "Enter asks for nothing twice");
        answer_search(&mut app, "absolutely", serial);
        assert_eq!(app.settings.search_history, ["absolutely"]);
        typed_search(&mut app, "absolutely sweet");
        assert_eq!(
            app.settings.search_history,
            ["absolutely sweet", "absolutely"]
        );
        app.backend.shutdown();
    }

    #[test]
    fn a_new_query_or_a_finished_search_keeps_its_own_recent_entry() {
        let mut app = headless_app();
        // Typing over the whole query starts a different search, even when
        // the new query is a prefix of the old one.
        typed_search(&mut app, "beatles");
        end_search_run(&mut app);
        typed_search(&mut app, "beat");
        assert_eq!(app.settings.search_history, ["beat", "beatles"]);

        // A different query typed after deleting the old one.
        typed_search(&mut app, "queen");
        assert_eq!(app.settings.search_history, ["queen", "beat", "beatles"]);

        // Emptying the field ends the run.
        app.settings.search_history.clear();
        typed_search(&mut app, "ab");
        end_search_run(&mut app);
        app.run_typed_search(String::new());
        typed_search(&mut app, "abba");
        assert_eq!(app.settings.search_history, ["abba", "ab"]);

        // A search submitted with Enter is kept even if typing extends it.
        end_search_run(&mut app);
        app.settings.search_history.clear();
        submit_search(&mut app, "ab");
        let serial = app.search.serial;
        answer_search(&mut app, "ab", serial);
        typed_search(&mut app, "abba");
        assert_eq!(app.settings.search_history, ["abba", "ab"]);

        // So is Enter on a query that already has results.
        end_search_run(&mut app);
        app.settings.search_history.clear();
        typed_search(&mut app, "ab");
        submit_search(&mut app, "ab");
        typed_search(&mut app, "abba");
        assert_eq!(app.settings.search_history, ["abba", "ab"]);

        // And a recent search, picked rather than typed.
        app.settings.search_history = vec!["ab".into()];
        app.actions.push(Action::Search("ab".into()));
        app.apply_actions(&egui::Context::default());
        let serial = app.search.serial;
        answer_search(&mut app, "ab", serial);
        typed_search(&mut app, "abc");
        assert_eq!(app.settings.search_history, ["abc", "ab"]);
        app.backend.shutdown();
    }

    #[test]
    fn typing_never_replaces_a_recent_search_it_did_not_add() {
        let mut app = headless_app();
        app.settings.search_history = vec!["older".into(), "ab".into()];
        typed_search(&mut app, "ab");
        typed_search(&mut app, "abc");
        assert_eq!(app.settings.search_history, ["abc", "ab", "older"]);

        // An answer for the run before a selection was typed over belongs
        // to that run.
        app.settings.search_history.clear();
        app.search.query = "beatles".into();
        app.run_typed_search("beatles".into());
        let serial = app.search.serial;
        end_search_run(&mut app);
        answer_search(&mut app, "beatles", serial);
        typed_search(&mut app, "beat");
        assert_eq!(app.settings.search_history, ["beat", "beatles"]);
        app.backend.shutdown();
    }

    /// A page of songs as `search3` answers one: full means there may be
    /// more.
    fn song_page(ids: &[&str], offset: u32, limit: u32) -> SearchResults {
        let items: Vec<Track> = ids
            .iter()
            .map(|id| Track {
                uri: format!("sonic:track:{id}"),
                starred: Some(*id == "starred"),
                ..Track::default()
            })
            .collect();
        SearchResults {
            tracks: Some(convert::page(items, offset, limit)),
            ..SearchResults::default()
        }
    }

    fn shown_songs(app: &App) -> Vec<String> {
        let songs = app.search.results.get().and_then(|r| r.tracks.as_ref());
        songs
            .map(|page| page.items.iter().map(|song| song.uri.clone()).collect())
            .unwrap_or_default()
    }

    fn further_pages(app: &App) -> Vec<(String, SearchFilter, u32)> {
        app.backend
            .asked_api()
            .into_iter()
            .filter_map(|request| match request {
                ApiRequest::SearchMore {
                    query,
                    filter,
                    offset,
                    ..
                } => Some((query, filter, offset)),
                _ => None,
            })
            .collect()
    }

    /// `search3` answers a search at most `SEARCH_LIMIT` of each kind; a
    /// page filtered to one kind asks for the next from where it ends.
    #[test]
    fn a_filtered_search_loads_more_of_its_kind_as_it_scrolls() {
        let mut app = headless_app();
        let more = |app: &mut App, serial, query: &str, offset, result| {
            app.handle_api(ApiResponse::SearchMore {
                query: query.into(),
                filter: SearchFilter::Songs,
                offset,
                serial,
                result,
            });
        };
        app.run_search("air".into());
        let serial = app.search.serial;
        app.search.filter = SearchFilter::Songs;
        app.load_more(Page::Search);
        assert!(
            further_pages(&app).is_empty(),
            "the search has not answered"
        );

        app.handle_api(ApiResponse::Search {
            query: "air".into(),
            serial,
            result: Ok(song_page(&["a", "b", "c"], 0, 3)),
        });
        app.search.filter = SearchFilter::All;
        app.load_more(Page::Search);
        assert!(further_pages(&app).is_empty(), "All shows the first set");

        app.search.filter = SearchFilter::Songs;
        app.load_more(Page::Search);
        app.load_more(Page::Search);
        assert_eq!(
            further_pages(&app),
            [("air".to_string(), SearchFilter::Songs, 3)],
            "one page at a time"
        );

        // An answer for another query, an older search or another offset
        // is not added, and the page asked for is still on its way.
        more(&mut app, serial, "aire", 3, Ok(song_page(&["x"], 3, 3)));
        more(&mut app, serial - 1, "air", 3, Ok(song_page(&["x"], 3, 3)));
        more(&mut app, serial, "air", 6, Ok(song_page(&["x"], 6, 3)));
        assert_eq!(app.search.more, Some((SearchFilter::Songs, 3)));
        assert_eq!(shown_songs(&app).len(), 3);

        // A repeated song shows once, and the next page starts after it.
        let page = song_page(&["c", "d", "starred"], 3, 3);
        more(&mut app, serial, "air", 3, Ok(page));
        assert_eq!(
            shown_songs(&app),
            [
                "sonic:track:a",
                "sonic:track:b",
                "sonic:track:c",
                "sonic:track:d",
                "sonic:track:starred"
            ]
        );
        assert_eq!(app.is_saved("sonic:track:starred"), Some(true));
        app.load_more(Page::Search);
        assert_eq!(
            further_pages(&app),
            [("air".to_string(), SearchFilter::Songs, 6)]
        );

        // A failed page stops the list until the next search.
        more(
            &mut app,
            serial,
            "air",
            6,
            Err(crate::api::ApiError::Network("offline".into())),
        );
        assert!(app.search.more_error.is_some());
        app.load_more(Page::Search);
        assert!(further_pages(&app).is_empty(), "an error stops it");
        assert_eq!(shown_songs(&app).len(), 5, "what was shown stays");

        // A newer query ignores a page still loading for the old one.
        app.run_search("bjork".into());
        let serial = app.search.serial;
        assert_eq!(app.search.more_error, None);
        app.handle_api(ApiResponse::Search {
            query: "bjork".into(),
            serial,
            result: Ok(song_page(&["e", "f"], 0, 2)),
        });
        app.load_more(Page::Search);
        assert_eq!(
            further_pages(&app),
            [("bjork".to_string(), SearchFilter::Songs, 2)]
        );
        app.run_search("cocteau".into());
        more(
            &mut app,
            serial,
            "bjork",
            2,
            Ok(song_page(&["g", "h"], 2, 2)),
        );
        assert_eq!(shown_songs(&app), ["sonic:track:e", "sonic:track:f"]);
        assert_eq!(app.search.more, None);
        app.load_more(Page::Search);
        assert!(
            further_pages(&app).is_empty(),
            "the newer query has not answered"
        );

        // A page shorter than asked for ends the list.
        let serial = app.search.serial;
        app.handle_api(ApiResponse::Search {
            query: "cocteau".into(),
            serial,
            result: Ok(song_page(&["i", "j"], 0, 2)),
        });
        app.load_more(Page::Search);
        more(&mut app, serial, "cocteau", 2, Ok(song_page(&["k"], 2, 2)));
        assert_eq!(shown_songs(&app).len(), 3);
        app.load_more(Page::Search);
        assert_eq!(
            further_pages(&app),
            [("cocteau".to_string(), SearchFilter::Songs, 2)]
        );
        assert_eq!(app.can_load_more_search(), None);
        app.backend.shutdown();
    }

    /// Rule 8 with no remote service in it, and rule 10 retired: the engine's word
    /// is the queue, even where it differs from what was just asked for.
    /// There is no second copy to keep, and nothing stale to ignore.
    #[test]
    fn the_engines_word_is_the_queue_even_where_it_differs_from_the_ask() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        app.local.track = Some(crate::engine::LocalTrack {
            uri: "sonic:track:a".into(),
            ..Default::default()
        });
        app.local.playback = Playback::Playing;
        app.handle_queue(snapshot(
            Some("sonic:track:a"),
            &["sonic:track:b"],
            &["sonic:track:ctx1"],
        ));
        app.apply(Action::ClearQueue, &ctx);
        let (_, next) = queue_uris(&app);
        assert_eq!(
            next,
            vec!["sonic:track:b", "sonic:track:ctx1"],
            "the panel waits for the engine rather than guessing at it"
        );
        app.apply(Action::Next, &ctx);
        let (current, _) = queue_uris(&app);
        assert_eq!(
            current.as_deref(),
            Some("sonic:track:a"),
            "and it does not move the playing row on its own either"
        );
    }

    fn picked(app: &App, page: &Page) -> Vec<usize> {
        app.picked_rows(page)
            .map(|rows| rows.iter().copied().collect())
            .unwrap_or_default()
    }

    /// A plain click selects one row; clicking it again clears selection.
    #[test]
    fn a_plain_click_picks_one_row_and_a_second_lets_it_go() {
        let mut app = test_app("pick-one");
        let page = Page::LikedSongs;
        app.pick_row(&page, "v", 3, RowPick::Only, 10);
        assert_eq!(picked(&app, &page), vec![3]);
        app.pick_row(&page, "v", 5, RowPick::Only, 10);
        assert_eq!(picked(&app, &page), vec![5], "the first one is dropped");
        app.pick_row(&page, "v", 5, RowPick::Only, 10);
        assert!(picked(&app, &page).is_empty(), "clicking it again lets go");
    }

    /// Ctrl-click toggles one row.
    #[test]
    fn ctrl_click_adds_and_removes_one_row() {
        let mut app = test_app("pick-toggle");
        let page = Page::LikedSongs;
        app.pick_row(&page, "v", 1, RowPick::Only, 10);
        app.pick_row(&page, "v", 4, RowPick::Toggle, 10);
        app.pick_row(&page, "v", 7, RowPick::Toggle, 10);
        assert_eq!(picked(&app, &page), vec![1, 4, 7]);
        app.pick_row(&page, "v", 4, RowPick::Toggle, 10);
        assert_eq!(
            picked(&app, &page),
            vec![1, 7],
            "the same click takes it out"
        );
    }

    /// Shift-click selects from the anchor without exceeding the list.
    #[test]
    fn shift_click_takes_the_run_back_to_the_anchor() {
        let mut app = test_app("pick-range");
        let page = Page::LikedSongs;
        app.pick_row(&page, "v", 2, RowPick::Only, 10);
        app.pick_row(&page, "v", 5, RowPick::Range, 10);
        assert_eq!(picked(&app, &page), vec![2, 3, 4, 5]);
        // Back the other way, from the same anchor.
        app.pick_row(&page, "v", 0, RowPick::Range, 10);
        assert_eq!(picked(&app, &page), vec![0, 1, 2]);
        // A list that has since shrunk cannot be reached past its end.
        app.pick_row(&page, "v", 9, RowPick::Range, 4);
        assert_eq!(picked(&app, &page), vec![2, 3]);
    }

    /// Shift-click without an anchor selects one row.
    #[test]
    fn shift_click_with_no_anchor_picks_one_row() {
        let mut app = test_app("pick-no-anchor");
        let page = Page::LikedSongs;
        app.pick_row(&page, "v", 6, RowPick::Range, 10);
        assert_eq!(picked(&app, &page), vec![6]);
    }

    /// Selection clears when sorting, filtering, or paging changes the rows.
    #[test]
    fn the_rows_let_go_when_the_list_moves_underneath() {
        let mut app = test_app("pick-stale");
        let page = Page::LikedSongs;
        app.pick_row(&page, "by-name|", 3, RowPick::Only, 10);
        app.keep_picked_rows_for(&page, "by-name|");
        assert_eq!(picked(&app, &page), vec![3], "the same list keeps them");
        app.keep_picked_rows_for(&page, "by-date|");
        assert!(picked(&app, &page).is_empty(), "a re-sort lets them go");
    }

    /// Selecting rows in another table replaces the current selection.
    #[test]
    fn picking_rows_on_another_page_replaces_the_first() {
        let mut app = test_app("pick-other-page");
        let liked = Page::LikedSongs;
        let album = Page::Album("a".to_string());
        app.pick_row(&liked, "v", 1, RowPick::Only, 10);
        app.pick_row(&album, "v", 2, RowPick::Only, 10);
        assert_eq!(picked(&app, &album), vec![2]);
        assert!(picked(&app, &liked).is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn system_theme_follows_desktop_but_fixed_choice_wins() {
        let mut app = test_app("system-theme");
        let ctx = egui::Context::default();
        app.settings.theme = ThemeChoice::System;
        ctx.set_theme(egui::ThemePreference::System);
        app.system_appearance = Some(crate::appearance::SystemAppearance::fixed(false));
        app.apply_theme(&ctx);
        assert_eq!(ctx.theme(), egui::Theme::Light);
        app.system_appearance = Some(crate::appearance::SystemAppearance::fixed(true));
        app.apply_theme(&ctx);
        assert_eq!(ctx.theme(), egui::Theme::Dark);
        app.settings.theme = ThemeChoice::Dark;
        ctx.set_theme(egui::ThemePreference::Dark);
        app.system_appearance = Some(crate::appearance::SystemAppearance::fixed(false));
        app.apply_theme(&ctx);
        assert_eq!(ctx.theme(), egui::Theme::Dark);
    }

    /// Follow system shows the chosen light palette in light mode and the
    /// dark one in dark mode, switching as the system does; a palette of
    /// the other base is refused, and a single palette still wins.
    #[test]
    fn follow_system_switches_between_the_chosen_light_and_dark_palettes() {
        let mut app = test_app("theme-pair");
        let ctx = egui::Context::default();
        app.settings.theme = ThemeChoice::System;
        let named = |filename: &str, mut palette: Palette, accent| {
            palette.accent = accent;
            theme::custom::CustomTheme {
                filename: filename.into(),
                palette,
            }
        };
        let latte = named("Latte.json", Palette::light(), egui::Color32::RED);
        let mocha = named("Mocha.json", Palette::dark(), egui::Color32::BLUE);
        app.custom_themes = theme::custom::Catalog::from_themes(vec![latte.clone(), mocha.clone()]);
        let pair = |dark, filename: Option<&str>| Action::SetPairTheme {
            dark,
            filename: filename.map(str::to_owned),
        };
        app.apply(pair(false, Some("Mocha.json")), &ctx);
        app.apply(pair(true, Some("Latte.json")), &ctx);
        app.apply(pair(true, Some("missing.json")), &ctx);
        assert!(
            app.settings.theme_pair.is_default(),
            "each side takes its own base"
        );
        app.apply(pair(false, Some("Latte.json")), &ctx);
        app.apply(pair(true, Some("Mocha.json")), &ctx);
        assert!(app.settings_dirty);
        assert_eq!(app.theme_preference(), egui::ThemePreference::System);

        let system = |app: &mut App, theme| {
            ctx.set_theme(egui::ThemePreference::System);
            ctx.options_mut(|options| options.fallback_theme = theme);
            #[cfg(target_os = "linux")]
            {
                app.system_appearance = Some(crate::appearance::SystemAppearance::fixed(
                    theme == egui::Theme::Dark,
                ));
            }
            app.apply_theme(&ctx);
        };
        system(&mut app, egui::Theme::Light);
        assert_eq!(ctx.theme(), egui::Theme::Light);
        assert_eq!(app.palette, latte.palette);
        system(&mut app, egui::Theme::Dark);
        assert_eq!(ctx.theme(), egui::Theme::Dark);
        assert_eq!(app.palette, mocha.palette);

        // Fastsonic's own Light for light mode again.
        app.apply(pair(false, None), &ctx);
        system(&mut app, egui::Theme::Light);
        assert_eq!(app.palette, Palette::light());
        assert_eq!(app.settings.theme_pair.filename(true), Some("Mocha.json"));

        // One palette for everything still wins over the pair, which comes
        // back with Follow system.
        app.apply(Action::SetCustomTheme("Latte.json".into()), &ctx);
        app.apply_theme(&ctx);
        assert_eq!(app.palette, latte.palette);
        app.apply(Action::SetTheme(ThemeChoice::System), &ctx);
        system(&mut app, egui::Theme::Dark);
        assert_eq!(app.palette, mocha.palette, "the pair comes back");
    }

    /// The light and dark palettes' files are read first, and an edited one
    /// shows its new colours; one that disappears keeps its last.
    #[test]
    fn a_listing_reads_the_pairs_files_and_takes_their_edits() {
        let mut app = test_app("theme-pair-listing");
        let ctx = egui::Context::default();
        let themes = app.dirs.themes_dir();
        std::fs::create_dir_all(&themes).unwrap();
        std::fs::write(
            themes.join("night.json"),
            r##"{"colors":{"accent":"#112233"}}"##,
        )
        .unwrap();
        app.settings.theme = ThemeChoice::System;
        app.load_custom_themes();
        wait_for_custom_themes(&mut app, &ctx);
        app.apply(
            Action::SetPairTheme {
                dark: true,
                filename: Some("night.json".into()),
            },
            &ctx,
        );
        let first = app.settings.palette_for(true).unwrap();
        assert_eq!(first.accent, egui::Color32::from_rgb(0x11, 0x22, 0x33));

        std::fs::write(
            themes.join("night.json"),
            r##"{"colors":{"accent":"#445566"}}"##,
        )
        .unwrap();
        app.settings_dirty = false;
        app.load_custom_themes();
        wait_for_custom_themes(&mut app, &ctx);
        assert!(app.settings_dirty, "the new colours are saved");
        let edited = app.settings.palette_for(true).unwrap();
        assert_eq!(edited.accent, egui::Color32::from_rgb(0x44, 0x55, 0x66));

        std::fs::remove_file(themes.join("night.json")).unwrap();
        app.load_custom_themes();
        wait_for_custom_themes(&mut app, &ctx);
        assert_eq!(app.settings.palette_for(true), Some(edited));
        assert!(
            app.custom_themes
                .pair_detail(&app.settings.theme_pair, true)
                .contains("no longer")
        );
        let _ = std::fs::remove_dir_all(themes);
    }

    fn wait_for_custom_themes(app: &mut App, ctx: &egui::Context) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while app.custom_themes.loading() {
            app.poll_custom_themes(ctx);
            assert!(Instant::now() < deadline, "the theme scan never ended");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// The chosen palette is cached in the settings, so the next start
    /// wears it from the first frame, and keeps wearing it when its file is
    /// deleted or broken, without the rest of the settings changing.
    #[test]
    fn a_chosen_palette_survives_a_restart_and_a_missing_or_broken_file() {
        let mut app = test_app("custom-theme-restart");
        app.backend.shutdown();
        let ctx = egui::Context::default();
        let directory = app.dirs.themes_dir();
        let file = directory.join("local.json");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(
            &file,
            br##"{"base":"light","colors":{"accent":"#8c3fa5"}}"##,
        )
        .unwrap();
        app.settings.theme = ThemeChoice::Dark;
        app.settings.audio_cache_mb = 777;
        app.settings.custom_theme = Some("local.json".into());
        assert!(
            !app.custom_themes.loading(),
            "building the app never reads the themes folder"
        );
        app.load_custom_themes();
        wait_for_custom_themes(&mut app, &ctx);
        app.apply_theme(&ctx);
        let mut expected = Palette::light();
        expected.accent = egui::Color32::from_rgb(0x8c, 0x3f, 0xa5);
        assert_eq!(app.palette, expected);
        app.save_settings();
        app.flush_files();
        let accepted = Settings::load(&app.dirs.settings_file());
        assert!(accepted.custom_theme_cache.is_some());

        for contents in [
            None,
            Some("{broken"),
            Some(r##"{"colors":{"accent":"#bad"}}"##),
        ] {
            match contents {
                Some(contents) => std::fs::write(&file, contents).unwrap(),
                None => std::fs::remove_file(&file).unwrap(),
            }
            let mut restored = App::new(
                &Waker::default(),
                app.dirs.clone(),
                Settings::load(&app.dirs.settings_file()),
                AppOptions {
                    media_controls: false,
                    tray: false,
                },
            );
            restored.backend.shutdown();
            assert_eq!(restored.palette, expected, "even the first frame");
            let ctx = egui::Context::default();
            restored.attach(&ctx);
            restored.apply_theme(&ctx);
            assert_eq!(ctx.theme(), egui::Theme::Light);
            assert_eq!(restored.palette, expected);
            restored.load_custom_themes();
            wait_for_custom_themes(&mut restored, &ctx);
            restored.apply_theme(&ctx);
            assert_eq!(restored.palette, expected);
            let detail = restored.custom_themes.detail(Some("local.json"));
            assert!(detail.contains("last colours stay"), "{detail}");
            restored.save_settings();
            restored.flush_files();
            assert_eq!(Settings::load(&restored.dirs.settings_file()), accepted);
        }
        std::fs::remove_dir_all(app.dirs.config.parent().unwrap()).unwrap();
    }

    /// Editing the chosen file and listing the folder again shows the new
    /// colours at once; a broken edit keeps the last ones.
    #[test]
    fn listing_again_takes_the_chosen_palettes_edits() {
        let mut app = test_app("custom-theme-reload");
        app.backend.shutdown();
        let ctx = egui::Context::default();
        let directory = app.dirs.themes_dir();
        let file = directory.join("mine.json");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(&file, br#"{"base":"dark"}"#).unwrap();
        app.settings.custom_theme = Some("mine.json".into());
        app.load_custom_themes();
        wait_for_custom_themes(&mut app, &ctx);
        app.apply_theme(&ctx);
        assert_eq!(app.palette, Palette::dark());
        for (contents, expected) in [
            (r#"{"base":"light"}"#, Palette::light()),
            ("broken", Palette::light()),
            (r#"{"base":"dark"}"#, Palette::dark()),
        ] {
            std::fs::write(&file, contents).unwrap();
            app.apply(Action::ReloadThemes, &ctx);
            wait_for_custom_themes(&mut app, &ctx);
            app.apply_theme(&ctx);
            assert_eq!(app.palette, expected, "{contents}");
            assert_eq!(app.settings.custom_theme.as_deref(), Some("mine.json"));
        }

        std::fs::write(directory.join("new.json"), "{}").unwrap();
        app.open(Page::Settings);
        assert!(app.custom_themes.loading(), "opening Settings lists again");
        wait_for_custom_themes(&mut app, &ctx);
        assert!(app.custom_themes.find("new.json").is_some());

        app.apply(Action::SetTheme(ThemeChoice::Light), &ctx);
        std::fs::write(&file, r#"{"base":"dark"}"#).unwrap();
        app.apply(Action::ReloadThemes, &ctx);
        wait_for_custom_themes(&mut app, &ctx);
        app.apply_theme(&ctx);
        assert_eq!(
            app.palette,
            Palette::light(),
            "listing again never chooses a palette file"
        );
        assert!(app.settings.custom_theme.is_none());
        std::fs::remove_dir_all(app.dirs.config.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_scan_does_not_hold_up_a_choice_or_bring_back_an_old_one() {
        let mut app = test_app("custom-theme-worker");
        app.backend.shutdown();
        let ctx = egui::Context::default();
        app.settings.custom_theme = Some("old.json".into());
        let (started, worker) = std::sync::mpsc::channel();
        let (finish, continue_load) = std::sync::mpsc::channel();
        app.custom_themes.load_test(move || {
            started.send(std::thread::current().id()).unwrap();
            continue_load.recv().unwrap();
            vec![theme::custom::CustomTheme {
                filename: "old.json".into(),
                palette: Palette::dark(),
            }]
        });
        assert_ne!(
            worker.recv_timeout(Duration::from_secs(3)).unwrap(),
            std::thread::current().id()
        );
        app.apply(Action::SetTheme(ThemeChoice::Light), &ctx);
        assert_eq!(app.palette, Palette::light());
        assert!(app.custom_themes.loading());
        finish.send(()).unwrap();
        wait_for_custom_themes(&mut app, &ctx);
        app.apply_theme(&ctx);
        assert_eq!(app.palette, Palette::light());
        assert!(app.custom_themes.find("old.json").is_some());
        assert!(app.settings.custom_theme.is_none());
        assert!(app.settings.custom_theme_cache.is_none());
    }

    #[test]
    fn a_palette_file_sets_egui_s_base_and_the_built_in_choices_stay() {
        let mut app = test_app("custom-theme");
        app.backend.shutdown();
        let ctx = egui::Context::default();
        app.settings.theme = ThemeChoice::System;
        let mut palette = Palette::light();
        palette.accent = egui::Color32::RED;
        app.custom_themes = theme::custom::Catalog::from_themes(vec![theme::custom::CustomTheme {
            filename: "local.json".into(),
            palette,
        }]);
        app.apply(Action::SetCustomTheme("local.json".into()), &ctx);
        assert_eq!(app.palette, palette);
        assert_eq!(
            app.settings.theme,
            ThemeChoice::System,
            "a palette file keeps the built-in choice underneath"
        );
        assert_eq!(ctx.theme(), egui::Theme::Light);
        assert!(!ctx.global_style().visuals.dark_mode);
        assert_eq!(ctx.global_style().visuals.panel_fill, palette.panel);
        let accepted = app.settings.clone();
        app.apply(Action::SetCustomTheme("missing.json".into()), &ctx);
        assert_eq!(
            app.settings, accepted,
            "a palette that was never read cannot replace usable colours"
        );
        app.apply(Action::SettingsChanged, &ctx);
        assert_eq!(
            ctx.theme(),
            egui::Theme::Light,
            "other settings keep the palette's base"
        );
        for choice in ThemeChoice::ALL {
            app.apply(Action::SetTheme(choice), &ctx);
            assert_eq!(app.settings.theme, choice);
            assert!(app.settings.custom_theme.is_none());
            assert!(app.settings.custom_theme_cache.is_none());
            if choice != ThemeChoice::System {
                assert_eq!(app.palette.dark, choice == ThemeChoice::Dark);
            }
        }
    }

    /// A glide goes on where it started: it ends when the pointer moves to
    /// another pane or out of the window, and outlasts the nudge of a hand.
    #[test]
    fn a_glide_ends_when_the_pointer_moves_away() {
        let from = egui::pos2(100.0, 100.0);
        for (event, glides) in [
            (egui::Event::PointerMoved(egui::pos2(103.0, 98.0)), true),
            (egui::Event::PointerMoved(egui::pos2(300.0, 100.0)), false),
            (egui::Event::PointerGone, false),
        ] {
            let mut app = test_app("touchpad-glide-pointer");
            let ctx = egui::Context::default();
            app.glide = Some(egui::vec2(0.0, -600.0));
            app.glide_at = Some(from);
            for events in [vec![egui::Event::PointerMoved(from)], vec![event.clone()]] {
                assert!(app.glide.is_some());
                let input = egui::RawInput {
                    events,
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| app.lock_scroll_axis(ui.ctx()));
                output.textures_delta.clear();
            }
            assert_eq!(app.glide.is_some(), glides, "{event:?}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn touchpad_rest_does_not_start_glide() {
        let mut app = test_app("touchpad-rest");
        let ctx = egui::Context::default();
        let frame = |app: &mut App, time: f64, phase: Option<egui::TouchPhase>, delta: f32| {
            let events = phase
                .map(|phase| egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, delta),
                    phase,
                    modifiers: egui::Modifiers::default(),
                })
                .into_iter()
                .collect();
            let mut output = ctx.run_ui(
                egui::RawInput {
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |_| app.lock_scroll_axis(&ctx),
            );
            output.textures_delta.clear();
        };
        frame(&mut app, 0.0, Some(egui::TouchPhase::Start), 20.0);
        frame(&mut app, 0.016, Some(egui::TouchPhase::Move), 20.0);
        frame(&mut app, 0.3, None, 0.0);
        assert!(app.glide.is_none());
        frame(&mut app, 1.0, Some(egui::TouchPhase::End), 0.0);
        assert!(app.glide.is_none());
    }

    /// Runs `lock_scroll_axis` for one frame of X11-style touchpad input,
    /// which never announces the fingers touching or lifting, optionally
    /// with a discarded first pass.
    #[cfg(target_os = "linux")]
    fn x11_touchpad_frame(
        ctx: &egui::Context,
        app: &mut App,
        time: f64,
        delta: f32,
        discard: bool,
    ) {
        let events = (delta != 0.0)
            .then(|| egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, delta),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::default(),
            })
            .into_iter()
            .collect();
        let mut output = ctx.run_ui(
            egui::RawInput {
                time: Some(time),
                events,
                ..Default::default()
            },
            |ui| {
                app.lock_scroll_axis(ui.ctx());
                if discard && ui.ctx().current_pass_index() == 0 {
                    ui.ctx().request_discard("test");
                }
            },
        );
        output.textures_delta.clear();
    }

    /// A frame that comes late, with no events yet, is not the fingers
    /// lifting: the gap is measured on the input clock, not the wall clock.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_slow_frame_is_not_taken_for_a_lift() {
        let mut app = test_app("touchpad-slow-frame");
        let ctx = egui::Context::default();
        let pointer = egui::pos2(100.0, 100.0);
        let over = egui::RawInput {
            time: Some(-0.016),
            events: vec![egui::Event::PointerMoved(pointer)],
            ..Default::default()
        };
        ctx.run_ui(over, |_| {}).textures_delta.clear();
        x11_touchpad_frame(&ctx, &mut app, 0.0, 20.0, false);
        x11_touchpad_frame(&ctx, &mut app, 0.016, 20.0, false);
        std::thread::sleep(Duration::from_millis(200));
        x11_touchpad_frame(&ctx, &mut app, 0.032, 0.0, false);
        assert!(app.glide.is_none(), "still scrolling, nothing glides");
        x11_touchpad_frame(&ctx, &mut app, 0.3, 0.0, false);
        assert!(app.glide.is_some(), "a quiet gap still lifts on X11");
        assert_eq!(app.glide_at, Some(pointer), "it glides where that is");
    }

    /// A discarded pass runs the frame again without its events; the glide
    /// moves on once per frame, not once per pass.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_discarded_pass_does_not_speed_up_the_glide() {
        let glide_after = |discard: bool| {
            let mut app = test_app(if discard {
                "touchpad-glide-discard"
            } else {
                "touchpad-glide-once"
            });
            let ctx = egui::Context::default();
            for (frame, delta) in [40.0, 40.0, 40.0].into_iter().enumerate() {
                x11_touchpad_frame(&ctx, &mut app, frame as f64 * 0.016, delta, false);
            }
            x11_touchpad_frame(&ctx, &mut app, 0.3, 0.0, false);
            assert!(app.glide.is_some(), "the lift starts a glide");
            x11_touchpad_frame(&ctx, &mut app, 0.316, 0.0, discard);
            app.glide.expect("still gliding").y
        };
        assert_eq!(glide_after(true), glide_after(false));
    }

    #[test]
    fn background_logic_schedules_pending_play_without_drawing() {
        let mut app = test_app("background-pending-play");
        app.pending_play_keys.push("song".into());
        let ctx = egui::Context::default();
        let delays = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = delays.clone();
        ctx.set_request_repaint_callback(move |info| seen.lock().unwrap().push(info.delay));
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| app.background_frame(&ctx));
        output.textures_delta.clear();
        assert!(
            delays
                .lock()
                .unwrap()
                .iter()
                .any(|delay| *delay <= Duration::from_millis(120))
        );
    }

    fn test_app(name: &str) -> App {
        let root =
            std::env::temp_dir().join(format!("fastsonic-{name}-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        App::new(
            &Waker::default(),
            AppDirs {
                config: root.join("config"),
                state: root.join("state"),
                cache: root.join("cache"),
            },
            Settings::default(),
            AppOptions {
                media_controls: false,
                tray: false,
            },
        )
    }

    /// Extra headers that do not read as headers are the form's to fix:
    /// nothing is sent, the box opens on the problem, and the password the
    /// user typed is still there to send once it is fixed.
    #[test]
    fn headers_that_do_not_read_stop_the_sign_in_at_the_form() {
        let mut app = test_app("sign-in-bad-headers");
        app.server = "https://music.example".into();
        app.server_user = "u".into();
        app.server_password = "hunter2".into();
        app.server_headers = "CF-Access-Client-Id: id\nthe-secret-on-its-own".into();
        app.sign_in();
        let AuthStatus::Failed(message) = &app.auth else {
            panic!("the sign-in went ahead: {:?}", app.auth);
        };
        assert!(message.contains("line 2"), "{message}");
        assert!(!message.contains("the-secret-on-its-own"), "{message}");
        assert!(app.server_headers_open);
        assert_eq!(app.server_password, "hunter2");

        // Readable headers are still refused on a plain-HTTP address, where
        // they would cross the network for anyone to read.
        app.server = "music.example".into();
        app.server_headers = "CF-Access-Client-Secret: s3cret".into();
        app.sign_in();
        assert!(
            matches!(&app.auth, AuthStatus::Failed(message) if message.contains("HTTPS")),
            "{:?}",
            app.auth
        );
        assert_eq!(app.server_password, "hunter2");
        app.backend.shutdown();
    }

    /// Signing out forgets the headers with the rest of the sign-in, so the
    /// next server typed in is not sent the last one's secret.
    #[test]
    fn signing_out_forgets_the_extra_headers() {
        let mut app = test_app("sign-out-headers");
        app.backend.set_offline(true);
        app.server_headers = "CF-Access-Client-Secret: s3cret".into();
        app.server_headers_open = true;
        app.actions.push(Action::SignOut);
        app.apply_actions(&egui::Context::default());
        assert!(app.server_headers.is_empty());
        assert!(!app.server_headers_open);
        app.backend.shutdown();
    }

    /// A window reopened from the tray draws with a new context, which
    /// must keep still too although the preference did not change.
    #[test]
    fn a_new_context_learns_the_wish_for_less_motion() {
        let mut app = test_app("reduced-motion-new-context");
        let tray = egui::Context::default();
        app.sync_motion(&tray);
        app.motion.set(true);
        crate::motion::apply(&tray, true);
        let window = egui::Context::default();
        theme::apply(&window, &Palette::dark());
        app.sync_motion(&window);
        assert!(crate::motion::reduced(&window));
        assert_eq!(window.global_style().animation_time, 0.0);
        app.backend.shutdown();
    }

    #[test]
    fn known_albums_include_those_songs_describe() {
        let mut app = test_app("known-track-albums");
        let album = |id: &str| Album {
            id: id.to_string(),
            ..Default::default()
        };
        let track = |album_id: &str| Track {
            album: Some(album(album_id)),
            ..Default::default()
        };
        app.library
            .liked
            .items
            .push(crate::api::models::SavedTrack {
                track: track("liked-album"),
                ..Default::default()
            });
        let mut page = PlaylistPage::default();
        page.items.items.push(crate::api::models::PlaylistItem {
            item: Some(PlayableItem::Track(track("playlist-album"))),
            ..Default::default()
        });
        app.playlist_pages.insert("playlist".to_string(), page);
        app.home.recently_played = Loadable::Loaded(vec![crate::api::models::PlayHistory {
            track: track("played-album"),
            played_at: None,
            context: None,
        }]);
        app.home.newest_albums = Loadable::Loaded(vec![album("shelf-album")]);

        for id in [
            "liked-album",
            "playlist-album",
            "played-album",
            "shelf-album",
        ] {
            assert_eq!(app.known_album(id).map(|album| album.id.as_str()), Some(id));
        }
        assert!(app.known_album("nowhere").is_none());
        app.backend.shutdown();
    }

    /// Demo mode is offline, but it reads cover art and its colours like
    /// the real app: the page header and the player bar take their tint.
    /// Anything else an offline backend reports is still dropped.
    #[test]
    fn an_offline_app_keeps_the_colours_read_from_cover_art() {
        let mut app = test_app("offline-accent");
        app.offline = true;
        let url = "https://picsum.photos/seed/offline-accent/64/64";
        app.handle_backend_events(vec![
            Event::Accent {
                url: url.into(),
                palette: Ok(vec![[200, 40, 40], [40, 40, 200]]),
            },
            Event::Error("from the server".into()),
        ]);
        assert_eq!(
            app.tint_for(Some(url)),
            Some(app.palette.tint_from_art([200, 40, 40]))
        );
        assert_eq!(
            app.art_palettes.get(url).map(Vec::as_slice),
            Some(&[[200, 40, 40], [40, 40, 200]][..])
        );
        assert!(app.toasts.is_empty(), "nothing else comes through");
        app.backend.shutdown();
    }

    /// A page asks for its cover's colour on every frame. A cover that has
    /// none is read once, not again on each of those frames.
    #[test]
    fn a_cover_without_a_colour_is_read_once() {
        let mut app = test_app("accent-once");
        let url = "http://127.0.0.1:9/grey";
        assert_eq!(app.tint_for(Some(url)), None);
        assert!(app.accent_pending.contains(url), "the first frame asks");
        app.handle_backend_events(vec![Event::Accent {
            url: url.into(),
            palette: Ok(Vec::new()),
        }]);
        assert_eq!(app.tint_for(Some(url)), None);
        assert!(!app.accent_pending.contains(url), "later frames do not");
        app.backend.shutdown();
    }

    /// A cover that could not be read, its bytes not decoding say, is asked
    /// for again after a pause, a few times at most, and once more when the
    /// system says the network is back.
    #[test]
    fn a_cover_that_could_not_be_read_is_asked_for_again_a_few_times() {
        let mut app = test_app("accent-retry");
        let ctx = egui::Context::default();
        let url = "http://127.0.0.1:9/offline";
        let mut reads = 0;
        for _ in 0..ACCENT_READS + 2 {
            app.tint_for(Some(url));
            if app.accent_pending.contains(url) {
                reads += 1;
                app.handle_backend_events(vec![Event::Accent {
                    url: url.into(),
                    palette: Err("the cover's bytes do not decode".into()),
                }]);
                app.tint_for(Some(url));
                assert!(!app.accent_pending.contains(url), "not at once");
                if reads < ACCENT_READS {
                    let wake = app
                        .next_accent_retry(Instant::now())
                        .expect("a frame comes for the next read");
                    assert!(wake <= ACCENT_RETRY * 2, "{wake:?}");
                }
            }
            if let Some(failed) = app.accent_failed.get_mut(url) {
                failed.retry_at = Instant::now() - Duration::from_millis(1);
            }
        }
        assert_eq!(reads, ACCENT_READS);
        assert_eq!(app.next_accent_retry(Instant::now()), None, "given up on");
        change_power(&app, |conditions| conditions.online = false);
        app.sync_power(&ctx);
        app.tint_for(Some(url));
        assert!(!app.accent_pending.contains(url), "still given up on");
        change_power(&app, |conditions| conditions.online = true);
        app.sync_power(&ctx);
        app.tint_for(Some(url));
        assert!(app.accent_pending.contains(url), "the network came back");
        app.backend.shutdown();
    }

    #[test]
    fn hovering_a_library_row_extracts_its_tint_only_when_art_tints() {
        let mut app = test_app("prepare-tint");
        let ctx = egui::Context::default();
        app.settings.accent_from_art = false;
        app.apply(Action::PrepareTint("sonic:art:64:al-1".into()), &ctx);
        assert!(app.accent_pending.is_empty());
        app.settings.accent_from_art = true;
        app.apply(Action::PrepareTint("sonic:art:64:al-1".into()), &ctx);
        assert!(app.accent_pending.contains("sonic:art:64:al-1"));
        app.backend.shutdown();
    }

    fn play(uri: &str, at: &str) -> crate::api::models::PlayHistory {
        crate::api::models::PlayHistory {
            track: crate::api::models::Track {
                uri: uri.to_string(),
                ..Default::default()
            },
            played_at: Some(at.to_string()),
            context: None,
        }
    }

    fn history(
        items: Vec<crate::api::models::PlayHistory>,
        before: Option<&str>,
    ) -> crate::api::models::CursorPage<crate::api::models::PlayHistory> {
        crate::api::models::CursorPage {
            items,
            cursors: Some(crate::api::models::Cursors {
                before: before.map(str::to_string),
                after: None,
            }),
            ..Default::default()
        }
    }

    /// Rule: the Recents tab is a history, so the same song played twice
    /// is two rows. Collapsing repeats would lose what the list is for.
    #[test]
    fn recents_keep_a_song_played_twice() {
        let mut app = test_app("recents-repeat");
        let page = history(
            vec![
                play("sonic:track:a", "2026-09-01T10:00:00Z"),
                play("sonic:track:a", "2026-09-01T09:00:00Z"),
                play("sonic:track:b", "2026-09-01T08:00:00Z"),
            ],
            Some("cursor-1"),
        );
        app.absorb_recents(page, 3);
        assert_eq!(app.recents.items.len(), 3, "both plays of a are kept");
    }

    /// Duplicate play records across page boundaries are removed.
    #[test]
    fn recents_drop_a_play_that_arrives_twice() {
        let mut app = test_app("recents-dedup");
        app.absorb_recents(
            history(
                vec![
                    play("sonic:track:a", "2026-09-01T10:00:00Z"),
                    play("sonic:track:b", "2026-09-01T09:00:00Z"),
                ],
                Some("cursor-1"),
            ),
            2,
        );
        app.absorb_recents(
            history(
                vec![
                    play("sonic:track:b", "2026-09-01T09:00:00Z"),
                    play("sonic:track:c", "2026-09-01T08:00:00Z"),
                ],
                Some("cursor-2"),
            ),
            2,
        );
        let uris: Vec<&str> = app
            .recents
            .items
            .iter()
            .map(|play| play.track.uri.as_str())
            .collect();
        assert_eq!(
            uris,
            vec!["sonic:track:a", "sonic:track:b", "sonic:track:c"]
        );
    }

    /// A short page ends history pagination, even with a cursor.
    #[test]
    fn a_short_page_ends_the_recents_list() {
        let mut app = test_app("recents-short");
        app.absorb_recents(
            history(
                vec![play("sonic:track:a", "2026-09-01T10:00:00Z")],
                Some("more"),
            ),
            50,
        );
        assert!(
            app.recents.complete,
            "a page of one against fifty is the end"
        );
        assert!(
            app.recents.after.is_none(),
            "and there is nothing to ask for"
        );
    }

    /// A full page with a cursor allows another history request.
    #[test]
    fn a_full_page_leaves_the_recents_list_open() {
        let mut app = test_app("recents-full");
        app.absorb_recents(
            history(
                vec![
                    play("sonic:track:a", "2026-09-01T10:00:00Z"),
                    play("sonic:track:b", "2026-09-01T09:00:00Z"),
                ],
                Some("cursor-1"),
            ),
            2,
        );
        assert!(!app.recents.complete);
        assert_eq!(app.recents.after.as_deref(), Some("cursor-1"));
    }

    /// Closing and reopening restores queue rows and their manual split.
    #[test]
    fn the_queue_comes_back_after_a_restart() {
        let root = std::env::temp_dir().join(format!(
            "fastsonic-queue-restart-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let dirs = AppDirs {
            config: root.join("config"),
            state: root.join("state"),
            cache: root.join("cache"),
        };
        let options = AppOptions {
            media_controls: false,
            tray: false,
        };
        let mut app = App::new(
            &Waker::default(),
            dirs.clone(),
            Settings::default(),
            options,
        );
        app.local_ready = true;
        app.resume_track = Some("sonic:track:a".into());
        app.manual_queue = vec!["sonic:track:b".into()];
        app.queue = loaded_queue("sonic:track:a", &["sonic:track:b", "sonic:track:ctx1"]);
        app.save_session();
        app.flush_files();

        let options = AppOptions {
            media_controls: false,
            tray: false,
        };
        let app = App::new(&Waker::default(), dirs, Settings::default(), options);
        let (_, next) = queue_uris(&app);
        assert_eq!(
            next,
            vec!["sonic:track:b", "sonic:track:ctx1"],
            "the queue is shown as it was left"
        );
        assert_eq!(
            app.queued_rows_len(),
            1,
            "the remembered hand-queued song keeps its own section"
        );
    }

    /// Rule 9, end to end: what the engine published is what the session
    /// file keeps, and what the session file keeps is what the resume asks
    /// the next engine for — the song, the position, the songs queued by
    /// hand, and the row the album was on underneath them.
    #[test]
    fn a_closed_session_comes_back_as_the_engine_left_it() {
        let root = std::env::temp_dir().join(format!(
            "fastsonic-session-restore-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let dirs = AppDirs {
            config: root.join("config"),
            state: root.join("state"),
            cache: root.join("cache"),
        };
        let options = AppOptions {
            media_controls: false,
            tray: false,
        };
        let mut app = App::new(
            &Waker::default(),
            dirs.clone(),
            Settings::default(),
            options,
        );
        app.local_ready = true;
        // A queued song playing over an album that has got as far as b.
        app.handle_queue(crate::engine::QueueSnapshot {
            current: Some(queue_row("sonic:track:q1")),
            queued: vec![queue_row("sonic:track:q2")],
            upcoming: vec![queue_row("sonic:track:c")],
            context_uri: Some("sonic:album:x".into()),
            context_at: Some("sonic:track:b".into()),
        });
        app.local.track = Some(crate::engine::LocalTrack {
            uri: "sonic:track:q1".into(),
            duration_ms: 300_000,
            ..Default::default()
        });
        app.local.playback = Playback::Playing;
        app.local.position_ms = 42_000;
        assert_eq!(
            app.playing_context_uri().as_deref(),
            Some("sonic:album:x"),
            "the album playing is the one the engine says it is playing"
        );
        app.save_session();
        app.flush_files();

        let options = AppOptions {
            media_controls: false,
            tray: false,
        };
        let mut app = App::new(&Waker::default(), dirs, Settings::default(), options);
        app.local_ready = true;
        app.local.connected = true;
        assert_eq!(app.resume_track.as_deref(), Some("sonic:track:q1"));
        assert_eq!(app.resume_context.as_deref(), Some("sonic:album:x"));
        assert_eq!(app.resume_context_track.as_deref(), Some("sonic:track:b"));
        assert_eq!(app.resume_queue, vec!["sonic:track:q2"]);
        assert_eq!(app.resume_position_ms, 42_000);
        let (current, next) = queue_uris(&app);
        assert_eq!(current, None, "nothing is playing until play is pressed");
        assert_eq!(
            next,
            vec!["sonic:track:q2", "sonic:track:c"],
            "the panel shows the queue it was closed with"
        );
        app.backend.asked();
        assert!(app.resume_last());
        let asked = app.backend.asked();
        let [PlayerCommand::Load(load)] = asked.as_slice() else {
            panic!("one load resumes the session: {asked:?}");
        };
        assert_eq!(load.context_uri.as_deref(), Some("sonic:album:x"));
        assert_eq!(load.offset_uri.as_deref(), Some("sonic:track:b"));
        assert_eq!(load.current.as_deref(), Some("sonic:track:q1"));
        assert_eq!(load.queued, vec!["sonic:track:q2"]);
        assert_eq!(load.position_ms, 42_000);
    }

    /// Rule 9 across an engine replacement: changing an audio setting
    /// hands the new engine the old one's queue, so the panel keeps
    /// drawing it rather than emptying and waiting to be told again.
    #[test]
    fn changing_an_audio_setting_keeps_the_queue_on_show() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        app.handle_queue(snapshot(
            Some("sonic:track:a"),
            &["sonic:track:q1"],
            &["sonic:track:b"],
        ));
        app.apply(Action::RestartEngine, &ctx);
        let (current, next) = queue_uris(&app);
        assert_eq!(current.as_deref(), Some("sonic:track:a"));
        assert_eq!(
            next,
            vec!["sonic:track:q1", "sonic:track:b"],
            "the queue survives the swap, because the engine carries it"
        );
        assert_eq!(app.queued_rows_len(), 1);
        assert!(
            app.can_clear_queue(),
            "and it is still a queue the engine can be asked to change"
        );
    }

    /// The album's row is only remembered when the engine's queue and the
    /// player agree on what is playing: a snapshot published for the track
    /// before this one would otherwise remember the album a row behind.
    #[test]
    fn a_stale_snapshot_does_not_move_the_remembered_album_row() {
        let mut app = headless_app();
        app.handle_queue(crate::engine::QueueSnapshot {
            current: Some(queue_row("sonic:track:a")),
            queued: Vec::new(),
            upcoming: vec![queue_row("sonic:track:b")],
            context_uri: Some("sonic:album:x".into()),
            context_at: Some("sonic:track:a".into()),
        });
        // The player has moved on; the queue has not been published yet.
        assert_eq!(app.context_row_under("sonic:track:b"), None);
        // Caught up, and the album's row is the song playing: nothing to
        // remember beyond the song itself.
        app.handle_queue(crate::engine::QueueSnapshot {
            current: Some(queue_row("sonic:track:b")),
            queued: Vec::new(),
            upcoming: Vec::new(),
            context_uri: Some("sonic:album:x".into()),
            context_at: Some("sonic:track:b".into()),
        });
        assert_eq!(app.context_row_under("sonic:track:b"), None);
        // A queued song playing over the album: both are remembered.
        app.handle_queue(crate::engine::QueueSnapshot {
            current: Some(queue_row("sonic:track:q1")),
            queued: Vec::new(),
            upcoming: Vec::new(),
            context_uri: Some("sonic:album:x".into()),
            context_at: Some("sonic:track:b".into()),
        });
        assert_eq!(
            app.context_row_under("sonic:track:q1").as_deref(),
            Some("sonic:track:b")
        );
    }

    /// The remembered song shown on a cold start is the session drawn, not
    /// a session played: saving again while it sits there must not read it
    /// back and lose the album it came out of.
    #[test]
    fn drawing_the_remembered_song_does_not_forget_its_album() {
        use crate::api::models::Track;
        let mut app = headless_app();
        app.resume_track = Some("sonic:track:abc".into());
        app.resume_context = Some("sonic:album:x".into());
        app.resume_context_track = Some("sonic:track:abc".into());
        app.track_cache.insert(
            "abc".into(),
            Track {
                id: Some("abc".into()),
                uri: "sonic:track:abc".into(),
                duration_ms: 264_000,
                ..Default::default()
            },
        );
        assert!(
            app.now_playing().is_some_and(|now| now.resuming),
            "the player bar draws the remembered song"
        );
        app.save_session();
        assert_eq!(
            app.resume_context.as_deref(),
            Some("sonic:album:x"),
            "the album survives a save while the preview is on show"
        );
        assert_eq!(app.resume_context_track.as_deref(), Some("sonic:track:abc"));
    }

    /// #1013: a paused song from a sorted playlist reports no context once
    /// the click's hold has passed, and closing keeps the playlist it plays
    /// from, so Play carries on through that playlist after a restart. A
    /// different song keeps no stale playlist.
    #[test]
    fn the_playing_playlist_survives_a_save_without_a_reported_context() {
        let paused_on = |uri: &str| LocalState {
            connected: true,
            playback: Playback::Paused,
            track: Some(crate::engine::LocalTrack {
                uri: uri.into(),
                duration_ms: 240_000,
                ..Default::default()
            }),
            position_ms: 5_000,
            ..Default::default()
        };
        let mut app = headless_app();
        app.local = paused_on("sonic:track:song");
        app.resume_context = Some("sonic:playlist:kept".into());
        app.resume_track = Some("sonic:track:song".into());
        app.assumed_context = Some(AssumedContext {
            uri: "sonic:playlist:kept".into(),
            shuffle: None,
            at: Instant::now() - ASSUMED_CONTEXT_HOLD - Duration::from_secs(1),
        });
        assert_eq!(app.playing_context_uri(), None, "nothing reports it");

        app.save_session();

        assert_eq!(app.resume_context.as_deref(), Some("sonic:playlist:kept"));
        assert_eq!(app.resume_position_ms, 5_000);
        app.backend.shutdown();

        let mut app = headless_app();
        app.local = paused_on("sonic:track:other");
        app.resume_context = Some("sonic:playlist:kept".into());
        app.resume_track = Some("sonic:track:song".into());
        app.save_session();
        assert_eq!(app.resume_context, None);
        app.backend.shutdown();
    }

    /// #1069: an artist's compilations have a category of their own, which
    /// asks the server for exactly those releases.
    #[test]
    fn compilations_load_under_their_own_discography_category() {
        let mut app = headless_app();
        let ctx = egui::Context::default();
        app.artist_pages
            .insert("art".into(), crate::model::ArtistPage::default());
        app.apply(
            Action::SetDiscographyFilter {
                artist_id: "art".into(),
                filter: DiscographyFilter::Compilations,
            },
            &ctx,
        );
        let page = &app.artist_pages["art"];
        assert_eq!(page.filter, DiscographyFilter::Compilations);
        assert!(page.albums["compilation"].loading);
        assert!(DiscographyFilter::ALL.contains(&DiscographyFilter::Compilations));
        app.backend.shutdown();
    }

    /// Saving the queue writes the playing song and every row after it,
    /// each song once, in playing order.
    #[test]
    fn saving_the_queue_writes_each_song_once_in_order() {
        let mut app = headless_app();
        app.local.track = Some(crate::engine::LocalTrack {
            uri: "sonic:track:a".into(),
            ..Default::default()
        });
        app.local.playback = Playback::Playing;
        app.queue = loaded_queue(
            "sonic:track:a",
            &[
                "sonic:track:b",
                "sonic:track:a",
                "sonic:track:b",
                "sonic:track:c",
            ],
        );
        assert_eq!(
            app.queue_playlist_uris(),
            vec!["sonic:track:a", "sonic:track:b", "sonic:track:c"],
            "the playing song leads and a repeat wrap adds nothing"
        );
    }

    /// A queue saved as a playlist is named after the day.
    #[test]
    fn a_saved_queue_is_named_after_the_day() {
        let app = headless_app();
        assert!(app.queue_playlist_name().starts_with("Queue "));
    }

    #[test]
    fn playing_from_names_the_context_and_its_page() {
        let mut app = headless_app();
        assert_eq!(app.playing_from(), None, "no context, no line");
        let assume = |app: &mut App, uri: &str| {
            app.assumed_context = Some(AssumedContext {
                uri: uri.into(),
                shuffle: None,
                at: Instant::now(),
            });
        };

        app.library.playlists = Loadable::Loaded(vec![crate::api::models::Playlist {
            id: "pl9".into(),
            uri: "sonic:playlist:pl9".into(),
            name: "Long Way Home".into(),
            ..Default::default()
        }]);
        assume(&mut app, "sonic:playlist:pl9");
        assert_eq!(
            app.playing_from(),
            Some(PlayingFrom {
                name: "Long Way Home".into(),
                page: Page::Playlist("pl9".into()),
            })
        );

        assume(&mut app, "sonic:album:unloaded");
        assert_eq!(
            app.playing_from(),
            Some(PlayingFrom {
                name: "Album".into(),
                page: Page::Album("unloaded".into()),
            })
        );

        assume(&mut app, COLLECTION_URI);
        assert_eq!(
            app.playing_from(),
            Some(PlayingFrom {
                name: "Liked Songs".into(),
                page: Page::LikedSongs,
            })
        );
    }

    /// Beside a classic skin MilkDrop opens in the frame, and only there;
    /// full screen hands it to the plain window until that leaves it.
    /// The way to full screen from a skin: the mini player's window goes,
    /// the main one comes, the lyrics take the screen with MilkDrop behind
    /// them, and leaving goes back to the same skin, not to a random pick.
    #[test]
    fn full_screen_from_a_skin_goes_there_and_back() {
        let ctx = egui::Context::default();
        let mut app = test_app("milkdrop-trip");
        app.settings.winamp_window = true;
        app.settings.milkdrop_open = true;
        app.settings.random_skin = true;
        app.settings.skin = Some("mine".into());
        app.actions.push(Action::MilkdropFullscreen);
        app.apply_actions(&ctx);
        assert!(!app.settings.winamp_window);
        assert!(app.skin_return);
        assert!(app.lyrics_after_switch);
        assert!(app.settings.milkdrop_open, "still open for the way back");
        assert!(!app.settings.lyrics_milkdrop, "the default is not changed");

        // The new window's first frame.
        app.switch_intent = false;
        app.lyrics_after_switch = false;
        app.actions.push(Action::SetLyricsFullscreen(true));
        app.apply_actions(&ctx);
        assert!(app.milkdrop_behind_lyrics());

        app.actions.push(Action::SetLyricsFullscreen(false));
        app.apply_actions(&ctx);
        assert!(app.settings.winamp_window, "back in the mini player");
        assert!(!app.skin_return);
        assert_eq!(app.settings.skin.as_deref(), Some("mine"));
        assert!(!app.milkdrop_backdrop, "and the art is the default again");
    }

    /// Quitting in the middle of the trip counts as having gone home.
    #[test]
    fn quitting_on_a_trip_from_a_skin_opens_the_mini_player_next() {
        let ctx = egui::Context::default();
        let mut app = test_app("milkdrop-trip-quit");
        app.settings.winamp_window = true;
        app.actions.push(Action::MilkdropFullscreen);
        app.apply_actions(&ctx);
        assert!(!app.settings.winamp_window);
        app.shutdown();
        assert!(app.settings.winamp_window);
    }

    /// A skin's pane, opened first, fetches the preset packs as MilkDrop's
    /// window does, so the first click on the art needs no visit elsewhere.
    #[cfg(feature = "milkdrop")]
    #[test]
    fn a_milkdrop_pane_opened_with_no_presets_fetches_them() {
        use crate::milkdrop::pane::Picture;
        let ctx = egui::Context::default();
        let mut app = test_app("pane-fetches-presets");
        app.answer_milkdrop(Picture::Waiting);
        app.sync_milkdrop_pane(&ctx);
        assert!(
            app.winamp.presets.downloading().is_none(),
            "nothing fetched for a pane nobody has seen"
        );
        let _ = app.milkdrop_picture(&ctx, [424.0, 140.0]);
        app.sync_milkdrop_pane(&ctx);
        assert!(app.winamp.presets.downloading().is_some());
        assert!(!app.settings.milkdrop_open, "and no window of its own");
        app.backend.shutdown();
    }

    /// One child at a time: the plain window waits out the backdrop, and its
    /// being open is not forgotten.
    #[cfg(feature = "milkdrop")]
    #[test]
    fn the_plain_milkdrop_window_steps_aside_for_the_backdrop() {
        let ctx = egui::Context::default();
        let mut app = test_app("milkdrop-one-child");
        app.settings.milkdrop_open = true;
        assert!(app.plain_milkdrop_wanted());
        app.lyrics_fullscreen = Some(false);
        assert!(app.plain_milkdrop_wanted(), "art behind the lyrics");
        app.actions.push(Action::ToggleLyricsMilkdrop);
        app.apply_actions(&ctx);
        assert!(!app.plain_milkdrop_wanted());
        assert!(app.settings.milkdrop_open);
        app.actions.push(Action::SetLyricsFullscreen(false));
        app.apply_actions(&ctx);
        assert!(app.plain_milkdrop_wanted(), "back with the backdrop gone");
    }

    /// In the main window the key flips the backdrop and it is remembered; a
    /// page opened from full screen ends a trip from a skin where it is.
    #[test]
    fn the_lyrics_backdrop_is_remembered_and_a_page_ends_the_trip() {
        let ctx = egui::Context::default();
        let mut app = test_app("milkdrop-backdrop");
        assert!(!app.milkdrop_backdrop, "art by default");
        app.actions.push(Action::SetLyricsFullscreen(true));
        app.actions.push(Action::ToggleLyricsMilkdrop);
        app.apply_actions(&ctx);
        assert!(app.milkdrop_behind_lyrics());
        assert!(app.settings.lyrics_milkdrop);
        app.actions.push(Action::SetLyricsFullscreen(false));
        app.apply_actions(&ctx);
        assert!(!app.milkdrop_behind_lyrics(), "only in full screen");
        assert!(app.settings.lyrics_milkdrop, "and kept for next time");

        app.settings.lyrics_milkdrop = false;
        app.milkdrop_backdrop = true;
        app.skin_return = true;
        app.lyrics_fullscreen = Some(false);
        app.actions.push(Action::Open(Page::Home));
        app.apply_actions(&ctx);
        assert!(
            !app.settings.winamp_window,
            "the page is in the main window"
        );
        assert!(!app.skin_return);
        assert!(!app.milkdrop_backdrop);
    }

    /// The deck is what a skin's sliders read back: a drag must not snap to
    /// the level from before it on the next tick.
    #[test]
    fn a_skin_s_drag_is_previewed_and_the_deck_shows_it() {
        use crate::skin::wmp::deck::Command;
        let mut app = test_app("skin-volume-drag");
        let deck = app.wmp_deck();
        let before = deck.volume;
        let dragged = before.wrapping_add(13) % 100;
        app.wmp_command(Command::PreviewVolume(dragged), &deck);
        assert_eq!(app.wmp_deck().volume, dragged);
        assert!(matches!(app.actions.last(), Some(Action::PreviewVolume(_))));
        app.wmp_command(Command::SetVolume(dragged), &deck);
        assert_eq!(app.volume_preview, None);
        assert!(matches!(app.actions.last(), Some(Action::SetVolume(_))));
    }

    #[test]
    fn milkdrop_opens_framed_beside_a_classic_skin() {
        let mut app = test_app("milkdrop-framed");
        app.settings.milkdrop_open = true;
        assert!(
            !app.milkdrop_framed(),
            "the main window keeps the plain one"
        );
        app.settings.winamp_window = true;
        assert!(app.milkdrop_framed());
        app.settings.winamp_window = false;
        assert!(
            !app.milkdrop_framed(),
            "the frame goes with the mini player"
        );
        app.settings.winamp_window = true;
        app.settings.milkdrop_open = false;
        assert!(!app.milkdrop_framed(), "and closed is closed");
    }

    /// A skin's next-visualisation button goes through the bars and the wave
    /// while no MilkDrop picture is on show.
    #[test]
    fn a_skins_effect_command_cycles_the_bars_without_a_picture() {
        let mut app = test_app("wmp-effect");
        app.wmp_command(
            crate::skin::wmp::deck::Command::Effect(1),
            &crate::skin::wmp::deck::Deck::default(),
        );
        assert!(matches!(app.actions.as_slice(), [Action::CycleVisualiser]));
    }

    /// MilkDrop playback keys produce the same actions as the main window.
    #[cfg(feature = "milkdrop")]
    #[test]
    fn the_milkdrop_window_drives_playback() {
        let mut app = headless_app();
        app.local.track = Some(crate::engine::LocalTrack {
            uri: "sonic:track:a".into(),
            ..Default::default()
        });
        app.local.playback = Playback::Playing;

        for command in [
            "play-pause",
            "next",
            "previous",
            "mute",
            "save-toggle",
            "shuffle",
            "volume-up",
            "volume-down",
        ] {
            app.actions.clear();
            app.milkdrop_command(command);
            assert_eq!(
                app.actions.len(),
                1,
                "{command} asks the player for one thing"
            );
        }

        app.actions.clear();
        app.milkdrop_command("save-toggle");
        assert!(matches!(
            app.actions.first(),
            Some(Action::ToggleSaved(uri)) if uri == "sonic:track:a"
        ));
        app.actions.clear();
        app.milkdrop_command("next");
        assert!(matches!(app.actions.first(), Some(Action::Next)));
        app.actions.clear();
        app.milkdrop_command("volume-down");
        assert!(matches!(app.actions.first(), Some(Action::VolumeBy(-5))));

        // Ignore unknown commands.
        app.actions.clear();
        app.milkdrop_command("teleport");
        assert!(app.actions.is_empty());
    }

    /// The first reported screen rate sets the default FPS, but later reports
    /// do not override a configured value.
    #[cfg(feature = "milkdrop")]
    #[test]
    fn the_frame_rate_matches_the_screen_the_first_time_it_is_known() {
        let mut app = headless_app();
        assert_eq!(app.settings.milkdrop_screen_hz, 0, "no screen has spoken");
        assert_eq!(app.settings.milkdrop_fps, crate::milkdrop::DEFAULT_FPS);

        app.learn_screen_hz(1);
        assert_eq!(
            app.settings.milkdrop_screen_hz, 0,
            "Windows's hardware default is no rate"
        );
        assert_eq!(app.settings.milkdrop_fps, crate::milkdrop::DEFAULT_FPS);

        app.learn_screen_hz(144);
        assert_eq!(app.settings.milkdrop_screen_hz, 144);
        assert_eq!(app.settings.milkdrop_fps, 144, "smooth without being asked");

        // Keep the configured FPS when the screen changes.
        app.settings.milkdrop_fps = 30;
        app.learn_screen_hz(60);
        assert_eq!(
            app.settings.milkdrop_screen_hz, 60,
            "the new screen is noted"
        );
        assert_eq!(app.settings.milkdrop_fps, 30, "their number stands");
    }

    /// The visualizers' dial offers the rate of the screen showing the main
    /// window, MilkDrop's until that screen has said, and none before
    /// either has.
    #[test]
    fn the_visualizer_dial_offers_the_main_windows_screen() {
        let mut app = headless_app();
        assert_eq!(app.visualiser_screen_hz(), 0, "no screen has said");
        app.settings.milkdrop_screen_hz = 144;
        assert_eq!(app.visualiser_screen_hz(), 144, "MilkDrop's meanwhile");
        app.screen_hz = 165;
        assert_eq!(app.visualiser_screen_hz(), 165, "the window's own");
        app.screen_hz = 0;
        assert_eq!(app.visualiser_screen_hz(), 144, "an unusable answer");
    }

    /// A fresh app with state directories of its own.
    ///
    /// One directory per app, not one per test run: an app writes its
    /// session when it is asked to save, and a shared directory would hand
    /// that session to whichever test built the next one — which is a
    /// remembered track, a queue and a resume point appearing in a test
    /// that never set them.
    /// A window in the Dock is drawn no frames, so the one frame a Show
    /// request buys has to be the frame that brings it back. Focus alone
    /// leaves it down there, and nothing asks again.
    #[test]
    fn showing_a_minimized_window_restores_it_before_focusing_it() {
        // #given a window exists, minimized rather than closed
        let mut app = headless_app();
        let ctx = egui::Context::default();
        assert!(!app.window_hidden, "a window this app still owns");

        // #when something asks for the window: the Dock, the tray, or
        // `fastpotify show`
        let mut output = ctx.run_ui(Default::default(), |ui| {
            app.apply(Action::ShowWindow, ui.ctx());
        });
        output.textures_delta.clear();

        // #then
        let commands = &output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .expect("the root viewport")
            .commands;
        assert!(
            commands.contains(&egui::ViewportCommand::Minimized(false)),
            "asked to show, but never asked to come out of the Dock: {commands:?}"
        );
        assert!(
            commands.contains(&egui::ViewportCommand::Focus),
            "restored but left behind whatever is in front of it: {commands:?}"
        );
    }

    /// The media controls are handed a downloaded file, never a URL: macOS
    /// loads cover art itself and dereferences a failed load without
    /// checking it, so a URL that does not answer aborts the process. The
    /// sync runs every frame, so the answer is remembered -- which means
    /// emptying the cache has to forget it, or the path outlives the file.
    #[test]
    fn the_media_controls_only_hear_about_artwork_that_exists() {
        // #given
        let mut app = headless_app();
        let ctx = egui::Context::default();
        let url = "sonic:art:640:album-1";
        let file = app.dirs.cache.join("art").join("0badc0de");
        std::fs::create_dir_all(file.parent().expect("a parent")).expect("the art cache");
        std::fs::write(&file, b"jpeg-ish").expect("a cached file");

        // #then nothing has been downloaded for this song yet, and the miss
        // starts the download
        assert_eq!(app.media_art_file(&ctx, url), None);
        assert!(
            !app.backend.art().prefetch(&ctx, url),
            "the miss should have started the download"
        );

        // #when the cache holds it, that file is what the controls are told
        app.media_art = Some((url.to_owned(), file.clone()));
        assert_eq!(app.media_art_file(&ctx, url), Some(file.clone()));

        // #then another song is not covered by what is remembered
        assert_eq!(app.media_art_file(&ctx, "sonic:art:640:album-2"), None);

        // #when the artwork cache is emptied, the remembered path goes too
        app.actions.push(Action::ClearArtCache);
        app.apply_actions(&ctx);
        assert_eq!(app.media_art, None, "a path into a deleted cache");

        let _ = std::fs::remove_file(&file);
    }

    /// Emptying the artwork cache has to let the cover come back: what the
    /// loader remembers of deleted files goes too, or the playing song stays
    /// coverless in the media controls until the track changes.
    #[test]
    fn clearing_the_artwork_cache_lets_the_cover_come_back() {
        let mut app = headless_app();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        let url = "sonic:art:640:album-cleared";
        assert!(app.backend.art().prefetch(&ctx, url), "the first request");
        app.actions.push(Action::ClearArtCache);
        app.apply_actions(&ctx);
        assert!(
            app.backend.art().prefetch(&ctx, url),
            "the loader still remembers artwork that has been deleted"
        );
    }

    #[test]
    fn lyrics_fullscreen_restores_the_previous_window_mode() {
        for was_fullscreen in [false, true] {
            let mut app = headless_app();
            let ctx = egui::Context::default();
            let mut input = egui::RawInput::default();
            input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .fullscreen = Some(was_fullscreen);
            let mut output = ctx.run_ui(input, |ui| {
                app.apply(Action::SetLyricsFullscreen(true), ui.ctx());
                assert!(app.show_lyrics_panel);
                assert_eq!(app.lyrics_fullscreen, Some(was_fullscreen));
                app.apply(Action::SetLyricsFullscreen(false), ui.ctx());
                assert_eq!(app.lyrics_fullscreen, None);
            });
            output.textures_delta.clear();
            let commands: Vec<_> = output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .filter_map(|command| match command {
                    egui::ViewportCommand::Fullscreen(value) => Some(*value),
                    _ => None,
                })
                .collect();
            assert_eq!(commands, vec![true, was_fullscreen]);
            app.backend.shutdown();
        }
    }

    #[test]
    fn closing_lyrics_leaves_fullscreen() {
        let mut app = headless_app();
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            app.apply(Action::SetLyricsFullscreen(true), ui.ctx());
            app.apply(Action::ToggleLyricsPanel, ui.ctx());
        });
        output.textures_delta.clear();
        assert!(!app.show_lyrics_panel);
        assert_eq!(app.lyrics_fullscreen, None);
        assert!(
            output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .contains(&egui::ViewportCommand::Fullscreen(false))
        );
        app.backend.shutdown();
    }

    /// Dock menu picks wait in their own queue, which the application reads
    /// with or without a window, and never in the menu bar's, which only a
    /// window reads. A pick in the tray would otherwise wait for a window.
    #[cfg(target_os = "macos")]
    #[test]
    fn dock_menu_picks_become_playback_actions_without_a_window() {
        use crate::mac_menu::{self, MenuCommand};
        let mut app = headless_app();
        let _ = mac_menu::drain_dock_commands();
        mac_menu::push_dock_command(MenuCommand::PlayPause);
        mac_menu::push_dock_command(MenuCommand::Next);
        mac_menu::push_dock_command(MenuCommand::Previous);
        assert!(mac_menu::drain_commands().is_empty());
        app.actions.clear();
        app.handle_dock_menu();
        assert!(matches!(
            app.actions.as_slice(),
            [Action::TogglePlay, Action::Next, Action::Previous]
        ));
        assert!(mac_menu::drain_dock_commands().is_empty());
        app.backend.shutdown();
    }

    /// Every click on the notch's card is the action the player bar's own
    /// control sends, in the order they were made.
    #[test]
    fn notch_clicks_become_the_player_bars_actions() {
        use crate::notch::NotchCommand;
        let mut app = headless_app();
        app.notch.push(NotchCommand::PlayPause);
        app.notch.push(NotchCommand::Next);
        app.notch
            .push(NotchCommand::ToggleSaved("sonic:track:a".into()));
        app.notch.push(NotchCommand::ShowWindow);
        app.actions.clear();
        app.handle_notch_commands();
        assert!(matches!(
            app.actions.as_slice(),
            [
                Action::TogglePlay,
                Action::Next,
                Action::ToggleSaved(uri),
                Action::ShowWindow,
            ] if uri == "sonic:track:a"
        ));
        assert!(app.notch.drain().is_empty());
        app.backend.shutdown();
    }

    /// Closed to the tray there is no window to draw a frame, only the
    /// background pass, and it reads the card's clicks: a click on the card
    /// asks the outer loop for the window back.
    #[test]
    fn a_notch_click_is_answered_from_the_tray() {
        use crate::notch::NotchCommand;
        let mut app = headless_app();
        app.window_gone();
        app.notch.push(NotchCommand::ShowWindow);
        app.background_frame(&egui::Context::default());
        assert!(app.notch.drain().is_empty());
        assert!(app.wants_show, "the window is asked back");
        app.backend.shutdown();
    }

    /// The player bar menu offers removal only while the playing track
    /// comes from a playlist the account may edit.
    #[test]
    fn player_bar_menu_knows_its_editable_playlist() {
        let mut app = headless_app();
        app.user = Some(User {
            id: "me".into(),
            ..User::default()
        });
        let playlist =
            |id: &str, owner: &str, snapshot: Option<&str>| crate::api::models::Playlist {
                id: id.into(),
                name: id.into(),
                uri: format!("sonic:playlist:{id}"),
                owner: crate::api::models::Owner {
                    id: Some(owner.into()),
                    ..Default::default()
                },
                snapshot_id: snapshot.map(Into::into),
                ..crate::api::models::Playlist::default()
            };
        app.library.playlists = Loadable::Loaded(vec![
            playlist("mine", "me", Some("snap1")),
            playlist("theirs", "friend", None),
        ]);
        app.playlist_pages.insert(
            "paged".into(),
            PlaylistPage {
                playlist: Loadable::Loaded(playlist("paged", "me", Some("snap9"))),
                ..Default::default()
            },
        );
        let assume = |app: &mut App, uri: &str| {
            app.assumed_context = Some(AssumedContext {
                uri: uri.into(),
                shuffle: None,
                at: Instant::now(),
            });
        };

        assume(&mut app, "sonic:playlist:mine");
        assert_eq!(
            app.editable_context_playlist(),
            Some(RowContext::Context {
                uri: "sonic:playlist:mine".into(),
                editable_playlist: Some(("mine".into(), Some("snap1".into()))),
            })
        );

        // A playlist known only by its open page still counts.
        assume(&mut app, "sonic:playlist:paged");
        assert_eq!(
            app.editable_context_playlist(),
            Some(RowContext::Context {
                uri: "sonic:playlist:paged".into(),
                editable_playlist: Some(("paged".into(), Some("snap9".into()))),
            })
        );

        for uri in [
            "sonic:playlist:theirs",
            "sonic:album:alb1",
            COLLECTION_URI,
            "sonic:playlist:unloaded",
        ] {
            assume(&mut app, uri);
            assert_eq!(app.editable_context_playlist(), None, "{uri}");
        }
        app.assumed_context = None;
        assert_eq!(app.editable_context_playlist(), None, "no context");
        app.backend.shutdown();
    }

    /// The title bar choice is saved and, because decorations are fixed when
    /// a window is created, replaces only the main window's native window.
    /// The mini player picks it up the next time the main window opens.
    #[test]
    fn choosing_the_custom_title_bar_recreates_only_the_main_window() {
        let mut app = headless_app();
        let ctx = egui::Context::default();
        app.apply(Action::SetCustomTitlebar(true), &ctx);
        assert!(app.settings.custom_titlebar);
        assert!(app.switch_intent, "the main window is replaced");
        assert_eq!(
            crate::window::custom_titlebar(),
            cfg!(any(windows, target_os = "linux"))
        );

        app.switch_intent = false;
        app.apply(Action::SetCustomTitlebar(true), &ctx);
        assert!(!app.switch_intent, "an unchanged choice keeps the window");

        app.settings.winamp_window = true;
        app.apply(Action::SetCustomTitlebar(false), &ctx);
        assert!(!app.settings.custom_titlebar);
        assert!(!app.switch_intent, "the mini player is not the main window");
        assert!(!crate::window::custom_titlebar());
        app.backend.shutdown();
    }

    #[test]
    fn a_closing_main_window_never_takes_the_mini_players_size() {
        let mut app = headless_app();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        app.actions.push(Action::ToggleWinampWindow);
        app.apply_actions(&ctx);
        assert!(app.switch_intent && app.settings.winamp_window);

        // Native close events may leave another UI frame to draw. It still
        // belongs to the main window, whose geometry eframe will save.
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| app.frame_ui(ui));
        output.textures_delta.clear();
        let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
        assert!(
            !commands.iter().any(|command| matches!(
                command,
                egui::ViewportCommand::InnerSize(_)
                    | egui::ViewportCommand::MinInnerSize(_)
                    | egui::ViewportCommand::MaxInnerSize(_)
                    | egui::ViewportCommand::Maximized(_)
            )),
            "the retiring main window must keep its geometry: {commands:?}"
        );
        app.backend.shutdown();
    }

    /// A reload of the playlists, after following or editing one, asks
    /// from the top; an answer to the load before it must not replace the
    /// newer list. Signing out keeps the count going, so a page the old
    /// account asked for stays out of the next account's lists.
    #[test]
    fn library_answers_to_an_earlier_load_or_account_are_ignored() {
        use crate::api::models::Page as ApiPage;
        let mut app = headless_app();
        let playlist = |id: &str| crate::api::models::Playlist {
            id: id.into(),
            uri: format!("sonic:playlist:{id}"),
            ..crate::api::models::Playlist::default()
        };
        fn page<T>(items: Vec<T>) -> ApiPage<T> {
            ApiPage {
                total: items.len() as u32,
                items,
                limit: 0,
                offset: 0,
                next: None,
            }
        }
        app.load_playlists();
        let earlier = app.library.playlists_generation;
        app.library.playlists = Loadable::NotLoaded;
        app.load_playlists();
        app.handle_api(ApiResponse::MyPlaylists {
            offset: 0,
            generation: app.library.playlists_generation,
            result: Ok(page(vec![playlist("new")])),
        });
        app.handle_api(ApiResponse::MyPlaylists {
            offset: 0,
            generation: earlier,
            result: Ok(page(vec![playlist("old")])),
        });
        let ids: Vec<&str> = app
            .library
            .playlists
            .get()
            .unwrap()
            .iter()
            .map(|playlist| playlist.id.as_str())
            .collect();
        assert_eq!(ids, ["new"], "the earlier load's answer is stale");

        let account = app.library.generation;
        app.reset_data();
        assert!(app.library.generation > account);
        app.handle_api(ApiResponse::SavedAlbums {
            offset: 0,
            generation: account,
            result: Ok(page(vec![crate::api::models::SavedAlbum::default()])),
        });
        assert!(
            app.library.albums.items.is_empty(),
            "the old account's page"
        );
        app.backend.shutdown();
    }

    /// A window size saved below the minimum is not restored, so the window
    /// opens at its default size; one the window can have is.
    #[test]
    fn a_saved_window_below_its_minimum_opens_at_the_default_size() {
        for (saved, restored) in [
            ([64.0, 64.0], false),
            ([700.0, 500.0], false),
            ([1240.0, 800.0], true),
        ] {
            let mut app = headless_app();
            app.session_window_size = Some(saved);
            let (_, commands) = open_main_window(&mut app, ORDINARY);
            let resized = commands.contains(&egui::ViewportCommand::InnerSize(egui::vec2(
                saved[0], saved[1],
            )));
            assert_eq!(resized, restored, "{saved:?}");
            app.backend.shutdown();
        }
    }

    use crate::settings::WindowMode;

    /// Opens a main window as eframe does from the mode it `restored`, and
    /// returns the mode it opens in and what its first pass asks of it.
    fn open_main_window(
        app: &mut App,
        restored: WindowMode,
    ) -> (WindowMode, Vec<egui::ViewportCommand>) {
        let mut window = egui::ViewportBuilder::default()
            .with_fullscreen(restored.fullscreen)
            .with_maximized(restored.maximized);
        if let Some(settle) = app.opening_mode() {
            window = settle(window);
        }
        let ctx = egui::Context::default();
        app.attach(&ctx);
        let mut input = egui::RawInput::default();
        let info = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
        info.fullscreen = window.fullscreen;
        info.maximized = window.maximized;
        let mut output = ctx.run_ui(input, |ui| app.restore_geometry(ui.ctx()));
        output.textures_delta.clear();
        let opened = WindowMode {
            fullscreen: window.fullscreen == Some(true),
            maximized: window.maximized == Some(true),
        };
        let first_pass = output.viewport_output.remove(&egui::ViewportId::ROOT);
        (opened, first_pass.expect("the root viewport").commands)
    }

    const ORDINARY: WindowMode = WindowMode {
        fullscreen: false,
        maximized: false,
    };
    const MAXIMIZED: WindowMode = WindowMode {
        fullscreen: false,
        maximized: true,
    };
    const FULL_SCREEN: WindowMode = WindowMode {
        fullscreen: true,
        maximized: false,
    };

    /// A window left maximized or full screen comes back that way, instead of
    /// being restored down by the session's size and position.
    #[test]
    fn a_window_that_fills_the_screen_keeps_its_state_over_the_session_geometry() {
        // Away from macOS a restored full screen with no fullscreen lyrics
        // behind it is left instead; see
        // a_window_closed_in_fullscreen_lyrics_returns_to_its_previous_mode.
        let cases: &[WindowMode] = if STARTS_WINDOWED {
            &[MAXIMIZED]
        } else {
            &[MAXIMIZED, FULL_SCREEN]
        };
        for &restored in cases {
            let mut app = headless_app();
            app.session_window_size = Some([1024.0, 768.0]);
            app.session_window_pos = Some([100.0, 150.0]);
            let (opened, commands) = open_main_window(&mut app, restored);
            assert_eq!(opened, restored);
            assert!(
                !commands.iter().any(|command| matches!(
                    command,
                    egui::ViewportCommand::InnerSize(_) | egui::ViewportCommand::OuterPosition(_)
                )),
                "{restored:?} is neither resized nor moved: {commands:?}"
            );
            app.backend.shutdown();
        }
    }

    /// Closing the app in fullscreen lyrics leaves eframe to restore the
    /// window full screen without them, and on Windows nothing else could
    /// leave it. The next start opens it in the mode the lyrics came from.
    #[test]
    fn a_window_closed_in_fullscreen_lyrics_returns_to_its_previous_mode() {
        for (left, expected) in [
            (Some(ORDINARY), ORDINARY),
            (Some(MAXIMIZED), MAXIMIZED),
            (Some(FULL_SCREEN), FULL_SCREEN),
            // Nothing remembered: only macOS keeps the restored state.
            (
                None,
                if STARTS_WINDOWED {
                    ORDINARY
                } else {
                    FULL_SCREEN
                },
            ),
        ] {
            let mut app = headless_app();
            app.session_window_size = Some([1024.0, 768.0]);
            app.session_lyrics_fullscreen_from = left;
            let (opened, commands) = open_main_window(&mut app, FULL_SCREEN);
            assert_eq!(opened, expected, "{left:?}");
            assert_eq!(
                commands
                    .iter()
                    .any(|command| matches!(command, egui::ViewportCommand::InnerSize(_))),
                expected == ORDINARY,
                "{left:?}: an ordinary window takes the session's size back"
            );
            assert_eq!(app.session_lyrics_fullscreen_from, None);
            app.backend.shutdown();
        }
    }

    /// Fullscreen lyrics still on in a window back from the tray keep the
    /// full screen eframe restores for them. A window eframe restores in any
    /// other mode is not touched, and the mini player leaves the mode for
    /// the main window that comes after it.
    #[test]
    fn only_a_main_window_without_its_lyrics_leaves_full_screen() {
        let mut app = headless_app();
        app.lyrics_fullscreen = Some(false);
        assert_eq!(open_main_window(&mut app, FULL_SCREEN).0, FULL_SCREEN);
        app.lyrics_fullscreen = None;

        app.session_lyrics_fullscreen_from = Some(MAXIMIZED);
        assert_eq!(open_main_window(&mut app, ORDINARY).0, ORDINARY);

        app.session_lyrics_fullscreen_from = Some(MAXIMIZED);
        app.settings.winamp_window = true;
        assert!(app.opening_mode().is_none());
        app.settings.winamp_window = false;
        assert_eq!(open_main_window(&mut app, FULL_SCREEN).0, MAXIMIZED);
        app.backend.shutdown();
    }

    /// The session remembers fullscreen lyrics and the mode they left, and a
    /// session file from before the field existed still loads.
    #[test]
    fn the_session_remembers_the_mode_fullscreen_lyrics_left() {
        let mut app = test_app("lyrics-fullscreen-session");
        app.lyrics_fullscreen = Some(false);
        app.lyrics_restore_maximized = true;
        app.save_session();
        app.flush_files();
        let session = SessionState::load(&app.dirs.session_file());
        assert_eq!(
            session.lyrics_fullscreen_from,
            Some(crate::settings::WindowMode {
                fullscreen: false,
                maximized: true,
            })
        );

        app.lyrics_fullscreen = None;
        app.save_session();
        app.flush_files();
        let text = std::fs::read_to_string(app.dirs.session_file()).unwrap();
        assert!(!text.contains("lyrics_fullscreen_from"));
        assert_eq!(
            SessionState::load(&app.dirs.session_file()).lyrics_fullscreen_from,
            None
        );
        app.backend.shutdown();
        let _ = std::fs::remove_dir_all(app.dirs.config.parent().unwrap());
    }

    /// The zoom belongs to the main window: a pass without a window, as in
    /// the tray, or in the mini player at its own scale, neither applies
    /// the saved zoom nor saves its own 1 over it.
    #[test]
    fn only_the_main_window_applies_and_saves_the_zoom() {
        for (hidden, mini, applied) in [(false, false, 1.5), (true, false, 1.0), (false, true, 1.0)]
        {
            let mut app = headless_app();
            app.settings.check_for_updates = false;
            app.settings.zoom = 1.5;
            app.window_hidden = hidden;
            app.settings.winamp_window = mini;
            let ctx = egui::Context::default();
            for _ in 0..2 {
                let mut output = ctx.run_ui(Default::default(), |ui| app.tick(ui.ctx()));
                output.textures_delta.clear();
            }
            assert_eq!(app.settings.zoom, 1.5, "hidden {hidden}, mini {mini}");
            assert_eq!(ctx.zoom_factor(), applied, "hidden {hidden}, mini {mini}");
            app.backend.shutdown();
        }
    }

    /// No tray, or closing set to quit: a start in the tray opens the
    /// window, since nothing could bring a hidden one back.
    #[test]
    fn a_hidden_start_without_a_way_back_opens_the_window() {
        let mut app = headless_app();
        assert!(app.tray.is_none());
        assert!(!app.start_hidden());
        assert!(!app.window_hidden);
        assert!(!app.starts_hidden());
        app.backend.shutdown();
    }

    /// A tray no panel shows yet may only be early at login; with none by
    /// the deadline the window opens, since nothing could bring it back.
    #[test]
    fn a_hidden_start_waits_for_a_panel_then_shows_the_window() {
        let mut app = headless_app();
        let started = Instant::now();
        app.tray_wait = Some(started + TRAY_WAIT);
        app.check_tray_wait(started + Duration::from_secs(5), false);
        assert!(!app.wants_show, "still early");
        app.check_tray_wait(started + TRAY_WAIT, false);
        assert!(app.wants_show, "no panel came");
        assert_eq!(app.tray_wait, None);

        app.wants_show = false;
        app.tray_wait = Some(started + TRAY_WAIT);
        app.check_tray_wait(started + Duration::from_secs(5), true);
        assert_eq!(app.tray_wait, None, "a panel shows the item");
        app.check_tray_wait(started + TRAY_WAIT, false);
        assert!(!app.wants_show);
        app.backend.shutdown();
    }

    /// A pick shows at once; a refusal (the Flatpak portal, a missing
    /// agent) puts back what the system has and says so. A run that does
    /// not use the real registration never sends it anything.
    #[test]
    fn a_failed_start_with_computer_shows_the_systems_state_again() {
        use crate::autostart::{Request, Start, State};
        let mut app = headless_app();
        let ctx = egui::Context::default();
        app.autostart.state = Some(State::Off);
        app.apply(Action::SetStartWithComputer(Some(Start::Window)), &ctx);
        assert_eq!(app.autostart.shown(), Some(Start::Window), "shown at once");
        app.on_autostart(Request::Set(Some(Start::Window)), Err("not allowed".into()));
        assert_eq!(app.autostart.shown(), None);
        assert!(
            app.toasts
                .iter()
                .any(|toast| toast.message.contains("starts with your computer"))
        );
        app.backend.shutdown();
    }

    /// Closing hides to the tray only when the tray can take the app, and
    /// never overrides a quit or a switch between windows. The decision runs
    /// in the logic pass, so it also holds for a minimised window, whose
    /// drawing eframe skips.
    #[test]
    fn a_close_request_hides_to_the_tray_from_the_logic_pass() {
        let mut app = headless_app();
        app.note_close_request(true, false);
        assert!(!app.hide_intent, "no tray to hide to");
        app.note_close_request(false, true);
        assert!(!app.hide_intent, "nothing asked to close");
        app.note_close_request(true, true);
        assert!(app.hide_intent);
        app.backend.shutdown();

        for (quit, switch) in [(true, false), (false, true)] {
            let mut app = headless_app();
            app.quit_requested = quit;
            app.switch_intent = switch;
            app.note_close_request(true, true);
            assert!(!app.hide_intent, "a quit or a switch wins");
            app.backend.shutdown();
        }
    }

    /// A Windows tray double click arrives as two show requests; neither may
    /// close or hide the window the first one raised.
    #[test]
    fn repeated_show_requests_never_close_or_hide_the_window() {
        for hidden in [false, true] {
            let mut app = headless_app();
            app.window_hidden = hidden;
            let ctx = egui::Context::default();
            let mut output = ctx.run_ui(Default::default(), |ui| {
                app.apply(Action::ShowWindow, ui.ctx());
                app.apply(Action::ShowWindow, ui.ctx());
            });
            output.textures_delta.clear();
            assert!(!app.hide_intent);
            assert_eq!(app.wants_show, hidden);
            let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
            assert!(!commands.contains(&egui::ViewportCommand::Close));
            if !hidden {
                assert!(commands.contains(&egui::ViewportCommand::Focus));
            }
            app.backend.shutdown();
        }
    }

    /// The rows of a playlist asked for since the last call, by the
    /// generation each read belongs to.
    fn playlist_rows_asked(app: &App) -> Vec<u64> {
        app.backend
            .asked_api()
            .into_iter()
            .filter_map(|request| match request {
                ApiRequest::PlaylistItems { generation, .. } => Some(generation),
                _ => None,
            })
            .collect()
    }

    fn song_rows(uris: &[&str]) -> Vec<crate::api::models::PlaylistItem> {
        uris.iter()
            .map(|uri| crate::api::models::PlaylistItem {
                item: Some(PlayableItem::Track(Track {
                    uri: (*uri).into(),
                    ..Default::default()
                })),
                ..Default::default()
            })
            .collect()
    }

    /// A whole read of a playlist's rows, as the server answers it.
    fn playlist_rows(id: &str, generation: u64, uris: &[&str]) -> ApiResponse {
        ApiResponse::PlaylistItems {
            id: id.into(),
            offset: 0,
            generation,
            details: None,
            result: Ok(crate::api::models::Page {
                items: song_rows(uris),
                total: uris.len() as u32,
                ..Default::default()
            }),
        }
    }

    fn shown_playlist_rows(app: &App, id: &str) -> Vec<String> {
        app.playlist_pages[id]
            .items
            .items
            .iter()
            .filter_map(|row| row.playable().map(|item| item.uri().to_string()))
            .collect()
    }

    /// A playlist created with songs (Save queue as playlist, a saved
    /// radio) opens while they are still being added. Whichever answer comes
    /// first, the page ends up showing them, or no songs when adding them
    /// failed.
    #[test]
    fn a_new_playlist_shows_the_songs_it_was_created_with() {
        let songs = ["sonic:track:one", "sonic:track:two"];
        for (written_first, added) in [(true, true), (false, true), (true, false)] {
            let mut app = headless_app();
            app.backend.set_offline(true);
            app.auth = AuthStatus::Connected {
                username: "me".into(),
            };
            app.apply(
                Action::CreatePlaylist {
                    name: "Song Radio".into(),
                    public: false,
                    add_uris: songs.map(String::from).to_vec(),
                },
                &egui::Context::default(),
            );
            app.backend.asked_api();
            app.handle_api(ApiResponse::PlaylistCreated(Ok(Playlist {
                id: "radio".into(),
                uri: "sonic:playlist:radio".into(),
                name: "Song Radio".into(),
                ..Default::default()
            })));
            assert_eq!(*app.page(), Page::Playlist("radio".into()));

            // The server answers a read sent before the songs were in
            // without them, and one sent after with them.
            let early = playlist_rows_asked(&app);
            let written = ApiResponse::PlaylistItemsChanged {
                id: "radio".into(),
                message: String::new(),
                result: if added {
                    Ok(None)
                } else {
                    Err(crate::api::subsonic::ApiError::NotSignedIn)
                },
            };
            let held: &[&str] = if added { &songs } else { &[] };
            if written_first {
                app.handle_api(written);
                for generation in playlist_rows_asked(&app) {
                    app.handle_api(playlist_rows("radio", generation, held));
                }
                for generation in early {
                    app.handle_api(playlist_rows("radio", generation, &[]));
                }
            } else {
                for generation in early {
                    app.handle_api(playlist_rows("radio", generation, &[]));
                }
                app.handle_api(written);
                for generation in playlist_rows_asked(&app) {
                    app.handle_api(playlist_rows("radio", generation, held));
                }
            }
            let rows = &app.playlist_pages["radio"].items;
            assert!(rows.is_complete() && !rows.loading);
            assert_eq!(
                shown_playlist_rows(&app, "radio"),
                held,
                "written first: {written_first}"
            );
            app.backend.shutdown();
        }
    }

    /// Page caches stay bounded: the least recently used go first, while
    /// the open page and the playing context stay whatever their age.
    /// Two edits on their way: a read of the rows that left before them is
    /// not taken, Refresh waits, and only the last answer reloads the rows,
    /// which stay on screen meanwhile.
    #[test]
    fn playlist_reads_wait_for_every_pending_edit() {
        use crate::api::models::{PlaylistItem, TrackCount};
        let ctx = egui::Context::default();
        let mut app = headless_app();
        app.user = Some(User {
            id: "me".into(),
            ..Default::default()
        });
        let row = |uri: &str| PlaylistItem {
            item: Some(PlayableItem::Track(Track {
                uri: uri.into(),
                ..Default::default()
            })),
            ..Default::default()
        };
        let mut page = PlaylistPage {
            generation: 7,
            playlist: Loadable::Loaded(crate::api::models::Playlist {
                id: "p".into(),
                name: "Mine".into(),
                owner: crate::api::models::Owner {
                    id: Some("me".into()),
                    ..Default::default()
                },
                tracks: Some(TrackCount { total: 3 }),
                ..Default::default()
            }),
            ..Default::default()
        };
        page.items.set_cached(vec![
            row("sonic:track:a"),
            row("sonic:track:b"),
            row("sonic:track:c"),
        ]);
        app.playlist_pages.insert("p".into(), page);
        let uris = |app: &App| -> Vec<String> {
            app.playlist_pages["p"]
                .items
                .items
                .iter()
                .filter_map(|row| row.playable().map(|item| item.uri().to_string()))
                .collect()
        };
        for (rows, to) in [(vec![0], 3), (vec![0, 2], 2)] {
            app.apply(
                Action::MoveInPlaylist {
                    playlist_id: "p".into(),
                    rows,
                    to,
                },
                &ctx,
            );
        }
        let edited = uris(&app);
        assert_eq!(edited, ["sonic:track:c", "sonic:track:b", "sonic:track:a"]);
        assert_eq!(app.playlist_pages["p"].pending_writes, 2);
        app.backend.asked_api();

        // A read that left before the edits answers with the old order.
        let before = ["sonic:track:a", "sonic:track:b", "sonic:track:c"];
        app.handle_api(playlist_rows("p", 7, &before));
        assert_eq!(
            uris(&app),
            edited,
            "a read from before the edits undid them"
        );
        app.apply(Action::Reload(Page::Playlist("p".into())), &ctx);
        assert!(
            app.backend.asked_api().is_empty(),
            "Refresh waits for the edits"
        );

        app.handle_api(ApiResponse::PlaylistItemsChanged {
            id: "p".into(),
            message: String::new(),
            result: Ok(Some("first".into())),
        });
        assert!(
            !app.playlist_pages["p"].items.refreshing,
            "one edit is still out"
        );
        app.handle_api(ApiResponse::PlaylistItemsChanged {
            id: "p".into(),
            message: String::new(),
            result: Ok(Some("second".into())),
        });
        let page = &app.playlist_pages["p"];
        assert_eq!(page.pending_writes, 0);
        assert!(page.items.refreshing, "the last answer reloads the rows");
        assert_eq!(uris(&app), edited, "and they stay on screen meanwhile");

        // The read from before the edits can also be the last to land.
        app.handle_api(playlist_rows("p", 7, &before));
        assert_eq!(uris(&app), edited, "it still counts for nothing");
        let generation = app.playlist_pages["p"].generation;
        app.handle_api(playlist_rows("p", generation, &before));
        assert_eq!(uris(&app), before, "the server has the last word");
    }

    /// Details still on their way when an edit is answered were asked for
    /// before it, so they are asked for again rather than waited for.
    #[test]
    fn details_read_before_an_edit_are_asked_for_again() {
        let mut app = headless_app();
        app.backend.set_offline(true);
        app.auth = AuthStatus::Connected {
            username: "me".into(),
        };
        let ctx = egui::Context::default();
        app.open(Page::Playlist("p".into()));
        app.apply(
            Action::AddToPlaylist {
                playlist_id: "p".into(),
                playlist_name: "Mine".into(),
                uris: vec!["sonic:track:a".into()],
            },
            &ctx,
        );
        let early = app.playlist_pages["p"].generation;
        app.backend.asked_api();
        app.handle_api(ApiResponse::PlaylistItemsChanged {
            id: "p".into(),
            message: String::new(),
            result: Ok(None),
        });
        let generation = app.playlist_pages["p"].generation;
        assert_ne!(generation, early);
        assert!(app.backend.asked_api().iter().any(|request| matches!(
            request,
            ApiRequest::Playlist { generation: asked, .. } if *asked == generation
        )));
        for (generation, songs) in [(generation, 1), (early, 0)] {
            app.handle_api(ApiResponse::Playlist {
                id: "p".into(),
                generation,
                result: Ok(Playlist {
                    id: "p".into(),
                    tracks: Some(crate::api::models::TrackCount { total: songs }),
                    ..Default::default()
                }),
            });
        }
        let page = &app.playlist_pages["p"];
        assert_eq!(page.playlist.get().map(Playlist::track_total), Some(1));
        app.backend.shutdown();
    }

    /// The playlist "mix" as the server describes it when it last changed at
    /// `snapshot`.
    fn mix(snapshot: &str, songs: usize) -> Playlist {
        Playlist {
            id: "mix".into(),
            uri: "sonic:playlist:mix".into(),
            name: "Mix".into(),
            owner: crate::api::models::Owner {
                id: Some("me".into()),
                ..Default::default()
            },
            images: convert::art_images_for(&format!("pl-mix_{snapshot}")),
            snapshot_id: Some(snapshot.into()),
            tracks: Some(crate::api::models::TrackCount {
                total: songs as u32,
            }),
            ..Default::default()
        }
    }

    /// An app that has just opened "mix", signed in as "me" to a server
    /// that answers only what a test says.
    fn app_opening_mix() -> App {
        let mut app = headless_app();
        app.backend.set_offline(true);
        app.auth = AuthStatus::Connected {
            username: "me".into(),
        };
        app.user = Some(User {
            id: "me".into(),
            ..Default::default()
        });
        app.open(Page::Playlist("mix".into()));
        app
    }

    /// An app showing "mix", which came in at the time answered here.
    fn app_showing_mix(songs: &[&str]) -> (App, egui::Context, Instant) {
        let mut app = app_opening_mix();
        let generation = app.playlist_pages["mix"].generation;
        app.handle_api(ApiResponse::Playlist {
            id: "mix".into(),
            generation,
            result: Ok(mix("monday", songs.len())),
        });
        app.handle_api(playlist_rows("mix", generation, songs));
        let ctx = egui::Context::default();
        let now = Instant::now();
        app.poll_open_playlist(&ctx, now);
        app.backend.asked_api();
        (app, ctx, now)
    }

    /// What was asked about playlists since the last call.
    fn playlist_reads(app: &App) -> Vec<&'static str> {
        app.backend
            .asked_api()
            .into_iter()
            .filter_map(|request| match request {
                ApiRequest::Playlist { .. } => Some("details"),
                ApiRequest::PlaylistItems { .. } => Some("rows"),
                ApiRequest::ListedPlaylists { .. } => Some("check"),
                ApiRequest::WholePlaylist { .. } => Some("whole"),
                ApiRequest::RecheckCover { .. } => Some("cover"),
                _ => None,
            })
            .collect()
    }

    /// The list of playlists with `mix` in it.
    fn listed_with(mix: Playlist, generation: u64) -> ApiResponse {
        let other = Playlist {
            id: "other".into(),
            snapshot_id: Some("elsewhere".into()),
            images: convert::art_images_for("pl-other"),
            ..Default::default()
        };
        ApiResponse::ListedPlaylists {
            generation,
            result: Ok(vec![other, mix]),
        }
    }

    /// Answers the last check of "mix", or the read that followed it.
    fn answer_mix_check(app: &mut App, listed: Playlist) {
        let generation = app.playlist_pages["mix"].generation;
        app.handle_api(listed_with(listed, generation));
    }

    fn answer_mix_read(app: &mut App, read: Playlist, songs: &[&str]) {
        app.handle_api(ApiResponse::WholePlaylist {
            id: "mix".into(),
            generation: app.playlist_pages["mix"].generation,
            result: Ok((read, song_rows(songs))),
        });
    }

    fn held_mix(app: &App) -> &Playlist {
        app.playlist_pages["mix"].playlist.get().unwrap()
    }

    /// An open playlist is checked every few minutes, and read again, whole
    /// and once, only when the server says it changed: by when it did, or by
    /// how many songs it has.
    #[test]
    fn an_open_playlist_follows_a_change_made_elsewhere() {
        let (mut app, ctx, start) = app_showing_mix(&["sonic:track:old"]);
        let second = Duration::from_secs(1);
        app.poll_open_playlist(&ctx, start + PLAYLIST_CHECK - second);
        assert!(playlist_reads(&app).is_empty(), "just read");
        app.poll_open_playlist(&ctx, start + PLAYLIST_CHECK);
        app.poll_open_playlist(&ctx, start + PLAYLIST_CHECK + second);
        assert_eq!(playlist_reads(&app), ["check"], "once while it is due");
        answer_mix_check(&mut app, mix("monday", 1));
        assert!(playlist_reads(&app).is_empty(), "nothing changed");

        // Neither a failure nor a server that does not list it says so.
        for result in [
            Err(crate::api::subsonic::ApiError::NotSignedIn),
            Ok(Vec::new()),
        ] {
            app.handle_api(ApiResponse::ListedPlaylists {
                generation: app.playlist_pages["mix"].generation,
                result,
            });
        }
        assert!(playlist_reads(&app).is_empty());
        assert!(app.toasts.is_empty(), "and nobody is told");

        let due = start + PLAYLIST_CHECK * 2;
        app.poll_open_playlist(&ctx, due);
        assert_eq!(playlist_reads(&app), ["check"]);
        answer_mix_check(&mut app, mix("tuesday", 1));
        assert_eq!(playlist_reads(&app), ["whole"]);
        assert_eq!(shown_playlist_rows(&app, "mix"), ["sonic:track:old"]);
        answer_mix_read(
            &mut app,
            mix("tuesday", 2),
            &["sonic:track:new", "sonic:track:old"],
        );
        app.poll_open_playlist(&ctx, due + second);
        assert_eq!(
            shown_playlist_rows(&app, "mix"),
            ["sonic:track:new", "sonic:track:old"]
        );
        assert_eq!(*held_mix(&app), mix("tuesday", 2));
        assert!(app.playlist_pages["mix"].items.is_complete());
        app.poll_open_playlist(&ctx, due + PLAYLIST_CHECK - second);
        assert!(playlist_reads(&app).is_empty(), "until the next check");

        app.poll_open_playlist(&ctx, due + PLAYLIST_CHECK);
        answer_mix_check(&mut app, mix("tuesday", 3));
        assert_eq!(playlist_reads(&app), ["check", "whole"], "another count");
        app.backend.shutdown();
    }

    /// Playing from the playlist on screen, in its order or a sorted one,
    /// checks it unless that happened within the last minute.
    #[test]
    fn playing_from_an_open_playlist_checks_it() {
        let song = "sonic:track:song";
        let uri = "sonic:playlist:mix";
        for context in [
            RowContext::Context {
                uri: uri.into(),
                editable_playlist: None,
            },
            RowContext::View {
                uris: std::sync::Arc::from([song.to_string()]),
                context_uri: uri.into(),
                editable_playlist: None,
            },
        ] {
            let (mut app, ctx, start) = app_showing_mix(&[song]);
            let play = |app: &mut App| {
                app.apply(
                    Action::PlayFromRow {
                        context: context.clone(),
                        uri: song.into(),
                        index: 0,
                    },
                    &ctx,
                );
                playlist_reads(app)
            };
            assert!(play(&mut app).is_empty(), "just read");
            app.playlist_pages.get_mut("mix").unwrap().checked_at =
                Some(start - PLAYLIST_PLAY_CHECK);
            assert_eq!(play(&mut app), ["check"]);
            assert!(play(&mut app).is_empty(), "just checked");
            app.open(Page::Home);
            app.playlist_pages.get_mut("mix").unwrap().checked_at =
                Some(start - PLAYLIST_PLAY_CHECK);
            app.backend.asked_api();
            assert!(play(&mut app).is_empty(), "nobody is looking at it");
            app.backend.shutdown();
        }
    }

    /// Navidrome picks a smart playlist's songs when it is read, and up to
    /// 0.63 its cover with them. Before 0.60.2 it said that one changed
    /// whenever it was asked about; since then it says until when the songs
    /// stay as picked. Either way the playlist is read once a check, and
    /// nothing on screen moves while it holds the same songs.
    #[test]
    fn a_smart_playlist_is_read_once_a_check_and_moves_nothing() {
        let songs = ["sonic:track:a", "sonic:track:b"];
        for says_until_when in [false, true] {
            let read = |check: u32| Playlist {
                valid_until: says_until_when.then(|| format!("2020-01-0{}T00:00:00Z", check + 1)),
                ..mix(&format!("read {check}"), 2)
            };
            let listed = |check: u32| match says_until_when {
                true => read(check - 1),
                false => mix(&format!("listed {check}"), 2),
            };
            let (mut app, ctx, start) = app_showing_mix(&songs);
            let revision = app.playlist_pages["mix"].items.revision;
            let cover = held_mix(&app).images.clone();
            for check in 1..4 {
                let now = start + PLAYLIST_CHECK * check;
                app.poll_open_playlist(&ctx, now);
                answer_mix_check(&mut app, listed(check));
                answer_mix_read(&mut app, read(check), &songs);
                app.poll_open_playlist(&ctx, now + Duration::from_secs(1));
                assert_eq!(playlist_reads(&app), ["check", "whole"]);
                let page = &app.playlist_pages["mix"];
                assert_eq!(page.items.revision, revision, "the rows stay");
                assert_eq!(held_mix(&app).images, cover, "and so does the cover");
            }

            app.poll_open_playlist(&ctx, start + PLAYLIST_CHECK * 4);
            answer_mix_check(&mut app, listed(4));
            answer_mix_read(&mut app, read(4), &["sonic:track:c", "sonic:track:a"]);
            app.poll_open_playlist(&ctx, start + PLAYLIST_CHECK * 4);
            assert_eq!(
                shown_playlist_rows(&app, "mix"),
                ["sonic:track:c", "sonic:track:a"]
            );
            assert_eq!(held_mix(&app).images, read(4).images);
            app.backend.shutdown();
        }
    }

    /// A cover changed in another app reaches the open page although the
    /// songs are the same, with the old one up until it is there: at once,
    /// or, where the server makes it a while after the change, as soon as
    /// that lists it, without reading the songs once more.
    #[test]
    fn a_cover_changed_elsewhere_reaches_an_open_playlist() {
        let songs = ["sonic:track:a", "sonic:track:b"];
        let (mut app, ctx, start) = app_showing_mix(&songs);
        let revision = app.playlist_pages["mix"].items.revision;
        let small = |playlist: &Playlist| pick_image(&playlist.images, 64).unwrap().to_string();
        app.poll_open_playlist(&ctx, start + PLAYLIST_CHECK);
        answer_mix_check(&mut app, mix("tuesday", 2));
        answer_mix_read(&mut app, mix("tuesday", 2), &songs);
        app.poll_open_playlist(&ctx, start + PLAYLIST_CHECK);
        assert_eq!(playlist_reads(&app), ["check", "whole"]);
        assert_eq!(*held_mix(&app), mix("tuesday", 2));
        assert_eq!(
            app.backend.art().replaced_cover(&small(held_mix(&app))),
            Some(small(&mix("monday", 2)))
        );

        let made_later = Playlist {
            images: mix("later", 2).images,
            ..mix("tuesday", 2)
        };
        let unnamed = Playlist {
            images: Vec::new(),
            ..mix("tuesday", 2)
        };
        for (check, listed, why) in [
            (2, &made_later, "listed under another id"),
            (3, &unnamed, "listed without a cover"),
        ] {
            app.poll_open_playlist(&ctx, start + PLAYLIST_CHECK * check);
            answer_mix_check(&mut app, listed.clone());
            assert_eq!(playlist_reads(&app), ["check"], "{why}");
            assert_eq!(*held_mix(&app), made_later, "{why}");
        }
        assert_eq!(app.playlist_pages["mix"].items.revision, revision);
        app.backend.shutdown();
    }

    /// What is done to the playlist after a check was asked for outranks its
    /// answers, whichever of them is still on its way: an edit, a saved
    /// change of its details, or a Refresh.
    #[test]
    fn a_check_overtaken_by_the_listener_changes_nothing() {
        type Overtake = fn(&mut App, &egui::Context);
        let edit: Overtake = |app, ctx| {
            app.apply(
                Action::RemoveFromPlaylist {
                    playlist_id: "mix".into(),
                    uris: vec!["sonic:track:b".into()],
                    positions: Vec::new(),
                },
                ctx,
            );
        };
        let settled: Overtake = |app, ctx| {
            app.apply(
                Action::RemoveFromPlaylist {
                    playlist_id: "mix".into(),
                    uris: vec!["sonic:track:b".into()],
                    positions: Vec::new(),
                },
                ctx,
            );
            app.handle_api(ApiResponse::PlaylistItemsChanged {
                id: "mix".into(),
                message: String::new(),
                result: Ok(Some("mine".into())),
            });
        };
        let details: Overtake = |app, _| {
            app.open_playlist_editor(Box::new(PlaylistEditor::new(&mix("monday", 2))));
            let generation = app.load_generation;
            let editor = app.playlist_editor(generation).unwrap();
            editor.name = "Renamed".into();
            editor.saving = true;
            app.handle_api(ApiResponse::PlaylistUpdated {
                generation,
                result: Ok(None),
            });
        };
        let refresh: Overtake =
            |app, ctx| app.apply(Action::Reload(Page::Playlist("mix".into())), ctx);

        let songs = ["sonic:track:a", "sonic:track:b"];
        for (name, overtake) in [
            ("an edit", edit),
            ("a settled edit", settled),
            ("a saved change", details),
            ("a refresh", refresh),
        ] {
            for step in 0..3 {
                let (mut app, ctx, start) = app_showing_mix(&songs);
                let due = start + PLAYLIST_CHECK;
                app.poll_open_playlist(&ctx, due);
                let asked = app.playlist_pages["mix"].generation;
                let answers = [
                    listed_with(mix("elsewhere", 1), asked),
                    ApiResponse::WholePlaylist {
                        id: "mix".into(),
                        generation: asked,
                        result: Ok((mix("elsewhere", 0), Vec::new())),
                    },
                ];
                let mut expected = None;
                for (at, answer) in answers.into_iter().enumerate() {
                    if at == step {
                        overtake(&mut app, &ctx);
                        app.backend.asked_api();
                        expected = Some((
                            shown_playlist_rows(&app, "mix"),
                            app.playlist_pages["mix"].playlist.clone(),
                        ));
                    }
                    app.handle_api(answer);
                }
                if step == 2 {
                    overtake(&mut app, &ctx);
                    app.backend.asked_api();
                    expected = Some((
                        shown_playlist_rows(&app, "mix"),
                        app.playlist_pages["mix"].playlist.clone(),
                    ));
                }
                app.poll_open_playlist(&ctx, due);
                assert!(playlist_reads(&app).is_empty(), "{name}, step {step}");
                assert_eq!(
                    Some((
                        shown_playlist_rows(&app, "mix"),
                        app.playlist_pages["mix"].playlist.clone(),
                    )),
                    expected,
                    "{name}, step {step}"
                );
                app.backend.shutdown();
            }
        }
    }

    /// The rows wait for a press, a double-click, a drag, a menu or a dialog
    /// that began over the ones on screen, and take their place once it is
    /// done, whether the ones on screen came from the server or the disk.
    #[test]
    fn a_changed_playlist_waits_for_what_acts_on_its_rows() {
        fn frame(ctx: &egui::Context, input: egui::RawInput) {
            ctx.run_ui(input, |_| {}).textures_delta.clear();
        }
        fn press(ctx: &egui::Context, pressed: bool) {
            let press = egui::Event::PointerButton {
                pos: egui::Pos2::ZERO,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let events = vec![egui::Event::PointerMoved(egui::Pos2::ZERO), press];
            frame(
                ctx,
                egui::RawInput {
                    events,
                    ..Default::default()
                },
            );
        }
        fn later(ctx: &egui::Context) {
            let time = Some(60.0);
            frame(
                ctx,
                egui::RawInput {
                    time,
                    ..Default::default()
                },
            );
        }
        type Hold = fn(&mut App, &egui::Context);
        let holds: [(&str, Hold, Hold); 5] = [
            (
                "a drag",
                |_, ctx| egui::DragAndDrop::set_payload(ctx, 1_u32),
                |_, ctx| egui::DragAndDrop::clear_payload(ctx),
            ),
            (
                "a menu",
                |_, ctx| egui::Popup::open_id(ctx, egui::Id::new("menu")),
                |_, ctx| egui::Popup::close_all(ctx),
            ),
            (
                "a dialog",
                |app, _| app.dialog = Some(Dialog::Shortcuts),
                |app, _| app.dialog = None,
            ),
            (
                "a press",
                |_, ctx| press(ctx, true),
                |_, ctx| {
                    press(ctx, false);
                    later(ctx);
                },
            ),
            (
                "the first of two clicks",
                |_, ctx| {
                    press(ctx, true);
                    press(ctx, false);
                },
                |_, ctx| later(ctx),
            ),
        ];
        for (name, hold, release) in holds {
            let (mut app, ctx, start) = app_showing_mix(&["sonic:track:old"]);
            app.poll_open_playlist(&ctx, start + PLAYLIST_CHECK);
            answer_mix_check(&mut app, mix("tuesday", 1));
            answer_mix_read(&mut app, mix("tuesday", 1), &["sonic:track:new"]);
            app.playlist_pages.get_mut("mix").unwrap().pending_cache =
                Some(SavedPlaylist::new("saved".into(), Vec::new(), 1));
            hold(&mut app, &ctx);
            app.poll_open_playlist(&ctx, start + PLAYLIST_CHECK);
            assert_eq!(
                shown_playlist_rows(&app, "mix"),
                ["sonic:track:old"],
                "{name}"
            );
            assert!(app.playlist_pages["mix"].pending_cache.is_some(), "{name}");
            release(&mut app, &ctx);
            app.poll_open_playlist(&ctx, start + PLAYLIST_CHECK);
            assert_eq!(
                shown_playlist_rows(&app, "mix"),
                ["sonic:track:new"],
                "after {name}"
            );
            assert!(app.playlist_pages["mix"].pending_cache.is_none(), "{name}");
            app.backend.shutdown();
        }
    }

    /// Nothing is asked while nobody can see the playlist or the server
    /// cannot be reached, nor while its rows are being read or edited; the
    /// check that came due meanwhile is asked for when that is over.
    #[test]
    fn a_playlist_nobody_sees_is_not_checked() {
        fn page(app: &mut App) -> &mut PlaylistPage {
            app.playlist_pages.get_mut("mix").unwrap()
        }
        type Change = fn(&mut App);
        let cases: [(&str, Change, Change); 9] = [
            (
                "minimised or hidden",
                |app| app.budget = crate::power::Budget::Background,
                |app| app.budget = crate::power::Budget::Saver,
            ),
            (
                "in the mini player",
                |app| app.settings.winamp_window = true,
                |app| app.settings.winamp_window = false,
            ),
            (
                "behind full-screen lyrics",
                |app| app.lyrics_fullscreen = Some(false),
                |app| app.lyrics_fullscreen = None,
            ),
            (
                "on another page",
                |app| app.open(Page::Settings),
                |app| app.open(Page::Playlist("mix".into())),
            ),
            (
                "signed out",
                |app| app.auth = AuthStatus::Connecting,
                |app| {
                    app.auth = AuthStatus::Connected {
                        username: "me".into(),
                    };
                },
            ),
            (
                "without a network",
                |app| {
                    app.follows_reachability = true;
                    app.network_online = false;
                },
                |app| app.network_online = true,
            ),
            (
                "while a page loads",
                |app| page(app).items.loading = true,
                |app| page(app).items.loading = false,
            ),
            (
                "after a failed read",
                |app| page(app).items.error = Some("no".into()),
                |app| page(app).items.error = None,
            ),
            (
                "with an edit on its way",
                |app| page(app).pending_writes = 1,
                |app| page(app).pending_writes = 0,
            ),
        ];
        for (name, begin, end) in cases {
            let (mut app, ctx, start) = app_showing_mix(&["sonic:track:a"]);
            begin(&mut app);
            app.poll_open_playlist(&ctx, start + PLAYLIST_CHECK);
            assert!(playlist_reads(&app).is_empty(), "{name}");
            end(&mut app);
            app.poll_open_playlist(&ctx, start + PLAYLIST_CHECK);
            assert_eq!(playlist_reads(&app), ["check"], "no longer {name}");
            app.backend.shutdown();
        }
    }

    /// A page whose cover changed keeps the old one's tint until the new
    /// one's is known, rather than passing through the playing song's.
    #[test]
    fn a_changed_playlist_keeps_its_tint_until_the_new_covers_is_known() {
        let (mut app, ctx, start) = app_showing_mix(&["sonic:track:old"]);
        let tint = |app: &mut App, snapshot: &str, color| {
            let images = mix(snapshot, 1).images;
            let url = pick_image(&images, 64).unwrap().to_string();
            app.accents.insert(url, color);
        };
        tint(&mut app, "monday", Color32::RED);
        assert_eq!(crate::ui::page_tint(&mut app), Some(Color32::RED));
        app.poll_open_playlist(&ctx, start + PLAYLIST_CHECK);
        answer_mix_check(&mut app, mix("tuesday", 1));
        answer_mix_read(&mut app, mix("tuesday", 1), &["sonic:track:new"]);
        app.poll_open_playlist(&ctx, start + PLAYLIST_CHECK);
        assert_eq!(held_mix(&app).images, mix("tuesday", 1).images);
        assert_eq!(crate::ui::page_tint(&mut app), Some(Color32::RED));
        tint(&mut app, "tuesday", Color32::BLUE);
        assert_eq!(crate::ui::page_tint(&mut app), Some(Color32::BLUE));
        app.backend.shutdown();
    }

    /// A cover uploaded in the playlist's editor outlives the playlist's
    /// refresh: a read from before the upload cannot bring the old cover
    /// back, and a later one that names the cover anew goes on showing the
    /// upload until the server's own copy is there.
    #[test]
    fn an_uploaded_cover_survives_a_playlist_refresh() {
        let songs = ["sonic:track:a", "sonic:track:b"];
        let (mut app, ctx, start) = app_showing_mix(&songs);
        app.navidrome = true;
        let due = start + PLAYLIST_CHECK;
        app.poll_open_playlist(&ctx, due);
        let asked = app.playlist_pages["mix"].generation;

        let preview = ctx.load_texture(
            "upload",
            egui::ColorImage::filled([8, 8], egui::Color32::RED),
            egui::TextureOptions::LINEAR,
        );
        app.open_playlist_editor(Box::new(PlaylistEditor::new(&mix("monday", 2))));
        let generation = app.load_generation;
        let editor = app.playlist_editor(generation).unwrap();
        editor.change = CoverChange::Upload(crate::images::CoverUpload {
            preview: preview.clone(),
            bytes: std::sync::Arc::from([]),
        });
        editor.saving = true;
        app.handle_api(ApiResponse::PlaylistUpdated {
            generation,
            result: Ok(Some(mix("uploaded", 2))),
        });
        let shown = |app: &App| {
            let cover = pick_image(&held_mix(app).images, 300).unwrap();
            app.backend.art().upload_preview(cover).map(|it| it.id())
        };
        assert_eq!(held_mix(&app).images, mix("uploaded", 2).images);
        assert_eq!(shown(&app), Some(preview.id()));

        // Both answers to the check from before the upload.
        app.handle_api(listed_with(mix("elsewhere", 1), asked));
        app.handle_api(ApiResponse::WholePlaylist {
            id: "mix".into(),
            generation: asked,
            result: Ok((mix("elsewhere", 0), Vec::new())),
        });
        app.poll_open_playlist(&ctx, due);
        assert_eq!(held_mix(&app).images, mix("uploaded", 2).images);
        assert_eq!(shown(&app), Some(preview.id()));

        // The upload under the id the server gives it once it took it in,
        // and then with other songs under it.
        app.backend.asked_api();
        app.poll_open_playlist(&ctx, due + PLAYLIST_CHECK);
        let taken_in = Playlist {
            images: mix("taken in", 2).images,
            ..mix("uploaded", 2)
        };
        answer_mix_check(&mut app, taken_in.clone());
        assert_eq!(playlist_reads(&app), ["check"]);
        assert_eq!(held_mix(&app).images, taken_in.images);
        assert_eq!(shown(&app), Some(preview.id()), "until the server's copy");

        app.poll_open_playlist(&ctx, due + PLAYLIST_CHECK * 2);
        answer_mix_check(&mut app, mix("later", 1));
        answer_mix_read(&mut app, mix("later", 1), &["sonic:track:c"]);
        app.poll_open_playlist(&ctx, due + PLAYLIST_CHECK * 2);
        assert_eq!(playlist_reads(&app), ["check", "whole"]);
        assert_eq!(held_mix(&app).images, mix("later", 1).images);
        assert_eq!(shown(&app), Some(preview.id()), "until the server's copy");
        app.backend.shutdown();
    }

    /// An app showing "mix", which its Library lists too, just after the
    /// server confirmed a song added to it.
    fn app_that_changed_mix(page: Page) -> (App, egui::Context, Instant) {
        let (mut app, ctx, _) = app_showing_mix(&["sonic:track:a"]);
        app.library.playlists = Loadable::Loaded(vec![mix("monday", 1)]);
        app.open(page);
        app.backend.asked_api();
        change_mix(&mut app, &ctx);
        (app, ctx, Instant::now())
    }

    /// Adds a song to "mix", and has the server confirm it.
    fn change_mix(app: &mut App, ctx: &egui::Context) {
        add_to_mix(app, ctx, Ok(None));
    }

    /// Adds a song to "mix", which the server answers with `result`.
    fn add_to_mix(
        app: &mut App,
        ctx: &egui::Context,
        result: crate::backend::ApiResult<Option<String>>,
    ) {
        app.apply(
            Action::AddToPlaylist {
                playlist_id: "mix".into(),
                playlist_name: "Mix".into(),
                uris: vec!["sonic:track:b".into()],
            },
            ctx,
        );
        app.handle_api(ApiResponse::PlaylistItemsChanged {
            id: "mix".into(),
            message: String::new(),
            result,
        });
    }

    /// Answers the read of the first rows of "mix", which has its details.
    fn answer_mix_rows(app: &mut App, read: Playlist, songs: &[&str]) {
        let generation = app.playlist_pages["mix"].generation;
        let mut answer = playlist_rows("mix", generation, songs);
        if let ApiResponse::PlaylistItems { details, .. } = &mut answer {
            *details = Some(read);
        }
        app.handle_api(answer);
    }

    /// Answers the read of the list of playlists asked for last.
    fn answer_cover_read(app: &mut App, listed: Playlist) {
        app.handle_api(listed_with(listed, app.load_generation));
    }

    /// `playlist` with the cover "mix" had at `snapshot`.
    fn covered(playlist: Playlist, snapshot: &str) -> Playlist {
        Playlist {
            images: mix(snapshot, 0).images,
            ..playlist
        }
    }

    /// The read of a new playlist's first rows brings its cover, its count
    /// and its version, to its page and to the Library, and nothing else is
    /// asked for them.
    #[test]
    fn the_library_row_takes_a_new_playlists_first_cover() {
        let songs = ["sonic:track:a", "sonic:track:b"];
        let mut app = app_opening_mix();
        app.library.playlists = Loadable::Loaded(Vec::new());
        app.playlist_pages.clear();
        app.dialog = Some(Dialog::CreatePlaylist {
            name: "Mix".into(),
            public: false,
            add_uris: songs.map(String::from).to_vec(),
        });
        app.handle_api(ApiResponse::PlaylistCreated(Ok(mix("monday", 0))));
        app.handle_api(ApiResponse::PlaylistItemsChanged {
            id: "mix".into(),
            message: String::new(),
            result: Ok(None),
        });
        app.backend.asked_api();
        answer_mix_rows(&mut app, mix("tuesday", 2), &songs);
        assert_eq!(*held_mix(&app), mix("tuesday", 2));
        assert_eq!(app.known_playlist("mix"), Some(&mix("tuesday", 2)));
        assert_eq!(shown_playlist_rows(&app, "mix"), songs);

        let later = Instant::now() + Duration::from_secs(60);
        app.poll_awaited_covers(&egui::Context::default(), later);
        assert!(playlist_reads(&app).is_empty(), "it has its cover");
        app.backend.shutdown();
    }

    /// One read of the list of playlists brings the Library up to date with
    /// a change to a playlist that is not on screen. Its page takes the
    /// cover, and leaves its count and version for the read of its rows, or
    /// they would look like the rows of that version.
    #[test]
    fn a_playlist_changed_off_screen_is_read_from_the_list() {
        let (mut app, ctx, now) = app_that_changed_mix(Page::Home);
        assert!(app.playlist_pages["mix"].playlist.get().is_some());
        app.poll_awaited_covers(&ctx, now);
        app.poll_awaited_covers(&ctx, now);
        assert_eq!(playlist_reads(&app), ["check"]);
        answer_cover_read(&mut app, mix("tuesday", 2));
        assert_eq!(app.known_playlist("mix"), Some(&mix("tuesday", 2)));
        assert_eq!(held_mix(&app).images, mix("tuesday", 2).images);
        assert_eq!(held_mix(&app).track_total(), 1);
        assert_eq!(held_mix(&app).snapshot_id, None);
        app.poll_awaited_covers(&ctx, now + Duration::from_secs(60));
        assert!(playlist_reads(&app).is_empty(), "it has its cover");

        app.open(Page::Playlist("mix".into()));
        assert_eq!(playlist_reads(&app), ["rows"]);
        app.backend.shutdown();
    }

    /// Navidrome from 0.64 on makes the cover some seconds after the change.
    /// It is looked for a few times, until it is there or for good, and
    /// once for all the times that passed while the server was out of reach.
    #[test]
    fn a_cover_made_later_is_looked_for_a_few_times() {
        let songs = ["sonic:track:a", "sonic:track:b"];
        let uncovered = || covered(mix("tuesday", 2), "monday");
        for comes in [true, false] {
            let (mut app, ctx, now) = app_that_changed_mix(Page::Playlist("mix".into()));
            let read_after = |app: &mut App, seconds| {
                app.poll_awaited_covers(&ctx, now + Duration::from_secs(seconds));
                playlist_reads(app)
            };
            assert_eq!(read_after(&mut app, 0), ["rows"], "the page's own read");
            answer_mix_rows(&mut app, uncovered(), &songs);
            assert_eq!(app.known_playlist("mix"), Some(&uncovered()));
            assert_eq!(read_after(&mut app, 1), ["cover"], "under the id it had");

            assert_eq!(read_after(&mut app, 2), ["check"]);
            answer_cover_read(&mut app, uncovered());
            assert!(read_after(&mut app, 7).is_empty());
            assert_eq!(read_after(&mut app, 8), ["check"]);
            if comes {
                answer_cover_read(&mut app, mix("tuesday", 2));
                assert_eq!(*held_mix(&app), mix("tuesday", 2));
                assert_eq!(app.known_playlist("mix"), Some(&mix("tuesday", 2)));
            } else {
                answer_cover_read(&mut app, uncovered());
                assert_eq!(read_after(&mut app, 30), ["check"]);
                answer_cover_read(&mut app, uncovered());
            }
            assert!(read_after(&mut app, 60).is_empty());
            assert!(read_after(&mut app, 600).is_empty());
            app.backend.shutdown();
        }

        let (mut app, ctx, now) = app_that_changed_mix(Page::Home);
        app.offline = true;
        app.poll_awaited_covers(&ctx, now + Duration::from_secs(9));
        assert!(playlist_reads(&app).is_empty());
        app.offline = false;
        app.poll_awaited_covers(&ctx, now + Duration::from_secs(9));
        app.poll_awaited_covers(&ctx, now + Duration::from_secs(10));
        assert_eq!(playlist_reads(&app), ["check"], "one for all it missed");
        app.backend.shutdown();
    }

    /// Of two quick changes, the cover of the first can come first, and is
    /// not the one to stop at.
    #[test]
    fn the_cover_of_an_earlier_change_is_not_the_last() {
        let (mut app, ctx, now) = app_that_changed_mix(Page::Home);
        change_mix(&mut app, &ctx);
        app.poll_awaited_covers(&ctx, now + Duration::from_secs(1));
        answer_cover_read(&mut app, covered(mix("wednesday", 3), "tuesday"));
        assert_eq!(held_mix(&app).images, mix("tuesday", 0).images);
        app.poll_awaited_covers(&ctx, now + Duration::from_secs(5));
        answer_cover_read(&mut app, mix("wednesday", 3));
        assert_eq!(app.known_playlist("mix"), Some(&mix("wednesday", 3)));
        assert_eq!(playlist_reads(&app), ["check", "check"]);
        app.poll_awaited_covers(&ctx, now + Duration::from_secs(60));
        assert!(playlist_reads(&app).is_empty());
        app.backend.shutdown();
    }

    /// What the list of playlists said before another change, or before new
    /// details were saved, does not undo them.
    #[test]
    fn a_cover_read_overtaken_by_the_listener_changes_nothing() {
        for renamed in [false, true] {
            let (mut app, ctx, now) = app_that_changed_mix(Page::Home);
            app.poll_awaited_covers(&ctx, now);
            let asked = app.load_generation;
            let expected = if renamed {
                app.open_playlist_editor(Box::new(PlaylistEditor::new(&mix("monday", 1))));
                let generation = app.load_generation;
                let editor = app.playlist_editor(generation).unwrap();
                editor.name = "Renamed".into();
                editor.saving = true;
                app.handle_api(ApiResponse::PlaylistUpdated {
                    generation,
                    result: Ok(Some(mix("monday", 1))),
                });
                Playlist {
                    name: "Renamed".into(),
                    public: Some(false),
                    ..mix("monday", 1)
                }
            } else {
                change_mix(&mut app, &ctx);
                Playlist {
                    snapshot_id: None,
                    ..mix("monday", 1)
                }
            };
            app.handle_api(listed_with(mix("tuesday", 2), asked));
            assert_eq!(app.known_playlist("mix"), Some(&expected));
            assert_eq!(held_mix(&app).images, mix("monday", 0).images);

            // The change that is still owed a cover gets one.
            app.backend.asked_api();
            app.poll_awaited_covers(&ctx, now + Duration::from_secs(5));
            assert_eq!(playlist_reads(&app), ["check"]);
            answer_cover_read(&mut app, mix("wednesday", 2));
            assert_eq!(app.known_playlist("mix"), Some(&mix("wednesday", 2)));
            app.backend.shutdown();
        }
    }

    /// A server may give a changed playlist another picture under the id the
    /// last one had. The copies kept here are held against it once, and with
    /// another picture come other colours.
    #[test]
    fn a_cover_that_keeps_its_id_is_compared_with_the_servers() {
        let (mut app, ctx, now) = app_that_changed_mix(Page::Home);
        app.poll_awaited_covers(&ctx, now);
        app.backend.asked_api();
        let url = pick_image(&mix("monday", 0).images, 64)
            .unwrap()
            .to_string();
        answer_cover_read(&mut app, covered(mix("tuesday", 2), "monday"));
        assert!(matches!(
            app.backend.asked_api().as_slice(),
            [ApiRequest::RecheckCover { url: asked }] if *asked == url
        ));
        app.accents.insert(url.clone(), Color32::RED);
        app.accent_pending.clear();
        app.handle_api(ApiResponse::CoverRechecked {
            url: url.clone(),
            changed: true,
        });
        assert!(app.accent_pending.contains(&url));
        assert_eq!(app.tint_for(Some(&url)), Some(Color32::RED), "until then");
        app.handle_backend_events(vec![Event::Accent {
            url: url.clone(),
            palette: Ok(Vec::new()),
        }]);
        assert_eq!(app.tint_for(Some(&url)), None);

        app.poll_awaited_covers(&ctx, now + Duration::from_secs(60));
        assert!(playlist_reads(&app).is_empty(), "that was the new cover");
        app.backend.shutdown();
    }

    /// A cover uploaded after a change is the playlist's cover: no read from
    /// before it brings back another, and none is awaited any more. After a
    /// later change it shows until the server's copy of it is there, also
    /// under another id.
    #[test]
    fn an_uploaded_cover_survives_the_cover_update_after_a_change() {
        let songs = ["sonic:track:a", "sonic:track:b"];
        let (mut app, ctx, now) = app_that_changed_mix(Page::Playlist("mix".into()));
        app.navidrome = true;
        let rows_asked = app.playlist_pages["mix"].generation;
        app.poll_awaited_covers(&ctx, now + Duration::from_secs(2));
        let list_asked = app.load_generation;
        assert_eq!(playlist_reads(&app), ["rows", "check"]);

        // The cover it replaces was painted, and an older upload once had the
        // id this one gets.
        let small = |snapshot: &str| {
            pick_image(&mix(snapshot, 0).images, 64)
                .unwrap()
                .to_string()
        };
        let scaled = crate::images::scaled_uri(&small("monday"), 64);
        app.backend
            .art()
            .note_texture(&small("monday"), &scaled, 64, 64);
        app.accents.insert(small("uploaded"), Color32::BLUE);
        let preview = ctx.load_texture(
            "upload",
            egui::ColorImage::filled([8, 8], egui::Color32::RED),
            egui::TextureOptions::LINEAR,
        );
        app.open_playlist_editor(Box::new(PlaylistEditor::new(held_mix(&app))));
        let generation = app.load_generation;
        let editor = app.playlist_editor(generation).unwrap();
        editor.change = CoverChange::Upload(crate::images::CoverUpload {
            preview: preview.clone(),
            bytes: std::sync::Arc::from([]),
        });
        editor.saving = true;
        app.handle_api(ApiResponse::PlaylistUpdated {
            generation,
            result: Ok(Some(mix("uploaded", 2))),
        });
        let assert_shown = |app: &App, snapshot: &str| {
            let images = &mix(snapshot, 0).images;
            assert_eq!(held_mix(app).images, *images);
            assert_eq!(app.known_playlist("mix").unwrap().images, *images);
            // Painted before the preview would be, if there were one.
            assert_eq!(app.backend.art().nearest_copy(&small(snapshot), 64), None);
            let shown = app.backend.art().upload_preview(&small(snapshot));
            assert_eq!(shown.map(|it| it.id()), Some(preview.id()));
        };
        assert_shown(&app, "uploaded");
        assert!(app.accent_pending.contains(&small("uploaded")));

        app.handle_api(listed_with(mix("tuesday", 2), list_asked));
        let mut rows = playlist_rows("mix", rows_asked, &songs);
        if let ApiResponse::PlaylistItems { details, .. } = &mut rows {
            *details = Some(mix("tuesday", 2));
        }
        app.handle_api(rows);
        assert_eq!(shown_playlist_rows(&app, "mix"), songs, "only the rows");
        assert_shown(&app, "uploaded");
        app.backend.asked_api();
        app.poll_awaited_covers(&ctx, now + Duration::from_secs(60));
        assert!(playlist_reads(&app).is_empty());

        change_mix(&mut app, &ctx);
        answer_mix_rows(&mut app, covered(mix("wednesday", 2), "uploaded"), &songs);
        assert_shown(&app, "uploaded");
        app.poll_awaited_covers(&ctx, Instant::now() + Duration::from_secs(2));
        answer_cover_read(&mut app, mix("wednesday", 2));
        assert_shown(&app, "wednesday");
        app.backend.shutdown();
    }

    /// The songs saved on the disk before a change here are not taken for the
    /// playlist, though the details on its page are still the ones they were
    /// saved with. A change said to have failed may have been made as well.
    #[test]
    fn songs_saved_before_a_change_do_not_outlive_it() {
        let songs = ["sonic:track:a", "sonic:track:b"];
        for result in [Ok(None), Err(crate::api::subsonic::ApiError::NotSignedIn)] {
            let (mut app, ctx, _) = app_showing_mix(&songs[..1]);
            app.account_id = Some("me".into());
            add_to_mix(&mut app, &ctx, result);
            app.handle_backend_events(vec![Event::PlaylistCache {
                account_id: "me".into(),
                id: "mix".into(),
                snapshot: "monday".into(),
                items: song_rows(&songs[..1]),
            }]);
            answer_mix_rows(&mut app, mix("tuesday", 2), &songs);
            assert_eq!(shown_playlist_rows(&app, "mix"), songs);
            assert_eq!(*held_mix(&app), mix("tuesday", 2));
            app.backend.shutdown();
        }
    }

    /// A playlist's details name the version its rows are of, so those of
    /// another read are not taken: a check would find nothing to read.
    #[test]
    fn a_playlists_details_are_those_of_its_rows() {
        let songs = ["sonic:track:a", "sonic:track:b"];
        let details = |app: &mut App, snapshot: &str| {
            let generation = app.playlist_pages["mix"].generation;
            app.handle_api(ApiResponse::Playlist {
                id: "mix".into(),
                generation,
                result: Ok(mix(snapshot, 2)),
            });
        };
        let mut app = app_opening_mix();
        answer_mix_rows(&mut app, mix("monday", 2), &songs);
        details(&mut app, "tuesday");
        assert_eq!(*held_mix(&app), mix("monday", 2), "read after its rows");
        app.backend.shutdown();

        let mut app = app_opening_mix();
        app.account_id = Some("me".into());
        details(&mut app, "monday");
        app.handle_backend_events(vec![Event::PlaylistCache {
            account_id: "me".into(),
            id: "mix".into(),
            snapshot: "monday".into(),
            items: song_rows(&songs),
        }]);
        assert!(app.playlist_pages["mix"].cache_complete);
        answer_mix_rows(&mut app, mix("tuesday", 1), &songs[1..]);
        assert_eq!(shown_playlist_rows(&app, "mix"), songs);
        assert_eq!(*held_mix(&app), mix("monday", 2), "its rows were not taken");
        app.backend.shutdown();
    }

    /// A playlist cache whose snapshot matches but whose song count does not
    /// is not the list, so it is never taken for it, and the live rows
    /// replace it; one that agrees on both is adopted whole.
    #[test]
    fn a_playlist_cache_must_match_the_server_song_count() {
        let cached = ["sonic:track:cached"; 4];
        let live = ["sonic:track:a", "sonic:track:b", "sonic:track:c"];
        for (count, adopted) in [(4, false), (3, true)] {
            let cached = &cached[..count];
            let mut app = headless_app();
            app.playlist_pages.insert(
                "mix".into(),
                PlaylistPage {
                    playlist: Loadable::Loaded(mix("monday", 3)),
                    pending_cache: Some(SavedPlaylist::new("monday".into(), song_rows(cached), 1)),
                    ..Default::default()
                },
            );
            app.try_adopt_playlist_cache("mix");
            let page = &app.playlist_pages["mix"];
            assert_eq!(page.cache_complete, adopted, "{count} cached songs");
            assert_eq!(page.items.items.len(), if adopted { 3 } else { 0 });
            assert_eq!(page.pending_cache.is_none(), adopted);

            app.handle_api(playlist_rows("mix", 0, &live));
            let shown = if adopted { cached } else { &live[..] };
            assert_eq!(shown_playlist_rows(&app, "mix"), shown);
            assert!(app.playlist_pages["mix"].pending_cache.is_none());
            app.backend.shutdown();
        }
    }

    /// Saved songs show the hearts they were saved with, except where this
    /// session knows better: it changed one, or the server's answer says so.
    #[test]
    fn saved_songs_show_their_hearts_until_the_server_says_otherwise() {
        let hearted = |uris: &[&str], hearted: bool| {
            let mut rows = song_rows(uris);
            for row in &mut rows {
                let Some(PlayableItem::Track(track)) = &mut row.item else {
                    unreachable!()
                };
                track.starred = Some(hearted);
            }
            rows
        };
        let songs = ["sonic:track:a", "sonic:track:b", "sonic:track:c"];
        let mut app = app_opening_mix();
        app.account_id = Some("me".into());
        app.saved.insert(songs[1].into(), false);
        app.handle_backend_events(vec![Event::PlaylistCache {
            account_id: "me".into(),
            id: "mix".into(),
            snapshot: "monday".into(),
            items: hearted(&songs, true),
        }]);
        let hearts = |app: &App| songs.map(|song| app.is_saved(song).unwrap());
        assert_eq!(hearts(&app), [true, false, true]);

        let generation = app.playlist_pages["mix"].generation;
        app.handle_api(ApiResponse::Playlist {
            id: "mix".into(),
            generation,
            result: Ok(mix("monday", 3)),
        });
        assert!(app.playlist_pages["mix"].cache_complete);
        assert_eq!(hearts(&app), [true, false, true], "confirmed");
        app.handle_api(ApiResponse::PlaylistItems {
            id: "mix".into(),
            offset: 0,
            generation,
            details: None,
            result: Ok(crate::api::models::Page {
                items: hearted(&songs[..1], false),
                total: 3,
                ..Default::default()
            }),
        });
        assert_eq!(hearts(&app), [false, false, true], "one changed elsewhere");
        assert_eq!(shown_playlist_rows(&app, "mix"), songs);
        app.handle_api(ApiResponse::WholePlaylist {
            id: "mix".into(),
            generation,
            result: Ok((mix("monday", 3), hearted(&songs, true))),
        });
        app.poll_open_playlist(&egui::Context::default(), Instant::now());
        assert_eq!(hearts(&app), [true; 3], "as a check found them");
        app.backend.shutdown();
    }

    /// Saved songs that come once the server's are in change nothing when
    /// they are not the same list: not the rows, nor which are picked.
    #[test]
    fn saved_songs_that_come_late_are_dropped() {
        let songs = ["sonic:track:a", "sonic:track:b"];
        let (mut app, ..) = app_showing_mix(&songs);
        app.account_id = Some("me".into());
        let key = Page::Playlist("mix".into());
        app.drawn_rows = Some((key.clone(), [0, 1].into()));
        app.pick_rows(&key, "the server's", [1].into());
        app.handle_backend_events(vec![Event::PlaylistCache {
            account_id: "me".into(),
            id: "mix".into(),
            snapshot: "sunday".into(),
            items: song_rows(&["sonic:track:b", "sonic:track:a"]),
        }]);
        assert!(app.playlist_pages["mix"].pending_cache.is_none());
        assert_eq!(shown_playlist_rows(&app, "mix"), songs);
        assert_eq!(app.picked_rows(&key), Some(&[1].into()));
        app.backend.shutdown();
    }

    /// A playlist on screen shows the songs saved on disk until the server
    /// says what it holds, also when it is asked again after a failure. A
    /// song picked meanwhile stays picked, whether the server confirms the
    /// saved ones or its own take their place.
    #[test]
    fn saved_songs_stay_until_the_server_answers_and_keep_their_picks() {
        let saved = ["sonic:track:a", "sonic:track:b"];
        let changed = ["sonic:track:new", "sonic:track:b", "sonic:track:a"];
        for (snapshot, live, picked) in [("monday", &saved[..], 0), ("tuesday", &changed[..], 2)] {
            let mut app = app_opening_mix();
            app.account_id = Some("me".into());
            let key = Page::Playlist("mix".into());
            app.handle_backend_events(vec![Event::PlaylistCache {
                account_id: "me".into(),
                id: "mix".into(),
                snapshot: "monday".into(),
                items: song_rows(&saved),
            }]);
            app.drawn_rows = Some((key.clone(), [0, 1].into()));
            app.pick_rows(&key, "the saved ones", [0].into());
            let ctx = egui::Context::default();
            let shows_saved = |app: &mut App| {
                app.poll_open_playlist(&ctx, Instant::now());
                app.playlist_pages["mix"].pending_cache.is_some()
            };
            let details = |app: &mut App, result| {
                app.handle_api(ApiResponse::Playlist {
                    id: "mix".into(),
                    generation: app.playlist_pages["mix"].generation,
                    result,
                });
            };
            assert!(shows_saved(&mut app));
            details(&mut app, Err(crate::api::subsonic::ApiError::NotSignedIn));
            assert!(shows_saved(&mut app), "the server cannot say");
            app.apply(Action::Reload(key.clone()), &ctx);
            assert!(shows_saved(&mut app), "it is asked again");

            app.rows_held = true;
            details(&mut app, Ok(mix(snapshot, live.len())));
            assert!(app.playlist_pages["mix"].pending_cache.is_some(), "pressed");
            assert_eq!(shows_saved(&mut app), snapshot != "monday");
            let generation = app.playlist_pages["mix"].generation;
            app.handle_api(playlist_rows("mix", generation, live));
            assert!(!shows_saved(&mut app), "the server's songs are in");
            assert_eq!(shown_playlist_rows(&app, "mix"), live);
            assert_eq!(app.picked_rows(&key), Some(&[picked].into()));
            app.backend.shutdown();
        }
    }

    #[test]
    fn page_caches_keep_the_open_page_and_the_playing_context() {
        let mut app = headless_app();
        app.assumed_context = Some(AssumedContext {
            uri: "sonic:album:al0".into(),
            shuffle: None,
            at: Instant::now(),
        });
        for index in 0..20 {
            let id = format!("al{index}");
            app.album_pages.insert(id.clone(), AlbumPage::default());
            app.open(Page::Album(id));
        }
        assert_eq!(app.album_pages.len(), 16);
        assert!(
            app.album_pages.contains_key("al0"),
            "the playing album stays"
        );
        assert!(app.album_pages.contains_key("al19"), "the open album stays");
        assert!(
            !app.album_pages.contains_key("al1"),
            "the oldest goes first"
        );
        assert!(app.album_pages.contains_key("al18"));

        // Opening an old page again makes it recent.
        app.open(Page::Album("al6".into()));
        for index in 20..24 {
            let id = format!("al{index}");
            app.album_pages.insert(id.clone(), AlbumPage::default());
            app.open(Page::Album(id));
        }
        assert!(app.album_pages.contains_key("al6"));
        assert!(!app.album_pages.contains_key("al7"));
        app.backend.shutdown();
    }

    /// Next, Previous, a queue jump and an end of track with nothing opened
    /// ahead of it load the next song while the last one is still on
    /// screen. The engine says so with `Loading`, and the transport's disc
    /// spins until the song starts, or until the load fails: a failed load
    /// never reaches Playing, so it must not leave the spinner behind.
    #[test]
    fn a_load_mid_song_spins_the_transport_until_it_starts_or_fails() {
        let mut app = headless_app();
        let track = |uri: &str| {
            Some(crate::engine::LocalTrack {
                uri: uri.into(),
                title: uri.into(),
                duration_ms: 100_000,
                ..Default::default()
            })
        };
        let playing = LocalState {
            connected: true,
            playback: Playback::Playing,
            track: track("sonic:track:a"),
            position_ms: 30_000,
            ..Default::default()
        };
        let spinning = |app: &mut App| {
            app.refresh_frame_now();
            app.now_playing().is_some_and(|now| now.loading)
        };
        app.handle_local(playing.clone());
        assert!(!spinning(&mut app));

        let loading = LocalState {
            playback: Playback::Loading,
            position_ms: 0,
            ..playing.clone()
        };
        app.handle_local(loading.clone());
        assert!(spinning(&mut app), "the next song is loading");

        app.handle_local(LocalState {
            playback: Playback::Playing,
            track: track("sonic:track:b"),
            track_sequence: 1,
            ..loading.clone()
        });
        assert!(!spinning(&mut app), "the next song started");

        app.handle_local(loading.clone());
        assert!(spinning(&mut app));
        app.handle_local(LocalState {
            playback: Playback::Stopped,
            error: Some("The server would not stream this song.".into()),
            ..loading
        });
        assert!(!spinning(&mut app), "the load failed");
        app.backend.shutdown();
    }

    /// A short song played twice in a row is two plays, each counted once
    /// it has been listened to long enough; pausing or seeking one play does
    /// not count it again.
    #[test]
    fn each_repeat_of_a_short_song_earns_its_own_history_entry() {
        let mut app = headless_app();
        app.plays = crate::history::History::default();
        for sequence in [1, 2] {
            app.handle_local(LocalState {
                connected: true,
                playback: Playback::Playing,
                track_sequence: sequence,
                track: Some(crate::engine::LocalTrack {
                    uri: "sonic:track:short".into(),
                    title: "Short interlude".into(),
                    duration_ms: 40_000,
                    ..Default::default()
                }),
                ..Default::default()
            });
            app.note_listening();
            assert_eq!(app.plays.plays().len(), sequence as usize - 1);
            let listening = app.listening.as_mut().unwrap();
            assert!(!listening.recorded, "the new play is counted separately");
            listening.playing_since = Some(Instant::now() - Duration::from_secs(21));
            app.note_listening();
            assert_eq!(app.plays.plays().len(), sequence as usize);

            let mut paused = app.local.clone();
            paused.playback = Playback::Paused;
            paused.seek_sequence += 1;
            app.handle_local(paused);
            app.note_listening();
            let mut resumed = app.local.clone();
            resumed.playback = Playback::Playing;
            app.handle_local(resumed);
            app.note_listening();
            assert_eq!(app.plays.plays().len(), sequence as usize);
        }
        app.backend.shutdown();
    }

    fn playing_for_seek(app: &mut App) {
        app.handle_local(LocalState {
            connected: true,
            playback: Playback::Playing,
            track_sequence: 1,
            track: Some(crate::engine::LocalTrack {
                uri: "sonic:track:seek".into(),
                title: "Seek me".into(),
                duration_ms: 180_000,
                ..Default::default()
            }),
            position_ms: 10_000,
            position_at: Some(Instant::now()),
            seek_sequence: 1,
            ..Default::default()
        });
    }

    /// A seek shows where it asked for at once, and a snapshot from before
    /// the engine carried it out does not pull the bar back.
    #[test]
    fn a_seek_holds_its_place_until_the_engine_carries_it_out() {
        let mut app = headless_app();
        playing_for_seek(&mut app);

        app.seek(95_000);
        let shown = app.now_playing().expect("playing").position_ms;
        assert!((95_000..96_000).contains(&shown), "shown at {shown}");

        let mut stale = app.local.clone();
        stale.position_ms = 11_000;
        stale.position_at = Some(Instant::now());
        app.handle_local(stale);
        let shown = app.now_playing().expect("playing").position_ms;
        assert!(shown >= 95_000, "a stale snapshot moved the bar to {shown}");

        let mut landed = app.local.clone();
        landed.seek_sequence = 2;
        landed.position_ms = 95_200;
        landed.position_at = None;
        landed.playback = Playback::Paused;
        app.handle_local(landed);
        assert!(app.held_seek.is_none());
        assert_eq!(app.now_playing().map(|now| now.position_ms), Some(95_200));
        app.backend.shutdown();
    }

    /// Two seeks in a row are held until the second lands: the answer to
    /// the first is already out of date.
    #[test]
    fn the_first_of_two_seeks_landing_does_not_release_the_second() {
        let mut app = headless_app();
        playing_for_seek(&mut app);
        app.local.playback = Playback::Paused;
        app.local.position_at = None;

        app.seek(40_000);
        app.seek(120_000);
        let mut first = app.local.clone();
        first.seek_sequence = 2;
        first.position_ms = 40_000;
        app.handle_local(first);
        assert_eq!(app.now_playing().map(|now| now.position_ms), Some(120_000));

        let mut second = app.local.clone();
        second.seek_sequence = 3;
        second.position_ms = 120_100;
        app.handle_local(second);
        assert!(app.held_seek.is_none());
        assert_eq!(app.now_playing().map(|now| now.position_ms), Some(120_100));
        app.backend.shutdown();
    }

    /// Another song starting is not an answer to the seek, but the seek no
    /// longer applies: the new song's own place is shown.
    #[test]
    fn a_new_song_lets_go_of_a_held_seek() {
        let mut app = headless_app();
        playing_for_seek(&mut app);
        app.seek(95_000);

        let mut next = app.local.clone();
        next.track_sequence = 2;
        next.track = Some(crate::engine::LocalTrack {
            uri: "sonic:track:next".into(),
            duration_ms: 200_000,
            ..Default::default()
        });
        next.position_ms = 0;
        next.position_at = None;
        next.playback = Playback::Loading;
        app.handle_local(next);
        assert!(app.held_seek.is_none());
        assert_eq!(app.now_playing().map(|now| now.position_ms), Some(0));
        app.backend.shutdown();
    }

    fn listener(username: &str, player: Option<&str>, song: &str) -> crate::listeners::Listener {
        crate::listeners::Listener {
            username: username.into(),
            player: player.map(str::to_string),
            minutes_ago: 0,
            playing: true,
            track: Track {
                id: Some(song.into()),
                uri: format!("sonic:track:{song}"),
                name: format!("Song {song}"),
                ..Track::default()
            },
        }
    }

    fn asked_who_listens(app: &App) -> usize {
        app.backend
            .asked_api()
            .iter()
            .filter(|request| matches!(request, ApiRequest::NowPlaying { .. }))
            .count()
    }

    /// Listening activity takes the right panel's place: opening it closes
    /// the Queue and Lyrics, and opening either of them closes it.
    #[test]
    fn listening_activity_swaps_places_with_the_queue_and_lyrics() {
        let ctx = egui::Context::default();
        let mut app = test_app("listeners-panel-swap");
        app.show_queue_panel = true;
        app.apply(Action::ToggleListenersPanel, &ctx);
        assert!(app.show_listeners_panel && !app.show_queue_panel);
        app.apply(Action::ToggleQueuePanel, &ctx);
        assert!(app.show_queue_panel && !app.show_listeners_panel);
        app.apply(Action::ToggleListenersPanel, &ctx);
        app.apply(Action::ToggleLyricsPanel, &ctx);
        assert!(app.show_lyrics_panel && !app.show_listeners_panel);
        app.apply(Action::ToggleListenersPanel, &ctx);
        assert!(app.show_listeners_panel && !app.show_lyrics_panel);
        app.apply(Action::ToggleListenersPanel, &ctx);
        assert!(!app.show_listeners_panel && !app.show_queue_panel && !app.show_lyrics_panel);
        app.apply(Action::ToggleListenersPanel, &ctx);
        app.apply(Action::SignOut, &ctx);
        assert!(!app.show_listeners_panel, "signing out closes it");
        app.backend.shutdown();
    }

    /// The server is asked who listens when the panel opens and every 15
    /// seconds after an answer while it stays open and in sight; never
    /// while it is closed, the window is hidden, or an answer is on its way.
    #[test]
    fn listening_activity_asks_only_while_it_is_open() {
        let ctx = egui::Context::default();
        let mut app = test_app("listeners-poll");
        app.auth = AuthStatus::Connected {
            username: "me".into(),
        };
        let long_ago = || Instant::now().checked_sub(LISTENERS_POLL).unwrap();
        app.backend.asked_api();
        app.poll_listeners(&ctx);
        assert_eq!(asked_who_listens(&app), 0, "closed, nobody is asked");

        app.apply(Action::ToggleListenersPanel, &ctx);
        assert_eq!(asked_who_listens(&app), 1, "opening asks at once");
        assert!(app.listeners.is_loading());
        app.poll_listeners(&ctx);
        assert_eq!(asked_who_listens(&app), 0, "one question at a time");

        app.receive_listeners(app.listeners_generation, Ok(Vec::new()));
        assert_eq!(app.listeners, Loadable::Loaded(Vec::new()));
        app.poll_listeners(&ctx);
        assert_eq!(asked_who_listens(&app), 0, "a fresh answer waits");
        app.listeners_fetched_at = Some(long_ago());
        app.poll_listeners(&ctx);
        assert_eq!(asked_who_listens(&app), 1, "15 seconds on, it asks again");
        app.receive_listeners(app.listeners_generation, Ok(Vec::new()));

        app.window_hidden = true;
        app.listeners_fetched_at = Some(long_ago());
        app.poll_listeners(&ctx);
        assert_eq!(asked_who_listens(&app), 0, "a hidden window asks nothing");
        app.window_hidden = false;

        app.apply(Action::ToggleListenersPanel, &ctx);
        app.listeners_fetched_at = Some(long_ago());
        app.poll_listeners(&ctx);
        assert_eq!(asked_who_listens(&app), 0, "closed again, it stops");
        app.backend.shutdown();
    }

    /// This app's own report never lists it, also when the server still
    /// has the song before the one now playing; the same account in another
    /// player stays.
    #[test]
    fn listening_activity_leaves_this_app_out() {
        let ctx = egui::Context::default();
        let mut app = test_app("listeners-self");
        app.user = Some(User {
            id: "me".into(),
            ..User::default()
        });
        app.local.track = Some(crate::engine::LocalTrack {
            uri: "sonic:track:s1".into(),
            ..Default::default()
        });
        app.local.playback = Playback::Playing;
        app.apply(Action::ToggleListenersPanel, &ctx);
        app.receive_listeners(
            app.listeners_generation,
            Ok(vec![
                listener("me", Some("fastsonic"), "s1"),
                listener("me", Some("NavidromeUI"), "s1"),
                listener("ann", Some("fastsonic"), "s1"),
            ]),
        );
        let names = |app: &App| -> Vec<(String, Option<String>)> {
            app.listeners
                .get()
                .unwrap()
                .iter()
                .map(|listener| (listener.username.clone(), listener.player.clone()))
                .collect()
        };
        assert_eq!(
            names(&app),
            [
                ("me".to_string(), Some("NavidromeUI".to_string())),
                ("ann".to_string(), Some("fastsonic".to_string())),
            ]
        );

        // The next song starts before the server hears of it.
        app.local.track = Some(crate::engine::LocalTrack {
            uri: "sonic:track:s2".into(),
            ..Default::default()
        });
        app.refresh_listeners();
        app.receive_listeners(
            app.listeners_generation,
            Ok(vec![
                listener("me", Some("fastsonic"), "s1"),
                listener("ann", None, "s2"),
            ]),
        );
        assert_eq!(names(&app), [("ann".to_string(), None)]);
        app.backend.shutdown();
    }

    /// A refresh that fails keeps the people already on screen; only a
    /// first read that fails says so.
    #[test]
    fn a_failed_listeners_refresh_keeps_the_last_answer() {
        let mut app = test_app("listeners-refresh");
        app.refresh_listeners();
        assert!(app.listeners.is_loading());
        let ann = listener("ann", None, "s1");
        app.receive_listeners(app.listeners_generation, Ok(vec![ann.clone()]));
        app.refresh_listeners();
        assert!(app.listeners_in_flight);
        assert_eq!(app.listeners.get(), Some(&vec![ann.clone()]));
        app.receive_listeners(
            app.listeners_generation,
            Err(crate::api::subsonic::ApiError::NotSignedIn),
        );
        assert_eq!(app.listeners.get(), Some(&vec![ann]));
        assert!(!app.listeners_in_flight);

        app.reset_data();
        app.refresh_listeners();
        app.receive_listeners(
            app.listeners_generation,
            Err(crate::api::subsonic::ApiError::NotSignedIn),
        );
        assert!(matches!(app.listeners, Loadable::Failed(_)));
        app.backend.shutdown();
    }

    /// An answer for the account that signed out never fills the panel for
    /// the next one.
    #[test]
    fn listeners_from_a_signed_out_account_are_dropped() {
        let mut app = test_app("listeners-account");
        app.refresh_listeners();
        let asked = app.listeners_generation;
        app.reset_data();
        assert!(!app.listeners_in_flight);
        assert_eq!(app.listeners, Loadable::NotLoaded);
        app.receive_listeners(asked, Ok(vec![listener("ann", None, "s1")]));
        assert_eq!(app.listeners, Loadable::NotLoaded);
        app.backend.shutdown();
    }

    #[test]
    fn identical_error_toasts_are_collapsed() {
        let mut app = headless_app();
        app.toast_error("Couldn't start playback: the server is not answering.");
        app.toast_error("Couldn't start playback: the server is not answering.");
        assert_eq!(app.toasts.len(), 1, "the same failure is shown once");

        app.toast_error("Couldn't skip: the server is not answering.");
        assert_eq!(app.toasts.len(), 2, "a different failure is still news");

        // Once the newest toast has faded, saying it again is news too.
        app.toasts.last_mut().unwrap().created = Instant::now() - Duration::from_secs(5);
        app.toast_error("Couldn't skip: the server is not answering.");
        assert_eq!(app.toasts.len(), 3);
        app.backend.shutdown();
    }

    /// A signed-in app paused on a 200 second song with these lyrics, shown
    /// in the side panel or in full screen. Nothing reaches a server or
    /// comes from the engine, so the song stands where a test puts it.
    fn app_showing_lyrics(
        lines: Vec<crate::lyrics::Line>,
        synced: bool,
        fullscreen: bool,
    ) -> (egui::Context, App) {
        let mut app = headless_app();
        app.offline = true;
        app.backend.set_offline(true);
        let ctx = egui::Context::default();
        app.attach(&ctx);
        app.auth = AuthStatus::Connected {
            username: "alice".into(),
        };
        app.user = Some(User {
            id: "alice".into(),
            ..Default::default()
        });
        app.settings.sidebar_visible = false;
        app.history = vec![Page::Search];
        app.history_index = 0;
        app.local.track = Some(crate::engine::LocalTrack {
            uri: "sonic:track:words".into(),
            title: "Words".into(),
            duration_ms: 200_000,
            ..Default::default()
        });
        app.local.playback = Playback::Paused;
        app.show_lyrics_panel = !fullscreen;
        app.lyrics_fullscreen = fullscreen.then_some(false);
        app.lyrics_uri = Some("sonic:track:words".into());
        app.lyrics = Loadable::Loaded(Some(crate::lyrics::Lyrics {
            lines,
            synced,
            instrumental: false,
        }));
        (ctx, app)
    }

    /// Draws that app 200 ms after its last frame, and answers how soon it
    /// wants to be drawn again: `Duration::MAX` when nothing moves.
    fn lyrics_frame(ctx: &egui::Context, app: &mut App, minimized: bool) -> Duration {
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            time: Some(ctx.input(|input| input.time) + 0.2),
            ..Default::default()
        };
        let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
        viewport.fullscreen = Some(app.lyrics_fullscreen.is_some());
        viewport.minimized = Some(minimized);
        let mut output = ctx.run_ui(input, |ui| {
            app.background_frame(ui.ctx());
            app.frame_ui(ui);
        });
        output.textures_delta.clear();
        output.viewport_output[&egui::ViewportId::ROOT].repaint_delay
    }

    /// The same once the lyrics are in place and their scroll has ended.
    fn settled_lyrics_frame(ctx: &egui::Context, app: &mut App, minimized: bool) -> Duration {
        for _ in 0..9 {
            lyrics_frame(ctx, app, minimized);
        }
        lyrics_frame(ctx, app, minimized)
    }

    /// Untimed lyrics while paused stop asking for repaints once they are
    /// in place, in the side panel and in full screen, at the start and the
    /// end of a song too, and when they are short enough to fit in view. A
    /// seek moves them once, and then they rest again.
    #[test]
    fn paused_untimed_lyrics_do_not_repaint_continuously() {
        for fullscreen in [false, true] {
            for (count, position_ms) in
                [(80, 0), (80, 100_000), (80, 200_000), (5, 0), (5, 200_000)]
            {
                let what = format!("fullscreen={fullscreen}, {count} lines, {position_ms} ms");
                let lines = (0..count)
                    .map(|i| crate::lyrics::Line {
                        at_ms: None,
                        text: format!("Untimed lyric line {i}"),
                        ..Default::default()
                    })
                    .collect();
                let (ctx, mut app) = app_showing_lyrics(lines, false, fullscreen);
                app.local.position_ms = position_ms;
                assert_eq!(
                    settled_lyrics_frame(&ctx, &mut app, false),
                    Duration::MAX,
                    "still repainting ({what})"
                );
                assert_eq!(
                    app.lyrics_line_shown,
                    Some(LyricsPosition::Clock {
                        position_ms,
                        duration_ms: 200_000,
                    }),
                    "the lyrics are drawn and placed ({what})"
                );

                app.local.position_ms = 120_000;
                let scrolls = lyrics_frame(&ctx, &mut app, false) == Duration::ZERO;
                assert_eq!(scrolls, count == 80, "a seek ({what})");
                assert_eq!(
                    settled_lyrics_frame(&ctx, &mut app, false),
                    Duration::MAX,
                    "still repainting after a seek ({what})"
                );
                app.backend.shutdown();
            }
        }
    }

    /// Timed lyrics while paused rest too: before the first line, on one in
    /// the middle and on one near the end.
    #[test]
    fn paused_timed_lyrics_do_not_repaint_continuously() {
        for fullscreen in [false, true] {
            for (position_ms, line) in [(0, None), (50_000, Some(19)), (195_000, Some(77))] {
                let what = format!("fullscreen={fullscreen}, {position_ms} ms");
                let lines = (1..=80)
                    .map(|i| crate::lyrics::Line {
                        at_ms: Some(i * 2_500),
                        text: format!("Timed lyric line {i}"),
                        ..Default::default()
                    })
                    .collect();
                let (ctx, mut app) = app_showing_lyrics(lines, true, fullscreen);
                app.local.position_ms = position_ms;
                assert_eq!(
                    settled_lyrics_frame(&ctx, &mut app, false),
                    Duration::MAX,
                    "still repainting ({what})"
                );
                assert_eq!(
                    app.lyrics_line_shown,
                    Some(LyricsPosition::Line(line)),
                    "the lyrics are drawn and placed ({what})"
                );
                app.backend.shutdown();
            }
        }
    }

    /// Lyrics that time their words draw at the filling rate only while a
    /// word fills in front of the reader: not while paused, minimised, closed
    /// or scrolled away, before a line's first word or after its last, nor
    /// with less motion asked for, when a word lights up whole.
    #[test]
    fn word_timed_lyrics_repaint_fast_only_while_a_word_fills() {
        let filling = Duration::from_millis(33);
        let mut lrc = String::from(
            "[00:05]Before\n[00:10]<00:11>one <00:12>two <00:13>\n[00:20]Whole line\n",
        );
        for i in 0..80 {
            lrc += &format!("[02:{:02}.{:02}]Later line {i}\n", i / 2, i % 2 * 50);
        }
        for fullscreen in [false, true] {
            let lines = crate::lyrics::parse_lrc(&lrc);
            let (ctx, mut app) = app_showing_lyrics(lines, true, fullscreen);
            app.motion.pin(false);
            // The clock stands where it is put, so each case can settle.
            let delay = |app: &mut App, playback, position_ms, minimized| {
                app.local.playback = playback;
                app.local.position_ms = position_ms;
                settled_lyrics_frame(&ctx, app, minimized)
            };
            let still = |what: &str, delay: Duration| {
                let what = format!("{what} (fullscreen={fullscreen}): {delay:?}");
                assert!(delay > filling * 3, "{what}");
            };

            let fast = delay(&mut app, Playback::Playing, 11_500, false);
            assert_eq!(fast, filling, "a word is filling (fullscreen={fullscreen})");
            for (what, playback, position_ms, minimized) in [
                ("paused", Playback::Paused, 11_500, false),
                ("minimised", Playback::Playing, 11_500, true),
                ("before the first word", Playback::Playing, 10_200, false),
                ("once the line is sung", Playback::Playing, 13_500, false),
                ("a line without words", Playback::Playing, 21_000, false),
            ] {
                still(what, delay(&mut app, playback, position_ms, minimized));
            }

            // Reading on at the end of the song, the sung line out of view.
            delay(&mut app, Playback::Playing, 150_000, false);
            app.lyrics_following = false;
            let away = delay(&mut app, Playback::Playing, 11_500, false);
            still("scrolled away", away);
            app.apply(Action::FollowLyrics, &ctx);
            let back = delay(&mut app, Playback::Playing, 11_500, false);
            assert_eq!(back, filling, "followed again (fullscreen={fullscreen})");

            app.motion.pin(true);
            let whole = delay(&mut app, Playback::Playing, 11_500, false);
            still("less motion", whole);
            app.motion.pin(false);

            app.show_lyrics_panel = false;
            app.lyrics_fullscreen = None;
            still("closed", delay(&mut app, Playback::Playing, 11_500, false));
            app.backend.shutdown();
        }
    }

    fn headless_app() -> App {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let count = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("fastsonic-headless-{}-{count}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dirs = AppDirs {
            config: root.join("config"),
            state: root.join("state"),
            cache: root.join("cache"),
        };
        let mut app = App::new(
            &Waker::default(),
            dirs,
            Settings::default(),
            AppOptions {
                media_controls: false,
                tray: false,
            },
        );
        app.local_ready = true;
        app
    }

    /// Settings, session and history saved on the UI thread are handed to
    /// the file writer: the thread never waits for the disk (which panics
    /// in tests), and everything is on the disk after a flush.
    #[test]
    fn saving_from_the_ui_thread_never_waits_for_the_disk() {
        let mut app = test_app("saves-off-the-ui-thread");
        crate::util::mark_ui_thread();
        app.settings.theme = ThemeChoice::Light;
        app.plays.record(
            Track {
                uri: "sonic:track:a".into(),
                ..Track::default()
            },
            jiff::Timestamp::now(),
        );
        app.save_state();
        app.save_plays();
        assert!(app.flush_files());
        assert_eq!(
            Settings::load(&app.dirs.settings_file()).theme,
            ThemeChoice::Light
        );
        assert!(app.dirs.session_file().exists());
        assert_eq!(
            crate::history::History::load(&app.dirs.history_file())
                .plays()
                .len(),
            1
        );
        app.backend.shutdown();
        let _ = std::fs::remove_dir_all(app.dirs.config.parent().unwrap());
    }

    /// Before the system sleeps or the session ends, the session and the
    /// play history reach the disk, and only then is the system let go.
    #[test]
    fn the_system_going_to_sleep_saves_the_session_and_the_history() {
        use crate::power::{Ack, Event};
        // Power events are handled in the logic pass, on the UI thread.
        crate::util::mark_ui_thread();
        for make in [Event::Suspending, Event::EndingSession] {
            let mut app = headless_app();
            let ctx = egui::Context::default();
            app.plays.record(
                Track {
                    uri: "sonic:track:a".into(),
                    ..Track::default()
                },
                "2026-09-01T09:00:00Z".parse().unwrap(),
            );
            app.session_dirty = true;
            let ack = Ack::default();
            app.power.send(make(ack.clone()));
            app.sync_power(&ctx);
            assert!(ack.answered(), "the system was held back for nothing");
            assert!(!app.session_dirty);
            assert!(app.dirs.session_file().exists());
            let history = crate::history::History::load(&app.dirs.history_file());
            assert_eq!(history.plays().len(), 1);
            let _ = std::fs::remove_dir_all(app.dirs.state.parent().unwrap());
        }
    }

    /// Playing music keeps the saved resume point fresh on its own, so a
    /// session that ends without a goodbye resumes close to where it was.
    #[test]
    fn playing_music_saves_the_resume_point_now_and_again() {
        let mut app = headless_app();
        app.local.track = Some(crate::engine::LocalTrack {
            uri: "sonic:track:a".into(),
            ..Default::default()
        });
        app.local.playback = Playback::Playing;
        let ctx = egui::Context::default();
        // The timers alone: the engine's own first report would take the
        // song away again.
        let pass = |app: &mut App| {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                app.tick(ui.ctx());
            });
            output.textures_delta.clear();
        };
        app.last_session_save = Instant::now();
        app.session_dirty = false;
        let saved = app.last_session_save;

        pass(&mut app);
        assert_eq!(app.last_session_save, saved, "no save while it is fresh");
        assert!(!app.session_dirty);

        app.last_session_save = Instant::now() - SESSION_REFRESH - Duration::from_secs(1);
        pass(&mut app);
        assert!(!app.session_dirty);
        assert!(
            app.last_session_save.elapsed() < SESSION_REFRESH,
            "saved again"
        );
    }

    /// A new song is a new resume point, saved without waiting for anything
    /// else to mark the session.
    #[test]
    fn a_new_song_marks_the_session_for_saving() {
        let mut app = headless_app();
        app.local.track = Some(crate::engine::LocalTrack {
            uri: "sonic:track:a".into(),
            ..Default::default()
        });
        app.local.playback = Playback::Playing;
        app.session_dirty = false;
        app.on_now_playing_changed();
        assert!(app.session_dirty);
        app.session_dirty = false;
        app.on_now_playing_changed();
        assert!(!app.session_dirty, "the same song is not a new point");
    }

    /// In the tray the app sleeps as long as nothing is due: until the next
    /// progress update while music plays, and a short tick while MilkDrop's
    /// window is open.
    #[test]
    fn the_tray_sleeps_until_something_is_due() {
        let mut app = headless_app();
        assert_eq!(app.headless_wait(), HEADLESS_SLEEP);

        app.local.track = Some(crate::engine::LocalTrack {
            uri: "sonic:track:a".into(),
            ..Default::default()
        });
        app.local.playback = Playback::Playing;
        assert_eq!(app.headless_wait(), Duration::from_millis(250));

        app.settings.milkdrop_open = true;
        assert_eq!(app.headless_wait(), HEADLESS_TICK);
    }

    /// Changes the conditions as the power reader would.
    fn change_power(app: &App, change: impl FnOnce(&mut crate::power::Conditions)) {
        let mut conditions = app.power.conditions();
        change(&mut conditions);
        app.power.set_conditions(conditions);
    }

    /// On a metered connection the media controls go without the large
    /// cover rather than download one for every song, and fetch it once
    /// the connection is not.
    #[test]
    fn a_metered_connection_downloads_no_cover_for_the_controls() {
        let mut app = headless_app();
        let ctx = egui::Context::default();
        let url = "sonic:art:640:metered";
        change_power(&app, |conditions| conditions.metered = true);
        assert_eq!(app.media_art_file(&ctx, url), None);
        assert!(
            app.backend
                .art()
                .prefetch(&ctx, "sonic:art:640:metered-probe"),
            "the loader takes requests"
        );
        change_power(&app, |conditions| conditions.metered = false);
        assert_eq!(app.media_art_file(&ctx, url), None);
        assert!(
            !app.backend.art().prefetch(&ctx, url),
            "an unmetered connection should have started the download"
        );
    }

    /// The queue and the Albums and Artists grids ask for the covers a little
    /// past those on screen, each at the very size its row then draws, and
    /// for none on a metered connection.
    #[test]
    fn lists_load_covers_ahead_except_on_a_metered_connection() {
        use crate::api::models::{Album, Artist, PlayableItem, SavedAlbum, Track};
        use crate::api::subsonic::convert::{art_images_for, art_url};
        use crate::images::request_for;
        const COUNT: usize = 200;
        let id = |list: &str, index: usize| format!("{list}{index}");
        // Each list, its cover's size, one just below the window and one far
        // past its reach.
        for (list, points, below, far) in [
            ("queue", 36.0, 12, 60),
            ("albums", 148.0, 12, 60),
            ("artists", 148.0, 12, 60),
        ] {
            for metered in [true, false] {
                let mut app = headless_app();
                change_power(&app, |conditions| conditions.metered = metered);
                let album = |index: usize| Album {
                    id: id("albums", index),
                    images: art_images_for(&id(list, index)),
                    ..Default::default()
                };
                app.queue.queue = (0..COUNT)
                    .map(|index| {
                        PlayableItem::Track(Track {
                            uri: format!("sonic:track:{index}"),
                            album: Some(album(index)),
                            ..Default::default()
                        })
                    })
                    .collect();
                app.library.albums.items = (0..COUNT)
                    .map(|index| SavedAlbum {
                        album: album(index),
                        ..Default::default()
                    })
                    .collect();
                app.library.artists.items = (0..COUNT)
                    .map(|index| Artist {
                        id: id("artists", index),
                        images: art_images_for(&id(list, index)),
                        ..Default::default()
                    })
                    .collect();
                let art = app.backend.art().clone();
                let ctx = egui::Context::default();
                app.attach(&ctx);
                let draw = |app: &mut App| {
                    let input = egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(800.0, 500.0),
                        )),
                        ..Default::default()
                    };
                    let mut output = ctx.run_ui(input, |ui| match list {
                        "queue" => crate::ui::queue::side_panel(app, ui),
                        "albums" => crate::ui::library::show(app, ui, Page::Albums),
                        _ => crate::ui::library::show(app, ui, Page::Artists),
                    });
                    output.textures_delta.clear();
                    std::thread::sleep(Duration::from_millis(2));
                };
                let request =
                    |index: usize| request_for(&art_url(&id(list, index), 64), points).into_owned();
                // With no server to ask, every cover settles by failing.
                let draw_until_settled = |app: &mut App, index: usize| {
                    let started = Instant::now();
                    while !art.is_settled(&request(index)) {
                        assert!(
                            started.elapsed() < Duration::from_secs(10),
                            "{list}: cover {index} was never asked for"
                        );
                        draw(app);
                    }
                };
                draw_until_settled(&mut app, 0);
                if metered {
                    for _ in 0..20 {
                        draw(&mut app);
                    }
                    assert!(
                        art.prefetch(&ctx, &request(below)),
                        "{list}: cover {below} is off screen, and nobody asks for it"
                    );
                } else {
                    draw_until_settled(&mut app, below);
                    assert!(
                        art.prefetch(&ctx, &request(far)),
                        "{list}: cover {far} is too far to ask for yet"
                    );
                }
                app.backend.shutdown();
            }
        }
    }

    /// The daily update check waits for a connection that is not metered,
    /// and, where the app follows the system's word on it, for the internet.
    /// Where it does not, a "no internet" hint holds nothing back.
    #[test]
    fn a_metered_connection_puts_off_the_update_check() {
        for (metered, online, follows, checked, why) in [
            (false, true, true, true, "not checked on a free network"),
            (true, true, false, false, "checked on a metered network"),
            (false, false, true, false, "checked without internet"),
            (
                false,
                false,
                false,
                true,
                "held by a hint it does not follow",
            ),
        ] {
            let mut app = headless_app();
            app.settings.check_for_updates = true;
            app.last_update_check = None;
            app.follows_reachability = follows;
            change_power(&app, |conditions| {
                conditions.metered = metered;
                conditions.online = online;
            });
            let ctx = egui::Context::default();
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                app.tick(ui.ctx());
            });
            output.textures_delta.clear();
            assert_eq!(app.last_update_check.is_some(), checked, "{why}");
        }
    }

    /// A check by hand runs whatever the connection.
    #[test]
    fn a_manual_update_check_runs_on_a_metered_connection() {
        let mut app = headless_app();
        change_power(&app, |conditions| conditions.metered = true);
        app.check_for_updates(true);
        assert!(app.update_checking);
    }

    /// One App Nap activity is held while playback plays, and let go once
    /// it pauses. The computer is kept awake for as long, with no setting;
    /// the test's fixed Power keeps the hold inert.
    #[test]
    fn playback_holds_one_activity_while_it_plays() {
        let mut app = headless_app();
        let ctx = egui::Context::default();
        app.sync_power(&ctx);
        assert!(app.playback_activity.is_none());
        assert!(app.keep_awake.is_none());
        app.local.connected = true;
        app.local.playback = Playback::Playing;
        app.sync_power(&ctx);
        assert!(app.playback_activity.is_some());
        assert!(app.keep_awake.is_some());
        assert!(
            !app.keep_awake.as_ref().is_some_and(|awake| awake.is_held()),
            "tests never keep the real computer awake"
        );
        app.sync_power(&ctx);
        assert!(app.playback_activity.is_some(), "the same one, kept");
        app.local.playback = Playback::Paused;
        app.sync_power(&ctx);
        assert!(app.playback_activity.is_none());
        assert!(app.keep_awake.is_none(), "a paused computer may sleep");
    }

    /// A window in the tray, minimised, behind the lock screen or on a
    /// display that is off is seen by nobody: nothing is drawn for it.
    #[test]
    fn nobody_sees_a_window_in_the_tray_or_behind_the_lock_screen() {
        use crate::power::{Budget, Conditions};
        let mut app = headless_app();
        let ctx = egui::Context::default();
        app.sync_power(&ctx);
        assert_eq!(app.budget, Budget::Normal);
        app.window_hidden = true;
        app.sync_power(&ctx);
        assert_eq!(app.budget, Budget::Background, "in the tray");
        app.window_hidden = false;
        app.power.set_conditions(Conditions {
            locked: true,
            ..Conditions::default()
        });
        app.sync_power(&ctx);
        assert_eq!(app.budget, Budget::Background, "locked");
        app.power.set_conditions(Conditions {
            saver: true,
            ..Conditions::default()
        });
        app.sync_power(&ctx);
        assert_eq!(app.budget, Budget::Saver, "saving energy");
    }

    /// Two toggles in one batch must see each other, not the frame snapshot.
    #[test]
    fn two_toggle_play_actions_in_one_batch_return_to_playing() {
        let mut app = headless_app();
        let ctx = egui::Context::default();
        app.local.track = Some(crate::engine::LocalTrack {
            uri: "sonic:track:a".into(),
            ..Default::default()
        });
        app.local.playback = Playback::Playing;
        app.refresh_frame_now();
        assert!(app.now_playing().expect("playing").playing);
        app.actions.push(Action::TogglePlay);
        app.actions.push(Action::TogglePlay);
        app.apply_actions(&ctx);
        assert!(
            app.now_playing().expect("playing").playing,
            "the second toggle must see the first pause, not the drawing snapshot"
        );
    }

    /// The palette's rows belong to the account they were read from, and its
    /// field would be left over the sign-in card.
    #[test]
    fn the_end_of_a_session_closes_the_palette() {
        let mut app = headless_app();
        app.dialog = Some(Dialog::Palette {
            query: "night".into(),
        });
        app.handle_auth(AuthStatus::SignedOut);
        assert!(app.dialog.is_none());
        app.backend.shutdown();
    }

    #[test]
    fn reset_data_drops_table_row_caches() {
        let mut app = headless_app();
        crate::ui::collection::cached_table_items(&mut app, Page::LikedSongs, 0, 0, 0, || {
            vec![(
                PlayableItem::Track(Track {
                    name: "Hold".into(),
                    uri: "sonic:track:hold".into(),
                    ..Track::default()
                }),
                None,
                None,
            )]
        });
        assert!(!app.table_rows.is_empty());
        app.reset_data();
        assert!(app.table_rows.is_empty());
        crate::ui::collection::cached_table_items(&mut app, Page::LikedSongs, 0, 0, 0, || {
            vec![(
                PlayableItem::Track(Track {
                    name: "Fresh".into(),
                    uri: "sonic:track:fresh".into(),
                    ..Track::default()
                }),
                None,
                None,
            )]
        });
        let name = app.table_rows[&Page::LikedSongs].items[0].0.name();
        assert_eq!(
            name, "Fresh",
            "reused revision 0 must not keep the old rows"
        );
    }

    #[test]
    fn a_manual_update_check_reports_its_result() {
        let mut app = headless_app();
        app.update = Some(crate::updates::Release {
            version: "1.2.3".into(),
            url: "https://github.com/rwojsznis/fastsonic/releases/tag/v1.2.3".into(),
        });
        app.update_checking = true;
        app.handle_backend_events(vec![Event::UpdateChecked {
            manual: true,
            result: Ok(None),
        }]);

        assert!(!app.update_checking);
        assert_eq!(app.update, None);
        assert_eq!(
            app.toasts.last().map(|toast| toast.message.as_str()),
            Some("Fastsonic is up to date")
        );

        app.toasts.clear();
        app.update_checking = true;
        app.handle_backend_events(vec![Event::UpdateChecked {
            manual: true,
            result: Err("GitHub is unavailable".into()),
        }]);

        assert!(!app.update_checking);
        assert_eq!(
            app.toasts.last().map(|toast| toast.message.as_str()),
            Some("Couldn't check for updates: GitHub is unavailable")
        );
        assert_eq!(
            app.toasts.last().map(|toast| &toast.kind),
            Some(&ToastKind::Error)
        );
    }

    #[test]
    fn the_daily_update_check_only_announces_a_new_release() {
        let mut app = headless_app();
        app.update_checking = true;
        app.handle_backend_events(vec![Event::UpdateChecked {
            manual: false,
            result: Ok(None),
        }]);
        assert!(
            app.toasts.is_empty(),
            "the current release needs no daily toast"
        );

        app.update_checking = true;
        app.handle_backend_events(vec![Event::UpdateChecked {
            manual: false,
            result: Ok(Some(crate::updates::Release {
                version: "1.2.3".into(),
                url: "https://github.com/rwojsznis/fastsonic/releases/tag/v1.2.3".into(),
            })),
        }]);

        assert_eq!(
            app.update.as_ref().map(|release| release.version.as_str()),
            Some("1.2.3")
        );
        assert_eq!(
            app.toasts.last().map(|toast| toast.message.as_str()),
            Some("Fastsonic 1.2.3 is available")
        );
    }

    #[test]
    fn changing_playlist_items_keeps_the_library_visible() {
        use crate::api::models::Playlist;

        let mut app = headless_app();
        app.library.playlists = Loadable::Loaded(vec![
            Playlist {
                id: "changed".into(),
                snapshot_id: Some("old".into()),
                ..Default::default()
            },
            Playlist {
                id: "untouched".into(),
                snapshot_id: Some("same".into()),
                ..Default::default()
            },
        ]);
        app.playlist_pages.insert(
            "changed".into(),
            PlaylistPage {
                playlist: Loadable::Loaded(Playlist {
                    id: "changed".into(),
                    snapshot_id: Some("old".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );

        app.handle_api(ApiResponse::PlaylistItemsChanged {
            id: "changed".into(),
            message: "Added to Playlist".into(),
            result: Ok(Some("new".into())),
        });

        let playlists = app
            .library
            .playlists
            .get()
            .expect("the loaded library stays on screen");
        assert_eq!(playlists.len(), 2);
        assert_eq!(playlists[0].snapshot_id.as_deref(), Some("new"));
        assert_eq!(playlists[1].snapshot_id.as_deref(), Some("same"));
        let open = app.playlist_pages["changed"]
            .playlist
            .get()
            .expect("the playlist page");
        assert_eq!(open.snapshot_id.as_deref(), Some("new"));
    }
    /// Shuffle picks a random loaded track or Web API offset. Local librespot
    /// playback chooses its own starting track.
    #[test]
    fn a_shuffled_play_does_not_start_at_track_one() {
        use crate::api::models::{
            Album, PlayableItem, Playlist, PlaylistItem, SavedAlbum, Track, TrackCount,
        };
        let track = |uri: &str| {
            Some(PlayableItem::Track(Track {
                uri: uri.into(),
                ..Default::default()
            }))
        };
        let mut app = headless_app();
        app.library.playlists = Loadable::Loaded(vec![
            Playlist {
                uri: "sonic:playlist:open".into(),
                tracks: Some(TrackCount { total: 3 }),
                ..Default::default()
            },
            Playlist {
                uri: "sonic:playlist:unopened".into(),
                tracks: Some(TrackCount { total: 57 }),
                ..Default::default()
            },
        ]);
        app.library.albums.items = vec![SavedAlbum {
            album: Album {
                uri: "sonic:album:saved".into(),
                total_tracks: Some(12),
                ..Default::default()
            },
            ..Default::default()
        }];
        app.library.liked.total = Some(9);
        app.playlist_pages.insert(
            "open".into(),
            PlaylistPage {
                items: PagedList {
                    items: vec![
                        PlaylistItem {
                            item: track("sonic:track:one"),
                            ..Default::default()
                        },
                        PlaylistItem {
                            item: track("sonic:track:two"),
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        // The playlist on screen: the start is one of its own rows.
        let (uri, position) = app.shuffle_start("sonic:playlist:open");
        assert!(
            matches!(uri.as_deref(), Some("sonic:track:one" | "sonic:track:two")),
            "the start comes from the rows, got {uri:?}"
        );
        assert_eq!(position, None);

        // Nothing saved, nothing loaded: no offset to give.
        assert_eq!(app.shuffle_start("sonic:playlist:unknown"), (None, None));

        // The local engine owns shuffling when no rows are loaded.
        assert_eq!(
            app.shuffle_start("sonic:playlist:unopened"),
            (None, None),
            "the engine is left to draw its own"
        );
    }

    /// One song plays as a context of its own; a list stays a list.
    #[test]
    fn one_song_is_loaded_as_a_context() {
        let one = local_load(&PlayRequest::tracks(vec!["sonic:track:a".into()]), false);
        assert_eq!(one.context_uri.as_deref(), Some("sonic:track:a"));
        assert!(one.uris.is_empty());
        let two = local_load(
            &PlayRequest::tracks(vec!["sonic:track:a".into(), "sonic:track:b".into()])
                .starting_at_index(1),
            true,
        );
        assert_eq!(two.context_uri, None);
        assert_eq!(two.uris.len(), 2);
        assert_eq!(two.offset_index, Some(1));
        // A chosen row keeps the list load straight; shuffle follows as a
        // command (see a_chosen_row_in_a_list_never_loads_shuffled).
        assert_eq!(two.shuffle, None);
    }

    #[test]
    fn copy_link_copies_the_server_independent_uri() {
        let mut app = headless_app();
        let ctx = egui::Context::default();
        ctx.begin_pass(Default::default());
        app.apply(Action::CopyLink("sonic:track:track-1".into()), &ctx);
        let mut output = ctx.end_pass();

        assert!(output.platform_output.commands.iter().any(|command| {
            matches!(command, egui::OutputCommand::CopyText(text) if text == "sonic:track:track-1")
        }));
        output.textures_delta.clear();
    }

    #[test]
    fn shuffled_header_play_of_a_shown_view_starts_at_a_random_row() {
        let mut app = headless_app();
        app.shuffle_wanted = true;
        let ctx = egui::Context::default();
        let uris: std::sync::Arc<[String]> = (0..20)
            .map(|n| format!("sonic:track:t{n}"))
            .collect::<Vec<_>>()
            .into();
        let view = || RowContext::View {
            context_uri: "sonic:playlist:mix".into(),
            uris: std::sync::Arc::clone(&uris),
            editable_playlist: None,
        };
        let mut starts = HashSet::new();
        for _ in 0..30 {
            app.apply(
                Action::PlayFromRow {
                    context: view(),
                    uri: String::new(),
                    index: 0,
                },
                &ctx,
            );
            let play = app.queued_play.as_ref().unwrap();
            assert_eq!(play.uris.as_slice(), uris.as_ref());
            let start = play.offset_position.unwrap();
            assert_eq!(
                app.current_track_uri(),
                Some(uris[start as usize].clone()),
                "the chosen song shows as playing at once"
            );
            starts.insert(start);
        }
        assert!(
            starts.len() > 1,
            "the header's Play must not always start at the top row: {starts:?}"
        );

        app.apply(
            Action::PlayFromRow {
                context: view(),
                uri: uris[0].clone(),
                index: 0,
            },
            &ctx,
        );
        assert_eq!(
            app.queued_play.as_ref().unwrap().offset_position,
            Some(0),
            "a clicked row still plays first with shuffle on"
        );

        // Without shuffle the header plays the shown songs from the top.
        app.shuffle_wanted = false;
        app.apply(
            Action::PlayFromRow {
                context: view(),
                uri: String::new(),
                index: 0,
            },
            &ctx,
        );
        assert_eq!(app.queued_play.as_ref().unwrap().offset_position, Some(0));
        app.backend.shutdown();
    }

    #[test]
    fn shuffled_header_play_of_a_long_view_hands_over_a_full_list() {
        let uris: Vec<String> = (0..600).map(|n| format!("sonic:track:t{n}")).collect();
        let (window, index) = cap_uris_around(&uris, 590);
        assert_eq!(
            window.len(),
            MAX_PLAYED_URIS,
            "a late start keeps 500 songs"
        );
        assert_eq!(window[index as usize], uris[590]);
        assert_eq!(
            window.first(),
            Some(&uris[100]),
            "the window ends at the last song"
        );
        let (window, index) = cap_uris_around(&uris, 3);
        assert_eq!(
            (window.len(), window.first(), index),
            (MAX_PLAYED_URIS, Some(&uris[3]), 0)
        );
        let (window, index) = cap_uris_around(&uris[..20], 7);
        assert_eq!((window.len(), index), (20, 7), "a short list is kept whole");

        let mut app = headless_app();
        app.shuffle_wanted = true;
        let ctx = egui::Context::default();
        let uris: std::sync::Arc<[String]> = uris.into();
        for _ in 0..20 {
            app.apply(
                Action::PlayFromRow {
                    context: RowContext::View {
                        context_uri: "sonic:playlist:mix".into(),
                        uris: std::sync::Arc::clone(&uris),
                        editable_playlist: None,
                    },
                    uri: String::new(),
                    index: 0,
                },
                &ctx,
            );
            let play = app.queued_play.as_ref().unwrap();
            assert_eq!(play.uris.len(), MAX_PLAYED_URIS);
            assert!(play.offset_position.unwrap() < MAX_PLAYED_URIS as u32);
        }
        app.backend.shutdown();
    }

    #[test]
    fn copy_text_copies_the_text_and_nothing_when_empty() {
        let copied = |text: &str| {
            let mut app = headless_app();
            let ctx = egui::Context::default();
            ctx.begin_pass(Default::default());
            app.apply(Action::CopyText(text.into()), &ctx);
            let mut output = ctx.end_pass();
            output.textures_delta.clear();
            output
                .platform_output
                .commands
                .into_iter()
                .filter_map(|command| match command {
                    egui::OutputCommand::CopyText(text) => Some(text),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(copied("Lumen - Fragments"), ["Lumen - Fragments"]);
        assert!(copied("").is_empty());
    }

    fn snapshot_at(percent: u8) -> LocalState {
        LocalState {
            volume: percent_to_volume(percent),
            ..LocalState::default()
        }
    }

    #[test]
    fn a_volume_set_here_is_saved_immediately() {
        let mut app = headless_app();
        app.set_volume(80, true);
        assert_eq!(volume_to_percent(app.settings.volume), 80);
        assert!(app.settings_dirty);
    }

    #[test]
    fn a_stale_engine_snapshot_does_not_pull_the_volume_back() {
        let mut app = headless_app();
        app.set_volume(80, true);

        // The engine reports `VolumeChanged` asynchronously, so its next
        // snapshot still carries the volume from before the change.
        app.handle_local(snapshot_at(20));
        assert_eq!(volume_to_percent(app.local.volume), 80);
        assert_eq!(volume_to_percent(app.settings.volume), 80);

        // Once it has caught up, its snapshots are trusted again.
        app.handle_local(snapshot_at(80));
        assert_eq!(volume_to_percent(app.local.volume), 80);
    }

    #[test]
    fn a_volume_changed_outside_the_app_is_adopted() {
        let mut app = headless_app();
        app.handle_local(snapshot_at(35));
        assert_eq!(volume_to_percent(app.local.volume), 35);
        assert_eq!(volume_to_percent(app.settings.volume), 35);
    }

    /// What a Raycast script sends becomes the same action a menu pick or a
    /// media key would produce.
    #[test]
    fn a_control_command_becomes_the_action_it_names() {
        // #given
        let mut app = headless_app();
        let queue: std::sync::Arc<std::sync::Mutex<Vec<ControlCommand>>> = Default::default();
        app.control_commands = Some(std::sync::Arc::clone(&queue));

        // #when
        queue.lock().expect("the queue").extend([
            ControlCommand::Next,
            ControlCommand::Previous,
            ControlCommand::SeekBy(-15_000),
            ControlCommand::VolumeBy(10),
            ControlCommand::SetVolume(240),
            ControlCommand::ToggleShuffle,
            ControlCommand::Show,
        ]);
        app.handle_control_commands();

        // #then
        assert!(
            matches!(
                app.actions.as_slice(),
                [
                    Action::Next,
                    Action::Previous,
                    Action::SeekBy(-15_000),
                    Action::VolumeBy(10),
                    // A percentage above the scale is clamped, not wrapped.
                    Action::SetVolume(100),
                    Action::ToggleShuffle,
                    Action::ShowWindow,
                ]
            ),
            "{:?}",
            app.actions
        );
        assert!(queue.lock().expect("the queue").is_empty());
    }

    /// A play-search that finishes late never replaces a newer search or
    /// something the listener started after it, and a play asked for before
    /// it never supersedes it, even within one batch of commands.
    #[test]
    fn a_late_play_search_never_overrides_a_newer_choice() {
        // #given
        let ctx = egui::Context::default();
        let mut app = headless_app();
        let queue: std::sync::Arc<std::sync::Mutex<Vec<ControlCommand>>> = Default::default();
        app.control_commands = Some(std::sync::Arc::clone(&queue));
        let search = |query: &str| ControlCommand::PlaySearch {
            kind: PlaySearchKind::Track,
            query: query.to_owned(),
        };
        let found = |serial: u64, uri: &str| ApiResponse::PlaySearch {
            query: "words".to_owned(),
            serial,
            result: Ok(Some(uri.to_owned())),
        };
        let send = |app: &mut App, commands: Vec<ControlCommand>| {
            queue.lock().expect("the queue").extend(commands);
            app.handle_control_commands();
            app.apply_actions(&ctx);
            app.play_search_serial
        };
        let answer = |app: &mut App, serial: u64, uri: &str| {
            app.handle_api(found(serial, uri));
            app.apply_actions(&ctx);
        };
        // The context the app last started, shown at once.
        let playing = |app: &App| {
            app.assumed_context
                .as_ref()
                .map(|context| context.uri.clone())
        };

        // #when two searches are sent and the older answers last
        let first = send(&mut app, vec![search("first")]);
        assert!(matches!(
            app.backend.asked_api().last(),
            Some(ApiRequest::PlaySearch {
                kind: PlaySearchKind::Track,
                query,
                serial,
            }) if query == "first" && *serial == first
        ));
        let second = send(&mut app, vec![search("second")]);
        answer(&mut app, second, "sonic:track:second");
        answer(&mut app, first, "sonic:track:first");

        // #then only the newer search plays
        assert_eq!(playing(&app).as_deref(), Some("sonic:track:second"));

        // #when the listener plays something before a search answers
        let third = send(&mut app, vec![search("third")]);
        send(
            &mut app,
            vec![ControlCommand::PlayUri("sonic:album:chosen".to_owned())],
        );
        answer(&mut app, third, "sonic:track:third");

        // #then the listener's choice stands
        assert_eq!(playing(&app).as_deref(), Some("sonic:album:chosen"));

        // #when one batch asks for a URI and then a search
        queue.lock().expect("the queue").extend([
            ControlCommand::PlayUri("sonic:album:older".to_owned()),
            search("fourth"),
        ]);
        app.handle_control_commands();

        // #then the search takes precedence after the URI, in command order
        assert!(
            matches!(
                app.actions.as_slice(),
                [Action::PlayContext { .. }, Action::PlaySearch { query, .. }] if query == "fourth"
            ),
            "{:?}",
            app.actions
        );
        app.apply_actions(&ctx);
        let fourth = app.play_search_serial;
        answer(&mut app, fourth, "sonic:track:fourth");
        assert_eq!(playing(&app).as_deref(), Some("sonic:track:fourth"));

        // #when a search arrives in the same frame as an older search's answer
        let fifth = send(&mut app, vec![search("fifth")]);
        queue.lock().expect("the queue").push(search("sixth"));
        app.handle_control_commands();
        app.handle_api(found(fifth, "sonic:track:fifth"));
        app.apply_actions(&ctx);
        // The serial the newer search was sent with; a stray play of the
        // older match would have moved the current one past it.
        let sixth = fifth.wrapping_add(1);
        answer(&mut app, sixth, "sonic:track:sixth");

        // #then the older answer, though current when it arrived, never plays
        assert_eq!(playing(&app).as_deref(), Some("sonic:track:sixth"));

        // #when a play waits for the engine and a search is sent meanwhile
        send(
            &mut app,
            vec![ControlCommand::PlayUri("sonic:album:waiting".to_owned())],
        );
        assert!(app.queued_play.is_some(), "the engine is not connected");
        let seventh = send(&mut app, vec![search("seventh")]);
        app.local.connected = true;
        app.handle_playback(LocalPlayback::Ready);
        assert!(app.queued_play.is_none(), "the waiting play has started");
        answer(&mut app, seventh, "sonic:track:seventh");

        // #then replaying the waiting play does not cancel the newer search
        assert_eq!(playing(&app).as_deref(), Some("sonic:track:seventh"));

        // #when the listener pauses, skips or steps back before a search answers
        for transport in [Action::TogglePlay, Action::Next, Action::Previous] {
            let pending = send(&mut app, vec![search("pending")]);
            app.actions.push(transport.clone());
            app.apply_actions(&ctx);
            answer(&mut app, pending, "sonic:track:pending");

            // #then that choice stands
            assert_eq!(
                playing(&app).as_deref(),
                Some("sonic:track:seventh"),
                "{transport:?}"
            );
        }

        // #when the listener only changes the volume
        let louder = send(&mut app, vec![search("louder")]);
        app.actions.push(Action::SetVolume(80));
        app.apply_actions(&ctx);
        answer(&mut app, louder, "sonic:track:louder");

        // #then the search still plays its match
        assert_eq!(playing(&app).as_deref(), Some("sonic:track:louder"));
        app.backend.shutdown();
    }

    /// A search that finds nothing says so, and plays nothing.
    #[test]
    fn a_play_search_that_finds_nothing_says_so() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        app.apply(
            Action::PlaySearch {
                kind: PlaySearchKind::Album,
                query: "no such album".to_owned(),
            },
            &ctx,
        );
        app.handle_api(ApiResponse::PlaySearch {
            query: "no such album".to_owned(),
            serial: app.play_search_serial,
            result: Ok(None),
        });
        app.apply_actions(&ctx);
        assert!(app.assumed_context.is_none());
        assert!(
            app.toasts
                .iter()
                .any(|toast| toast.message.contains("Nothing on your server matches")),
        );
        app.backend.shutdown();
    }

    /// Control clients can set state, seek, and play a URI.
    #[test]
    fn a_key_can_ask_for_a_state_rather_than_a_toggle() {
        // #given
        let mut app = headless_app();
        let queue: std::sync::Arc<std::sync::Mutex<Vec<ControlCommand>>> = Default::default();
        app.control_commands = Some(std::sync::Arc::clone(&queue));

        // #when
        queue.lock().expect("the queue").extend([
            ControlCommand::SetShuffle(true),
            ControlCommand::SetRepeat(RepeatMode::Track),
            ControlCommand::SeekTo(90_000),
            ControlCommand::PlayUri("sonic:playlist:pl1".to_owned()),
            // Nothing is playing in a headless app, so there is no track to
            // save and this one falls away rather than erroring.
            ControlCommand::ToggleSaved,
        ]);
        app.handle_control_commands();

        // #then
        assert!(
            matches!(
                app.actions.as_slice(),
                [
                    Action::SetShuffle(true),
                    Action::SetRepeat(RepeatMode::Track),
                    Action::Seek(90_000),
                    Action::PlayContext {
                        offset_uri: None,
                        offset_index: None,
                        ..
                    },
                ]
            ),
            "{:?}",
            app.actions
        );
        assert!(queue.lock().expect("the queue").is_empty());
    }

    /// New snapshot fields are appended so older clients keep working.
    #[test]
    fn the_snapshot_appends_what_a_key_needs_without_moving_what_was_there() {
        // #given
        let mut app = headless_app();
        app.handle_local(LocalState {
            playback: Playback::Playing,
            track: Some(crate::engine::LocalTrack {
                uri: "sonic:track:t1".to_owned(),
                title: "Go".to_owned(),
                artists: vec!["The Band".to_owned()],
                album: "First".to_owned(),
                art_url: Some("https://i.scdn.co/image/abc".to_owned()),
                duration_ms: 200_000,
                ..Default::default()
            }),
            position_ms: 20_000,
            volume: percent_to_volume(35),
            shuffle: true,
            repeat: RepeatMode::Track,
            ..LocalState::default()
        });

        // #when
        let snapshot = app.control_snapshot();
        let fields: Vec<&str> = snapshot.split('\t').collect();

        // #then
        assert_eq!(
            fields,
            [
                // The nine a media key or a Raycast script already read.
                "playing",
                "Go",
                "The Band",
                "First",
                "20000",
                "200000",
                "35",
                "on",
                "track",
                // The three a Stream Deck key needs, appended.
                "https://i.scdn.co/image/abc",
                // Saved state is unknown before sign-in.
                "unknown",
                "this computer",
            ]
        );
    }

    /// `play` and `pause` say what state to end in, so the one that would
    /// undo the current state does nothing.
    #[test]
    fn play_and_pause_do_not_toggle_the_wrong_way() {
        let mut app = headless_app();
        let queue: std::sync::Arc<std::sync::Mutex<Vec<ControlCommand>>> = Default::default();
        app.control_commands = Some(std::sync::Arc::clone(&queue));

        // Nothing is playing in a headless app, so `pause` has nothing to do
        // and `play` asks for the toggle.
        queue
            .lock()
            .expect("the queue")
            .extend([ControlCommand::Pause, ControlCommand::Play]);
        app.handle_control_commands();

        assert!(
            matches!(app.actions.as_slice(), [Action::TogglePlay]),
            "{:?}",
            app.actions
        );
    }

    /// A skin with a bitmap in it, for pretending one was read.
    fn some_skin(name: &str) -> crate::skin::Skin {
        let image = image::RgbImage::from_pixel(275, 116, image::Rgb([9, 9, 9]));
        let mut png = std::io::Cursor::new(Vec::new());
        image.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let archive = crate::skin::zip::write(&[("main.bmp", png.get_ref(), false)]);
        crate::skin::Skin::from_archive(name, &archive).unwrap()
    }

    #[test]
    fn a_skin_read_late_does_not_override_a_newer_choice() {
        let mut app = headless_app();
        app.settings.winamp_window = true;
        app.settings.skin = Some("B.wsz".into());
        app.skin_loaded(
            crate::winamp::Loaded {
                name: "A.wsz".into(),
                result: Ok(some_skin("A")),
                installed: false,
                preferences: std::collections::HashMap::new(),
                file: None,
            },
            &egui::Context::default(),
        );
        assert_eq!(app.winamp.worn.as_deref(), Some("A.wsz"));
        assert_eq!(app.settings.skin.as_deref(), Some("B.wsz"));
    }

    #[test]
    fn random_skin_changes_when_mini_player_opens_and_manual_choice_stops_it() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        let skins = app.dirs.skins_dir();
        std::fs::create_dir_all(&skins).unwrap();
        std::fs::write(skins.join("A.wsz"), b"skin").unwrap();
        app.apply(Action::SetRandomSkin(true), &ctx);
        app.settings.skin = None;
        app.apply(Action::ToggleWinampWindow, &ctx);
        assert_eq!(app.settings.skin, None, "nothing to pick from until listed");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !app.winamp.choices_known() {
            assert!(
                std::time::Instant::now() < deadline,
                "the listing never came back"
            );
            app.winamp.poll_choices();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        // The built-in skin, A and the shipped Media Player skin.
        for _ in 0..6 {
            let before = app.settings.skin.clone();
            app.apply(Action::ToggleWinampWindow, &ctx);
            app.apply(Action::ToggleWinampWindow, &ctx);
            assert_ne!(app.settings.skin, before, "never the same twice in a row");
        }
        app.apply(Action::SetSkin(Some("A.wsz".into())), &ctx);
        assert!(!app.settings.random_skin);
        app.apply(Action::ToggleWinampWindow, &ctx);
        app.apply(Action::ToggleWinampWindow, &ctx);
        assert_eq!(app.settings.skin.as_deref(), Some("A.wsz"));
    }

    #[test]
    fn a_dropped_skin_becomes_the_choice_and_a_failed_one_is_forgotten() {
        let mut app = headless_app();
        app.settings.winamp_window = true;
        app.skin_loaded(
            crate::winamp::Loaded {
                name: "Dropped.wsz".into(),
                result: Ok(some_skin("Dropped")),
                installed: true,
                preferences: std::collections::HashMap::new(),
                file: None,
            },
            &egui::Context::default(),
        );
        assert_eq!(app.settings.skin.as_deref(), Some("Dropped.wsz"));
        assert_eq!(app.winamp.worn.as_deref(), Some("Dropped.wsz"));
        assert!(
            app.toasts
                .iter()
                .any(|toast| toast.message == "Added Dropped skin")
        );

        app.settings.skin = Some("Gone.wsz".into());
        app.skin_loaded(
            crate::winamp::Loaded {
                name: "Gone.wsz".into(),
                result: Err(crate::skin::SkinError::Empty),
                installed: false,
                preferences: std::collections::HashMap::new(),
                file: None,
            },
            &egui::Context::default(),
        );
        assert_eq!(app.settings.skin.as_deref(), Some("Dropped.wsz"));
        assert_eq!(app.winamp.worn.as_deref(), Some("Dropped.wsz"));
        assert!(
            app.toasts
                .iter()
                .any(|toast| toast.message.starts_with("Gone: "))
        );
    }

    /// The worn skin read again failed, after another was chosen while it
    /// was being read: the new choice stays.
    #[test]
    fn a_failed_reread_does_not_undo_a_newer_choice() {
        let mut app = headless_app();
        app.settings.winamp_window = true;
        app.winamp
            .wear(Some("A.wsz".into()), std::sync::Arc::new(some_skin("A")));
        app.settings.skin = Some("B.wsz".into());
        app.skin_loaded(
            crate::winamp::Loaded {
                name: "A.wsz".into(),
                result: Err(crate::skin::SkinError::Empty),
                installed: false,
                preferences: std::collections::HashMap::new(),
                file: None,
            },
            &egui::Context::default(),
        );
        assert_eq!(app.settings.skin.as_deref(), Some("B.wsz"));
        assert_eq!(app.winamp.worn.as_deref(), Some("A.wsz"));
    }

    /// A tool rewrites the worn skin's file: the mini player reads it again
    /// without being asked, and without a restart.
    #[test]
    fn the_worn_skin_is_read_again_when_its_file_is_rewritten() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        let skins = app.dirs.skins_dir();
        std::fs::create_dir_all(&skins).unwrap();
        let archive = |extra: &[u8]| {
            let image = image::RgbImage::from_pixel(275, 116, image::Rgb([9, 9, 9]));
            let mut png = std::io::Cursor::new(Vec::new());
            image.write_to(&mut png, image::ImageFormat::Png).unwrap();
            crate::skin::zip::write(&[
                ("main.bmp", png.get_ref(), false),
                ("readme.txt", extra, false),
            ])
        };
        let path = skins.join("Desktop.wsz");
        std::fs::write(&path, archive(b"")).unwrap();
        app.settings.winamp_window = true;
        app.settings.skin = Some("Desktop.wsz".into());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let wait_for = |app: &mut App, done: &dyn Fn(&App) -> bool| {
            while !done(app) {
                assert!(std::time::Instant::now() < deadline, "timed out");
                app.sync_skin(&ctx);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        wait_for(&mut app, &|app| {
            app.winamp.worn.as_deref() == Some("Desktop.wsz") && !app.winamp.is_loading()
        });
        let first = app.winamp.skin.clone();
        std::fs::write(&path, archive(b"in the desktop's new colours")).unwrap();
        wait_for(&mut app, &|app| {
            !std::sync::Arc::ptr_eq(&app.winamp.skin, &first) && !app.winamp.is_loading()
        });
        assert_eq!(app.winamp.worn.as_deref(), Some("Desktop.wsz"));
        assert_eq!(app.settings.skin.as_deref(), Some("Desktop.wsz"));
    }

    /// Switching from Winamp back to the main window preserves the main
    /// window's size and position across the closing mini-window frame.
    #[test]
    fn closing_winamp_frame_does_not_overwrite_main_window_geometry() {
        let mut app = headless_app();
        app.last_window_size = Some([1024.0, 768.0]);
        app.last_window_pos = Some([100.0, 150.0]);

        // Toggle from main window to Winamp window
        let ctx = egui::Context::default();
        app.actions.push(Action::ToggleWinampWindow);
        app.apply_actions(&ctx);

        assert!(app.settings.winamp_window);
        assert!(app.switch_intent);
        assert_eq!(app.session_window_size, Some([1024.0, 768.0]));
        assert_eq!(app.session_window_pos, Some([100.0, 150.0]));

        // Attach the Winamp window (clears switch_intent, keeps session geometry)
        app.attach(&ctx);
        assert!(!app.switch_intent);
        assert_eq!(app.session_window_size, Some([1024.0, 768.0]));

        // Trigger switch back to the main window
        app.actions.push(Action::ToggleWinampWindow);

        // Run the closing frame of the mini-window with its tiny viewport geometry
        let mut raw_input = egui::RawInput::default();
        let mini_rect = egui::Rect::from_min_size(egui::pos2(50.0, 50.0), egui::vec2(275.0, 116.0));
        let viewport = raw_input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default();
        viewport.inner_rect = Some(mini_rect);
        viewport.outer_rect = Some(mini_rect);

        let mut closing_output = ctx.run_ui(raw_input, |ui| {
            app.frame_ui(ui);
        });
        closing_output.textures_delta.clear();

        // The closing frame switched window mode and armed switch_intent...
        assert!(!app.settings.winamp_window);
        assert!(app.switch_intent);

        // ...but switch_intent prevented the closing mini-window rect from
        // overwriting the saved main window size and position.
        assert_eq!(app.last_window_size, Some([1024.0, 768.0]));
        assert_eq!(app.last_window_pos, Some([100.0, 150.0]));
        assert_eq!(app.session_window_size, Some([1024.0, 768.0]));
        assert_eq!(app.session_window_pos, Some([100.0, 150.0]));

        // The new main window takes the saved geometry back on its first pass
        let (_, commands) = open_main_window(&mut app, ORDINARY);
        assert!(
            commands.contains(&egui::ViewportCommand::InnerSize(egui::vec2(1024.0, 768.0))),
            "the main window size came back: {commands:?}"
        );
        assert!(
            commands.contains(&egui::ViewportCommand::OuterPosition(egui::pos2(
                100.0, 150.0
            ))),
            "the main window position came back: {commands:?}"
        );
    }

    /// Unliking a song shortens Liked Songs. The table caches its row order
    /// against the list's revision, so a silent removal leaves the cache
    /// pointing past the end of the rows and the next frame panics.
    #[test]
    fn unliking_a_song_moves_the_liked_revision() {
        use crate::api::models::SavedTrack;

        let saved = |uri: &str| SavedTrack {
            added_at: None,
            track: Track {
                uri: uri.into(),
                ..Default::default()
            },
        };
        let mut app = headless_app();
        app.library.liked.items = vec![saved("spotify:track:stays"), saved("spotify:track:goes")];
        app.library.liked.total = Some(2);
        app.library.liked.loaded_once = true;
        let before = app.library.liked.revision;

        app.handle_api(ApiResponse::SavedChanged {
            uris: vec!["spotify:track:goes".into()],
            saved: false,
            done: 1,
            result: Ok(()),
        });

        let uris: Vec<&str> = app
            .library
            .liked
            .items
            .iter()
            .map(|item| item.track.uri.as_str())
            .collect();
        assert_eq!(uris, vec!["spotify:track:stays"], "the song is gone");
        assert_eq!(app.library.liked.total, Some(1));
        assert_ne!(
            app.library.liked.revision, before,
            "the shorter list must invalidate the table's cached row order"
        );
    }

    #[test]
    fn the_playing_song_keeps_its_album_and_art_without_cached_details() {
        let mut app = headless_app();
        crate::demo::populate(&mut app);
        app.local_ready = false;
        app.frame_now = None;
        app.track_cache.clear();

        let now = app.now_playing().unwrap();
        assert!(!now.album_name.is_empty());
        assert!(now.art_small.is_some());
        let Some(PlayableItem::Track(track)) = app.now_playing_item() else {
            panic!("the demo plays a song");
        };
        let album = track.album.as_ref().expect("the album goes along");
        assert_eq!(album.name, now.album_name);
        assert_eq!(album.id, now.album_id.clone().unwrap_or_default());
        assert_eq!(track.image(64), now.art_small.as_deref());
        assert_eq!(track.image(640), now.art_url.as_deref());
        app.backend.shutdown();
    }

    /// The topbar's drawn buttons and the player bar's loading disc are
    /// named for a screen reader, which otherwise reads nothing there.
    #[test]
    fn topbar_controls_and_the_loading_disc_have_accessible_names() {
        use egui::accesskit::Role;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut app = test_app("topbar-accessible-names");
        app.attach(&ctx);
        crate::demo::populate(&mut app);
        app.local.playback = Playback::Loading;
        let user = app.user.as_ref().unwrap().name().to_string();
        let mut tree = None;
        for time in 0..2 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 800.0),
                    )),
                    time: Some(f64::from(time) / 60.0),
                    ..Default::default()
                },
                |ui| app.frame_ui(ui),
            );
            output.textures_delta.clear();
            tree = output.platform_output.accesskit_update;
        }
        let tree = tree.unwrap();
        let named = |role: Role, label: &str| {
            tree.nodes
                .iter()
                .find(|(_, node)| node.role() == role && node.label() == Some(label))
                .map(|(_, node)| node.clone())
        };
        let back = named(Role::Button, "Back").expect("Back is named");
        assert!(
            back.is_disabled(),
            "a fresh window has nowhere to go back to"
        );
        assert!(named(Role::Button, "Forward").is_some());
        assert!(named(Role::Button, &user).is_some(), "the account button");
        assert!(named(Role::ProgressIndicator, "Loading…").is_some());
        app.backend.shutdown();
    }

    /// Clear audio works on the backend runtime, offline as in demo mode
    /// too, with audio caching off: what an earlier run left goes, the
    /// button says Clearing… until then, and a second press asks nothing.
    #[test]
    fn clearing_audio_runs_in_the_background_and_lets_the_button_go() {
        let mut app = headless_app();
        let ctx = egui::Context::default();
        app.offline = true;
        app.backend.set_offline(true);
        app.audio_cache = None;
        let audio = app.dirs.audio_cache_dir();
        std::fs::create_dir_all(audio.join("song")).unwrap();
        std::fs::write(audio.join("song/00000000"), [0; 2_500]).unwrap();
        app.storage_usage.sizes = [crate::storage::Size::Bytes(2_500); 3];

        app.apply(Action::ClearAudioCache, &ctx);
        assert!(app.clearing_audio_cache);
        app.apply(Action::ClearAudioCache, &ctx);
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.clearing_audio_cache {
            assert!(Instant::now() < deadline, "the clear never answered");
            std::thread::sleep(Duration::from_millis(5));
            app.handle_events();
        }

        assert!(audio.is_dir(), "the folder stays");
        assert_eq!(std::fs::read_dir(&audio).unwrap().count(), 0);
        assert_eq!(app.storage_usage.sizes, [crate::storage::Size::Checking; 3]);
        let messages: Vec<&str> = app
            .toasts
            .iter()
            .map(|toast| toast.message.as_str())
            .collect();
        assert_eq!(
            messages,
            ["Cleared 2.5 kB of audio"],
            "one clear, one answer"
        );
        app.backend.shutdown();
    }

    #[test]
    fn a_failed_audio_clear_lets_the_button_go_and_says_why() {
        let mut app = headless_app();
        app.offline = true;
        app.clearing_audio_cache = true;
        app.storage_usage.sizes = [crate::storage::Size::Bytes(100); 3];
        app.handle_backend_events(vec![Event::AudioCacheCleared(Err(
            "audio: Permission denied".into(),
        ))]);
        assert!(!app.clearing_audio_cache);
        assert_eq!(app.storage_usage.sizes, [crate::storage::Size::Checking; 3]);
        assert_eq!(
            app.toasts
                .last()
                .map(|toast| (toast.message.as_str(), &toast.kind)),
            Some((
                "Couldn't clear the audio cache: audio: Permission denied",
                &ToastKind::Error
            ))
        );
        app.backend.shutdown();
    }

    /// Sizes are measured on the backend runtime, offline too, and one
    /// asked for before a clear never puts the old size back.
    #[test]
    fn storage_sizes_come_from_the_backend_and_a_clear_drops_older_ones() {
        let mut app = headless_app();
        let ctx = egui::Context::default();
        app.offline = true;
        app.backend.set_offline(true);
        std::fs::create_dir_all(app.dirs.art_cache_dir()).unwrap();
        std::fs::write(app.dirs.art_cache_dir().join("cover"), [0; 13]).unwrap();

        app.apply(Action::MeasureStorage, &ctx);
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.storage_usage.sizes[0] == crate::storage::Size::Checking {
            assert!(Instant::now() < deadline, "the measurement never answered");
            std::thread::sleep(Duration::from_millis(5));
            app.handle_events();
        }
        assert_eq!(
            app.storage_usage.sizes,
            [
                crate::storage::Size::Bytes(13),
                crate::storage::Size::Bytes(0),
                crate::storage::Size::Bytes(0)
            ]
        );

        app.storage_usage.invalidate();
        app.handle_backend_events(vec![Event::StorageMeasured {
            generation: 0,
            sizes: [crate::storage::Size::Bytes(13); 3],
        }]);
        assert_eq!(app.storage_usage.sizes, [crate::storage::Size::Checking; 3]);
        app.backend.shutdown();
    }

    /// The backend opens the skins, MilkDrop and themes folders, so the
    /// window never waits for a file manager the launcher runs itself, and
    /// demo mode's offline backend still does. A folder that will not open
    /// is named. A file in each folder's place keeps the test from opening
    /// a file manager.
    #[test]
    fn a_folder_opens_off_the_ui_thread_offline_too_and_is_named_when_it_cannot() {
        let mut app = headless_app();
        let ctx = egui::Context::default();
        app.offline = true;
        app.backend.set_offline(true);
        for (action, folder) in [
            (Action::OpenSkinsFolder, app.dirs.skins_dir()),
            (Action::OpenMilkdropFolder, app.dirs.milkdrop_dir()),
            (Action::OpenThemesFolder, app.dirs.themes_dir()),
        ] {
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(folder.parent().unwrap()).unwrap();
            std::fs::write(&folder, "").unwrap();
            app.toasts.clear();

            app.apply(action, &ctx);
            assert!(app.toasts.is_empty(), "the UI thread tried {folder:?}");
            let deadline = Instant::now() + Duration::from_secs(10);
            while app.toasts.is_empty() {
                assert!(Instant::now() < deadline, "{folder:?} never answered");
                std::thread::sleep(Duration::from_millis(5));
                app.handle_events();
            }
            let toast = app.toasts.last().unwrap();
            assert_eq!(toast.kind, ToastKind::Error);
            let expected = format!("Couldn't open {}: ", folder.display());
            assert!(toast.message.starts_with(&expected), "{}", toast.message);
        }
        app.backend.shutdown();
    }
}
