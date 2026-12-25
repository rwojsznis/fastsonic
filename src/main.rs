//! Desktop entry point.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use fastsonic::{app, backend, paths, settings, single_instance, util};

use clap::Parser;

/// A fast, native client for self-hosted music servers.
#[derive(Debug, Parser)]
#[command(name = "fastsonic", version, about)]
struct Cli {
    /// A command for the running instance; without one, the app starts.
    #[command(subcommand)]
    control: Option<Control>,

    /// Log more from the audio engine and server API client.
    #[arg(short, long)]
    verbose: bool,

    /// Start in the tray, without a window, as Start with your computer's
    /// In the tray does. Without the tray, or with "Keep music playing when
    /// the window closes" off, the window opens anyway.
    #[arg(long)]
    start_hidden: bool,

    /// Start with sample data and no server connection (for screenshots).
    #[cfg(feature = "demo")]
    #[arg(long)]
    demo: bool,

    /// Page to open in demo mode, e.g. `home`, `playlist:pl1`, `artist:art0`.
    #[cfg(feature = "demo")]
    #[arg(long)]
    demo_page: Option<String>,

    /// Extra demo surfaces: a comma-separated list of `queue`, `playing-next`,
    /// `recents`, `shortcuts`, `palette` (or `palette=TEXT`, with that typed into it), `create`,
    /// `edit-playlist`, `light`, `system-light`, `system-dark`,
    /// `focus`, `resume`, `lyrics`, `lyrics-fullscreen`, `player-bar-spectrum`,
    /// `player-bar-waveform`, `scripts`, `rtl`, `signed-out`, `connecting`, `library-list` and
    /// `library-grid` (each also `-narrow` or `-wide`), `collection-loading`,
    /// `start-in-tray`, and the Winamp ones. `wmp-skin=PATH` wears a Windows
    /// Media Player skin, and `wmp-run=SCRIPT` runs script in it once it
    /// starts (`|` for a comma), to open a drawer or view for a capture.
    #[cfg(feature = "demo")]
    #[arg(long)]
    demo_show: Option<String>,

    /// Write a PNG of the demo window to this path and exit. Implies
    /// `--demo`. Without `--demo-size`, the shot is the window's own frame
    /// buffer: full screen where that request is honoured, and the size of
    /// the tile under a tiling window manager, which decides for itself.
    #[cfg(feature = "demo")]
    #[arg(long, value_name = "PATH")]
    demo_shot: Option<std::path::PathBuf>,

    /// How long to let cover art download before the shot is taken.
    #[cfg(feature = "demo")]
    #[arg(long, value_name = "MS", default_value_t = 6000)]
    demo_shot_delay: u64,

    /// Inner window size for `--demo-shot`, as `WIDTHxHEIGHT`.
    #[cfg(feature = "demo")]
    #[arg(long, value_name = "WIDTHxHEIGHT", value_parser = parse_demo_size)]
    demo_size: Option<[f32; 2]>,
}

/// Remote control of the running instance, for Raycast scripts, launchers,
/// and hands on keyboards.
#[derive(Debug, clap::Subcommand)]
enum Control {
    /// Toggle play/pause
    PlayPause,
    /// Start playback if paused
    Play,
    /// Pause playback if playing
    Pause,
    /// Skip to the next track
    Next,
    /// Return to the previous track
    Previous,
    /// Seek by this many seconds; negative seeks backwards
    Seek {
        #[arg(allow_negative_numbers = true)]
        seconds: i64,
    },
    /// Seek to a position, in seconds from the start
    SeekTo { seconds: u32 },
    /// Set the volume to a percentage
    Volume {
        #[arg(value_parser = clap::value_parser!(u8).range(0..=100))]
        percent: u8,
    },
    /// Raise the volume
    VolumeUp {
        #[arg(default_value_t = 10, value_parser = clap::value_parser!(u8).range(1..=100))]
        percent: u8,
    },
    /// Lower the volume
    VolumeDown {
        #[arg(default_value_t = 10, value_parser = clap::value_parser!(u8).range(1..=100))]
        percent: u8,
    },
    /// Toggle mute
    Mute,
    /// Toggle shuffle, or set it outright
    Shuffle { state: Option<OnOff> },
    /// Cycle the repeat mode, or set it outright
    Repeat { mode: Option<Repeat> },
    /// Save the playing track to your library, or take it back out
    Like,
    /// Play a sonic URI: a track, album, playlist, or artist
    PlayUri { uri: String },
    /// Search your server and play the best match: `play-search hey jude`,
    /// or `play-search --kind album abbey road`
    PlaySearch {
        /// What to look for: a song, or an album, artist, or playlist to play from the start
        #[arg(long, value_enum, default_value_t = SearchKind::Track)]
        kind: SearchKind,
        /// The words to search for
        #[arg(required = true, num_args = 1..)]
        query: Vec<String>,
    },
    /// Print the playing track
    NowPlaying {
        /// Print the fields tab-separated instead: state, title, artists,
        /// album, position_ms, duration_ms, volume, shuffle, repeat,
        /// art_url, saved, device.
        #[arg(long)]
        raw: bool,
    },
    /// Bring the window of the running instance forward
    Show,
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
enum SearchKind {
    Track,
    Album,
    Artist,
    Playlist,
}

impl SearchKind {
    fn word(self) -> &'static str {
        match self {
            Self::Track => "track",
            Self::Album => "album",
            Self::Artist => "artist",
            Self::Playlist => "playlist",
        }
    }
}

/// The words of `play-search`, or the reason the running instance would
/// refuse them, checked here so that the refusal can say why.
fn search_words(query: &[String]) -> Result<String, String> {
    single_instance::search_text(&query.join(" ")).ok_or_else(|| {
        format!(
            "search for up to {} characters of text",
            single_instance::SEARCH_TEXT_LIMIT
        )
    })
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
enum OnOff {
    On,
    Off,
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
enum Repeat {
    /// Play through and stop
    Off,
    /// Repeat the album, playlist, or queue
    Context,
    /// Repeat this track
    Track,
}

/// Sends one control verb to the running instance. Speaks over the
/// single-instance loopback socket, which Linux does not have.
#[cfg(not(target_os = "linux"))]
fn run_control(control: Control) -> i32 {
    let raw = matches!(control, Control::NowPlaying { raw: true });
    let verb = match control {
        Control::PlayPause => "playpause".to_owned(),
        Control::Play => "play".to_owned(),
        Control::Pause => "pause".to_owned(),
        Control::Next => "next".to_owned(),
        Control::Previous => "previous".to_owned(),
        Control::Seek { seconds } => format!("seek-by {}", seconds.saturating_mul(1000)),
        Control::SeekTo { seconds } => format!("seek-to {}", u64::from(seconds) * 1000),
        Control::Volume { percent } => format!("volume-set {percent}"),
        Control::VolumeUp { percent } => format!("volume-by {percent}"),
        Control::VolumeDown { percent } => format!("volume-by -{percent}"),
        Control::Mute => "mute".to_owned(),
        Control::Shuffle { state: None } => "shuffle".to_owned(),
        Control::Shuffle { state: Some(state) } => {
            let state = match state {
                OnOff::On => "on",
                OnOff::Off => "off",
            };
            format!("shuffle-set {state}")
        }
        Control::Repeat { mode: None } => "repeat".to_owned(),
        Control::Repeat { mode: Some(mode) } => {
            let mode = match mode {
                Repeat::Off => "off",
                Repeat::Context => "context",
                Repeat::Track => "track",
            };
            format!("repeat-set {mode}")
        }
        Control::Like => "save-toggle".to_owned(),
        Control::PlayUri { uri } => format!("play-uri {uri}"),
        Control::PlaySearch { kind, query } => match search_words(&query) {
            Ok(words) => format!("play-search {} {words}", kind.word()),
            Err(reason) => {
                eprintln!("play-search: {reason}");
                return 2;
            }
        },
        Control::NowPlaying { .. } => "nowplaying".to_owned(),
        Control::Show => "show".to_owned(),
    };
    let printed = match single_instance::send(&verb) {
        Ok(single_instance::Reply::Ok) => return 0,
        Ok(single_instance::Reply::NowPlaying(snapshot)) => {
            if raw {
                format!("{snapshot}\n")
            } else {
                format!("{}\n", format_now_playing(&snapshot))
            }
        }
        Err(error) => {
            eprintln!("Fastsonic is not running or does not support remote control: {error}");
            return 1;
        }
    };
    write_reply(&mut std::io::stdout().lock(), &printed)
}

/// Writes a command's reply to standard output. A reader that stops early,
/// such as `head`, closes the pipe; that ends the command quietly instead of
/// panicking as `println!` does.
#[cfg(not(target_os = "linux"))]
fn write_reply(out: &mut impl std::io::Write, text: &str) -> i32 {
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Ok(()) => 0,
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => 0,
        Err(error) => {
            eprintln!("cannot print the reply: {error}");
            1
        }
    }
}

#[cfg(target_os = "linux")]
fn run_control(control: Control) -> i32 {
    // MPRIS has no verb for starring a song or for playing one by name, so
    // the instance answers those itself.
    let sent = match control {
        Control::Like => single_instance::toggle_saved(),
        Control::PlaySearch { kind, query } => match search_words(&query) {
            Ok(words) => single_instance::play_search_on_instance(kind.word(), &words),
            Err(reason) => {
                eprintln!("play-search: {reason}");
                return 2;
            }
        },
        _ => {
            eprintln!(
                "On Linux the running instance speaks MPRIS instead; use e.g. \
                 `playerctl --player=fastsonic play-pause`."
            );
            return 2;
        }
    };
    match sent {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("Fastsonic is not running or does not support remote control: {error}");
            1
        }
    }
}

/// The `nowplaying` snapshot as one human-readable line.
#[cfg(not(target_os = "linux"))]
fn format_now_playing(snapshot: &str) -> String {
    let mut fields = snapshot.split('\t');
    let state = fields.next().unwrap_or_default();
    let title = fields.next().unwrap_or_default();
    let artists = fields.next().unwrap_or_default();
    let _album = fields.next();
    let position_ms: u32 = fields.next().and_then(|ms| ms.parse().ok()).unwrap_or(0);
    let duration_ms: u32 = fields.next().and_then(|ms| ms.parse().ok()).unwrap_or(0);
    let clock = |ms: u32| format!("{}:{:02}", ms / 60_000, ms % 60_000 / 1000);
    match state {
        "playing" | "paused" => {
            let mark = if state == "playing" { "▶" } else { "⏸" };
            format!(
                "{mark} {title} — {artists}  [{} / {}]",
                clock(position_ms),
                clock(duration_ms)
            )
        }
        _ => "Nothing playing".to_owned(),
    }
}

#[cfg(target_os = "linux")]
const PULSEAUDIO_PROPERTIES: [(&str, &str); 2] = [
    ("PULSE_PROP_application.name", "Fastsonic"),
    ("PULSE_PROP_stream.description", "Music playback"),
];

#[cfg(target_os = "linux")]
const PULSEAUDIO_ICON: &str = "PULSE_PROP_application.icon_name";

/// The desktop entry's icon, which a mixer shows beside the stream: its own
/// name, or inside Flatpak the app id, which the icon is exported under.
#[cfg(target_os = "linux")]
fn mixer_icon(flatpak_id: Option<String>) -> String {
    flatpak_id
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| "fastsonic".to_owned())
}

#[cfg(target_os = "linux")]
fn missing_pulseaudio_properties(
    icon: &str,
    mut is_set: impl FnMut(&str) -> bool,
) -> impl Iterator<Item = (&'static str, String)> {
    PULSEAUDIO_PROPERTIES
        .into_iter()
        .map(|(key, value)| (key, value.to_owned()))
        .chain([(PULSEAUDIO_ICON, icon.to_owned())])
        .filter(move |(key, _)| !is_set(key))
}

/// Names the stream, with the app's icon, for mixers when ALSA plays
/// through PulseAudio's plugin, which otherwise leaves them to guess.
/// Values set by the launcher or the user are kept.
#[cfg(target_os = "linux")]
fn configure_pulseaudio_properties() {
    let icon = mixer_icon(std::env::var("FLATPAK_ID").ok());
    for (key, value) in missing_pulseaudio_properties(&icon, |key| std::env::var_os(key).is_some())
    {
        // SAFETY: main calls this first, before any thread exists.
        unsafe { std::env::set_var(key, value) };
    }
}

fn main() -> eframe::Result<()> {
    #[cfg(target_os = "linux")]
    configure_pulseaudio_properties();
    // A MilkDrop child launch is a bare visualiser window, not the app: it has
    // its own event loop and OpenGL context, reads the sound from a shared
    // buffer, and never touches the app's state. Handle it before anything
    // else, including the argument parser, which does not know its flags.
    #[cfg(feature = "milkdrop")]
    if let Some(args) = fastsonic::milkdrop::child::Args::parse() {
        std::process::exit(fastsonic::milkdrop::child::run(args));
    }

    let cli = Cli::parse();
    // A control launch is a client, not a second app: talk to the running
    // instance and exit before touching the log file it is writing to.
    if let Some(control) = cli.control {
        std::process::exit(run_control(control));
    }
    let default_filter = if cli.verbose {
        "info,fastsonic=debug"
    } else {
        "warn,fastsonic=info"
    };
    #[cfg(feature = "demo")]
    let demo = cli.demo || cli.demo_shot.is_some();
    // Demo mode invents plays, settings and a signed-in account, and the
    // backend restores the saved sign-in as it starts. With the real profile
    // it would reach the real server, write its inventions over the user's
    // own, and truncate the log of an instance already running.
    #[cfg(feature = "demo")]
    let found = if demo {
        let root = std::env::temp_dir().join(format!("fastsonic-demo-{}", std::process::id()));
        paths::Found::given(paths::AppDirs::inside(&root))
    } else {
        paths::AppDirs::discover()
    };
    // A portable Windows copy's own folder, made the first time from the
    // per-user one, or the per-user one.
    #[cfg(not(feature = "demo"))]
    let found = paths::AppDirs::discover();
    let dirs = found.dirs.clone();
    let window_file = found.window_file();
    let dirs_ready = dirs.ensure();
    let mut logger =
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(default_filter));
    // Launched from a desktop, stderr goes nowhere; keep the run's log where
    // a bug report can find it. The file opens once this run is the only
    // instance, so a second launch leaves the running one's log alone.
    let log_file = LogFile::default();
    logger.target(env_logger::Target::Pipe(Box::new(Tee(log_file.clone()))));
    logger.init();
    log::info!(
        "Starting Fastsonic {} on {} ({})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    found.log();
    if let Err(error) = dirs_ready {
        log::warn!("unable to create the application directories: {error}");
    }
    log_panics(dirs.panic_log());
    let settings = settings::Settings::load(&dirs.settings_file());
    fastsonic::window::set_custom_titlebar(settings.custom_titlebar);
    // The application (audio engine, Web API, MPRIS, tray) outlives any
    // window. Closing to the tray destroys the window and this loop creates
    // a new one when the tray or MPRIS asks for it. Plain window lifecycle,
    // portable across desktops.
    let waker = backend::Waker::default();

    // A second launch surfaces the instance already running instead of
    // starting a rival one. Held for the lifetime of the process.
    #[cfg(feature = "demo")]
    let guarded = !demo;
    #[cfg(not(feature = "demo"))]
    let guarded = true;
    let instance = if guarded {
        match single_instance::acquire(&waker, cli.start_hidden) {
            single_instance::Outcome::Only(guard) => Some(guard),
            single_instance::Outcome::Surfaced if cli.start_hidden => {
                log::info!("Fastsonic is already running");
                return Ok(());
            }
            single_instance::Outcome::Surfaced => {
                log::info!("Fastsonic is already running; asked it to show its window");
                return Ok(());
            }
        }
    } else {
        None
    };
    let log_paths = LogPaths {
        current: &dirs.log_file(),
        previous: &dirs.previous_log_file(),
        full: &dirs.full_log_file(),
    };
    if let Err(error) = log_file.open(&log_paths, LOG_LIMIT) {
        log::warn!("not keeping a log file: {error}");
    }

    // A capture run is a throwaway process next to the real one: no tray
    // icon of its own, and no second MPRIS service to fight over media keys.
    #[allow(unused_mut)]
    let mut options = app::AppOptions::default();
    #[cfg(feature = "demo")]
    if cli.demo_shot.is_some() {
        options = app::AppOptions {
            media_controls: false,
            tray: false,
        };
    }
    #[cfg(windows)]
    let desktop_surfaces = options.media_controls;
    // This thread builds the app, draws every window and runs the tray's
    // passes between them: it must never wait for the disk.
    fastsonic::util::mark_ui_thread();
    #[allow(unused_mut)]
    let mut app = app::App::new(&waker, dirs, settings, options);
    app.custom_themes.install_bundled_palettes();
    app.load_custom_themes();
    if let Some(guard) = &instance {
        app.set_remote_control(guard);
    }
    #[cfg(feature = "demo")]
    if demo {
        fastsonic::demo::populate(&mut app);
        fastsonic::demo::apply_flags(&mut app, cli.demo_page.as_deref(), cli.demo_show.as_deref());
    }
    // A demo never reads or changes the real login registration.
    #[cfg(feature = "demo")]
    let real = !demo;
    #[cfg(not(feature = "demo"))]
    let real = true;
    if real {
        app.use_login_registration();
    }
    // A start at login in the tray. The app opens the window itself when
    // nothing would keep it in the tray.
    let start_hidden = start_hidden(cli.start_hidden, real) && app.start_hidden();
    #[cfg(feature = "demo")]
    let shot = cli.demo_shot.clone().map(|path| Shot {
        path,
        due: std::time::Instant::now() + std::time::Duration::from_millis(cli.demo_shot_delay),
        asked: false,
    });
    #[cfg(feature = "demo")]
    let demo_inner = cli.demo_size;
    #[cfg(feature = "demo")]
    fastsonic::window::set_fixed_size(demo_inner.is_some());
    #[cfg(feature = "demo")]
    let demo_storage = app.dirs.cache.join("demo-window.ron");
    let slot = std::sync::Arc::new(std::sync::Mutex::new(Some(app)));

    // Linux and Windows need no window to start in the tray, so the app
    // goes there straight away. macOS needs one to launch the app at all,
    // so its first window is made unseen and closes itself to the menu bar.
    let quit_at_once = !cfg!(target_os = "macos") && start_hidden && stay_in_tray(&slot, &waker);
    loop {
        if quit_at_once {
            break;
        }
        let creator_slot = std::sync::Arc::clone(&slot);
        let creator_waker = waker.clone();
        #[cfg(feature = "demo")]
        let creator_shot = shot.clone();
        let mini = {
            let guard = slot.lock().unwrap_or_else(|p| p.into_inner());
            MiniWindow::wanted(guard.as_ref().expect("application state present"))
        };
        #[cfg(feature = "demo")]
        let options = {
            let options = native_options(
                shot.is_some() && mini.is_none() && demo_inner.is_none(),
                mini,
                demo_inner,
            );
            if demo {
                demo_native_options(options, demo_storage.clone())
            } else {
                options
            }
        };
        #[cfg(not(feature = "demo"))]
        let options = native_options(false, mini, None);
        let options = keep_window_in(options, window_file.clone());
        let options = {
            let mut guard = slot.lock().unwrap_or_else(|p| p.into_inner());
            let app = guard.as_mut().expect("application state present");
            eframe::NativeOptions {
                window_builder: app.opening_mode(),
                ..options
            }
        };
        #[cfg(target_os = "macos")]
        let options = {
            let guard = slot.lock().unwrap_or_else(|p| p.into_inner());
            let app = guard.as_ref().expect("application state present");
            launch_options(options, !app.shows_in_dock_at_launch(), app.starts_hidden())
        };
        let persist_memory = options.persist_window;
        #[cfg(target_os = "linux")]
        let hide_from_taskbar = options.viewport.taskbar == Some(false);
        #[cfg(windows)]
        let see_through = options.viewport.transparent == Some(true);
        let window_started = std::cell::Cell::new(false);
        let started = &window_started;
        eframe::run_native(
            "Fastsonic",
            options,
            Box::new(move |cc| {
                started.set(true);
                if let Some(gl) = &cc.gl {
                    use eframe::glow::HasContext;
                    // eframe has made this window's GL context current before
                    // calling the app creator. These name the renderer
                    // actually chosen, which may not be the GPU listed.
                    unsafe {
                        log::info!(
                            "OpenGL renderer: {}; vendor: {}; version: {}",
                            gl.get_parameter_string(eframe::glow::RENDERER),
                            gl.get_parameter_string(eframe::glow::VENDOR),
                            gl.get_parameter_string(eframe::glow::VERSION)
                        );
                    }
                }
                creator_waker.attach(&cc.egui_ctx);
                let mut app = creator_slot
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .take()
                    .expect("application state present");
                // Built once per window, before the first frame; the handler
                // wakes the loop so a menu pick is not held until the next
                // repaint.
                #[cfg(target_os = "macos")]
                {
                    fastsonic::mac_touchbar_crash_guard::install();
                    fastsonic::mac_menu::init();
                    fastsonic::mac_dock::use_packaged_icon();
                    // The backend's waker, so a Dock menu pick also wakes
                    // the app while it lives in the menu bar.
                    let wake = creator_waker.clone();
                    fastsonic::mac_menu::set_waker(move || wake.wake());
                    // The window a start in the menu bar launches the app
                    // with is never seen; its first pass closes it.
                    if app.starts_hidden() {
                        use raw_window_handle::HasWindowHandle;
                        if let Ok(handle) = cc.window_handle() {
                            fastsonic::window::conceal(handle.as_raw());
                        }
                    }
                }
                {
                    use raw_window_handle::HasDisplayHandle;
                    if let Ok(display) = cc.display_handle() {
                        app.window_level_supported =
                            fastsonic::window::supports_window_level(display.as_raw());
                        // Or'd so that the `taskbar` demo surface keeps the
                        // row on any backend.
                        app.taskbar_hiding_supported |=
                            fastsonic::window::supports_hiding_from_taskbar(display.as_raw());
                    }
                }
                // winit hides a taskbar button on Windows only; X11 is asked
                // here, while the window is still unmapped.
                #[cfg(target_os = "linux")]
                if hide_from_taskbar {
                    use raw_window_handle::HasWindowHandle;
                    if let Ok(handle) = cc.window_handle() {
                        fastsonic::window::skip_x11_taskbar(handle.as_raw());
                    }
                }
                #[cfg(windows)]
                if see_through {
                    use raw_window_handle::HasWindowHandle;
                    if let Ok(handle) = cc.window_handle() {
                        fastsonic::window::drop_undecorated_shadow(handle.as_raw());
                    }
                }
                app.attach(&cc.egui_ctx);
                #[cfg(windows)]
                let thumbbar = {
                    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
                    let mut toolbar = fastsonic::thumbbar::ThumbBar::new();
                    if desktop_surfaces
                        && let Ok(handle) = cc.window_handle()
                        && let RawWindowHandle::Win32(window) = handle.as_raw()
                    {
                        let wake = creator_waker.clone();
                        // The shell and toolbar share this window's thread
                        // and lifetime; the toolbar is detached on shell drop.
                        unsafe { toolbar.attach(window.hwnd.get(), move || wake.wake()) };
                    }
                    toolbar
                };
                Ok(Box::new(Shell {
                    app: Some(app),
                    slot: std::sync::Arc::clone(&creator_slot),
                    persist_memory,
                    recovery_passes: OFFSCREEN_RECOVERY_PASSES,
                    screen_asked: None,
                    #[cfg(windows)]
                    thumbbar,
                    #[cfg(feature = "demo")]
                    shot: creator_shot.clone(),
                    stalls: StallWatch::default(),
                }))
            }),
        )
        // Launched from a desktop there is no console to see this on; the
        // log file is where a report of a window that never opened starts.
        .inspect_err(|error| {
            log::error!("Native window failed: {error}");
            if fastsonic::no_window::needs_explaining(error, window_started.get()) {
                fastsonic::no_window::explain();
            }
        })?;
        waker.detach();

        let (switch, hide) = {
            let guard = slot.lock().unwrap_or_else(|p| p.into_inner());
            let app = guard.as_ref().expect("application state present");
            (
                !app.quit_requested && app.switch_intent,
                !app.quit_requested && app.hide_intent,
            )
        };
        if switch {
            // Straight back round: the other kind of window opens.
            continue;
        }
        if !hide {
            break;
        }

        if stay_in_tray(&slot, &waker) {
            break;
        }
    }

    if let Some(mut app) = slot.lock().unwrap_or_else(|p| p.into_inner()).take() {
        app.shutdown();
    }
    Ok(())
}

/// Tray life: no window, but audio, MPRIS, the tray, and polling all keep
/// running until Show or Quit. Whether it ended in Quit.
fn stay_in_tray(slot: &std::sync::Mutex<Option<app::App>>, waker: &backend::Waker) -> bool {
    let headless = egui::Context::default();
    slot.lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_mut()
        .expect("application state present")
        .window_gone();
    // Each pass sleeps until something is due, and tray clicks, media keys
    // and the backend's events wake it at once.
    loop {
        let wait = {
            let mut guard = slot.lock().unwrap_or_else(|p| p.into_inner());
            let app = guard.as_mut().expect("application state present");
            headless_pass(&headless, |ctx| app.background_frame(ctx));
            if app.quit_requested {
                return true;
            }
            if app.wants_show {
                return false;
            }
            app.headless_wait()
        };
        fastsonic::tray::idle(wait, waker);
    }
}

/// Whether the first window waits in the tray: asked for (a start at login
/// in the tray), and not a demo, which shows itself.
fn start_hidden(requested: bool, real: bool) -> bool {
    requested && real
}

/// Runs one tick in the tray as an egui pass on the windowless context.
///
/// egui lets go of what a pass collected (repaint requests and their
/// causes, viewport commands, texture uploads and frees) only when the pass
/// ends. Without passes the context kept every repaint the app asked for
/// for as long as it sat in the tray, and its memory grew without bound.
/// Nothing paints the pass, so its textures are dropped.
fn headless_pass<T>(ctx: &egui::Context, tick: impl FnOnce(&egui::Context) -> T) -> T {
    ctx.begin_pass(egui::RawInput::default());
    let answer = tick(ctx);
    let mut output = ctx.end_pass();
    output.textures_delta.clear();
    answer
}

/// Every log line goes to stderr and to the log file.
struct Tee(LogFile);

impl std::io::Write for Tee {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let _ = std::io::stderr().write_all(buf);
        self.0.write_all(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let _ = std::io::stderr().flush();
        self.0.flush()
    }
}

/// The run's log file. Lines logged before [`LogFile::open`] wait in memory
/// and are written first when it opens.
#[derive(Clone, Default)]
struct LogFile(std::sync::Arc<std::sync::Mutex<LogSink>>);

enum LogSink {
    Pending(Vec<u8>),
    Open(OpenLog),
    Off,
}

impl Default for LogSink {
    fn default() -> Self {
        Self::Pending(Vec::new())
    }
}

/// The size a log file is kept under. A repeated warning once grew
/// upstream's log to 155 GB; 10 MiB holds days of ordinary use and a
/// verbose run's detail, and still attaches to a GitHub issue.
const LOG_LIMIT: u64 = 10 * 1024 * 1024;

/// An earlier run's log this many times [`LOG_LIMIT`] is deleted at start
/// rather than kept: only a version without the limit leaves one.
const HUGE_LOG_FACTOR: u64 = 10;

/// Where the run's log goes and where it moves once full.
struct LogPaths<'a> {
    current: &'a std::path::Path,
    previous: &'a std::path::Path,
    full: &'a std::path::Path,
}

/// The open log, which counts what it writes instead of asking the system
/// for its size on every line.
struct OpenLog {
    path: std::path::PathBuf,
    full: std::path::PathBuf,
    /// `None` once a new file could not be made: lines go to stderr alone.
    file: Option<std::fs::File>,
    written: u64,
    limit: u64,
}

impl OpenLog {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<()> {
        use std::io::Write;
        let size = u64::try_from(buf.len()).unwrap_or(u64::MAX);
        if self.written > 0 && self.written.saturating_add(size) > self.limit {
            self.start_over();
        }
        if let Some(file) = &mut self.file {
            file.write_all(buf)?;
            self.written = self.written.saturating_add(size);
        }
        Ok(())
    }

    /// Moves the full log aside, replacing an older full one, and starts a
    /// new one, so the run keeps between one and two files of its latest
    /// lines. When a copy started later moved this log aside, the file at
    /// the log's path is that copy's, so this one starts over in place.
    fn start_over(&mut self) {
        self.written = 0;
        if let Some(mut file) = self.file.take() {
            if !is_at(&file, &self.path) {
                // Its new name is not known here.
                let emptied = file
                    .set_len(0)
                    .and_then(|()| std::io::Seek::rewind(&mut file));
                self.file = emptied.is_ok().then_some(file);
                return;
            }
            // Windows renames no open file.
            drop(file);
        }
        // When the rename fails the new file replaces the full one: a short
        // log is better than one without a limit.
        let _ = std::fs::rename(&self.path, &self.full);
        self.file = open_held_log(&self.path).ok();
    }
}

/// Creates the run's log at `path`, empty and readable by the user alone,
/// and marks it as in use ([`hold`]).
fn open_held_log(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    let file = fastsonic::util::open_log(path, &mut options)?;
    hold(&file);
    Ok(file)
}

/// The `number`th name for an earlier run's log: `previous` itself for the
/// first, then `fastsonic.previous.2.log`, `fastsonic.previous.3.log` and
/// so on.
fn kept_log(previous: &std::path::Path, number: usize) -> std::path::PathBuf {
    if number < 2 {
        return previous.to_owned();
    }
    let mut name = previous.file_stem().unwrap_or_default().to_os_string();
    name.push(format!(".{number}"));
    if let Some(extension) = previous.extension() {
        name.push(".");
        name.push(extension);
    }
    previous.with_file_name(name)
}

/// Moves the earlier run's log aside, to the first kept name
/// ([`kept_log`]) that no running copy writes, so a copy started while
/// another runs never replaces that copy's log.
///
/// The earlier run's log is worth more than a failed rename: the new file
/// is made either way. Kept logs no running copy writes that are over
/// [`HUGE_LOG_FACTOR`] times `limit` are deleted: only a version without
/// the limit leaves one, and it can fill the disk.
fn keep_earlier_log(paths: &LogPaths<'_>, limit: u64) {
    let kept_logs = || (1..).map(|number| kept_log(paths.previous, number));
    let Some(kept) = kept_logs().find(|kept| !in_use(kept)) else {
        return;
    };
    if std::fs::rename(paths.current, &kept).is_ok() {
        // A version before logs were private left it readable by others.
        fastsonic::util::make_log_private(&kept);
    }
    let huge = limit.saturating_mul(HUGE_LOG_FACTOR);
    for kept in kept_logs().take_while(|kept| std::fs::symlink_metadata(kept).is_ok()) {
        let too_big = std::fs::symlink_metadata(&kept)
            .is_ok_and(|found| found.is_file() && found.len() > huge);
        if too_big && !in_use(&kept) {
            let _ = std::fs::remove_file(&kept);
        }
    }
}

/// Marks the log this run writes as in use, for [`in_use`] in copies
/// started while this one runs. On Unix it is an advisory lock, which
/// readers of the log never notice and which moves with the file when a
/// later copy renames it. On Windows the open file is mark enough: a lock
/// there would keep everyone else from reading the log.
fn hold(file: &std::fs::File) {
    // Without the lock the log is still written, as before there was one.
    #[cfg(unix)]
    let _ = file.try_lock();
    #[cfg(not(unix))]
    let _ = file;
}

/// Whether a running copy writes the log at `path`. A missing file, a
/// link, or one whose state cannot be told is not in use, and is replaced
/// as before.
fn in_use(path: &std::path::Path) -> bool {
    // A link may lead to a pipe, which would block the open below.
    std::fs::symlink_metadata(path).is_ok_and(|found| found.is_file()) && held(path)
}

/// Whether another open file holds the log at `path`: on Unix, the lock
/// that [`hold`] takes.
#[cfg(unix)]
fn held(path: &std::path::Path) -> bool {
    std::fs::File::open(path).is_ok_and(|file| {
        matches!(
            file.try_lock_shared(),
            Err(std::fs::TryLockError::WouldBlock)
        )
    })
}

/// Whether another open file holds the log at `path`: on Windows, whether
/// it cannot be opened for this process alone. A running copy writing it
/// is the usual reason; anything else holding it open only leaves it in
/// place too.
#[cfg(windows)]
fn held(path: &std::path::Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    // `ERROR_SHARING_VIOLATION`.
    const SHARING_VIOLATION: i32 = 32;
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(path)
        .is_err_and(|error| error.raw_os_error() == Some(SHARING_VIOLATION))
}

/// Whether the open `file` is still the one at `path`, and not moved aside
/// by a copy started later.
#[cfg(unix)]
fn is_at(file: &std::fs::File, path: &std::path::Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (file.metadata(), std::fs::symlink_metadata(path)) {
        (Ok(open), Ok(found)) => open.dev() == found.dev() && open.ino() == found.ino(),
        _ => false,
    }
}

/// Whether the open `file` is still the one at `path`. Without a stable
/// file identity in the standard library here, its size and creation time
/// stand in: another copy's log matching both is unlikely.
#[cfg(not(unix))]
fn is_at(file: &std::fs::File, path: &std::path::Path) -> bool {
    match (file.metadata(), std::fs::metadata(path)) {
        (Ok(open), Ok(found)) => {
            open.len() == found.len() && open.created().ok() == found.created().ok()
        }
        _ => false,
    }
}

impl LogFile {
    /// Starts `paths.current` afresh, keeping the earlier run's file as
    /// `paths.previous`, so a run that hung and was killed still has its log
    /// after the restart. While a copy that is still running writes that
    /// one, as copies the single-instance guard could not keep apart do,
    /// the earlier run's file goes to the next free numbered name instead
    /// ([`kept_log`]). The file is kept under `limit` bytes by moving it to
    /// `paths.full` when it fills. Without a file, logging stays on stderr.
    fn open(&self, paths: &LogPaths<'_>, limit: u64) -> std::io::Result<()> {
        keep_earlier_log(paths, limit);
        let mut sink = self.0.lock().unwrap_or_else(|poison| poison.into_inner());
        let pending = match std::mem::replace(&mut *sink, LogSink::Off) {
            LogSink::Pending(pending) => pending,
            other => {
                *sink = other;
                return Ok(());
            }
        };
        let file = open_held_log(paths.current)?;
        let mut log = OpenLog {
            path: paths.current.to_owned(),
            full: paths.full.to_owned(),
            file: Some(file),
            written: 0,
            limit,
        };
        log.write(&pending)?;
        *sink = LogSink::Open(log);
        Ok(())
    }
}

impl std::io::Write for LogFile {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match &mut *self.0.lock().unwrap_or_else(|poison| poison.into_inner()) {
            LogSink::Pending(pending) => pending.extend_from_slice(buf),
            LogSink::Open(log) => log.write(buf)?,
            LogSink::Off => {}
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match &mut *self.0.lock().unwrap_or_else(|poison| poison.into_inner()) {
            LogSink::Open(OpenLog {
                file: Some(file), ..
            }) => file.flush(),
            _ => Ok(()),
        }
    }
}

/// Records every panic in `path` before the process dies of it.
///
/// Release builds abort on panic and, on Windows, have no console, so a
/// crash would otherwise leave nothing behind to put in a bug report.
fn log_panics(path: std::path::PathBuf) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // A panic message can quote a request URL, which carries the
        // credential, so neither stderr nor the file gets it unredacted.
        let message = info.to_string();
        let message = fastsonic::api::subsonic::auth::redacted_text(&message);
        if message == info.to_string() {
            previous(info);
        } else {
            eprintln!("{message}");
        }
        let thread = std::thread::current();
        let entry = format!(
            "{} fastsonic {} on thread {:?}: {message}\n",
            jiff::Timestamp::now(),
            env!("CARGO_PKG_VERSION"),
            thread.name().unwrap_or("unnamed"),
        );
        let file =
            fastsonic::util::open_log(&path, std::fs::OpenOptions::new().create(true).append(true));
        if let Ok(mut file) = file {
            use std::io::Write;
            let _ = file.write_all(entry.as_bytes());
        }
    }));
}

/// The Winamp mini player's window, when that is the window to open.
struct MiniWindow {
    /// A first size; the window corrects it once it knows the display.
    size: egui::Vec2,
    position: Option<[f32; 2]>,
    on_top: bool,
    taskbar: bool,
    storage_path: std::path::PathBuf,
}

impl MiniWindow {
    fn wanted(app: &app::App) -> Option<Self> {
        app.settings.winamp_window.then(|| Self {
            size: fastsonic::ui::winamp::initial_size(&app.settings, &app.winamp.skin),
            // AppKit opens a borderless window wherever it is told, even on
            // a display unplugged since; Windows checks later, in App::attach.
            position: app.winamp.restore_pos.filter(|&pos| {
                !cfg!(target_os = "macos") || fastsonic::window::can_restore(pos, 1.0)
            }),
            on_top: app.settings.winamp_on_top,
            taskbar: app.settings.winamp_show_taskbar,
            storage_path: app.dirs.cache.join("winamp.ron"),
        })
    }
}

// Windows can stop drawing a window created outside the current monitors.
// App::attach restores the saved position only once the native scale is known
// and window::can_restore has checked its title bar against a live work area.
fn mini_creation_position(position: Option<[f32; 2]>, on_windows: bool) -> Option<[f32; 2]> {
    if on_windows { None } else { position }
}

/// How AppKit is to launch the app, which happens with the first window's
/// event loop; eframe keeps that loop for every window after, and ignores
/// this then. `accessory` starts it out of the Dock, as Settings can ask:
/// a packaged app would otherwise show in the Dock until the window's
/// first pass took it out, and winit puts a run outside a bundle there
/// as it launches. `background` leaves the app behind the one in front, as
/// a start in the menu bar at login asks.
#[cfg(target_os = "macos")]
fn launch_options(
    mut options: eframe::NativeOptions,
    accessory: bool,
    background: bool,
) -> eframe::NativeOptions {
    use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
    options.event_loop_builder = Some(Box::new(move |builder| {
        if accessory {
            builder.with_activation_policy(ActivationPolicy::Accessory);
        }
        builder.with_activate_ignoring_other_apps(!background);
    }));
    options
}

/// eframe keeps the main window's geometry and zoom in a file of its own,
/// outside the profile, and loads it whether or not saving is on. A path
/// nothing else uses, and saving off, keep the real window's geometry out
/// of a demo and the demo's out of it.
#[cfg(any(test, feature = "demo"))]
fn demo_native_options(
    mut options: eframe::NativeOptions,
    storage: std::path::PathBuf,
) -> eframe::NativeOptions {
    options.persistence_path = Some(storage);
    options.persist_window = false;
    options
}

/// Points the main window's eframe memory at `window_file`, which a portable
/// copy keeps in its own folder. Without one, eframe picks its per-user file.
/// The mini player and a demo keep the paths they were given.
fn keep_window_in(
    mut options: eframe::NativeOptions,
    window_file: Option<std::path::PathBuf>,
) -> eframe::NativeOptions {
    if options.persist_window && window_file.is_some() {
        options.persistence_path = window_file;
    }
    options
}

const fn main_window_decorated(custom_titlebar: bool) -> bool {
    !custom_titlebar
}

#[cfg(any(test, feature = "demo"))]
fn parse_demo_size(spec: &str) -> Result<[f32; 2], String> {
    let (width, height) = spec
        .split_once(['x', 'X'])
        .ok_or_else(|| format!("expected WIDTHxHEIGHT, got {spec}"))?;
    let width: f32 = width
        .trim()
        .parse()
        .map_err(|_| format!("invalid width in {spec}"))?;
    let height: f32 = height
        .trim()
        .parse()
        .map_err(|_| format!("invalid height in {spec}"))?;
    if width < 1.0 || height < 1.0 {
        return Err(format!("size must be at least 1x1, got {spec}"));
    }
    Ok([width, height])
}

fn native_options(
    fullscreen: bool,
    mini: Option<MiniWindow>,
    inner_size: Option<[f32; 2]>,
) -> eframe::NativeOptions {
    // The app keeps the mini player's position and shaded size separately.
    // Its closing window must not replace the main window's eframe geometry.
    let persist_window = mini.is_none();
    // Disabling saving does not disable eframe's startup restore. Give the
    // mini player its own path, and Shell disables its egui-memory saving too,
    // so it neither reads the main window's geometry nor creates a state file.
    let persistence_path = mini.as_ref().map(|mini| mini.storage_path.clone());
    let icon = if cfg!(target_os = "macos") {
        // macOS takes the dock icon from the bundle's .icns, which is the
        // 1024px drawing with the platform's rounding. Setting a window
        // icon there replaces it with this flat 128px square.
        egui::IconData::default()
    } else {
        app_icon()
    };
    let viewport = egui::ViewportBuilder::default()
        .with_title("Fastsonic")
        .with_app_id("fastsonic")
        .with_taskbar(true)
        .with_icon(icon);
    let viewport = match mini {
        Some(mini) => {
            let level = app::on_top_window_level(mini.on_top);
            // See-through, for skins that are not rectangles; the skin
            // paints every pixel that is the window. MilkDrop runs in its own
            // process, so nothing else shares this window's surface.
            let viewport = viewport
                .with_decorations(false)
                .with_transparent(true)
                .with_resizable(false)
                .with_maximize_button(false)
                .with_inner_size(mini.size)
                .with_min_inner_size(mini.size)
                .with_max_inner_size(mini.size)
                .with_window_level(level)
                // egui applies this native attribute on Windows only; the app
                // creator asks X11 itself (window::skip_x11_taskbar).
                .with_taskbar(mini.taskbar);
            match mini_creation_position(mini.position, cfg!(windows)) {
                Some([x, y]) => viewport.with_position([x, y]),
                None => viewport,
            }
        }
        None => {
            let size = inner_size.unwrap_or([1240.0, 800.0]);
            let mut viewport = viewport
                // macOS: no title bar strip above the app. The content runs to
                // the top edge and the traffic lights float over it, the way
                // every other music player on the platform looks; the interface
                // leaves room for them with `theme::titlebar_inset`.
                .with_fullsize_content_view(true)
                .with_titlebar_shown(false)
                .with_title_shown(false)
                // Windows has no equivalent to macOS's floating traffic lights.
                // The custom title bar removes its decorations so the app
                // surface fills the window; the standard frame is the default.
                .with_decorations(main_window_decorated(fastsonic::window::custom_titlebar()))
                .with_inner_size(size)
                .with_fullscreen(fullscreen);
            if inner_size.is_some() {
                viewport = viewport.with_min_inner_size(size).with_max_inner_size(size);
            } else if !cfg!(windows) {
                // On Windows this minimum would be held in pixels of the
                // monitor the window is created on, before it moves to its
                // saved place: a 760-point one at 150% keeps a window on a
                // 100% monitor 1140 wide. The first frame sets it there, once
                // the window's own scale is known (`ui::keep_room_for_panels`).
                viewport = viewport.with_min_inner_size(fastsonic::window::MAIN_MIN_SIZE);
            }
            viewport
        }
    };
    eframe::NativeOptions {
        viewport,
        persist_window,
        persistence_path,
        // See `window::vsync` for where waiting for the display is safe,
        // and `window::vsync_swap` for Windows, which waits in `ui` instead.
        // Repaints are event-driven, so nothing spins.
        glow_options: eframe::egui_glow::GlowConfiguration {
            vsync: fastsonic::window::vsync_swap(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// The eframe adapter around the long-lived [`app::App`]: delegates frames
/// and, when the window goes away, hands the state back for the next window.
/// A window is checked on its first pass, where eframe placed it, and on
/// the second, after the saved position the first pass asked for, which
/// either can leave on a monitor unplugged since.
const OFFSCREEN_RECOVERY_PASSES: u8 = 2;

struct Shell {
    app: Option<app::App>,
    slot: std::sync::Arc<std::sync::Mutex<Option<app::App>>>,
    /// Whether eframe keeps this window's memory: the main window's only,
    /// and never a demo's. Fixed when the window opens, even after an
    /// action switches modes.
    persist_memory: bool,
    /// The first passes left to move a window that opened on no monitor
    /// back onto one.
    recovery_passes: u8,
    /// Where the window was when it last asked its monitor's refresh rate,
    /// and when.
    screen_asked: Option<(Option<egui::Rect>, std::time::Instant)>,
    #[cfg(windows)]
    thumbbar: fastsonic::thumbbar::ThumbBar,
    /// A pending `--demo-shot` capture, if this is a screenshot run.
    #[cfg(feature = "demo")]
    shot: Option<Shot>,
    /// Logs a warning when an update freezes the window.
    stalls: StallWatch,
}

/// An update (logic and drawing) this long freezes the window visibly.
const STALL: std::time::Duration = std::time::Duration::from_millis(250);
/// At most one stall warning in this long; the next counts the rest.
const STALL_WARNING_GAP: std::time::Duration = std::time::Duration::from_secs(10);

/// Notices UI updates slow enough to freeze the window, so a freeze shows
/// in the log with how long it lasted.
#[derive(Default)]
struct StallWatch {
    /// The first update builds fonts and textures; it is not a freeze.
    started: bool,
    /// How long this pass's logic took, until its drawing adds to it.
    logic_took: Option<std::time::Duration>,
    warned_at: Option<std::time::Instant>,
    /// Stalls since the last warning that it did not report.
    unreported: u32,
}

impl StallWatch {
    /// Runs one pass's logic, timed.
    fn logic(&mut self, run: impl FnOnce()) {
        let started = std::time::Instant::now();
        run();
        let warning = self.logic_ran(started.elapsed(), std::time::Instant::now());
        Self::log(warning);
    }

    /// Runs one pass's drawing, timed together with the logic before it.
    fn ui(&mut self, run: impl FnOnce()) {
        let started = std::time::Instant::now();
        run();
        let warning = self.drawn(started.elapsed(), std::time::Instant::now());
        Self::log(warning);
    }

    /// Notes a logic pass that took `took`. Its drawing adds to it; a pass
    /// before it that drew nothing (a hidden window) was a whole update.
    fn logic_ran(&mut self, took: std::time::Duration, now: std::time::Instant) -> Option<String> {
        let undrawn = self.logic_took.replace(took)?;
        self.finished(undrawn, now)
    }

    /// Notes a drawing that took `took`, which ends the update.
    fn drawn(&mut self, took: std::time::Duration, now: std::time::Instant) -> Option<String> {
        let logic = self.logic_took.take().unwrap_or_default();
        self.finished(logic + took, now)
    }

    /// The warning to log for an update that took `took`, if any.
    fn finished(&mut self, took: std::time::Duration, now: std::time::Instant) -> Option<String> {
        if !std::mem::replace(&mut self.started, true) || took < STALL {
            return None;
        }
        if self
            .warned_at
            .is_some_and(|at| now.duration_since(at) < STALL_WARNING_GAP)
        {
            self.unreported += 1;
            return None;
        }
        self.warned_at = Some(now);
        let mut warning = format!(
            "the window stalled for {} ms in one update",
            took.as_millis()
        );
        match std::mem::take(&mut self.unreported) {
            0 => {}
            1 => warning.push_str(" (and once more since the last warning)"),
            more => warning.push_str(&format!(" (and {more} more times since the last warning)")),
        }
        Some(warning)
    }

    fn log(warning: Option<String>) {
        if let Some(warning) = warning {
            log::warn!("{warning}");
        }
    }
}

/// A screenshot the window still owes us.
///
/// Cover art arrives over the network, so the capture waits for `due` before
/// asking egui for the frame buffer. The image comes back as an input event
/// on a later frame, which is where it gets written and the window closed.
#[cfg(feature = "demo")]
#[derive(Clone)]
struct Shot {
    path: std::path::PathBuf,
    due: std::time::Instant,
    asked: bool,
}

#[cfg(feature = "demo")]
impl Shell {
    fn drive_shot(&mut self, ctx: &egui::Context) {
        let Some(shot) = self.shot.as_mut() else {
            return;
        };

        // Nothing here is driven by user input, so the frames have to be
        // asked for: art still has to load and the request has to be issued.
        ctx.request_repaint();

        if !shot.asked && std::time::Instant::now() >= shot.due {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
            shot.asked = true;
        }

        let image = ctx.input(|input| {
            input.events.iter().find_map(|event| match event {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        let Some(image) = image else {
            return;
        };

        let [width, height] = [image.size[0] as u32, image.size[1] as u32];
        let pixels: Vec<u8> = image
            .pixels
            .iter()
            .flat_map(|pixel| pixel.to_srgba_unmultiplied())
            .collect();
        match image::RgbaImage::from_raw(width, height, pixels) {
            Some(buffer) => match buffer.save(&shot.path) {
                Ok(()) => log::info!("wrote {}x{} to {}", width, height, shot.path.display()),
                Err(error) => log::error!("could not write {}: {error}", shot.path.display()),
            },
            None => log::error!("the frame buffer did not match {width}x{height}"),
        }
        self.shot = None;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

impl Shell {
    /// Asks the monitor showing the window how often it refreshes, for the
    /// visualizers' frame-rate dial: whenever the window moves, and
    /// otherwise once a second, as a display can change its mode in place
    /// and Wayland names the monitor only once the window is on it. A
    /// monitor with no usable answer clears the window's rate rather than
    /// keeping the last screen's, so the dial falls back to MilkDrop's.
    fn read_screen_hz(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(app) = self.app.as_mut() else {
            return;
        };
        let place = ctx.input(|input| input.viewport().outer_rect);
        if let Some((asked, when)) = self.screen_asked
            && asked == place
            && when.elapsed() < std::time::Duration::from_secs(1)
        {
            return;
        }
        self.screen_asked = Some((place, std::time::Instant::now()));
        app.screen_hz = frame
            .winit_window()
            .and_then(|window| window.current_monitor())
            .and_then(|monitor| monitor.refresh_rate_millihertz())
            .and_then(fastsonic::milkdrop::screen_hz)
            .unwrap_or(0);
    }

    /// One pass of the window's logic, run under the stall watch.
    fn run_logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if self.recovery_passes > 0 {
            self.recovery_passes -= 1;
            fastsonic::window::recover_offscreen(ctx, frame);
            if self.recovery_passes > 0 {
                if let Some(app) = self.app.as_mut() {
                    app.restore_geometry(ctx);
                }
                ctx.request_repaint();
            }
        }
        self.read_screen_hz(ctx, frame);
        if let Some(app) = self.app.as_mut() {
            #[cfg(target_os = "macos")]
            for command in fastsonic::mac_menu::drain_commands() {
                use fastsonic::mac_menu::MenuCommand;
                use fastsonic::model::{Action, Dialog, Page};
                let action = match command {
                    MenuCommand::PlayPause => Action::TogglePlay,
                    MenuCommand::Next => Action::Next,
                    MenuCommand::Previous => Action::Previous,
                    MenuCommand::SeekForward => Action::SeekBy(10_000),
                    MenuCommand::SeekBackward => Action::SeekBy(-10_000),
                    MenuCommand::ToggleShuffle => Action::ToggleShuffle,
                    MenuCommand::CycleRepeat => Action::CycleRepeat,
                    MenuCommand::VolumeUp => Action::VolumeBy(5),
                    MenuCommand::VolumeDown => Action::VolumeBy(-5),
                    MenuCommand::ToggleMute => Action::ToggleMute,
                    MenuCommand::Home => Action::Open(Page::Home),
                    MenuCommand::Search => Action::FocusSearch,
                    MenuCommand::Palette => Action::ShowDialog(Dialog::Palette {
                        query: String::new(),
                    }),
                    MenuCommand::LikedSongs => Action::Open(Page::LikedSongs),
                    MenuCommand::Sidebar => Action::ToggleSidebar,
                    MenuCommand::Queue => Action::ToggleQueuePanel,
                    MenuCommand::Settings => Action::Open(Page::Settings),
                    MenuCommand::CheckForUpdates => Action::CheckForUpdates,
                    MenuCommand::Shortcuts => Action::ShowDialog(Dialog::Shortcuts),
                    MenuCommand::Back => Action::Back,
                    MenuCommand::Forward => Action::Forward,
                    MenuCommand::OpenRepo => {
                        ctx.open_url(egui::OpenUrl::new_tab(
                            "https://github.com/rwojsznis/fastsonic",
                        ));
                        continue;
                    }
                    // Editing goes through egui, which owns the text field
                    // and the clipboard.
                    MenuCommand::Cut => {
                        ctx.send_viewport_cmd(egui::ViewportCommand::RequestCut);
                        continue;
                    }
                    MenuCommand::Copy => {
                        ctx.send_viewport_cmd(egui::ViewportCommand::RequestCopy);
                        continue;
                    }
                    MenuCommand::Paste => {
                        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                        continue;
                    }
                    MenuCommand::SelectAll => {
                        ctx.input_mut(|input| {
                            input.events.push(egui::Event::Key {
                                key: egui::Key::A,
                                physical_key: None,
                                pressed: true,
                                repeat: false,
                                modifiers: egui::Modifiers::COMMAND,
                            });
                        });
                        continue;
                    }
                };
                app.actions.push(action);
            }
            #[cfg(windows)]
            for command in self.thumbbar.drain_commands() {
                if let Some(action) = command.action(&app.thumb_state(false)) {
                    app.actions.push(action);
                }
            }
            app.background_frame(ctx);
            #[cfg(windows)]
            self.thumbbar
                .sync(app.thumb_state(ctx.system_theme() != Some(egui::Theme::Light)));
        }
        #[cfg(feature = "demo")]
        self.drive_shot(ctx);
    }

    /// One pass of the window's drawing, run under the stall watch.
    fn draw(&mut self, ui: &mut egui::Ui) {
        if let Some(app) = self.app.as_mut() {
            app.frame_ui(ui);
            #[cfg(windows)]
            self.thumbbar
                .sync(app.thumb_state(ui.ctx().system_theme() != Some(egui::Theme::Light)));
        }
    }
}

impl eframe::App for Shell {
    fn persist_egui_memory(&self) -> bool {
        self.persist_memory
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // Taken out for the pass, so the logic can borrow the whole shell.
        let mut stalls = std::mem::take(&mut self.stalls);
        stalls.logic(|| self.run_logic(ctx, frame));
        self.stalls = stalls;
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // Waiting for the display is not a stall, so it goes before the watch.
        fastsonic::window::wait_for_compositor();
        let mut stalls = std::mem::take(&mut self.stalls);
        stalls.ui(|| self.draw(ui));
        self.stalls = stalls;
    }

    /// The mini player's window is see-through where the skin leaves it
    /// out; the big window paints itself over eframe's own ground.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        if self
            .app
            .as_ref()
            .is_some_and(|app| app.settings.winamp_window)
        {
            [0.0; 4]
        } else {
            egui::Color32::from_rgba_unmultiplied(12, 12, 12, 180).to_normalized_gamma_f32()
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(app) = self.app.as_mut() {
            app.save_state();
            app.flush_files();
        }
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        #[cfg(windows)]
        self.thumbbar.detach();
        *self.slot.lock().unwrap_or_else(|p| p.into_inner()) = self.app.take();
    }
}

/// The window icon, from the shared runtime drawing.
fn app_icon() -> egui::IconData {
    const SIZE: usize = 128;
    egui::IconData {
        rgba: util::app_icon_rgba(SIZE),
        width: SIZE as u32,
        height: SIZE as u32,
    }
}

#[cfg(test)]
mod native_window_tests {
    use super::*;

    /// The earlier run's log is kept beside the new one, which starts with
    /// the lines logged before it opened.
    #[test]
    fn the_earlier_runs_log_is_kept_beside_the_new_one() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("fastsonic-log-kept-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("fastsonic.log");
        let previous = dir.join("fastsonic.previous.log");
        std::fs::write(&path, "the run that hung\n").unwrap();
        std::fs::write(&previous, "an older run\n").unwrap();
        let mut log = LogFile::default();
        log.write_all(b"before\n").unwrap();
        let paths = LogPaths {
            current: &path,
            previous: &previous,
            full: &dir.join("fastsonic.1.log"),
        };
        log.open(&paths, LOG_LIMIT).unwrap();
        log.write_all(b"after\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "before\nafter\n");
        assert_eq!(
            std::fs::read_to_string(&previous).unwrap(),
            "the run that hung\n"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A log may reach its limit exactly; the line that would pass it
    /// moves the full file aside, replacing an older full one, and starts a
    /// new one.
    #[test]
    fn a_full_log_moves_aside_and_a_new_one_starts() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("fastsonic-log-full-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("fastsonic.log");
        let full = dir.join("fastsonic.1.log");
        std::fs::write(&full, "an older full log\n").unwrap();
        let paths = LogPaths {
            current: &path,
            previous: &dir.join("fastsonic.previous.log"),
            full: &full,
        };
        let mut log = LogFile::default();
        log.open(&paths, 13).unwrap();
        log.write_all(b"first\n").unwrap();
        log.write_all(b"second\n").unwrap();
        let read = |path: &std::path::Path| std::fs::read_to_string(path).unwrap_or_default();
        assert_eq!(read(&path), "first\nsecond\n", "exactly at the limit");
        assert_eq!(read(&full), "an older full log\n");
        log.write_all(b"third\n").unwrap();
        assert_eq!(read(&path), "third\n");
        assert_eq!(read(&full), "first\nsecond\n");
        log.write_all(b"a line longer than the limit\n").unwrap();
        assert_eq!(read(&path), "a line longer than the limit\n");
        assert_eq!(read(&full), "third\n");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// An earlier run's log far past the limit, which only a version
    /// without one leaves, is deleted instead of kept.
    #[test]
    fn a_huge_earlier_log_is_deleted_at_start() {
        let dir = std::env::temp_dir().join(format!("fastsonic-log-huge-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("fastsonic.log");
        let previous = dir.join("fastsonic.previous.log");
        let paths = LogPaths {
            current: &path,
            previous: &previous,
            full: &dir.join("fastsonic.1.log"),
        };
        std::fs::write(&path, "x".repeat(101)).unwrap();
        LogFile::default().open(&paths, 10).unwrap();
        assert!(!previous.exists(), "over ten times the limit");
        std::fs::write(&path, "x".repeat(100)).unwrap();
        LogFile::default().open(&paths, 10).unwrap();
        assert_eq!(std::fs::read_to_string(&previous).unwrap().len(), 100);
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn log_folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("fastsonic-log-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A copy of the app started on `dir`'s logs, as one the single-instance
    /// guard could not keep apart from another starts.
    fn start_copy(dir: &std::path::Path) -> LogFile {
        let log = LogFile::default();
        let paths = LogPaths {
            current: &dir.join("fastsonic.log"),
            previous: &dir.join("fastsonic.previous.log"),
            full: &dir.join("fastsonic.1.log"),
        };
        log.open(&paths, LOG_LIMIT).unwrap();
        log
    }

    fn log_through(log: &LogFile, line: &str) {
        use std::io::Write;
        let mut log = log.clone();
        log.write_all(line.as_bytes()).unwrap();
        log.flush().unwrap();
    }

    #[test]
    fn earlier_logs_are_numbered_after_the_previous_one() {
        let previous = std::path::Path::new("/state/fastsonic.previous.log");
        assert_eq!(kept_log(previous, 1), previous);
        assert_eq!(
            kept_log(previous, 2),
            std::path::Path::new("/state/fastsonic.previous.2.log")
        );
    }

    #[test]
    fn a_log_is_in_use_while_its_copy_runs() {
        let dir = log_folder("in-use");
        let path = dir.join("fastsonic.log");
        let missing = in_use(&path);
        let running = start_copy(&dir);
        let while_running = in_use(&path);
        drop(running);
        let after = in_use(&path);
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!((missing, while_running, after), (false, true, false));
    }

    /// Copies running at once: the third start keeps the second copy's log
    /// under a new name instead of replacing the previous log, which the
    /// first copy still writes.
    #[test]
    fn copies_running_at_once_each_keep_their_log() {
        let dir = log_folder("copies");
        let first = start_copy(&dir);
        let second = start_copy(&dir);
        let third = start_copy(&dir);
        log_through(&first, "from the first copy\n");
        log_through(&second, "from the second copy\n");
        log_through(&third, "from the third copy\n");
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
        let logs = [
            read("fastsonic.log"),
            read("fastsonic.previous.log"),
            read("fastsonic.previous.2.log"),
        ];
        drop((first, second, third));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            logs,
            [
                "from the third copy\n",
                "from the first copy\n",
                "from the second copy\n"
            ]
        );
    }

    /// Kept logs no running copy writes are replaced as before: once the
    /// first copy quits, the previous log takes the next earlier run again,
    /// and a numbered log left by a copy that quit is reused, not added to.
    #[test]
    fn a_kept_log_no_copy_writes_is_replaced() {
        let dir = log_folder("quit");
        std::fs::write(dir.join("fastsonic.previous.2.log"), "a copy that quit\n").unwrap();
        let first = start_copy(&dir);
        let second = start_copy(&dir);
        let third = start_copy(&dir);
        log_through(&second, "from the second copy\n");
        log_through(&third, "from the third copy\n");
        drop(first);
        let fourth = start_copy(&dir);
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
        let logs = [
            read("fastsonic.previous.log"),
            read("fastsonic.previous.2.log"),
        ];
        let third_kept = dir.join("fastsonic.previous.3.log").exists();
        drop((second, third, fourth));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(logs, ["from the third copy\n", "from the second copy\n"]);
        assert!(!third_kept, "no new name while a free one is left");
    }

    /// A later copy moved this copy's log aside: the file at the log's path
    /// is the later copy's and stays as it is, and this copy's log starts
    /// over where it now is. Unix only: elsewhere files are told apart by
    /// size and creation time, which this test cannot control.
    #[cfg(unix)]
    #[test]
    fn a_log_another_copy_moved_aside_starts_over_in_place() {
        use std::io::Write;
        let dir = log_folder("moved");
        let path = dir.join("fastsonic.log");
        let paths = LogPaths {
            current: &path,
            previous: &dir.join("fastsonic.previous.log"),
            full: &dir.join("fastsonic.1.log"),
        };
        let mut log = LogFile::default();
        log.open(&paths, 12).unwrap();
        log.write_all(b"first\n").unwrap();
        std::fs::rename(&path, dir.join("fastsonic.previous.log")).unwrap();
        std::fs::write(&path, "the later copy's log\n").unwrap();
        log.write_all(b"second\n").unwrap();
        log.write_all(b"3rd\n").unwrap();
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
        let logs = [
            read("fastsonic.log"),
            read("fastsonic.previous.log"),
            read("fastsonic.1.log"),
        ];
        drop(log);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(logs, ["the later copy's log\n", "second\n3rd\n", ""]);
    }

    /// Every kept log far past the limit is deleted at start, the numbered
    /// ones too, and smaller ones are kept.
    #[test]
    fn huge_numbered_earlier_logs_are_deleted_at_start() {
        let dir = log_folder("huge-numbered");
        let path = dir.join("fastsonic.log");
        let previous = dir.join("fastsonic.previous.log");
        std::fs::write(&path, "x".repeat(101)).unwrap();
        std::fs::write(&previous, "x".repeat(500)).unwrap();
        std::fs::write(dir.join("fastsonic.previous.2.log"), "y".repeat(101)).unwrap();
        std::fs::write(dir.join("fastsonic.previous.3.log"), "z".repeat(100)).unwrap();
        let paths = LogPaths {
            current: &path,
            previous: &previous,
            full: &dir.join("fastsonic.1.log"),
        };
        let log = LogFile::default();
        log.open(&paths, 10).unwrap();
        let exists = [
            "fastsonic.previous.log",
            "fastsonic.previous.2.log",
            "fastsonic.previous.3.log",
        ]
        .map(|name| dir.join(name).exists());
        drop(log);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(exists, [false, false, true]);
    }

    /// A slow update is logged with its length, once per stall, and a
    /// burst of stalls makes one warning that counts the rest.
    #[test]
    fn a_stalled_update_is_logged_once_with_its_length() {
        use std::time::{Duration, Instant};
        let mut watch = StallWatch::default();
        let start = Instant::now();
        assert_eq!(
            watch.finished(Duration::from_secs(2), start),
            None,
            "the first update sets the window up"
        );
        assert_eq!(watch.finished(Duration::from_millis(16), start), None);
        assert_eq!(
            watch
                .finished(Duration::from_millis(1200), start)
                .as_deref(),
            Some("the window stalled for 1200 ms in one update")
        );
        let soon = start + Duration::from_secs(1);
        assert_eq!(watch.finished(Duration::from_millis(400), soon), None);
        assert_eq!(watch.finished(Duration::from_millis(300), soon), None);
        let later = start + STALL_WARNING_GAP;
        assert_eq!(
            watch.finished(Duration::from_millis(900), later).as_deref(),
            Some(
                "the window stalled for 900 ms in one update (and 2 more times since the last warning)"
            )
        );
        assert_eq!(
            watch
                .finished(Duration::from_millis(300), later + STALL_WARNING_GAP)
                .as_deref(),
            Some("the window stalled for 300 ms in one update"),
            "a warning counts only the stalls since the one before"
        );
    }

    /// Each tick in the tray is a pass of its own, so what one tick asks of
    /// the windowless context is let go by the next instead of piling up
    /// for as long as the app sits in the tray.
    #[test]
    fn a_tick_in_the_tray_lets_go_of_what_it_asked_of_the_context() {
        let ctx = egui::Context::default();
        let mut seen = Vec::new();
        for _ in 0..100 {
            headless_pass(&ctx, |ctx| {
                seen.push((ctx.cumulative_pass_nr(), ctx.repaint_causes().len()));
                ctx.request_repaint();
                ctx.request_repaint_after(std::time::Duration::from_millis(250));
                ctx.send_viewport_cmd(egui::ViewportCommand::Title("Playing".into()));
                drop(ctx.load_texture("cover", egui::ColorImage::example(), Default::default()));
            });
        }
        for (tick, (pass, causes)) in seen.iter().enumerate() {
            assert_eq!(*pass, tick as u64, "one pass per tick");
            assert!(*causes <= 4, "tick {tick} still holds {causes} repaints");
        }
        assert!(seen[1].1 > 0, "a tick sees the repaints of the one before");
    }

    /// An update is its logic and its drawing together; a logic pass that
    /// draws nothing, as a hidden window's does, is an update of its own.
    #[test]
    fn an_update_counts_its_logic_and_its_drawing() {
        use std::time::{Duration, Instant};
        let mut watch = StallWatch::default();
        let start = Instant::now();
        let ms = Duration::from_millis;
        assert_eq!(watch.logic_ran(ms(10), start), None);
        assert_eq!(watch.drawn(ms(400), start), None, "the first update");

        assert_eq!(watch.logic_ran(ms(150), start), None);
        assert_eq!(
            watch.drawn(ms(150), start).as_deref(),
            Some("the window stalled for 300 ms in one update")
        );

        let later = start + STALL_WARNING_GAP;
        assert_eq!(
            watch.logic_ran(ms(260), later),
            None,
            "its drawing may follow"
        );
        assert_eq!(
            watch.logic_ran(ms(5), later).as_deref(),
            Some("the window stalled for 260 ms in one update"),
            "the hidden window's pass drew nothing"
        );
        assert_eq!(watch.drawn(ms(5), later), None, "10 ms in all");
    }

    /// A reader that closes the pipe early ends the command quietly.
    #[cfg(not(target_os = "linux"))]
    #[test]
    fn a_closed_pipe_ends_a_reply_quietly() {
        struct Closed;
        impl std::io::Write for Closed {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        assert_eq!(write_reply(&mut Closed, "playing\n"), 0);
        let mut buffer = Vec::new();
        assert_eq!(write_reply(&mut buffer, "playing\n"), 0);
        assert_eq!(buffer, b"playing\n");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn pulse_metadata_defaults_preserve_existing_properties() {
        let owned = |pairs: &[(&'static str, &str)]| {
            pairs
                .iter()
                .map(|(key, value)| (*key, (*value).to_owned()))
                .collect::<Vec<_>>()
        };
        let defaults = missing_pulseaudio_properties("fastsonic", |_| false).collect::<Vec<_>>();
        assert_eq!(
            defaults,
            owned(&[
                ("PULSE_PROP_application.name", "Fastsonic"),
                ("PULSE_PROP_stream.description", "Music playback"),
                ("PULSE_PROP_application.icon_name", "fastsonic"),
            ])
        );
        let defaults = missing_pulseaudio_properties("fastsonic", |key| {
            key != "PULSE_PROP_stream.description"
        })
        .collect::<Vec<_>>();
        assert_eq!(
            defaults,
            owned(&[("PULSE_PROP_stream.description", "Music playback")])
        );
        assert_eq!(
            missing_pulseaudio_properties("fastsonic", |_| true).count(),
            0
        );
    }

    /// The mixer shows the icon the desktop entry has: the app id inside
    /// Flatpak, which exports it under that name.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_mixer_icon_follows_the_desktop_entry() {
        assert_eq!(mixer_icon(None), "fastsonic");
        assert_eq!(mixer_icon(Some(String::new())), "fastsonic");
        assert_eq!(
            mixer_icon(Some("io.github.rwojsznis.Fastsonic".into())),
            "io.github.rwojsznis.Fastsonic"
        );
    }

    /// A launch out of the Dock is asked of the event loop that launches
    /// the app; any other leaves winit's own choice.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_launch_out_of_the_dock_asks_the_event_loop() {
        let mut builder = winit::event_loop::EventLoop::<eframe::UserEvent>::with_user_event();
        for (accessory, background) in [(false, false), (true, false), (false, true)] {
            let options = launch_options(native_options(false, None, None), accessory, background);
            let hook = options.event_loop_builder.expect("a hook for the loop");
            hook(&mut builder);
        }
    }

    /// The main window's first pass asks for the size the session remembers;
    /// later passes leave the window as the user has it.
    #[test]
    fn a_main_windows_first_pass_restores_the_sessions_size() {
        let root =
            std::env::temp_dir().join(format!("fastsonic-first-pass-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dirs = paths::AppDirs::inside(&root);
        settings::SessionState {
            window_size: Some([1024.0, 768.0]),
            ..Default::default()
        }
        .save(&dirs.session_file());
        let settings = settings::Settings {
            check_for_updates: false,
            ..Default::default()
        };
        let options = app::AppOptions {
            media_controls: false,
            tray: false,
        };
        let mut app = app::App::new(&backend::Waker::default(), dirs, settings, options);
        let ctx = egui::Context::default();
        app.attach(&ctx);
        let mut shell = Shell {
            app: Some(app),
            slot: std::sync::Arc::default(),
            persist_memory: false,
            recovery_passes: OFFSCREEN_RECOVERY_PASSES,
            screen_asked: None,
            #[cfg(windows)]
            thumbbar: fastsonic::thumbbar::ThumbBar::new(),
            #[cfg(feature = "demo")]
            shot: None,
            stalls: StallWatch::default(),
        };
        let mut frame = eframe::Frame::_new_kittest();
        let mut sizes_asked_for = || -> Vec<egui::Vec2> {
            let mut output = ctx.run_ui(Default::default(), |ui| {
                shell.run_logic(ui.ctx(), &mut frame);
            });
            output.textures_delta.clear();
            output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .filter_map(|command| match command {
                    egui::ViewportCommand::InnerSize(size) => Some(*size),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(sizes_asked_for(), [egui::vec2(1024.0, 768.0)]);
        assert!(sizes_asked_for().is_empty());
        drop(shell);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn only_the_main_window_persists_framework_geometry() {
        assert!(native_options(false, None, None).persist_window);
        for shaded in [false, true] {
            let settings = settings::Settings {
                winamp_shaded: shaded,
                skin_scale: Some(2),
                ..Default::default()
            };
            let size =
                fastsonic::ui::winamp::initial_size(&settings, &fastsonic::skin::Skin::builtin());
            let options = native_options(
                false,
                Some(MiniWindow {
                    size,
                    position: Some([300.0, 200.0]),
                    on_top: false,
                    taskbar: true,
                    storage_path: std::path::PathBuf::from("cache/winamp.ron"),
                }),
                None,
            );
            assert!(
                !options.persist_window,
                "mini geometry must not overwrite main"
            );
            assert_eq!(options.viewport.inner_size, Some(size));
            assert_eq!(
                options.viewport.position,
                mini_creation_position(Some([300.0, 200.0]), cfg!(windows)).map(egui::Pos2::from)
            );
            assert!(options.persistence_path.is_some());
        }
    }

    #[test]
    fn demo_window_storage_is_separate_and_never_saved() {
        let cache = std::path::PathBuf::from("isolated-demo/cache");
        for mini in [
            None,
            Some(MiniWindow {
                size: egui::vec2(550.0, 232.0),
                position: None,
                on_top: false,
                taskbar: true,
                storage_path: cache.join("winamp.ron"),
            }),
        ] {
            let options = demo_native_options(
                native_options(false, mini, Some([760.0, 520.0])),
                cache.join("demo-window.ron"),
            );
            assert_eq!(
                options.persistence_path,
                Some(cache.join("demo-window.ron"))
            );
            assert!(!options.persist_window);
        }
    }

    #[test]
    fn a_portable_copy_keeps_only_the_main_windows_memory_in_its_folder() {
        let window_file = std::path::PathBuf::from("fastsonic-data/state/app.ron");
        let main = keep_window_in(native_options(false, None, None), Some(window_file.clone()));
        assert_eq!(main.persistence_path, Some(window_file.clone()));
        let installed = keep_window_in(native_options(false, None, None), None);
        assert_eq!(installed.persistence_path, None, "eframe's own file");
        assert_eq!(
            installed.viewport.app_id.as_deref(),
            Some("fastsonic"),
            "the app id names eframe's folder, paths::installed_window_file"
        );
        let mini_file = std::path::PathBuf::from("cache/winamp.ron");
        let mini = keep_window_in(
            native_options(
                false,
                Some(MiniWindow {
                    size: egui::vec2(275.0, 116.0),
                    position: None,
                    on_top: false,
                    taskbar: true,
                    storage_path: mini_file.clone(),
                }),
                None,
            ),
            Some(window_file.clone()),
        );
        assert_eq!(mini.persistence_path, Some(mini_file));
        let demo_file = std::path::PathBuf::from("temporary/demo.ron");
        let demo = keep_window_in(
            demo_native_options(native_options(false, None, None), demo_file.clone()),
            Some(window_file),
        );
        assert_eq!(demo.persistence_path, Some(demo_file));
    }

    #[test]
    fn windows_never_creates_the_mini_player_at_an_unchecked_saved_position() {
        for position in [Some([3560.0, 908.0]), Some([-1920.0, 100.0]), None] {
            assert_eq!(mini_creation_position(position, true), None);
            assert_eq!(mini_creation_position(position, false), position);
        }
    }

    #[test]
    fn main_window_uses_the_platform_decoration_policy() {
        let options = native_options(false, None, None);
        assert_eq!(
            options.viewport.decorations,
            Some(!fastsonic::window::custom_titlebar())
        );
        assert_eq!(options.viewport.fullsize_content_view, Some(true));
        assert_eq!(options.viewport.titlebar_shown, Some(false));
        assert_eq!(options.viewport.title_shown, Some(false));
    }

    #[test]
    fn both_windows_follow_the_vsync_decision() {
        let swap = fastsonic::window::vsync() && !cfg!(windows);
        assert_eq!(fastsonic::window::vsync_swap(), swap);
        assert_eq!(native_options(false, None, None).glow_options.vsync, swap);
        let mini = MiniWindow {
            size: egui::vec2(550.0, 232.0),
            position: None,
            on_top: false,
            taskbar: true,
            storage_path: "cache/winamp.ron".into(),
        };
        assert_eq!(
            native_options(false, Some(mini), None).glow_options.vsync,
            swap
        );
    }

    #[test]
    fn hiding_the_mini_taskbar_button_never_hides_the_main_window_button() {
        for taskbar in [false, true] {
            let mini = MiniWindow {
                size: egui::vec2(550.0, 232.0),
                position: Some([123.0, 456.0]),
                on_top: true,
                taskbar,
                storage_path: "cache/winamp.ron".into(),
            };
            let options = native_options(false, Some(mini), None);
            assert_eq!(options.viewport.taskbar, Some(taskbar));
            assert_eq!(options.viewport.inner_size, Some(egui::vec2(550.0, 232.0)));
            assert_eq!(
                options.viewport.window_level,
                Some(egui::WindowLevel::AlwaysOnTop)
            );
            assert_eq!(
                native_options(false, None, None).viewport.taskbar,
                Some(true)
            );
        }
    }

    #[test]
    fn demo_size_parses_width_by_height() {
        assert_eq!(parse_demo_size("760x800").unwrap(), [760.0, 800.0]);
        assert!(parse_demo_size("wide").is_err());
        let options = native_options(false, None, Some([760.0, 800.0]));
        assert_eq!(options.viewport.inner_size, Some(egui::vec2(760.0, 800.0)));
        assert_eq!(
            options.viewport.min_inner_size,
            Some(egui::vec2(760.0, 800.0))
        );
        assert_eq!(
            options.viewport.max_inner_size,
            Some(egui::vec2(760.0, 800.0))
        );
    }

    /// Windows holds a minimum given at creation in pixels of the monitor
    /// the window is created on, so there the first frame sets it instead.
    #[test]
    fn a_window_on_windows_waits_for_its_own_scale_before_its_minimum() {
        let viewport = native_options(false, None, None).viewport;
        assert_eq!(
            viewport.min_inner_size,
            (!cfg!(windows)).then_some(fastsonic::window::MAIN_MIN_SIZE.into())
        );
        assert_eq!(viewport.max_inner_size, None);
    }

    #[test]
    fn only_windows_removes_the_native_frame() {
        assert!(!main_window_decorated(true));
        assert!(main_window_decorated(false));
    }

    /// The login entry's `--start-hidden` starts in the tray, except in a
    /// demo, which shows itself.
    #[test]
    fn a_start_at_login_in_the_tray_waits_unless_it_is_a_demo() {
        let launch = Cli::try_parse_from(["fastsonic", "--start-hidden"]).expect("it parses");
        assert!(launch.start_hidden);
        assert!(
            !Cli::try_parse_from(["fastsonic"])
                .expect("it parses")
                .start_hidden
        );
        assert_eq!(
            fastsonic::autostart::START_HIDDEN,
            "--start-hidden",
            "the argument the login entry passes"
        );
        assert!(start_hidden(true, true));
        assert!(!start_hidden(false, true));
        assert!(!start_hidden(true, false), "a demo shows itself");
    }

    /// `play-search` takes its words unquoted, a song by default, and
    /// refuses words the running instance would refuse.
    #[test]
    fn play_search_takes_a_kind_and_words() {
        let parsed = |args: &[&str]| {
            let cli = Cli::try_parse_from(std::iter::once("fastsonic").chain(args.iter().copied()))
                .expect("a command line");
            match cli.control {
                Some(Control::PlaySearch { kind, query }) => (kind.word(), search_words(&query)),
                other => panic!("not play-search: {other:?}"),
            }
        };
        assert_eq!(
            parsed(&["play-search", "hey", "jude"]),
            ("track", Ok("hey jude".to_owned()))
        );
        assert_eq!(
            parsed(&["play-search", "--kind", "album", "abbey road"]),
            ("album", Ok("abbey road".to_owned()))
        );
        assert!(Cli::try_parse_from(["fastsonic", "play-search"]).is_err());
        assert!(Cli::try_parse_from(["fastsonic", "play-search", "--kind", "song", "x"]).is_err());
        let long = "a".repeat(single_instance::SEARCH_TEXT_LIMIT + 1);
        assert!(parsed(&["play-search", &long]).1.is_err());
        assert!(parsed(&["play-search", "bell\u{7}"]).1.is_err());
    }
}
