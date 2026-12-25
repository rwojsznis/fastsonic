//! Sample data for screenshots and headless rendering tests.
//!
//! Nothing here talks to a server: the backend is switched offline, the
//! session is marked signed in, and every page is filled with the shapes a
//! Navidrome library hands over — `sonic:` URIs, whole-second durations, a
//! starred flag carried on each object, and nothing in the fields Subsonic
//! has no answer for (no follower counts, no popularity, no copyright
//! line, no date or name against a playlist row).
//!
//! Three departures from what the client really receives, each deliberate:
//!
//! **Cover art is a placeholder URL.** Real models carry
//! `sonic:art:<size>:<id>` requests that `src/images.rs` turns into
//! `getCoverArt` calls with the current credential; demo mode has neither
//! credential nor server, so covers point at a public placeholder service.
//! That is also what keeps the artwork pipeline — download, disk cache,
//! accent colour — exercised, which is why it was a URL here before.
//!
//! **The ids are readable.** A Navidrome id is an opaque 22-character
//! string; `alb0`, `trk3` and `pl1` are what `--demo-page`, the screenshot
//! commands in `docs/` and the tests below address, so they stay as they
//! are. Nothing in the app reads meaning into an id.
//!
//! **Playback is published, not played.** There is no engine, so
//! [`populate`] hands the app one `LocalState` and one `QueueSnapshot`
//! through the same two doors `src/engine/` publishes them through. The
//! interface then draws the queue, the player bar, the context and the
//! hearts the way it draws the real thing — see `docs/_reference/queue.md`.

use std::time::Instant;

use jiff::{SignedDuration, Timestamp};

use crate::api::models::{
    Album, Artist, ArtistRef, DiscTitle, Image, Owner, Page as ApiPage, PlayHistory, PlayableItem,
    Playlist, PlaylistItem, SavedAlbum, SavedTrack, SearchResults, Track, TrackCount, User,
};
use crate::api::subsonic::convert::{ART_SIZES, album_uri, artist_uri, playlist_uri, track_uri};
use crate::app::App;
use crate::backend::{AuthStatus, LocalPlayback};
use crate::engine::{
    Format, LocalState, LocalTrack, Playback, QueueRow, QueueSnapshot, RepeatMode,
};
use crate::model::*;

/// The account signed in. A Subsonic user is a username and nothing else:
/// no display name of its own, no avatar, no plan.
const USER: &str = "demo";

/// Another account on the same server. Its playlist is public, so this one
/// can read it and cannot edit it.
const OTHER_USER: &str = "kasia";

/// Invented Hebrew and Arabic titles for `--demo-show rtl`: whole lines,
/// lines mixed with English, numbers, brackets, and punctuation.
#[cfg(feature = "demo")]
const RTL_TRACKS: &[(&str, &str, &str)] = &[
    ("שיר ישן (גרסה חיה)", "להקת הים", "גלים, 2024"),
    ("Song 12 שיר ישן, part 3", "Kasia & נועה", "Sessions: חלק ב"),
    ("غيوم في السماء (Live) 2024", "فرقة الغيوم", "السماء"),
    ("ليل طويل، الجزء الأول", "نور", "رحلة 7"),
    ("Tel Aviv Nights: לילות, חלק 2", "Sam & דנה", "Nights"),
    ("مدينة [Remix]", "فرقة الغيوم", "Remixes: مدينة"),
];

/// Cover art, in the three sizes `convert::art_images` offers. A real one
/// is a `sonic:art:` request; see the note at the top of the module.
fn cover(seed: u32) -> Vec<Image> {
    ART_SIZES
        .iter()
        .map(|size| Image {
            url: format!("https://picsum.photos/seed/fastsonic{seed}/{size}/{size}"),
            width: Some(*size),
            height: Some(*size),
        })
        .collect()
}

/// An artist's picture, in the three sizes a bare server offers: the
/// artist page gets them from `getArtistInfo2` as pre-signed share URLs
/// (`convert::info_images`), and Home's shelf from the artist id
/// (`convert::art_images_for`). Three either way.
fn artist_image(seed: u32) -> Vec<Image> {
    cover(seed)
}

/// The artists in the library. The index is the id: `art3` is `ARTISTS[3]`.
/// The last is the album artist a compilation is filed under.
const ARTISTS: &[&str] = &[
    "Bonobo",
    "Khruangbin",
    "Nils Frahm",
    "Little Simz",
    "Floating Points",
    "Jon Hopkins",
    "Sault",
    "Four Tet",
    "Various Artists",
];

/// One song: title, the disc it is on, its length in **whole seconds** —
/// which is all a Subsonic duration carries — the performer where it
/// differs from the album artist, and whether the tag says explicit.
type Song = (&'static str, u32, u32, Option<usize>, bool);

/// One album, and the songs on it. Ordinary tags, in other words: a
/// scanned library's albums own their songs and the numbers add up.
struct Record {
    title: &'static str,
    /// The album artist, as an index into [`ARTISTS`].
    artist: usize,
    year: u32,
    /// One genre, as `getAlbum` returns it from the tag.
    genre: &'static str,
    /// `recordLabels`, which most libraries have no tag for.
    label: Option<&'static str>,
    /// OpenSubsonic `releaseTypes`, which `convert::album_kind` lowercases
    /// and `Album::kind_label` draws. Untagged on an ordinary album.
    kind: Option<&'static str>,
    songs: &'static [Song],
}

/// The library, in the order a scan found it. The index is the id: `alb0`
/// is the first, and its songs are `trk0` onwards.
const RECORDS: &[Record] = &[
    Record {
        title: "Fragments",
        artist: 0,
        year: 2022,
        genre: "Electronic",
        label: Some("Ninja Tune"),
        kind: None,
        // Two songs called "Reprise", deliberately: a playlist holding
        // both is the fixture for removing a row by its index rather than
        // by its id (`migration/01-api-mapping.md`).
        songs: &[
            ("Rosewood", 1, 214, None, false),
            ("Otomo", 1, 249, None, false),
            ("Reprise", 1, 96, None, false),
            ("Tides", 1, 305, None, false),
            ("Elysian", 1, 271, None, false),
            ("Reprise", 1, 88, None, false),
            ("Sapien", 1, 232, None, false),
            ("Day by Day", 1, 258, None, false),
        ],
    },
    Record {
        title: "Mordechai",
        artist: 1,
        year: 2020,
        genre: "Psychedelic",
        label: Some("Dead Oceans"),
        kind: None,
        songs: &[
            ("First Class", 1, 262, None, false),
            ("Time Moves Slow", 1, 233, None, false),
            ("Pelota", 1, 198, None, false),
            ("So We Won't Forget", 1, 274, None, false),
            ("Dearest Alfredo", 1, 219, None, false),
            ("If There Is No Question", 1, 205, None, false),
            ("Shida", 1, 241, None, false),
        ],
    },
    Record {
        title: "All Melody",
        artist: 2,
        year: 2018,
        genre: "Ambient",
        label: Some("Erased Tapes"),
        kind: None,
        songs: &[
            (
                "The Whole Universe Wants to Be Touched",
                1,
                260,
                None,
                false,
            ),
            ("Sunson", 1, 543, None, false),
            ("A Place", 1, 289, None, false),
            ("My Friend the Forest", 1, 293, None, false),
            ("Human Range", 1, 372, None, false),
            ("Kaleidoscope", 1, 316, None, false),
        ],
    },
    Record {
        title: "Sometimes I Might Be Introvert",
        artist: 3,
        year: 2021,
        genre: "Hip-Hop",
        label: Some("Age 101"),
        kind: None,
        songs: &[
            ("Introvert", 1, 285, None, false),
            ("Woman", 1, 227, None, false),
            ("Two Worlds Apart", 1, 200, None, false),
            ("I Love You, I Hate You", 1, 246, None, true),
            ("Little Q", 1, 232, None, false),
            ("Speed", 1, 154, None, false),
            ("Point and Kill", 1, 214, None, false),
        ],
    },
    Record {
        title: "Ritual",
        artist: 4,
        year: 2024,
        genre: "Electronic",
        label: None,
        // A tagged release type, which is the only way the "Single" label
        // under a title gets there.
        kind: Some("single"),
        songs: &[
            ("Ritual", 1, 402, None, false),
            ("Ritual (Edit)", 1, 218, None, false),
        ],
    },
    Record {
        title: "Immunity",
        artist: 5,
        year: 2013,
        genre: "Electronic",
        label: Some("Domino"),
        kind: None,
        // Two discs, and the track numbers start again on the second.
        songs: &[
            ("We Disappear", 1, 249, None, false),
            ("Open Eye Signal", 1, 469, None, false),
            ("Breathe This Air", 1, 320, None, false),
            ("Collider", 1, 508, None, false),
            ("Abandon Window", 2, 254, None, false),
            ("Form by Firelight", 2, 292, None, false),
            ("Immunity", 2, 561, None, false),
        ],
    },
    Record {
        title: "Untitled (Black Is)",
        artist: 6,
        year: 2020,
        genre: "Soul",
        label: None,
        kind: None,
        songs: &[
            ("Out of the Lies", 1, 210, None, false),
            ("Hard Life", 1, 195, None, false),
            ("Bow", 1, 178, None, false),
            ("Wildfires", 1, 202, None, false),
            ("Black", 1, 231, None, false),
        ],
    },
    Record {
        title: "There Is Love in You",
        artist: 7,
        year: 2010,
        genre: "Electronic",
        label: Some("Domino"),
        kind: None,
        songs: &[
            ("Angel Echoes", 1, 199, None, false),
            ("Love Cry", 1, 542, None, false),
            ("Circling", 1, 269, None, false),
            ("Pablo's Heart", 1, 88, None, false),
            ("Sing", 1, 379, None, false),
            ("This Unfolds", 1, 429, None, false),
        ],
    },
    Record {
        title: "Late Night Tapes",
        artist: 8,
        year: 2024,
        genre: "Compilation",
        label: None,
        kind: Some("compilation"),
        // A compilation: every row's performer differs from the album's.
        songs: &[
            ("Counterpart", 1, 244, Some(7), false),
            ("From You", 1, 218, Some(1), false),
            ("Age of Phase", 1, 262, Some(5), false),
            ("Polyghost", 1, 233, Some(2), false),
            ("Encores", 1, 251, Some(0), false),
            ("So Rare", 1, 207, Some(6), false),
        ],
    },
];

/// The playlists the server lists: this account's own, and one public one
/// belonging to another. `pl1` is the one the docs screenshot and the
/// tests below drag rows around in, so it is owned and it is long.
const PLAYLISTS: &[(&str, &str, Option<&str>)] = &[
    (
        "Everything ambient",
        OTHER_USER,
        Some("Long records for long evenings. Shared with the house."),
    ),
    ("Late night focus", USER, None),
    ("Sunday morning", USER, None),
    ("Running 2026", USER, Some("Nothing under 120bpm.")),
    ("New this month", USER, None),
    ("Berlin nights", USER, None),
    ("Dinner party", USER, None),
    ("Deep work", USER, None),
    ("Road trip", USER, None),
    ("Kitchen jams", USER, None),
];

/// Which objects the server says are starred. Deterministic, and spread so
/// that every page has some hearts filled and some not.
fn starred_song(index: usize) -> bool {
    index.is_multiple_of(3)
}

fn starred_album(index: usize) -> bool {
    matches!(index, 0 | 3 | 7)
}

fn starred_artist(index: usize) -> bool {
    matches!(index, 0 | 2)
}

fn artist_ref(index: usize) -> ArtistRef {
    let id = format!("art{index}");
    ArtistRef {
        name: ARTISTS[index].to_string(),
        uri: Some(artist_uri(&id)),
        id: Some(id),
    }
}

fn artist(index: usize) -> Artist {
    let id = format!("art{index}");
    Artist {
        name: ARTISTS[index].to_string(),
        uri: artist_uri(&id),
        images: artist_image(100 + index as u32),
        // None of these exist in this protocol: an artist has a name, a
        // picture, and the albums filed under it.
        genres: Vec::new(),
        followers: None,
        popularity: None,
        starred: Some(starred_artist(index)),
        id,
    }
}

fn album(index: usize) -> Album {
    let record = &RECORDS[index];
    let id = format!("alb{index}");
    Album {
        name: record.title.to_string(),
        uri: album_uri(&id),
        album_type: record.kind.map(str::to_string),
        album_group: None,
        total_tracks: Some(record.songs.len() as u32),
        images: cover(200 + index as u32),
        artists: vec![artist_ref(record.artist)],
        // An OpenSubsonic server gives the day when the tags hold it; the
        // second album is known only to the year, as older tags often are.
        release_date: Some(match index {
            1 => record.year.to_string(),
            _ => format!("{}-03-1{}", record.year, index % 9),
        }),
        label: record.label.map(str::to_string),
        genres: vec![record.genre.to_string()],
        // Neither a popularity score nor a copyright line is anything a
        // Subsonic server knows about.
        popularity: None,
        tracks: None,
        copyrights: Vec::new(),
        // `discTitles`: the second disc of the two-disc album has a name.
        disc_titles: match index {
            5 => vec![DiscTitle {
                disc: 2,
                title: "Asleep Versions".into(),
            }],
            _ => Vec::new(),
        },
        starred: Some(starred_album(index)),
        id,
    }
}

/// The album a *song* carries: its id, name, artists, year and artwork,
/// which is as much as `convert::song_album` can build out of the song's
/// own tags. The album page loads the rest.
fn song_album(index: usize) -> Album {
    let record = &RECORDS[index];
    let id = format!("alb{index}");
    Album {
        name: record.title.to_string(),
        uri: album_uri(&id),
        images: cover(200 + index as u32),
        artists: vec![artist_ref(record.artist)],
        release_date: Some(record.year.to_string()),
        id,
        ..Album::default()
    }
}

/// Every song in the library, in album order: `songs()[3]` is `trk3`.
/// The second value is where each album's songs begin.
fn songs() -> (Vec<Track>, Vec<usize>) {
    let mut songs = Vec::new();
    let mut starts = Vec::new();
    for (album_index, record) in RECORDS.iter().enumerate() {
        starts.push(songs.len());
        for (position, song) in record.songs.iter().enumerate() {
            let (title, disc, seconds, performer, explicit) = *song;
            let index = songs.len();
            let id = format!("trk{index}");
            // Numbering restarts on each disc, as the tags do.
            let number = record.songs[..position]
                .iter()
                .filter(|other| other.1 == disc)
                .count() as u32
                + 1;
            songs.push(Track {
                name: title.to_string(),
                uri: track_uri(&id),
                // Whole seconds: `convert::track` multiplies the only
                // number the server sends, so every duration here is a
                // multiple of a thousand.
                duration_ms: seconds * 1000,
                explicit,
                artists: vec![artist_ref(performer.unwrap_or(record.artist))],
                album: Some(song_album(album_index)),
                track_number: Some(number),
                disc_number: Some(disc),
                is_local: false,
                is_playable: Some(true),
                popularity: None,
                starred: Some(starred_song(index)),
                id: Some(id),
            });
        }
    }
    (songs, starts)
}

/// The songs on one album, out of the whole library.
fn album_songs(songs: &[Track], starts: &[usize], album: usize) -> Vec<Track> {
    let start = starts[album];
    songs[start..start + RECORDS[album].songs.len()].to_vec()
}

fn playlist(index: usize, songs: &[Track]) -> Playlist {
    let (name, owner, comment) = PLAYLISTS[index];
    let id = format!("pl{index}");
    Playlist {
        name: name.to_string(),
        uri: playlist_uri(&id),
        // A playlist's `comment`, which most have none of.
        description: comment.map(str::to_string),
        images: cover(300 + index as u32),
        // One string for both: a Subsonic playlist's owner is a username.
        owner: Owner {
            id: Some(owner.to_string()),
            display_name: Some(owner.to_string()),
            uri: None,
        },
        public: Some(owner != USER || index.is_multiple_of(2)),
        collaborative: false,
        // `changed`, which is the nearest thing to a snapshot id: it moves
        // whenever the contents do.
        snapshot_id: Some("2026-08-30T18:12:04Z".into()),
        valid_until: None,
        tracks: Some(TrackCount {
            total: playlist_songs(index, songs).len() as u32,
        }),
        items_count: None,
        id,
    }
}

/// What is on a playlist: songs from across the library, deterministic.
fn playlist_songs(index: usize, songs: &[Track]) -> Vec<Track> {
    match index {
        // The one the screenshots and the drag tests use. The first two
        // albums in order, so it carries both songs called "Reprise".
        1 => songs.iter().take(15).cloned().collect(),
        _ => songs
            .iter()
            .skip(index)
            .step_by(1 + index % 4)
            .take(20)
            .cloned()
            .collect(),
    }
}

/// A playlist's rows. Subsonic keeps no history against an entry, so
/// nothing here has a date or a name against it (`convert::playlist_items`).
fn playlist_rows(songs: Vec<Track>) -> Vec<PlaylistItem> {
    songs
        .into_iter()
        .map(|track| PlaylistItem {
            added_at: None,
            added_by: None,
            is_local: false,
            item: Some(PlayableItem::Track(track)),
            track: None,
        })
        .collect()
}

/// A page of a list the server sent whole, which is most of them: Subsonic
/// answers with everything and `convert` slices it.
fn page<T>(items: Vec<T>) -> ApiPage<T> {
    let total = items.len() as u32;
    ApiPage {
        items,
        total,
        limit: total,
        offset: 0,
        next: None,
    }
}

/// One song as the engine describes what it is playing.
fn local_track(track: &Track) -> LocalTrack {
    LocalTrack {
        uri: track.uri.clone(),
        title: track.name.clone(),
        artists: track
            .artists
            .iter()
            .map(|artist| artist.name.clone())
            .collect(),
        album: track
            .album
            .as_ref()
            .map(|album| album.name.clone())
            .unwrap_or_default(),
        art_url: track.image(640).map(str::to_string),
        art_small_url: track.image(64).map(str::to_string),
        duration_ms: track.duration_ms,
        starred: track.starred,
    }
}

fn queue_row(track: &Track) -> QueueRow {
    QueueRow {
        uri: track.uri.clone(),
        track: Some(local_track(track)),
    }
}

/// How long ago the *n*th row of Recents was played. The first rows cover
/// each relative-date unit; the rest are days.
/// How long ago the nth liked song was starred. Spread across the labels
/// `util::format_relative_date` can produce, so a screenshot of the Date
/// Added column shows the range rather than five copies of one word.
fn starred_ago(index: usize) -> SignedDuration {
    match index {
        0 => SignedDuration::from_mins(20),
        1 => SignedDuration::from_hours(6),
        2 => SignedDuration::from_hours(3 * 24),
        3 => SignedDuration::from_hours(3 * 7 * 24),
        _ => SignedDuration::from_hours((40 + index as i64 * 9) * 24),
    }
}

fn played_ago(index: usize) -> SignedDuration {
    match index {
        0 => SignedDuration::from_secs(30),
        1 => SignedDuration::from_mins(5),
        2 => SignedDuration::from_hours(3),
        3 => SignedDuration::from_hours(2 * 24),
        4 => SignedDuration::from_hours(2 * 7 * 24),
        _ => SignedDuration::from_hours((35 + index as i64) * 24),
    }
}

/// The play history the server reports: songs, in the order they were
/// last played, and **no times at all** — the native API sends none the
/// interface can use, so the order is the only fact (`backend::
/// history_page`). The times in Recents come from this app's own plays.
fn history(songs: &[Track]) -> Vec<PlayHistory> {
    songs
        .iter()
        .map(|track| PlayHistory {
            track: track.clone(),
            played_at: None,
            context: None,
        })
        .collect()
}

pub fn populate(app: &mut App) {
    app.backend.set_offline(true);
    app.offline = true;
    app.navidrome = true;
    // A demo never reads the real login registration; it shows the row.
    app.autostart.state = Some(crate::autostart::State::Off);
    // Screenshots look the same whatever the desktop prefers; `light` asks
    // for the other theme.
    app.settings.theme = crate::settings::ThemeChoice::Dark;
    app.auth = AuthStatus::Connected {
        username: USER.into(),
    };
    app.local_ready = true;
    app.local_playback = LocalPlayback::Ready;
    app.user = Some(User {
        id: USER.into(),
        display_name: Some(USER.into()),
        // No avatar, no plan, no country: `getUser` carries none of them,
        // and every account on a server you own can stream.
        images: Vec::new(),
        country: None,
        uri: None,
    });

    let artists: Vec<Artist> = (0..ARTISTS.len()).map(artist).collect();
    let albums: Vec<Album> = (0..RECORDS.len()).map(album).collect();
    let (songs, starts) = songs();
    let playlists: Vec<Playlist> = (0..PLAYLISTS.len())
        .map(|index| playlist(index, &songs))
        .collect();

    // What a loaded page already knows: every object arrives with the
    // server's starred flag on it, and `App::note_saved` copies it here as
    // the page lands — no page asks (P4.2).
    for track in &songs {
        app.saved
            .insert(track.uri.clone(), track.starred.unwrap_or_default());
    }
    for album in &albums {
        app.saved
            .insert(album.uri.clone(), album.starred.unwrap_or_default());
    }
    for artist in &artists {
        app.saved
            .insert(artist.uri.clone(), artist.starred.unwrap_or_default());
    }
    // A playlist has nothing to star: it is yours or it is public. Every
    // one the server listed is on the sidebar.
    for playlist in &playlists {
        app.saved.insert(playlist.uri.clone(), true);
    }
    app.library.playlists = Loadable::Loaded(playlists.clone());

    // Playlist pages: the long owned one the screenshots use, and the
    // public one belonging to somebody else, which offers no editing.
    for index in [1, 0] {
        let mut playlist_page = PlaylistPage {
            playlist: Loadable::Loaded(playlists[index].clone()),
            ..PlaylistPage::default()
        };
        playlist_page
            .items
            .absorb(0, page(playlist_rows(playlist_songs(index, &songs))));
        app.playlist_pages
            .insert(format!("pl{index}"), playlist_page);
    }

    // Album pages: the first album, and the two-disc one.
    for index in [0, 5] {
        let mut album_page = AlbumPage {
            album: Loadable::Loaded(albums[index].clone()),
            ..AlbumPage::default()
        };
        album_page
            .tracks
            .absorb(0, page(album_songs(&songs, &starts, index)));
        app.album_pages.insert(format!("alb{index}"), album_page);
    }

    // Artist pages. Both halves of D11: `art0` is a bare self-hosted
    // server, where Popular and Fans also like are empty because both are
    // Last.fm-backed and there is no key — verified against the
    // development server, `getTopSongs` answers `{}` — and `art2` is a
    // server with a key, where they have something on them.
    for index in [0, 2] {
        let mine: Vec<usize> = (0..RECORDS.len())
            .filter(|album| RECORDS[*album].artist == index)
            .collect();
        let top: Vec<Track> = mine
            .iter()
            .flat_map(|album| album_songs(&songs, &starts, *album))
            .take(10)
            .collect();
        let lastfm = index == 2;
        let mut artist_page = ArtistPage {
            artist: Loadable::Loaded(artists[index].clone()),
            top_tracks: Loadable::Loaded(if lastfm { top } else { Vec::new() }),
            related: Loadable::Loaded(if lastfm {
                artists.iter().skip(3).take(5).cloned().collect()
            } else {
                Vec::new()
            }),
            ..ArtistPage::default()
        };
        let mut discography = PagedList::default();
        discography.absorb(
            0,
            page(mine.iter().map(|album| albums[*album].clone()).collect()),
        );
        artist_page
            .albums
            .insert(DiscographyFilter::All.groups().to_string(), discography);
        app.artist_pages.insert(format!("art{index}"), artist_page);
    }

    // Radio pages. A song's and a playlist's, as a server with a Last.fm
    // key answers them, and `art0`'s from a bare server, where
    // `getSimilarSongs2` answers `{}` as it does for every artist. A song
    // radio starts with the song it is based on.
    for (seed, name, images, seed_song, first) in [
        (
            track_uri("trk0"),
            &songs[0].name,
            songs[0].album.as_ref().map(|album| album.images.clone()),
            songs.first(),
            1,
        ),
        (
            playlist_uri("pl1"),
            &playlists[1].name,
            Some(playlists[1].images.clone()),
            None,
            8,
        ),
    ] {
        app.radio_pages.insert(
            seed,
            RadioPage {
                songs: Loadable::Loaded(
                    seed_song
                        .into_iter()
                        .chain(songs.iter().skip(first).step_by(2))
                        .take(30)
                        .cloned()
                        .collect(),
                ),
                name: Some(name.clone()),
                images: images.unwrap_or_default(),
                ..RadioPage::default()
            },
        );
    }
    app.radio_pages.insert(
        artist_uri("art0"),
        RadioPage {
            songs: Loadable::Loaded(Vec::new()),
            name: Some(artists[0].name.clone()),
            images: artists[0].images.clone(),
            ..RadioPage::default()
        },
    );

    // Library. Starred songs carry the date they were starred, as
    // `getStarred2` reports it, newest first, and starred albums the date
    // `getAlbumList2` reports, listed in the server's own order. Starred
    // artists carry none, because the Library keeps no date for them.
    let starred_at = Timestamp::now();
    app.library.liked.absorb(
        0,
        page(
            songs
                .iter()
                .filter(|track| track.starred.unwrap_or_default())
                .enumerate()
                .map(|(index, track)| SavedTrack {
                    added_at: Some((starred_at - starred_ago(index)).to_string()),
                    track: track.clone(),
                })
                .collect(),
        ),
    );
    app.library.albums.absorb(
        0,
        page(
            albums
                .iter()
                .filter(|album| album.starred.unwrap_or_default())
                .enumerate()
                .map(|(index, album)| SavedAlbum {
                    // The last one listed was starred most recently.
                    added_at: Some((starred_at - starred_ago(RECORDS.len() - index)).to_string()),
                    album: album.clone(),
                })
                .collect(),
        ),
    );
    app.library.artists.items = artists
        .iter()
        .filter(|artist| artist.starred.unwrap_or_default())
        .cloned()
        .collect();
    app.library.artists.loaded_once = true;
    app.library.artists.complete = true;

    // Home. Recently added and something at random come off any library;
    // the four in between are the ones the native API answers once
    // something has been played (D11, D13).
    app.home.requested = true;
    app.home.loaded_at = Some(Instant::now());
    app.home.newest_albums = Loadable::Loaded(albums.iter().rev().cloned().collect());
    app.home.frequent_albums = Loadable::Loaded(albums.iter().skip(2).cloned().collect());
    app.home.random_albums = Loadable::Loaded(albums.iter().rev().skip(3).cloned().collect());
    // One song from each album, so the shelf is a shelf rather than one
    // cover eight times.
    app.home.recently_played = Loadable::Loaded(history(
        &(0..RECORDS.len())
            .filter_map(|album| album_songs(&songs, &starts, album).into_iter().nth(1))
            .collect::<Vec<_>>(),
    ));
    app.home.top_artists = Loadable::Loaded(artists.iter().take(8).cloned().collect());
    app.home.top_tracks = Loadable::Loaded(songs.iter().skip(10).take(20).cloned().collect());
    app.home.top_songs = Loadable::Loaded(songs.iter().skip(10).cloned().collect());
    app.home.top_songs_complete = true;

    // Recents. Two halves, as the tab really has them: the server's rows,
    // which carry no time, and this app's own plays, which do — and which
    // sort above them (`history::merged`).
    app.plays.clear();
    let now = Timestamp::now();
    for (index, track) in songs.iter().skip(2).take(6).enumerate().rev() {
        app.plays.record(track.clone(), now - played_ago(index));
    }
    app.recents.items = history(&songs.iter().skip(8).take(18).cloned().collect::<Vec<_>>());
    app.recents.loaded_once = true;
    app.recents.loading = false;
    app.recents.error = None;
    // There is more to load: the cursor is an offset, being the number of
    // rows read so far.
    app.recents.after = Some(app.recents.items.len().to_string());
    app.recents.complete = false;
    app.rebuild_recents();

    // Search. `search3` has three buckets and no playlists.
    app.search.query = "Bonobo".into();
    app.search.committed = "Bonobo".into();
    app.search.results = Loadable::Loaded(SearchResults {
        tracks: Some(page(songs.iter().take(10).cloned().collect())),
        artists: Some(page(artists.iter().take(6).cloned().collect())),
        albums: Some(page(albums.iter().take(6).cloned().collect())),
        playlists: None,
    });
    app.settings.search_history = vec!["Khruangbin".into(), "ambient".into(), "immunity".into()];

    for track in &songs {
        if let Some(id) = &track.id {
            app.track_cache.insert(id.clone(), track.clone());
        }
    }

    // Playback: this computer is playing the first album, with one song
    // queued by hand over the top of it. Both of these go in the way the
    // engine sends them, so nothing about them is drawn specially.
    let playing = &songs[0];
    let queued = &songs[starts[2] + 1];
    app.handle_queue(QueueSnapshot {
        current: Some(queue_row(playing)),
        queued: vec![queue_row(queued)],
        upcoming: album_songs(&songs, &starts, 0)
            .iter()
            .skip(1)
            .map(queue_row)
            .collect(),
        context_uri: Some(albums[0].uri.clone()),
        context_at: Some(playing.uri.clone()),
    });
    app.handle_local(LocalState {
        playback: Playback::Playing,
        track: Some(local_track(playing)),
        position_ms: 83_000,
        position_at: Some(Instant::now()),
        volume: crate::app::percent_to_volume(70),
        shuffle: false,
        repeat: RepeatMode::Off,
        connected: true,
        username: USER.into(),
        error: None,
        seek_sequence: 0,
        track_sequence: 1,
        format: Some(Format {
            uri: playing.uri.clone(),
            codec: "flac",
            sample_rate: Some(44_100),
            bit_depth: Some(24),
            kbps: Some(1_480),
            output_rate: Some(48_000),
        }),
        sleep: None,
    });
}

/// Other people on the demo server, for `--demo-show listeners`: two
/// listening now, one of them the demo account in another player, long
/// names and titles, and reports from minutes to days old.
fn demo_listeners() -> Vec<crate::listeners::Listener> {
    let (songs, _) = songs();
    let listener = |username: &str, player: Option<&str>, minutes_ago, playing, song: usize| {
        crate::listeners::Listener {
            username: username.into(),
            player: player.map(str::to_string),
            minutes_ago,
            playing,
            track: songs[song % songs.len()].clone(),
        }
    };
    vec![
        listener("maria", Some("Feishin"), 0, true, 8),
        listener(USER, Some("NavidromeUI"), 1, true, 3),
        listener("tomasz", Some("Symfonium"), 25, false, 0),
        listener("sam.whitfield-montgomery", Some("fastsonic"), 300, false, 1),
        listener("lee", None, 4000, false, 20),
    ]
}

/// Enough fixed sound for the tap's speaker lag and the analyzer window.
/// No server or audio device is involved.
#[cfg(feature = "demo")]
pub(crate) fn demo_sound() -> Vec<f64> {
    (0..20_000)
        .flat_map(|frame| {
            let phase = frame as f64 / 44_100.0 * std::f64::consts::TAU;
            let sample = (phase * 220.0).sin() * 0.35
                + (phase * 440.0).sin() * 0.2
                + (phase * 880.0).sin() * 0.1;
            [sample, sample]
        })
        .collect()
}

/// Words to go with the sample track, timed so that the one being sung
/// sits mid-panel at the demo's playback position. Each word has a time of
/// its own, evenly spread over its line, so the sung line fills.
#[cfg(any(test, feature = "demo"))]
fn sample_lyrics() -> crate::lyrics::Lyrics {
    let lines = [
        (40_000, "Streetlights blinking down the river road"),
        (46_500, "Every window holding someone's evening"),
        (53_000, "I keep the radio low so you can sleep"),
        (59_500, "Counting mile markers like a rosary"),
        (66_000, "We left the city with the tank half full"),
        (72_500, "And a map that only shows the way back"),
        (79_000, "But the night is wide and the road is long"),
        (85_500, "And there's nowhere I would rather be"),
        (92_000, "Coffee going cold in the cup holder"),
        (98_500, "Your hand asleep on the gear stick"),
        (105_000, "Somewhere past the county line"),
        (111_500, "The stars come out to see us through"),
        (118_000, "Still the night is wide and the road is long"),
        (124_500, "And there's nowhere I would rather be"),
    ];
    crate::lyrics::Lyrics {
        lines: lines
            .iter()
            .map(|(at_ms, text)| {
                let starts =
                    std::iter::once(0).chain(text.match_indices(' ').map(|(at, _)| at + 1));
                let step = 5_600 / text.split(' ').count() as u32;
                crate::lyrics::Line {
                    at_ms: Some(*at_ms),
                    text: (*text).to_string(),
                    words: starts
                        .zip(0..)
                        .map(|(start, word)| crate::lyrics::Word {
                            at_ms: at_ms + word * step,
                            start,
                        })
                        .collect(),
                }
            })
            .collect(),
        synced: true,
        instrumental: false,
    }
}

/// Copies a skin into the demo's skins folder and says what it is called
/// there. The demo may be pointed at a skin in someone's real folder, so it
/// writes nothing through a link and never opens the file it would replace:
/// the copy arrives by rename, which replaces a name, not what it points at.
#[cfg(any(feature = "demo", all(test, unix)))]
fn place_skin(source: &std::path::Path, folder: &std::path::Path) -> std::io::Result<String> {
    use std::io::{Error, ErrorKind};
    let name = source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "the skin has no file name"))?;
    // The folder, or the config folder holding it, linked elsewhere would
    // put the writes below in someone's real data.
    for level in folder.ancestors().take(2) {
        if std::fs::symlink_metadata(level).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "the demo's skins folder is a link",
            ));
        }
    }
    std::fs::create_dir_all(folder)?;
    let target = folder.join(&name);
    let source = source.canonicalize()?;
    if target.canonicalize().is_ok_and(|target| target == source) {
        return Ok(name);
    }
    let temporary = folder.join(format!(".{name}.{}.part", std::process::id()));
    let written = std::fs::File::open(&source).and_then(|mut from| {
        let mut to = std::fs::File::create_new(&temporary)?;
        std::io::copy(&mut from, &mut to)?;
        std::fs::rename(&temporary, &target)
    });
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written.map(|()| name)
}

/// Applies `--demo-page` and `--demo-show`.
#[cfg(feature = "demo")]
pub fn apply_flags(app: &mut App, page: Option<&str>, show: Option<&str>) {
    // Default screenshots to the main window regardless of saved settings.
    app.settings.winamp_window = false;
    if let Some(page) = page.and_then(Page::decode) {
        app.open(page);
    }
    for surface in show.unwrap_or("").split(',').map(str::trim) {
        match surface {
            // The Library as rows or cards in a narrow, a middling and the
            // widest sidebar, with the artwork collapsed so captures of each
            // match.
            "library-list"
            | "library-list-narrow"
            | "library-list-wide"
            | "library-grid"
            | "library-grid-narrow"
            | "library-grid-wide" => {
                app.settings.sidebar_grid = surface.starts_with("library-grid");
                app.settings.art_expanded = false;
                app.settings.sidebar_width = if surface.ends_with("-narrow") {
                    230.0
                } else if surface.ends_with("-wide") {
                    440.0
                } else {
                    380.0
                };
            }
            "library-by-you" => app.settings.library_by_you = true,
            "queue" => app.show_queue_panel = true,
            "listeners" => {
                app.show_listeners_panel = true;
                app.listeners = Loadable::Loaded(demo_listeners());
            }
            "listeners-empty" => {
                app.show_listeners_panel = true;
                app.listeners = Loadable::Loaded(Vec::new());
            }
            "playing-next" => {
                app.show_queue_panel = true;
                app.manual_queue = app
                    .queue
                    .queue
                    .iter()
                    .take(6)
                    .map(|item| item.uri().to_string())
                    .collect();
            }
            "recents" => {
                app.show_queue_panel = true;
                app.queue_tab = QueueTab::Recents;
            }
            "shortcuts" => app.dialog = Some(Dialog::Shortcuts),
            // `palette=TEXT` has the text typed into it.
            surface if surface == "palette" || surface.starts_with("palette=") => {
                let query = surface["palette".len()..].trim_start_matches('=').into();
                app.dialog = Some(Dialog::Palette { query });
            }
            "edit-playlist" => {
                let playlist = app.playlist_pages["pl1"].playlist.get().unwrap();
                app.open_playlist_editor(Box::new(PlaylistEditor::new(playlist)));
            }
            "create" => {
                app.dialog = Some(Dialog::CreatePlaylist {
                    name: "Autumn drives".into(),
                    public: false,
                    add_uris: vec![track_uri("trk1")],
                })
            }
            "light" => {
                app.settings.theme = crate::settings::ThemeChoice::Light;
                app.actions.push(Action::SettingsChanged);
            }
            // Follow system with Catppuccin Latte for light mode and
            // Catppuccin for dark mode. On Linux the desktop is fixed light
            // or dark; elsewhere the system's own appearance decides.
            "system-light" | "system-dark" => {
                app.settings.theme = crate::settings::ThemeChoice::System;
                app.settings.custom_theme = None;
                app.settings.custom_theme_cache = None;
                for (dark, filename) in
                    [(false, "Catppuccin Latte.json"), (true, "Catppuccin.json")]
                {
                    let theme = crate::theme::custom::bundled(filename);
                    app.settings.theme_pair.set(dark, theme.as_ref());
                }
                #[cfg(target_os = "linux")]
                {
                    app.system_appearance = Some(crate::appearance::SystemAppearance::fixed(
                        surface == "system-dark",
                    ));
                }
                app.actions.push(Action::SettingsChanged);
            }
            "focus" => app.settings.sidebar_visible = false,
            // A cold start: nothing is playing, and all the app has is
            // what the last session left it — the song, the place the
            // playlist had got to, and the rows that were queued behind
            // it (rule 9).
            "resume" => resume(app),
            // The same cold start, one press of Next in: the song moved on
            // and nothing started playing.
            "resume-next" => {
                resume(app);
                app.actions.push(Action::Next);
            }
            // Use the built-in skin for deterministic screenshots.
            "winamp" | "winamp-bars" | "winamp-scope" => {
                app.settings.winamp_window = true;
                app.settings.skin = None;
                if surface != "winamp" {
                    app.settings.vis = if surface == "winamp-bars" {
                        crate::settings::VisMode::Bars
                    } else {
                        crate::settings::VisMode::Scope
                    };
                    app.winamp.tap.push(&demo_sound(), 1.0);
                }
            }
            surface if surface.starts_with("wmp-run=") => {
                // `|` stands for the comma that separates surfaces.
                let script = surface["wmp-run=".len()..].replace('|', ",");
                app.winamp.demo_scripts.push(script);
            }
            surface if surface.starts_with("wmp-skin=") => {
                // Through the skins folder, as the real load path reads it.
                let path = std::path::Path::new(&surface["wmp-skin=".len()..]);
                let placed = place_skin(path, &app.dirs.skins_dir());
                if let Err(error) = &placed {
                    log::warn!("the demo left {} alone: {error}", path.display());
                }
                if let Ok(name) = placed {
                    app.settings.winamp_window = true;
                    app.settings.skin = Some(name);
                    app.settings.skin_scale = Some(1);
                    app.settings.vis = crate::settings::VisMode::Bars;
                    app.local.playback = Playback::Playing;
                    app.winamp.tap.push(&demo_sound(), 1.0);
                    app.winamp.demo_sounding = true;
                }
            }
            // MilkDrop with something to answer, beside a skin: give it
            // after the skin, whose window the Winamp frame then opens from.
            "milkdrop-framed" => {
                app.settings.milkdrop_open = true;
                app.settings.skin_scale = Some(2);
                app.winamp.demo_sounding = true;
            }
            // Full screen lyrics with MilkDrop behind them, on whatever is
            // in the demo's presets folder.
            "lyrics-immersive" => {
                app.demo_lyrics_milkdrop(true);
                app.lyrics_uri = app.now_playing().map(|now| now.uri);
                app.lyrics = Loadable::Loaded(Some(sample_lyrics()));
                app.lyrics_following = true;
                app.winamp.demo_sounding = true;
                app.local.playback = Playback::Playing;
                app.actions.push(Action::EnterImmersive);
            }
            "lyrics-milkdrop" | "lyrics-art" => {
                app.demo_lyrics_milkdrop(surface == "lyrics-milkdrop");
                app.lyrics_uri = app.now_playing().map(|now| now.uri);
                app.lyrics = Loadable::Loaded(Some(sample_lyrics()));
                app.lyrics_following = true;
                app.winamp.demo_sounding = true;
                app.local.playback = Playback::Playing;
            }
            "playlist" => app.settings.playlist_open = true,
            "shade" => app.settings.winamp_shaded = true,
            "playlist-shade" => app.settings.playlist_shaded = true,
            "eq" => {
                app.settings.eq_open = true;
                app.settings.eq_on = true;
                app.settings.eq_bands_db = crate::eq::PRESETS[13].bands_db;
            }
            "presets" => app.winamp.open_presets = true,
            // A headphone correction saved as a preset, and in use.
            "eq-user-presets" => {
                let bands_db = [1.2, 0.0, -1.9, -2.0, 0.0, 1.6, 1.6, 2.6, 0.0, -4.4];
                app.settings.eq_user_presets = vec![crate::settings::UserEqPreset {
                    name: "AirPods".into(),
                    preamp_db: -3.0,
                    bands_db,
                }];
                app.settings.eq_on = true;
                app.settings.eq_preamp_db = -3.0;
                app.settings.eq_bands_db = bands_db;
            }
            "art" => app.settings.art_expanded = true,
            "small" => app.settings.skin_scale = Some(1),
            "taskbar" => app.taskbar_hiding_supported = true,
            "start-in-tray" => {
                app.autostart.state =
                    Some(crate::autostart::State::On(crate::autostart::Start::Hidden));
            }
            "compact" => {
                app.settings.sidebar_compact = true;
                app.settings.tracklist_compact = true;
            }
            "eq-shade" => {
                app.settings.eq_open = true;
                app.settings.eq_shaded = true;
            }
            "milkdrop" => app.settings.milkdrop_open = true,
            "pins" => {
                app.settings.pinned_contexts = vec![playlist_uri("pl2"), playlist_uri("pl4")];
            }
            // By title: a playlist row carries no date to sort by, so the
            // Added column has nothing in it to order.
            "sorted" => {
                app.table_sorts.insert(
                    Page::Playlist("pl1".into()),
                    crate::model::TableSort {
                        column: crate::model::SortColumn::Title,
                        ascending: false,
                    },
                );
            }
            // Home while the server has yet to answer for its shelves.
            "home-loading" => {
                app.home.recently_played = Loadable::Loading;
                app.home.top_artists = Loadable::Loading;
                app.home.top_tracks = Loadable::Loading;
                app.home.newest_albums = Loadable::Loading;
                app.home.frequent_albums = Loadable::Loading;
                app.home.random_albums = Loadable::Loading;
            }
            // The open page as it is while its details load: what the list
            // that opened it already knew, over skeleton rows.
            "collection-loading" => match app.page().clone() {
                Page::Playlist(id) => {
                    if let Some(page) = app.playlist_pages.get_mut(&id) {
                        page.playlist = Loadable::Loading;
                    }
                }
                Page::Album(id) => {
                    if let Some(page) = app.album_pages.get_mut(&id) {
                        page.album = Loadable::Loading;
                    }
                }
                Page::Artist(id) => {
                    if let Some(page) = app.artist_pages.get_mut(&id) {
                        page.artist = Loadable::Loading;
                    }
                }
                _ => {}
            },
            "lyrics" | "lyrics-fullscreen" => {
                app.lyrics_uri = app.now_playing().map(|now| now.uri);
                app.lyrics = Loadable::Loaded(Some(sample_lyrics()));
                app.lyrics_following = true;
                app.show_lyrics_panel = true;
                if surface == "lyrics-fullscreen" {
                    app.actions.push(Action::SetLyricsFullscreen(true));
                }
            }
            "player-bar-spectrum" | "player-bar-waveform" => {
                app.settings.player_bar_vis = if surface == "player-bar-spectrum" {
                    crate::settings::PlayerBarVis::Spectrum
                } else {
                    crate::settings::PlayerBarVis::Waveform
                };
                app.winamp.tap.push(&demo_sound(), 1.0);
                // Read the cover's colours, as a change of song does, so the
                // visualizer draws in them.
                if let Some(now) = app.now_playing() {
                    app.tint_for(now.art_small.or(now.art_url).as_deref());
                }
            }
            // Titles in scripts the interface font does not cover.
            "rtl" => {
                if let Some(page) = app.playlist_pages.get_mut("pl1") {
                    for (item, &(title, artist, album)) in
                        page.items.items.iter_mut().zip(RTL_TRACKS)
                    {
                        if let Some(PlayableItem::Track(track)) = &mut item.item {
                            track.name = title.into();
                            if let Some(first) = track.artists.first_mut() {
                                first.name = artist.into();
                            }
                            if let Some(album_ref) = &mut track.album {
                                album_ref.name = album.into();
                            }
                        }
                    }
                    page.items.revision += 1;
                }
            }
            // The sign-in card and the card while the session connects.
            "signed-out" => {
                app.auth = AuthStatus::SignedOut;
                app.user = None;
            }
            "connecting" => {
                app.auth = AuthStatus::Connecting;
                app.user = None;
            }
            "sign-in-headers" => {
                app.auth = AuthStatus::SignedOut;
                app.user = None;
                app.server = "https://music.example".into();
                app.server_user = "demo".into();
                app.server_headers = "CF-Access-Client-Id: 1a2b3c.access\n\
                                      CF-Access-Client-Secret: demo-secret"
                    .into();
                app.server_headers_open = true;
            }
            "scripts" => {
                let titles = [
                    ("\u{591c}\u{306b}\u{99c6}\u{3051}\u{308b}", "YOASOBI"),
                    (
                        "\u{8d77}\u{98ce}\u{4e86}",
                        "\u{4e70}\u{8fa3}\u{6912}\u{4e5f}\u{7528}\u{5238}",
                    ),
                    (
                        "\u{bd04}\u{c5ec}\u{b984}\u{ac00}\u{c744}\u{aca8}\u{c6b8} (Still Life)",
                        "BIGBANG",
                    ),
                    (
                        "\u{6253}\u{4e0a}\u{82b1}\u{706b}",
                        "DAOKO, \u{7c73}\u{6d25}\u{7384}\u{5e2b}",
                    ),
                    (
                        "\u{5149}\u{5e74}\u{4e4b}\u{5916}",
                        "G.E.M. \u{9093}\u{7d2b}\u{68cb}",
                    ),
                    ("\u{bc24}\u{d3b8}\u{c9c0}", "IU"),
                    ("Lemon", "\u{7c73}\u{6d25}\u{7384}\u{5e2b}"),
                    (
                        "\u{7ea2}\u{8272}\u{9ad8}\u{8ddf}\u{978b}",
                        "\u{8521}\u{5065}\u{96c5}",
                    ),
                ];
                let rename = |track: &mut Track, (title, artist): (&str, &str)| {
                    track.name = title.to_string();
                    track.artists = vec![ArtistRef {
                        id: None,
                        name: artist.to_string(),
                        uri: None,
                    }];
                };
                if let Some(page) = app.playlist_pages.get_mut("pl1") {
                    for (entry, names) in page.items.items.iter_mut().zip(titles) {
                        if let Some(PlayableItem::Track(track)) = &mut entry.item {
                            rename(track, names);
                        }
                    }
                }
                for (item, names) in app.queue.queue.iter_mut().zip(titles) {
                    let PlayableItem::Track(track) = item;
                    rename(track, names);
                }
                if let Some(item) = &mut app.queue.currently_playing {
                    let PlayableItem::Track(track) = item;
                    rename(track, titles[0]);
                }
                if let Some(track) = &mut app.local.track {
                    let (title, artist) = titles[0];
                    track.title = title.to_string();
                    track.artists = vec![artist.to_string()];
                }
                if let Some(track) = app.track_cache.get_mut("trk0") {
                    rename(track, titles[0]);
                }
                if let Loadable::Loaded(playlists) = &mut app.library.playlists {
                    let names = [
                        "\u{901a}\u{52e4}\u{306e}BGM",
                        "\u{7761}\u{524d}\u{6b4c}\u{5355}",
                        "\u{cd9c}\u{adfc}\u{ae38} \u{d50c}\u{b808}\u{c774}\u{b9ac}\u{c2a4}\u{d2b8}",
                    ];
                    for (playlist, name) in playlists.iter_mut().skip(3).zip(names) {
                        playlist.name = name.to_string();
                    }
                }
            }
            _ => {}
        }
    }
    // Surfaces set the panel flags directly, past the toggles that keep one
    // side panel at a time: the queue wins, as entering full screen has it.
    if app.show_queue_panel {
        app.show_lyrics_panel = false;
    }
}

/// A session picked up where the last one left off, before a first press:
/// nothing is playing, and what the app has is the remembered song, the
/// place the playlist had reached, and the rows queued behind it. This is
/// rule 9 as the interface sees it — `App::new` builds the same thing out
/// of the saved session, and demo mode has no session file to read.
#[cfg(feature = "demo")]
fn resume(app: &mut App) {
    // The engine has nothing on. The volume is a setting rather than
    // something the engine remembers, so it survives (`App::new`).
    app.local = LocalState {
        volume: app.local.volume,
        ..LocalState::default()
    };
    app.resume_context = Some(playlist_uri("pl1"));
    app.resume_track = Some(track_uri("trk0"));
    app.resume_position_ms = 19_566;
    let remembered: Vec<PlayableItem> = ["trk18", "trk1", "trk2", "trk3"]
        .iter()
        .filter_map(|id| app.track_cache.get(*id).cloned())
        .map(PlayableItem::Track)
        .collect();
    // The first row was queued by hand; the rest is where the playlist
    // had got to.
    app.set_remembered_queue(remembered, 1);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::AppOptions;
    use crate::paths::AppDirs;
    use crate::settings::Settings;
    use std::sync::Arc;

    /// Only a window backend that can leave the mini player out of the
    /// taskbar offers the switch, and flipping it keeps Settings open.
    #[test]
    fn the_taskbar_setting_keeps_its_choice_without_closing_settings() {
        use egui::accesskit::Role;
        const LABEL: &str = "Show the mini player in taskbar";
        let (ctx, mut app) = accessible_app("winamp-taskbar-setting");
        let finish_listing = app.winamp.defer_skin_listing();
        app.taskbar_hiding_supported = false;
        app.open(Page::Settings);
        accessible_frame(&ctx, &mut app, vec![]);
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        assert!(
            !tree
                .nodes
                .iter()
                .any(|(_, node)| node.label() == Some(LABEL))
        );
        app.taskbar_hiding_supported = true;
        accessible_frame(&ctx, &mut app, vec![]);
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        let control = accessible_node(&tree, LABEL, Role::CheckBox);
        // The skin grid appears between the screen reader finding the switch
        // and its click reaching the next frame.
        finish_listing();
        let clicked = accessible_frame(
            &ctx,
            &mut app,
            vec![accessible_action(
                control,
                egui::accesskit::Action::Click,
                None,
            )],
        );
        assert!(app.winamp.choices_known());
        assert_eq!(accessible_node(&clicked, LABEL, Role::CheckBox), control);
        accessible_frame(&ctx, &mut app, vec![]);
        assert!(!app.settings.winamp_show_taskbar);
        assert!(!app.settings.winamp_window && !app.switch_intent);
        assert_eq!(app.page(), &Page::Settings);
        let path = app.dirs.config.join("winamp-taskbar-choice.json");
        app.settings.save(&path);
        assert!(!Settings::load(&path).winamp_show_taskbar);
        app.backend.shutdown();
    }

    #[test]
    fn wayland_on_top_setting_is_disabled_and_does_not_look_active() {
        use egui::accesskit::{Role, Toggled};
        let (ctx, mut app) = accessible_app("wayland-on-top");
        app.window_level_supported = false;
        app.settings.winamp_on_top = true;
        app.open(Page::Settings);
        accessible_frame(&ctx, &mut app, vec![]);
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        let id = accessible_node(&tree, "Always on top", Role::CheckBox);
        let node = &tree
            .nodes
            .iter()
            .find(|(node_id, _)| *node_id == id)
            .unwrap()
            .1;
        assert!(node.is_disabled());
        assert_eq!(node.toggled(), Some(Toggled::False));
        assert!(
            app.settings.winamp_on_top,
            "the saved preference is preserved"
        );
        app.backend.shutdown();
    }

    fn accessible_app(name: &str) -> (egui::Context, App) {
        let (ctx, mut app) = unpopulated_app(name);
        populate(&mut app);
        (ctx, app)
    }

    /// `accessible_app` without the sample library, so nothing plays and
    /// no cover is fetched.
    fn unpopulated_app(name: &str) -> (egui::Context, App) {
        let root =
            std::env::temp_dir().join(format!("fastsonic-a11y-{name}-{}", std::process::id()));
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let waker = crate::backend::Waker::default();
        waker.attach(&ctx);
        let mut app = App::new(
            &waker,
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
        );
        app.attach(&ctx);
        (ctx, app)
    }

    fn accessible_frame(
        ctx: &egui::Context,
        app: &mut App,
        events: Vec<egui::Event>,
    ) -> egui::accesskit::TreeUpdate {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 800.0),
                )),
                events,
                ..Default::default()
            },
            |ui| app.frame_ui(ui),
        );
        output.textures_delta.clear();
        output
            .platform_output
            .accesskit_update
            .expect("screen-reader tree")
    }

    fn accessible_node(
        tree: &egui::accesskit::TreeUpdate,
        label: &str,
        role: egui::accesskit::Role,
    ) -> egui::accesskit::NodeId {
        tree.nodes
            .iter()
            .find(|(_, node)| node.label() == Some(label) && node.role() == role)
            .unwrap_or_else(|| panic!("missing {label:?} with role {role:?}"))
            .0
    }

    fn accessible_action(
        target: egui::accesskit::NodeId,
        action: egui::accesskit::Action,
        data: Option<egui::accesskit::ActionData>,
    ) -> egui::Event {
        egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: target,
            action,
            data,
        })
    }

    fn keyboard(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    /// One frame of the demo at `width`.
    fn listeners_frame(
        ctx: &egui::Context,
        app: &mut App,
        width: f32,
        events: Vec<egui::Event>,
    ) -> egui::accesskit::TreeUpdate {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 800.0),
                )),
                events,
                ..Default::default()
            },
            |ui| app.frame_ui(ui),
        );
        output.textures_delta.clear();
        output
            .platform_output
            .accesskit_update
            .expect("screen-reader tree")
    }

    fn button_bounds(
        tree: &egui::accesskit::TreeUpdate,
        label: &str,
    ) -> Option<egui::accesskit::Rect> {
        tree.nodes.iter().find_map(|(_, node)| {
            (node.role() == egui::accesskit::Role::Button
                && node.label().is_some_and(|text| text.starts_with(label)))
            .then(|| node.bounds())
            .flatten()
        })
    }

    /// The account menu stays where it opened while a playing song repaints
    /// the window. Lined up by its end from the width it measured on the
    /// last frame, a menu can move a pixel and back on every repaint at a
    /// zoom such as 90%, where that width depends on the pixel grid.
    #[test]
    fn the_account_menu_holds_still_at_a_fractional_zoom() {
        use egui::accesskit::{Action as AccessibleAction, Role};
        for zoom in [0.9_f32, 1.0, 1.1, 1.25] {
            let (ctx, mut app) = accessible_app("account-menu-zoom");
            app.settings.zoom = zoom;
            ctx.set_zoom_factor(zoom);
            app.local.playback = Playback::Playing;
            let name = app.user.as_ref().expect("signed in").name().to_string();
            // A 1920 by 1040 pixel window.
            let size = egui::vec2(1920.0, 1040.0) / zoom;
            let mut time = 0.0;
            let mut frame = |app: &mut App, events: Vec<egui::Event>| {
                time += 0.25;
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                        time: Some(time),
                        predicted_dt: 1.0 / 60.0,
                        events,
                        ..Default::default()
                    },
                    |ui| app.frame_ui(ui),
                );
                output.textures_delta.clear();
                let tree = output.platform_output.accesskit_update.expect("tree");
                let avatar = tree.nodes.iter().find(|(_, node)| {
                    node.label() == Some(name.as_str()) && node.role() == Role::Button
                });
                let avatar = avatar.map(|(id, node)| (*id, node.bounds()));
                let menu = ctx.memory(|memory| {
                    memory
                        .areas()
                        .visible_layer_ids()
                        .into_iter()
                        .filter(|layer| layer.order == egui::Order::Foreground)
                        .find_map(|layer| memory.area_rect(layer.id))
                });
                (avatar, menu)
            };
            for _ in 0..4 {
                frame(&mut app, vec![]);
            }
            let (avatar, _) = frame(&mut app, vec![]);
            let (avatar, bounds) = avatar.expect("the avatar");
            let click = accessible_action(avatar, AccessibleAction::Click, None);
            frame(&mut app, vec![click]);
            let (_, first) = frame(&mut app, vec![]);
            let first = first.expect("the menu opened");
            for step in 0..12 {
                app.local.position_ms = 60_000 + step * 250;
                let (_, menu) = frame(&mut app, vec![]);
                assert_eq!(menu, Some(first), "zoom {zoom}, repaint {step}");
            }
            // It ends at the avatar, within two pixels.
            let avatar_right = bounds.expect("the avatar's bounds").x1 as f32;
            assert!(
                (first.right() - avatar_right).abs() <= 2.0 / zoom,
                "zoom {zoom}: the menu {first:?} ends at the avatar's right edge {avatar_right}"
            );
            app.backend.shutdown();
        }
    }

    /// The mini player and full screen buttons end the player bar, and give
    /// way in that order in a narrow window before the bar crowds Repeat.
    /// Listening activity sits in the top bar, however narrow the window.
    #[test]
    fn the_window_buttons_never_crowd_the_transport() {
        use egui::accesskit::{Action as AccessibleAction, Role};
        let (ctx, mut app) = accessible_app("window-buttons-room");
        let mut mini_from = None;
        let mut full_from = None;
        for width in (760..=1600).step_by(8) {
            let width = width as f32;
            listeners_frame(&ctx, &mut app, width, vec![]);
            let tree = listeners_frame(&ctx, &mut app, width, vec![]);
            let repeat = button_bounds(&tree, "Repeat").expect("Repeat");
            let lyrics = button_bounds(&tree, "Lyrics").expect("Lyrics");
            let full = button_bounds(&tree, "Full screen lyrics");
            // The full screen button is the last on the right, keeps clear
            // of Repeat, and outlasts the mini player's as it narrows.
            if let Some(full) = full {
                full_from.get_or_insert(width);
                assert!(full.x1 <= f64::from(width), "inside the bar at {width}");
                assert!(lyrics.x1 < full.x0, "right of the rest at {width}");
                assert!(lyrics.x0 - repeat.x1 >= 10.0, "clear of Repeat at {width}");
            } else {
                assert!(full_from.is_none(), "it stays once shown, gone at {width}");
            }
            if let Some(mini) = button_bounds(&tree, "Mini player") {
                mini_from.get_or_insert(width);
                assert!(mini.y0 > 700.0, "in the player bar at {width}");
                assert!(lyrics.x1 < mini.x0, "right of the rest at {width}");
                let full = full.expect("full screen outlasts the mini player");
                assert!(mini.x1 <= full.x0, "before full screen at {width}");
            } else {
                assert!(mini_from.is_none(), "it stays once shown, gone at {width}");
            }
            let people = button_bounds(&tree, "Listening activity").expect("Listening activity");
            assert!(people.y1 < 100.0, "in the top bar at {width}");
        }
        // With no devices button beside it, it fits the narrowest window.
        assert_eq!(full_from, Some(760.0), "full screen from {full_from:?}");
        assert!(
            mini_from.is_some_and(|width| Some(width) > full_from && width <= 840.0),
            "the mini player from {mini_from:?}"
        );

        // Both do from their new places what they did from the old ones.
        let click = |app: &mut App, label: &str| {
            let tree = listeners_frame(&ctx, app, 1280.0, vec![]);
            let button = tree.nodes.iter().find(|(_, node)| {
                node.role() == Role::Button
                    && node.label().is_some_and(|text| text.starts_with(label))
            });
            let button = button.unwrap_or_else(|| panic!("{label}")).0;
            let click = accessible_action(button, AccessibleAction::Click, None);
            listeners_frame(&ctx, app, 1280.0, vec![click]);
        };
        click(&mut app, "Listening activity");
        assert!(
            app.show_listeners_panel,
            "the people button opens the panel"
        );
        click(&mut app, "Mini player");
        assert!(app.settings.winamp_window, "the mini player takes over");
        app.backend.shutdown();
    }

    /// Pointing at a person plays their song here at once, and the same
    /// row then offers to pause it; the song played here already offers
    /// Pause from the start.
    #[test]
    fn a_listeners_song_plays_here_and_then_pauses() {
        use egui::accesskit::Action as AccessibleAction;
        let (ctx, mut app) = accessible_app("listeners-play");
        app.show_listeners_panel = true;
        app.listeners = Loadable::Loaded(demo_listeners());
        let here = app.now_playing().expect("the demo plays a song").title;
        listeners_frame(&ctx, &mut app, 1280.0, vec![]);
        let tree = listeners_frame(&ctx, &mut app, 1280.0, vec![]);
        assert!(
            button_bounds(&tree, &format!("Play {here}")).is_none(),
            "the song playing here offers Pause"
        );
        let pauses = tree
            .nodes
            .iter()
            .filter(|(_, node)| {
                node.role() == egui::accesskit::Role::Button && node.label() == Some("Pause")
            })
            .count();
        assert_eq!(pauses, 2, "the player bar's and the row's");

        let song = app.listeners.get().unwrap()[0].track.clone();
        let play = accessible_node(
            &tree,
            &format!("Play {}", song.name),
            egui::accesskit::Role::Button,
        );
        listeners_frame(
            &ctx,
            &mut app,
            1280.0,
            vec![accessible_action(play, AccessibleAction::Click, None)],
        );
        assert_eq!(app.current_track_uri(), Some(song.uri.clone()));
        let tree = listeners_frame(&ctx, &mut app, 1280.0, vec![]);
        assert!(button_bounds(&tree, &format!("Play {}", song.name)).is_none());
        app.backend.shutdown();
    }

    /// Long names and titles truncate instead of widening the panel: it
    /// keeps the narrow width chosen for it.
    #[test]
    fn long_listener_titles_never_widen_the_panel() {
        let (ctx, mut app) = accessible_app("listeners-panel-width");
        app.settings.queue_width = crate::theme::SIDE_PANEL_MIN_WIDTH;
        app.show_listeners_panel = true;
        app.listeners = Loadable::Loaded(demo_listeners());
        let long = "A very long song title that never ends ".repeat(4);
        if let Loadable::Loaded(listeners) = &mut app.listeners {
            let listener = &mut listeners[0];
            listener.username = long.clone();
            listener.player = Some(long.clone());
            listener.track.name = long.clone();
            listener.track.artists[0].name = long.clone();
            if let Some(album) = &mut listener.track.album {
                album.name = long;
            }
        }
        for _ in 0..4 {
            listeners_frame(&ctx, &mut app, 1400.0, vec![]);
        }
        let width =
            egui::containers::panel::PanelState::load(&ctx, egui::Id::new("listeners-panel"))
                .unwrap()
                .size()
                .x;
        assert!(
            width <= crate::theme::SIDE_PANEL_MIN_WIDTH + 1.0,
            "the panel grew to {width}"
        );
        app.backend.shutdown();
    }

    #[test]
    fn accessible_navigation_and_pause_work_without_a_pointer() {
        use egui::accesskit::{Action, Role};
        let (ctx, mut app) = accessible_app("navigate");
        accessible_frame(&ctx, &mut app, vec![]);
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        let liked = accessible_node(&tree, "Liked Songs", Role::Button);
        accessible_frame(
            &ctx,
            &mut app,
            vec![accessible_action(liked, Action::Click, None)],
        );
        assert_eq!(app.page(), &Page::LikedSongs);
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        let pause = accessible_node(&tree, "Pause", Role::Button);
        assert!(app.believed_playing());
        accessible_frame(
            &ctx,
            &mut app,
            vec![accessible_action(pause, Action::Focus, None)],
        );
        let tree = accessible_frame(
            &ctx,
            &mut app,
            vec![keyboard(egui::Key::Space, egui::Modifiers::NONE)],
        );
        assert!(
            !app.believed_playing(),
            "focused Space must pause once, without firing the global shortcut too"
        );
        assert_eq!(tree.focus, pause);
        app.backend.shutdown();
    }

    /// #596: clearing the global search from another page empties the field
    /// without leaving that page.
    #[test]
    fn clearing_the_global_search_stays_on_the_current_page() {
        use egui::accesskit::{Action as AccessibleAction, Role};
        let (ctx, mut app) = accessible_app("global-search-clear");
        app.open(Page::Home);
        accessible_frame(&ctx, &mut app, vec![]);
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        assert!(!app.search.query.is_empty());
        let clear = tree
            .nodes
            .iter()
            .find(|(_, node)| {
                node.label() == Some("Clear")
                    && node.role() == Role::Button
                    && node.bounds().is_some_and(|bounds| bounds.y1 < 80.0)
            })
            .expect("Clear beside the global search")
            .0;
        accessible_frame(
            &ctx,
            &mut app,
            vec![accessible_action(clear, AccessibleAction::Click, None)],
        );
        for _ in 0..3 {
            accessible_frame(&ctx, &mut app, vec![]);
        }
        assert!(app.search.query.is_empty());
        assert!(
            matches!(app.page(), Page::Home),
            "clearing must not open the search page"
        );
        assert!(
            ctx.memory(|memory| memory.has_focus(egui::Id::new("global-search"))),
            "the field stays ready for the next query"
        );
        // Typing a new query still goes to the search page.
        accessible_frame(&ctx, &mut app, vec![egui::Event::Text("Rework".into())]);
        accessible_frame(&ctx, &mut app, vec![]);
        assert_eq!(app.search.query, "Rework");
        assert!(matches!(app.page(), Page::Search));
        app.backend.shutdown();
    }

    /// Typing over the selected query, or emptying the field, ends the run
    /// of typing whose pauses replace one Recent search; typing on extends
    /// it. The field says so through an action, after drawing.
    #[test]
    fn typing_over_the_selected_query_starts_a_new_run() {
        use egui::text::{CCursor, CCursorRange};
        let (ctx, mut app) = accessible_app("search-run");
        let id = egui::Id::new("global-search");
        app.search.query = "beatles".into();
        app.search.focus_requested = true;
        accessible_frame(&ctx, &mut app, vec![]);
        accessible_frame(&ctx, &mut app, vec![]);
        let run = app.search.edit_run;

        let select_all = |ctx: &egui::Context| {
            let mut state = egui::TextEdit::load_state(ctx, id).expect("the field's state");
            state
                .cursor
                .set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(7))));
            state.store(ctx, id);
        };
        select_all(&ctx);
        accessible_frame(&ctx, &mut app, vec![egui::Event::Text("q".into())]);
        assert_eq!(app.search.query, "q");
        assert_eq!(app.search.edit_run, run + 1, "a new query, not an edit");

        accessible_frame(&ctx, &mut app, vec![egui::Event::Text("u".into())]);
        assert_eq!(app.search.query, "qu");
        assert_eq!(app.search.edit_run, run + 1, "typing on is the same run");

        accessible_frame(
            &ctx,
            &mut app,
            vec![
                keyboard(egui::Key::Backspace, egui::Modifiers::NONE),
                keyboard(egui::Key::Backspace, egui::Modifiers::NONE),
            ],
        );
        assert!(app.search.query.is_empty());
        assert_eq!(app.search.edit_run, run + 2, "emptying the field ends it");
        app.backend.shutdown();
    }

    #[test]
    fn accessible_sliders_accept_keyboard_and_screen_reader_values() {
        use crate::ui::widgets::{SliderEvent, thin_slider};
        use egui::accesskit::{Action, ActionData, Role};
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::theme::install(&ctx);
        let palette = crate::theme::Palette::dark();
        let mut value = 0.5;
        let mut render = |events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    if let SliderEvent::Committed(next) = thin_slider(
                        ui,
                        &palette,
                        egui::Id::new("test-volume"),
                        "Volume (%)",
                        value,
                        200.0,
                        Some(0.05),
                    ) {
                        value = next;
                    }
                },
            );
            output.textures_delta.clear();
            (value, output.platform_output.accesskit_update.unwrap())
        };
        let (_, tree) = render(vec![]);
        let slider = accessible_node(&tree, "Volume (%)", Role::Slider);
        render(vec![accessible_action(slider, Action::Focus, None)]);
        let (value, _) = render(vec![keyboard(egui::Key::ArrowRight, egui::Modifiers::NONE)]);
        assert!((value - 0.55).abs() < 0.001);
        let (value, tree) = render(vec![accessible_action(
            slider,
            Action::SetValue,
            Some(ActionData::NumericValue(35.0)),
        )]);
        assert!((value - 0.35).abs() < 0.001);
        let node = &tree.nodes.iter().find(|(id, _)| *id == slider).unwrap().1;
        assert!((node.numeric_value().unwrap() - 35.0).abs() < 0.001);
        assert_eq!(node.min_numeric_value(), Some(0.0));
        assert_eq!(node.max_numeric_value(), Some(100.0));
        let (value, _) = render(vec![accessible_action(
            slider,
            Action::SetValue,
            Some(ActionData::NumericValue(200.0)),
        )]);
        assert_eq!(value, 1.0);
        let (value, _) = render(vec![accessible_action(
            slider,
            Action::SetValue,
            Some(ActionData::NumericValue(f64::NAN)),
        )]);
        assert_eq!(value, 1.0);
    }

    #[test]
    fn accessible_switch_has_a_name_state_and_keyboard_activation() {
        use egui::accesskit::{Action, Role, Toggled};
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::theme::install(&ctx);
        let palette = crate::theme::Palette::dark();
        let mut on = false;
        let mut render = |events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    crate::ui::widgets::switch(ui, &palette, "Autoplay", &mut on);
                },
            );
            output.textures_delta.clear();
            (on, output.platform_output.accesskit_update.unwrap())
        };
        let (_, tree) = render(vec![]);
        let switch = accessible_node(&tree, "Autoplay", Role::CheckBox);
        let node = &tree.nodes.iter().find(|(id, _)| *id == switch).unwrap().1;
        assert_eq!(node.toggled(), Some(Toggled::False));
        render(vec![accessible_action(switch, Action::Focus, None)]);
        let (on, tree) = render(vec![keyboard(egui::Key::Space, egui::Modifiers::NONE)]);
        assert!(on);
        let node = &tree.nodes.iter().find(|(id, _)| *id == switch).unwrap().1;
        assert_eq!(node.toggled(), Some(Toggled::True));
    }

    #[test]
    fn accessible_song_focus_survives_visible_row_changes_and_keeps_duplicates_distinct() {
        use crate::ui::widgets::{TrackRow, track_row};
        use egui::accesskit::{Action as AccessibleAction, Role};
        let (ctx, mut app) = accessible_app("rows");
        let item = app.queue.queue[0].clone();
        let context = crate::model::RowContext::Uris(Arc::from(vec![item.uri().to_string(); 2]));
        let label = format!("Play {}, {}", item.name(), item.subtitle());
        let mut render = |first, events| {
            app.actions.clear();
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    for index in first..2 {
                        track_row(
                            ui,
                            &mut app,
                            TrackRow {
                                index,
                                number: Some(index + 1),
                                item: &item,
                                context: &context,
                                show_cover: false,
                                show_album: false,
                                added_at: None,
                                added_by: None,
                                show_added_by: false,
                                compact: false,
                                thin: false,
                                shift: 0.0,
                                picked: false,
                                picked_songs: &[],
                                picked_positions: &[],
                                position: None,
                            },
                        );
                    }
                },
            );
            output.textures_delta.clear();
            (
                output.platform_output.accesskit_update.unwrap(),
                app.actions.clone(),
            )
        };
        let (tree, _) = render(0, vec![]);
        let mut positioned_rows: Vec<_> = tree
            .nodes
            .iter()
            .filter(|(_, node)| node.label() == Some(label.as_str()) && node.role() == Role::Button)
            .map(|(id, node)| (*id, node.bounds().unwrap().y0))
            .collect();
        positioned_rows.sort_by(|a, b| a.1.total_cmp(&b.1));
        let rows: Vec<_> = positioned_rows.into_iter().map(|(id, _)| id).collect();
        assert_eq!(rows.len(), 2);
        assert_ne!(rows[0], rows[1]);
        render(
            0,
            vec![accessible_action(rows[1], AccessibleAction::Focus, None)],
        );
        let (tree, _) = render(1, vec![]);
        assert_eq!(
            accessible_node(&tree, &label, Role::Button),
            rows[1],
            "scrolling must not give a song another row's identity"
        );
        assert_eq!(tree.focus, rows[1]);
        let (_, actions) = render(1, vec![keyboard(egui::Key::Enter, egui::Modifiers::NONE)]);
        assert!(matches!(
            actions.as_slice(),
            [crate::model::Action::PlayFromRow { index: 1, .. }]
        ));
        let (tree, _) = render(1, vec![]);
        let more = accessible_node(&tree, "More", Role::Button);
        render(
            1,
            vec![accessible_action(more, AccessibleAction::Focus, None)],
        );
        let (tree, _) = render(1, vec![]);
        assert_eq!(
            tree.focus, more,
            "More must remain reachable after focus leaves the song row"
        );
        let (tree, _) = render(1, vec![keyboard(egui::Key::Enter, egui::Modifiers::NONE)]);
        assert!(
            tree.nodes
                .iter()
                .any(|(_, node)| node.label() == Some("Add to queue")),
            "the keyboard opens the song menu"
        );
        app.backend.shutdown();
    }

    #[test]
    fn accessible_tab_reaches_songs_beyond_the_visible_list() {
        use crate::ui::widgets::{TrackRow, track_row, virtual_rows};
        use egui::accesskit::{Action as AccessibleAction, Role};
        let (ctx, mut app) = accessible_app("scroll");
        let item = app.queue.queue[0].clone();
        let context = crate::model::RowContext::Uris(Arc::from(vec![item.uri().to_string(); 20]));
        let label = format!("Play {}, {}", item.name(), item.subtitle());
        let mut reached_last = false;
        let mut render = |events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(700.0, 200.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::ScrollArea::vertical().animated(false).show(ui, |ui| {
                        virtual_rows(ui, 20, crate::theme::ROW_HEIGHT, |ui, index| {
                            if index == 19 && ui.cursor().top() < ui.clip_rect().bottom() {
                                reached_last = true;
                            }
                            track_row(
                                ui,
                                &mut app,
                                TrackRow {
                                    index,
                                    number: Some(index + 1),
                                    item: &item,
                                    context: &context,
                                    show_cover: false,
                                    show_album: false,
                                    added_at: None,
                                    added_by: None,
                                    show_added_by: false,
                                    compact: false,
                                    thin: false,
                                    shift: 0.0,
                                    picked: false,
                                    picked_songs: &[],
                                    picked_positions: &[],
                                    position: None,
                                },
                            );
                        });
                    });
                },
            );
            output.textures_delta.clear();
            output.platform_output.accesskit_update.unwrap()
        };
        let tree = render(vec![]);
        let first = accessible_node(&tree, &label, Role::Button);
        render(vec![accessible_action(
            first,
            AccessibleAction::Focus,
            None,
        )]);
        for _ in 0..120 {
            render(vec![keyboard(egui::Key::Tab, egui::Modifiers::NONE)]);
        }
        assert!(
            reached_last,
            "Tab must scroll through the virtual list instead of trapping focus in its first visible rows"
        );
        app.backend.shutdown();
    }

    #[test]
    fn accessible_tab_reaches_cards_beyond_the_visible_grid() {
        use crate::ui::widgets::{CardCover, card, card_row_height, virtual_wrapped_cards};
        use egui::accesskit::{Action as AccessibleAction, Role};
        let (ctx, mut app) = accessible_app("card-grid");
        let mut reached_last = false;
        let mut render = |events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(400.0, 280.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::ScrollArea::vertical().animated(false).show(ui, |ui| {
                        let height = card_row_height(ui);
                        virtual_wrapped_cards(ui, 24, height, |ui, index| {
                            if index == 23 && ui.cursor().top() < ui.clip_rect().bottom() {
                                reached_last = true;
                            }
                            card(
                                ui,
                                &mut app,
                                None,
                                &format!("Album {index}"),
                                "Artist",
                                CardCover::default(),
                            );
                        });
                    });
                },
            );
            output.textures_delta.clear();
            output.platform_output.accesskit_update.unwrap()
        };
        let tree = render(vec![]);
        let first = accessible_node(&tree, "Album 0, Artist", Role::Button);
        render(vec![accessible_action(
            first,
            AccessibleAction::Focus,
            None,
        )]);
        for _ in 0..80 {
            render(vec![keyboard(egui::Key::Tab, egui::Modifiers::NONE)]);
        }
        assert!(
            reached_last,
            "Tab must scroll through the virtual card grid instead of trapping focus in its first visible row"
        );
        app.backend.shutdown();
    }

    #[test]
    fn accessible_playing_and_queued_copies_target_their_own_context() {
        use crate::model::RowContext;
        use crate::ui::widgets::{TrackRow, track_row};
        use egui::accesskit::{Action as AccessibleAction, Role};
        let (ctx, mut app) = accessible_app("queued-copy");
        let item = app.queue.currently_playing.clone().unwrap();
        let contexts = [
            RowContext::Uris(Arc::from([item.uri().to_string()])),
            RowContext::Queue,
        ];
        let label = format!("Play {}, {}", item.name(), item.subtitle());
        let mut render = |events| {
            app.actions.clear();
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    for context in &contexts {
                        track_row(
                            ui,
                            &mut app,
                            TrackRow {
                                index: 0,
                                number: Some(1),
                                item: &item,
                                context,
                                show_cover: false,
                                show_album: false,
                                added_at: None,
                                added_by: None,
                                show_added_by: false,
                                compact: false,
                                thin: false,
                                shift: 0.0,
                                picked: false,
                                picked_songs: &[],
                                picked_positions: &[],
                                position: None,
                            },
                        );
                    }
                },
            );
            output.textures_delta.clear();
            (
                output.platform_output.accesskit_update.unwrap(),
                app.actions.clone(),
            )
        };
        let (tree, _) = render(vec![]);
        let mut rows: Vec<_> = tree
            .nodes
            .iter()
            .filter(|(_, node)| node.label() == Some(label.as_str()) && node.role() == Role::Button)
            .map(|(id, node)| (*id, node.bounds().unwrap().y0))
            .collect();
        rows.sort_by(|a, b| a.1.total_cmp(&b.1));
        assert_eq!(
            rows.len(),
            2,
            "the playing song and queued copy need separate controls"
        );
        let (_, actions) = render(vec![accessible_action(
            rows[1].0,
            AccessibleAction::Click,
            None,
        )]);
        assert!(matches!(
            actions.as_slice(),
            [crate::model::Action::PlayFromRow {
                context: RowContext::Queue,
                index: 0,
                ..
            }]
        ));
        let (_, actions) = render(vec![accessible_action(
            rows[0].0,
            AccessibleAction::Click,
            None,
        )]);
        assert!(matches!(
            actions.as_slice(),
            [crate::model::Action::PlayFromRow {
                context: RowContext::Uris(_),
                index: 0,
                ..
            }]
        ));
        app.backend.shutdown();
    }

    fn frame(ctx: &egui::Context, app: &mut App) {
        frame_events(ctx, app, Vec::new());
    }

    /// The sung line grows, but each line wraps for its grown size all
    /// along, so lighting one up never rewraps its words.
    #[test]
    fn fullscreen_lyrics_highlight_preserves_line_layout() {
        let (ctx, mut app) = accessible_app("lyrics-layout");
        app.backend.set_offline(true);
        populate(&mut app);
        app.show_lyrics_panel = true;
        app.lyrics_fullscreen = Some(false);
        app.lyrics = Loadable::Loaded(Some(sample_lyrics()));
        app.lyrics_following = false;
        // Light differs from the dark palette this view is always drawn in.
        let accent = crate::theme::Palette::light().accent;
        ctx.set_theme(egui::Theme::Light);
        let mut rows = Vec::new();
        let mut sung = None;
        for (step, position) in [0, 41_000].into_iter().enumerate() {
            app.local.playback = Playback::Paused;
            app.local.position_ms = position;
            app.local.position_at = None;
            for frame in 0..30 {
                let input = egui::RawInput {
                    time: Some(step as f64 + f64::from(frame) / 30.0),
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 800.0),
                    )),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| app.frame_ui(ui));
                output.textures_delta.clear();
                if frame == 29 {
                    let line = output
                        .shapes
                        .iter()
                        .find_map(|shape| match &shape.shape {
                            egui::Shape::Text(text)
                                if text.galley.job.text
                                    == "Streetlights blinking down the river road" =>
                            {
                                sung = text.galley.job.sections.first().map(|s| s.format.color);
                                Some(text.galley.rows.len())
                            }
                            _ => None,
                        })
                        .expect("the lyric line is rendered");
                    rows.push(line);
                }
            }
        }
        app.backend.shutdown();
        assert_eq!(rows[0], rows[1], "highlighting must not rewrap a line");
        assert_eq!(sung, Some(accent), "the sung line takes the theme's accent");
    }

    /// Where a line of lyrics was drawn, in a frame of full screen lyrics.
    fn lyric_at(ctx: &egui::Context, app: &mut App, line: &str) -> egui::Pos2 {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| app.frame_ui(ui));
        output.textures_delta.clear();
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == line => {
                    Some(text.pos + text.galley.size() / 2.0)
                }
                _ => None,
            })
            .expect("the line is drawn")
    }

    /// A frame at this input time, with what egui hands back.
    #[cfg(feature = "milkdrop")]
    fn timed(
        ctx: &egui::Context,
        app: &mut App,
        time: f64,
        events: Vec<egui::Event>,
    ) -> Vec<String> {
        let (text, _) = timed_output(ctx, app, time, events);
        text
    }

    #[cfg(feature = "milkdrop")]
    fn timed_output(
        ctx: &egui::Context,
        app: &mut App,
        time: f64,
        events: Vec<egui::Event>,
    ) -> (Vec<String>, egui::CursorIcon) {
        let input = egui::RawInput {
            time: Some(time),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| app.frame_ui(ui));
        output.textures_delta.clear();
        let text = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.job.text.clone()),
                _ => None,
            })
            .collect();
        (text, output.platform_output.cursor_icon)
    }

    #[cfg(feature = "milkdrop")]
    fn immersive_app(name: &str) -> (egui::Context, App) {
        use crate::milkdrop::pane::Picture;
        let (ctx, mut app) = accessible_app(name);
        app.backend.set_offline(true);
        populate(&mut app);
        app.show_lyrics_panel = true;
        app.lyrics_fullscreen = Some(false);
        app.lyrics = Loadable::Loaded(Some(sample_lyrics()));
        app.lyrics_following = false;
        app.answer_milkdrop(Picture::Frame(egui::TextureId::default()));
        // With a preset here, nothing is fetched.
        let presets = app.dirs.milkdrop_dir();
        std::fs::create_dir_all(&presets).unwrap();
        std::fs::write(presets.join("test.milk"), "").unwrap();
        (ctx, app)
    }

    /// The cover opens MilkDrop alone; any click brings back just what was
    /// there; the controls come with the mouse and go again.
    #[cfg(feature = "milkdrop")]
    #[test]
    fn the_cover_opens_milkdrop_alone_and_any_click_comes_back() {
        use egui::PointerButton::Primary;
        const LINE: &str = "Streetlights blinking down the river road";
        const BAR: &str = "1:23";
        let (ctx, mut app) = immersive_app("immersive");
        let cover = egui::pos2(288.0, 300.0);
        let mut t = 10.0;
        let mut step = |ctx: &egui::Context, app: &mut App, events| {
            t += 0.1;
            timed_output(ctx, app, t, events)
        };
        let (text, _) = step(&ctx, &mut app, vec![egui::Event::PointerMoved(cover)]);
        assert!(text.iter().any(|text| text == LINE), "lyrics to begin with");
        step(&ctx, &mut app, Vec::new());
        step(&ctx, &mut app, pointer_click(cover, Primary));
        assert!(
            !app.settings.lyrics_milkdrop,
            "the backdrop's memory is safe"
        );
        assert!(app.milkdrop_behind_lyrics(), "MilkDrop comes on");
        step(&ctx, &mut app, Vec::new());
        let (text, cursor) = step(&ctx, &mut app, Vec::new());
        assert!(app.immersive());
        assert!(text.is_empty(), "nothing but the picture: {text:?}");
        assert_eq!(cursor, egui::CursorIcon::None, "and no cursor while idle");

        // The mouse brings the controls over the picture, and they leave.
        let (text, cursor) = step(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(cover + egui::vec2(9.0, 0.0))],
        );
        assert!(text.iter().any(|text| text.contains(BAR)), "{text:?}");
        assert_ne!(cursor, egui::CursorIcon::None);
        let (text, _) = timed_output(&ctx, &mut app, 40.0, Vec::new());
        assert!(text.is_empty(), "gone again: {text:?}");

        // Any click: lyrics again, and the backdrop off as it was.
        let far = egui::pos2(1000.0, 100.0);
        timed(&ctx, &mut app, 41.0, vec![egui::Event::PointerMoved(far)]);
        timed(&ctx, &mut app, 41.1, pointer_click(far, Primary));
        assert!(!app.immersive());
        assert!(!app.milkdrop_behind_lyrics(), "off as it was, not toggled");
        let text = timed(&ctx, &mut app, 41.2, Vec::new());
        assert!(text.iter().any(|text| text == LINE));

        // With the backdrop on, it stays on.
        app.actions.push(Action::ToggleLyricsMilkdrop);
        timed(&ctx, &mut app, 45.0, vec![egui::Event::PointerMoved(cover)]);
        timed(&ctx, &mut app, 45.1, Vec::new());
        timed(&ctx, &mut app, 45.2, pointer_click(cover, Primary));
        timed(&ctx, &mut app, 45.3, Vec::new());
        timed(&ctx, &mut app, 45.4, Vec::new());
        assert!(app.immersive());
        timed(&ctx, &mut app, 45.5, pointer_click(far, Primary));
        assert!(app.milkdrop_behind_lyrics(), "on as it was");
        assert!(app.settings.lyrics_milkdrop);
        app.actions.push(Action::ToggleLyricsMilkdrop);
        timed(&ctx, &mut app, 45.6, Vec::new());

        // Esc leaves full screen as ever, and the backdrop as it was.
        timed(&ctx, &mut app, 49.8, vec![egui::Event::PointerMoved(cover)]);
        timed(&ctx, &mut app, 49.9, Vec::new());
        timed(&ctx, &mut app, 50.0, pointer_click(cover, Primary));
        timed(&ctx, &mut app, 50.1, Vec::new());
        timed(&ctx, &mut app, 50.2, Vec::new());
        assert!(app.immersive());
        let esc = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        timed(&ctx, &mut app, 50.3, vec![esc]);
        assert!(app.lyrics_fullscreen.is_none());
        assert!(!app.immersive());
        app.actions.push(Action::SetLyricsFullscreen(true));
        timed(&ctx, &mut app, 50.4, Vec::new());
        assert!(!app.milkdrop_behind_lyrics());
        app.lyrics = Loadable::Loaded(Some(sample_lyrics()));

        // V stays a choice of its own: MilkDrop off, and remembered.
        timed(&ctx, &mut app, 54.8, vec![egui::Event::PointerMoved(cover)]);
        timed(&ctx, &mut app, 54.9, Vec::new());
        timed(&ctx, &mut app, 55.0, pointer_click(cover, Primary));
        timed(&ctx, &mut app, 55.1, Vec::new());
        timed(&ctx, &mut app, 55.2, Vec::new());
        assert!(app.immersive());
        let key = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        timed(&ctx, &mut app, 55.3, vec![key(egui::Key::N)]);
        assert!(app.immersive(), "N changes the preset and nothing else");
        timed(&ctx, &mut app, 55.4, vec![key(egui::Key::V)]);
        assert!(!app.immersive());
        assert!(!app.milkdrop_behind_lyrics(), "V is the backdrop's own key");
        app.backend.shutdown();
    }

    /// Ctrl+K opens the palette over MilkDrop alone too. There V and N are
    /// the picture's keys and any click leaves it, but not under the palette.
    #[cfg(feature = "milkdrop")]
    #[test]
    fn the_palette_opens_over_milkdrop_alone_and_closes_back_to_it() {
        let (ctx, mut app) = immersive_app("immersive-palette");
        let mut t = 10.0;
        let mut step = |app: &mut App, events| {
            t += 0.1;
            timed(&ctx, app, t, events)
        };
        app.actions.push(Action::EnterImmersive);
        for _ in 0..3 {
            step(&mut app, Vec::new());
        }
        assert!(app.immersive());
        let far = egui::pos2(1000.0, 60.0);
        for click in [false, true] {
            let shortcut = keyboard(egui::Key::K, egui::Modifiers::COMMAND);
            step(&mut app, vec![shortcut]);
            for (key, letter) in [(egui::Key::V, "v"), (egui::Key::N, "n")] {
                let key = keyboard(key, egui::Modifiers::NONE);
                step(&mut app, vec![key, egui::Event::Text(letter.into())]);
            }
            let text = step(&mut app, Vec::new());
            assert!(text.iter().any(|text| text == "vn"), "{text:?}");
            assert!(text.iter().any(|text| text.contains("“vn”")), "{text:?}");
            if click {
                step(&mut app, vec![egui::Event::PointerMoved(far)]);
                step(&mut app, pointer_click(far, egui::PointerButton::Primary));
            } else {
                let esc = keyboard(egui::Key::Escape, egui::Modifiers::NONE);
                step(&mut app, vec![esc]);
            }
            assert!(app.dialog.is_none(), "closed by a click: {click}");
            step(&mut app, Vec::new());
            assert!(app.immersive(), "closed by a click: {click}");
        }
        app.backend.shutdown();
    }

    /// With no MilkDrop, or no art to click, nothing changes.
    #[cfg(feature = "milkdrop")]
    #[test]
    fn the_cover_changes_nothing_without_milkdrop_or_art() {
        use crate::milkdrop::pane::Picture;
        use egui::PointerButton::Primary;
        let (ctx, mut app) = immersive_app("immersive-none");
        app.answer_milkdrop(Picture::None);
        let cover = egui::pos2(288.0, 300.0);
        timed(&ctx, &mut app, 10.0, vec![egui::Event::PointerMoved(cover)]);
        timed(&ctx, &mut app, 10.1, Vec::new());
        timed(&ctx, &mut app, 10.2, pointer_click(cover, Primary));
        for frame in 0..4 {
            timed(&ctx, &mut app, 10.3 + f64::from(frame) / 10.0, Vec::new());
        }
        assert!(!app.immersive());
        assert!(!app.milkdrop_behind_lyrics(), "and the backdrop as it was");

        let (ctx, mut app) = immersive_app("immersive-no-art");
        if let Some(track) = &mut app.local.track {
            track.art_url = None;
            track.art_small_url = None;
        }
        timed(&ctx, &mut app, 10.0, vec![egui::Event::PointerMoved(cover)]);
        timed(&ctx, &mut app, 10.1, Vec::new());
        timed(&ctx, &mut app, 10.2, pointer_click(cover, Primary));
        timed(&ctx, &mut app, 10.3, Vec::new());
        timed(&ctx, &mut app, 10.4, Vec::new());
        assert!(!app.immersive());
        app.backend.shutdown();
    }

    /// A click on nothing in full screen lyrics is the backdrop's switch, and
    /// nothing else that happens there touches it.
    #[cfg(feature = "milkdrop")]
    #[test]
    fn only_a_click_on_nothing_switches_the_lyrics_backdrop() {
        use egui::PointerButton::Primary;
        let (ctx, mut app) = accessible_app("lyrics-backdrop-click");
        app.backend.set_offline(true);
        populate(&mut app);
        app.show_lyrics_panel = true;
        app.lyrics_fullscreen = Some(false);
        app.lyrics = Loadable::Loaded(Some(sample_lyrics()));
        app.lyrics_following = false;
        let empty = egui::pos2(20.0, 400.0);
        for _ in 0..3 {
            frame(&ctx, &mut app);
        }
        assert!(!app.milkdrop_behind_lyrics(), "the art by default");

        // Far enough apart in time that no two make a double click.
        let run = |ctx: &egui::Context, app: &mut App, events: Vec<egui::Event>| {
            let time = ctx.input(|input| input.time) + 2.0;
            let input = egui::RawInput {
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 800.0),
                )),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| app.frame_ui(ui));
            output.textures_delta.clear();
        };
        run(&ctx, &mut app, vec![egui::Event::PointerMoved(empty)]);
        run(&ctx, &mut app, pointer_click(empty, Primary));
        assert!(app.milkdrop_behind_lyrics(), "a click turns it on");
        assert!(app.settings.lyrics_milkdrop, "remembered as V is");
        run(&ctx, &mut app, Vec::new());
        run(&ctx, &mut app, pointer_click(empty, Primary));
        assert!(!app.milkdrop_behind_lyrics(), "and off");
        run(&ctx, &mut app, Vec::new());

        // A drag is no click.
        let press = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let far = egui::pos2(160.0, 400.0);
        run(&ctx, &mut app, vec![press(empty, true)]);
        run(&ctx, &mut app, vec![egui::Event::PointerMoved(far)]);
        run(&ctx, &mut app, vec![press(far, false)]);
        assert!(!app.milkdrop_behind_lyrics(), "dragged, not clicked");

        // A synced line still seeks and a plain one does nothing; neither
        // reaches the backdrop.
        let line = lyric_at(&ctx, &mut app, "Streetlights blinking down the river road");
        run(&ctx, &mut app, vec![egui::Event::PointerMoved(line)]);
        run(&ctx, &mut app, pointer_click(line, Primary));
        assert!(!app.milkdrop_behind_lyrics(), "a timed line");
        if let Loadable::Loaded(Some(lyrics)) = &mut app.lyrics {
            lyrics.synced = false;
        }
        app.lyrics_following = false;
        run(&ctx, &mut app, Vec::new());
        let line = lyric_at(&ctx, &mut app, "Streetlights blinking down the river road");
        run(&ctx, &mut app, vec![egui::Event::PointerMoved(line)]);
        run(&ctx, &mut app, pointer_click(line, Primary));
        assert!(!app.milkdrop_behind_lyrics(), "an untimed line");

        // A double click is two clicks, back where it started, and leaves
        // nothing: full screen has no double click of its own.
        run(&ctx, &mut app, vec![egui::Event::PointerMoved(empty)]);
        frame_clicks_close_together(&ctx, &mut app, empty);
        assert!(app.lyrics_fullscreen.is_some());
        assert!(!app.milkdrop_behind_lyrics(), "off, on, off");

        // The bar's button is a control: it leaves and comes back, and the
        // backdrop stays out of it.
        let button = egui::pos2(1280.0 - 16.0 - 15.0, 800.0 - 45.0);
        run(&ctx, &mut app, vec![egui::Event::PointerMoved(button)]);
        run(&ctx, &mut app, pointer_click(button, Primary));
        assert!(app.lyrics_fullscreen.is_none(), "the button leaves");
        assert!(!app.settings.lyrics_milkdrop);
        run(&ctx, &mut app, Vec::new());
        run(&ctx, &mut app, Vec::new());
        run(&ctx, &mut app, pointer_click(button, Primary));
        assert!(app.lyrics_fullscreen.is_some(), "and enters");
        assert!(!app.settings.lyrics_milkdrop);
    }

    #[cfg(feature = "milkdrop")]
    fn frame_clicks_close_together(ctx: &egui::Context, app: &mut App, at: egui::Pos2) {
        let start = ctx.input(|input| input.time) + 2.0;
        for step in 0..4 {
            let input = egui::RawInput {
                time: Some(start + f64::from(step) * 0.1),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 800.0),
                )),
                events: if step % 2 == 0 {
                    pointer_click(at, egui::PointerButton::Primary)
                } else {
                    Vec::new()
                },
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| app.frame_ui(ui));
            output.textures_delta.clear();
        }
    }

    fn song(uri: &str, name: &str) -> PlayableItem {
        PlayableItem::Track(crate::api::models::Track {
            uri: uri.into(),
            name: name.into(),
            ..Default::default()
        })
    }

    fn view_frame(
        ctx: &egui::Context,
        app: &mut App,
        events: Vec<egui::Event>,
        view: fn(&mut App, &mut egui::Ui),
    ) -> Vec<(String, egui::Rect)> {
        view_frame_sized(ctx, app, events, view, egui::vec2(1280.0, 2200.0))
    }

    fn view_frame_sized(
        ctx: &egui::Context,
        app: &mut App,
        events: Vec<egui::Event>,
        view: fn(&mut App, &mut egui::Ui),
        size: egui::Vec2,
    ) -> Vec<(String, egui::Rect)> {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                events,
                ..Default::default()
            },
            |ui| view(app, ui),
        );
        output.textures_delta.clear();
        painted_text(&output)
    }

    /// Every text a frame drew, and where.
    fn painted_text(output: &egui::FullOutput) -> Vec<(String, egui::Rect)> {
        fn walk(shape: &egui::epaint::Shape, text: &mut Vec<(String, egui::Rect)>) {
            match shape {
                egui::epaint::Shape::Text(shape) => text.push((
                    shape.galley.job.text.clone(),
                    shape.galley.rect.translate(shape.pos.to_vec2()),
                )),
                egui::epaint::Shape::Vec(shapes) => {
                    shapes.iter().for_each(|shape| walk(shape, text));
                }
                _ => {}
            }
        }
        let mut text = Vec::new();
        for shape in &output.shapes {
            walk(&shape.shape, &mut text);
        }
        text
    }

    fn pointer_click(pos: egui::Pos2, button: egui::PointerButton) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos,
                button,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    /// A click on the player bar's empty space switches the visualizer,
    /// unless that has been turned off in Settings; the play button keeps
    /// its own click either way.
    #[test]
    fn clicking_the_empty_player_bar_switches_the_visualizer_unless_turned_off() {
        let (ctx, mut app) = accessible_app("player-bar-click");
        let view = crate::ui::player_bar::show;
        let cycled = |app: &App| {
            app.actions
                .iter()
                .any(|action| matches!(action, Action::CyclePlayerBarVis))
        };
        // The empty margin beside the cover.
        let empty = egui::pos2(6.0, 796.0);
        let play = egui::pos2(640.0, 800.0 - crate::theme::PLAYER_BAR_HEIGHT / 2.0 - 10.0);
        let run = |app: &mut App, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 800.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| view(app, ui),
            );
            output.textures_delta.clear();
        };
        for clicks in [true, false] {
            app.settings.player_bar_vis_click = clicks;
            run(&mut app, vec![]);
            app.actions.clear();
            run(&mut app, pointer_click(empty, egui::PointerButton::Primary));
            assert_eq!(cycled(&app), clicks, "clicks {clicks}");
            for _ in 0..30 {
                run(&mut app, vec![]);
            }
            app.actions.clear();
            run(&mut app, pointer_click(play, egui::PointerButton::Primary));
            assert!(!cycled(&app), "the play button is still the play button");
            assert!(
                app.actions
                    .iter()
                    .any(|action| matches!(action, Action::TogglePlay)),
                "clicks {clicks}: {:?}",
                app.actions
            );
            for _ in 0..30 {
                run(&mut app, vec![]);
            }
        }
        app.backend.shutdown();
    }

    /// The empty space's tooltip belongs to the empty space: once shown, it
    /// closes when the pointer moves onto a control drawn over the bar.
    #[cfg(feature = "demo")]
    #[test]
    fn the_visualizer_tooltip_stays_off_the_player_bar_controls() {
        let (ctx, mut app) = accessible_app("player-bar-tooltip");
        ctx.global_style_mut(|style| style.interaction.tooltip_delay = 0.0);
        let mut time = 0.0;
        let mut draw = |app: &mut App, pos: egui::Pos2| {
            time += 1.0;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 800.0),
                    )),
                    time: Some(time),
                    events: vec![egui::Event::PointerMoved(pos)],
                    ..Default::default()
                },
                |ui| crate::ui::player_bar::show(app, ui),
            );
            output.textures_delta.clear();
            fn texts(shape: &egui::epaint::Shape, found: &mut Vec<String>) {
                match shape {
                    egui::epaint::Shape::Text(text) => found.push(text.galley.job.text.clone()),
                    egui::epaint::Shape::Vec(shapes) => {
                        shapes.iter().for_each(|shape| texts(shape, found));
                    }
                    _ => {}
                }
            }
            let mut found = Vec::new();
            output
                .shapes
                .iter()
                .for_each(|clipped| texts(&clipped.shape, &mut found));
            found
        };
        let tip = "Click to change the visualizer";

        // The tooltip shown over the empty margin beside the cover.
        let empty = egui::pos2(6.0, 796.0);
        for _ in 0..3 {
            draw(&mut app, empty);
        }
        assert!(draw(&mut app, empty).iter().any(|text| text == tip));

        // The pointer moves onto the play button.
        let play = egui::pos2(640.0, 800.0 - crate::theme::PLAYER_BAR_HEIGHT / 2.0 - 10.0);
        for _ in 0..3 {
            draw(&mut app, play);
        }

        let shown = draw(&mut app, play);
        assert!(!shown.iter().any(|text| text == tip), "{shown:?}");
        app.backend.shutdown();
    }

    /// The format sits under the artist, and only its own tooltip shows over
    /// it: the one of the visualizer behind it used to cover it.
    #[test]
    fn the_format_sits_under_the_artist_with_its_own_tooltip() {
        let (ctx, mut app) = accessible_app("player-bar-format-tooltip");
        ctx.global_style_mut(|style| style.interaction.tooltip_delay = 0.0);
        let mut time = 0.0;
        let mut draw = |app: &mut App, pos: egui::Pos2| {
            time += 1.0;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 800.0),
                    )),
                    time: Some(time),
                    events: vec![egui::Event::PointerMoved(pos)],
                    ..Default::default()
                },
                |ui| crate::ui::player_bar::show(app, ui),
            );
            output.textures_delta.clear();
            painted_text(&output)
        };
        let tip = "Click to change the visualizer";
        let shows = |found: &[(String, egui::Rect)], words: &str| {
            found.iter().any(|(text, _)| text.contains(words))
        };

        // The visualizer's tooltip shown over the empty space.
        let empty = egui::pos2(6.0, 796.0);
        for _ in 0..3 {
            draw(&mut app, empty);
        }
        let found = draw(&mut app, empty);
        assert!(shows(&found, tip), "{found:?}");
        let now = app.now_playing().unwrap();
        let line = |words: &str| {
            found
                .iter()
                .find(|(text, _)| text.starts_with(words))
                .unwrap_or_else(|| panic!("{words} is drawn: {found:?}"))
                .1
        };
        let artist = line(&now.artists[0].name);
        let format = line("FLAC");
        assert!(
            format.top() >= artist.bottom() - 1.0,
            "{format:?} {artist:?}"
        );
        assert!((format.left() - artist.left()).abs() < 1.0);
        let bar = 800.0 - crate::theme::PLAYER_BAR_HEIGHT;
        assert!(line(&now.title).top() > bar && format.bottom() < 800.0);

        // On the format, the format explains itself, and only itself.
        for _ in 0..3 {
            draw(&mut app, format.center());
        }
        let found = draw(&mut app, format.center());
        assert!(shows(&found, "Sample rate"), "{found:?}");
        assert!(!shows(&found, tip), "{found:?}");
        app.backend.shutdown();
    }

    /// Beside an artist line shorter than the title, the player bar's empty
    /// space is the visualizer's control, and the words keep their links.
    #[test]
    fn a_click_beside_the_playing_artist_changes_the_visualizer() {
        use crate::engine::{LocalState, LocalTrack, Playback};
        let (ctx, mut app) = accessible_app("player-bar-beside-artist");
        app.settings.player_bar_vis_click = true;
        let title = "A song with a rather long title";
        let mut cached = app.track_cache["trk0"].clone();
        cached.name = title.into();
        cached.artists = vec![ArtistRef {
            id: Some("short".into()),
            name: "Abba".into(),
            uri: Some(artist_uri("short")),
        }];
        app.track_cache.insert("trk0".into(), cached);
        app.local = LocalState {
            playback: Playback::Playing,
            track: Some(LocalTrack {
                uri: track_uri("trk0"),
                title: title.into(),
                artists: vec!["Abba".into()],
                duration_ms: 200_000,
                ..LocalTrack::default()
            }),
            ..LocalState::default()
        };
        let view = crate::ui::player_bar::show;
        let size = egui::vec2(1280.0, 800.0);
        view_frame_sized(&ctx, &mut app, vec![], view, size);
        let text = view_frame_sized(&ctx, &mut app, vec![], view, size);
        let rect = |label: &str| text.iter().find(|(text, _)| text == label).unwrap().1;
        let title = rect(title);
        let artist = rect("Abba");
        assert!(title.right() > artist.right() + 40.0);

        app.actions.clear();
        let beside = egui::pos2((artist.right() + title.right()) / 2.0, artist.center().y);
        view_frame_sized(
            &ctx,
            &mut app,
            pointer_click(beside, egui::PointerButton::Primary),
            view,
            size,
        );
        assert!(
            matches!(app.actions.as_slice(), [Action::CyclePlayerBarVis]),
            "{:?}",
            app.actions
        );

        app.actions.clear();
        view_frame_sized(
            &ctx,
            &mut app,
            pointer_click(artist.center(), egui::PointerButton::Primary),
            view,
            size,
        );
        assert!(
            matches!(app.actions.as_slice(), [Action::Open(Page::Artist(id))] if id == "short"),
            "{:?}",
            app.actions
        );
        app.backend.shutdown();
    }

    /// A liked song's heart opens a checklist where unchecking Liked Songs
    /// and choosing Done unlikes it; the heart then likes it at once,
    /// without a menu.
    #[test]
    fn a_liked_songs_heart_opens_a_playlist_checklist() {
        use egui::accesskit::{Action as AccessibleAction, Role};
        let (ctx, mut app) = accessible_app("player-bar-liked-heart");
        let click = |ctx: &egui::Context, app: &mut App, label: &str| {
            let tree = accessible_frame(ctx, app, vec![]);
            let button = accessible_node(&tree, label, Role::Button);
            accessible_frame(
                ctx,
                app,
                vec![accessible_action(button, AccessibleAction::Click, None)],
            );
            // A menu's first frame only measures it.
            accessible_frame(ctx, app, vec![]);
        };
        let filter_shown = |tree: &egui::accesskit::TreeUpdate| {
            tree.nodes
                .iter()
                .any(|(_, node)| node.label() == Some("Filter playlists"))
        };
        accessible_frame(&ctx, &mut app, vec![]);
        let now = app.now_playing().unwrap().uri;
        assert_eq!(app.is_saved(&now), Some(true));

        click(&ctx, &mut app, "Add to playlist");
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        assert!(filter_shown(&tree), "the heart opens the checklist");
        accessible_node(&tree, "New playlist", Role::Button);
        assert_eq!(app.is_saved(&now), Some(true), "opening it keeps the like");
        let liked = accessible_node(&tree, "Liked Songs", Role::CheckBox);
        accessible_frame(
            &ctx,
            &mut app,
            vec![accessible_action(liked, AccessibleAction::Click, None)],
        );
        assert_eq!(app.is_saved(&now), Some(true), "a check waits for Done");
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        assert!(filter_shown(&tree), "a check leaves the menu open");

        click(&ctx, &mut app, "Done");
        assert_eq!(app.is_saved(&now), Some(false));
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        assert!(!filter_shown(&tree), "Done closes the menu");

        click(&ctx, &mut app, "Save to Liked Songs");
        assert_eq!(app.is_saved(&now), Some(true));
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        assert!(!filter_shown(&tree), "liking a song does not open the menu");
        app.backend.shutdown();
    }

    /// Clicking a page's header cover shows its largest artwork, and a
    /// click on it, a click beside it, or Esc closes it. Liked Songs' drawn
    /// cover has nothing to enlarge.
    #[test]
    fn clicking_a_header_cover_enlarges_it_until_any_click_or_escape() {
        use egui::accesskit::{Action as AccessibleAction, Role};
        let (ctx, mut app) = accessible_app("cover-art");
        let open = |ctx: &egui::Context, app: &mut App| {
            let tree = accessible_frame(ctx, app, vec![]);
            let cover = accessible_node(&tree, "Enlarge cover", Role::Button);
            accessible_frame(
                ctx,
                app,
                vec![accessible_action(cover, AccessibleAction::Click, None)],
            );
            let Some(Dialog::CoverArt { url, shown, title }) = &app.dialog else {
                panic!("the cover opens enlarged: {:?}", app.dialog);
            };
            assert!(url.ends_with("/640/640"), "the largest artwork: {url}");
            assert!(shown.is_some(), "the header's copy stands in");
            assert_eq!(title, PLAYLISTS[1].0);
            // The modal's first frame only measures it.
            accessible_frame(ctx, app, vec![]);
            accessible_frame(ctx, app, vec![])
        };
        app.open(Page::Playlist("pl1".into()));
        accessible_frame(&ctx, &mut app, vec![]);
        let centre = egui::pos2(640.0, 400.0);
        for close in [
            pointer_click(centre, egui::PointerButton::Primary),
            pointer_click(egui::pos2(8.0, 8.0), egui::PointerButton::Primary),
            vec![keyboard(egui::Key::Escape, egui::Modifiers::NONE)],
        ] {
            let tree = open(&ctx, &mut app);
            let image = accessible_node(&tree, PLAYLISTS[1].0, Role::Image);
            let bounds = tree
                .nodes
                .iter()
                .find(|(id, _)| *id == image)
                .and_then(|(_, node)| node.bounds())
                .unwrap();
            assert_eq!((bounds.x1 - bounds.x0).round(), 640.0, "{bounds:?}");
            accessible_frame(&ctx, &mut app, close);
            accessible_frame(&ctx, &mut app, vec![]);
            assert!(app.dialog.is_none(), "it closes");
            assert_eq!(app.page(), &Page::Playlist("pl1".into()), "on its page");
        }
        app.open(Page::LikedSongs);
        accessible_frame(&ctx, &mut app, vec![]);
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        assert!(
            !tree
                .nodes
                .iter()
                .any(|(_, node)| node.label() == Some("Enlarge cover")),
            "Liked Songs has no artwork to enlarge"
        );
        app.backend.shutdown();
    }

    #[test]
    fn the_liked_songs_menu_is_as_narrow_as_the_other_menus() {
        use egui::accesskit::Role;
        let (ctx, mut app) = accessible_app("liked-menu-width");
        let button = |tree: &egui::accesskit::TreeUpdate, label: &str| {
            let bounds = tree
                .nodes
                .iter()
                .find(|(_, node)| node.role() == Role::Button && node.label() == Some(label))
                .unwrap_or_else(|| panic!("missing button {label}"))
                .1
                .bounds()
                .unwrap();
            (
                bounds.x0 as f32,
                bounds.x1 as f32,
                bounds.y0 as f32,
                bounds.y1 as f32,
            )
        };

        let tree = accessible_frame(&ctx, &mut app, vec![]);
        let (x0, x1, y0, y1) = button(&tree, "Liked Songs");
        accessible_frame(
            &ctx,
            &mut app,
            pointer_click(
                egui::pos2((x0 + x1) / 2.0, (y0 + y1) / 2.0),
                egui::PointerButton::Secondary,
            ),
        );
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        // A menu item spans its menu, so its width is the menu's.
        let (x0, x1, _, _) = button(&tree, "Play");
        assert!(x1 - x0 <= 300.0, "the menu is {} points wide", x1 - x0);
        app.backend.shutdown();
    }

    /// Library cards and an artist's discography and related-artist cards
    /// answer a right click with their own menu, as Home's and Search's do.
    #[test]
    fn library_and_discography_cards_open_their_own_menus() {
        fn albums(app: &mut App, ui: &mut egui::Ui) {
            crate::ui::library::show(app, ui, Page::Albums);
        }
        fn artists(app: &mut App, ui: &mut egui::Ui) {
            crate::ui::library::show(app, ui, Page::Artists);
        }
        fn artist_page(app: &mut App, ui: &mut egui::Ui) {
            crate::ui::artist::show(app, ui, "art2");
        }
        let (ctx, mut app) = accessible_app("library-card-menus");
        let library_album = app.library.albums.items[0].album.name.clone();
        let library_artist = app.library.artists.items[0].name.clone();
        let page = &app.artist_pages["art2"];
        let discography = page.albums[DiscographyFilter::All.groups()].items[0]
            .name
            .clone();
        let related = page.related.get().unwrap()[0].name.clone();
        type View = fn(&mut App, &mut egui::Ui);
        let cases: [(&str, String, View, &str); 4] = [
            ("library album", library_album, albums, "Add to queue"),
            ("library artist", library_artist, artists, "Copy link"),
            ("discography", discography, artist_page, "Add to queue"),
            ("related artist", related, artist_page, "Copy link"),
        ];
        for (name, title, view, item) in cases {
            view_frame(&ctx, &mut app, vec![], view);
            let text = view_frame(&ctx, &mut app, vec![], view);
            let pos = text
                .iter()
                .rev()
                .find(|(text, _)| *text == title)
                .unwrap_or_else(|| panic!("{name}: {title} is not drawn"))
                .1
                .center();
            app.actions.clear();
            view_frame(
                &ctx,
                &mut app,
                pointer_click(pos, egui::PointerButton::Secondary),
                view,
            );
            let text = view_frame(&ctx, &mut app, vec![], view);
            assert!(
                app.actions.is_empty(),
                "right-clicking a {name} must not act"
            );
            assert!(
                text.iter().any(|(text, _)| text == item),
                "the {name} menu did not open"
            );
            // Close the menu before the next case.
            view_frame(
                &ctx,
                &mut app,
                vec![keyboard(egui::Key::Escape, egui::Modifiers::NONE)],
                view,
            );
        }
        app.backend.shutdown();
    }

    fn loading_playlist(app: &mut App, ui: &mut egui::Ui) {
        crate::ui::collection::playlist(app, ui, "pl1");
    }

    fn loading_album(app: &mut App, ui: &mut egui::Ui) {
        crate::ui::collection::album(app, ui, "alb0");
    }

    fn loading_artist(app: &mut App, ui: &mut egui::Ui) {
        crate::ui::artist::show(app, ui, "art0");
    }

    type LoadingCase = (&'static str, &'static str, fn(&mut App, &mut egui::Ui));

    /// Each page's title, a line of its header, and its view.
    const LOADING_CASES: [LoadingCase; 3] = [
        (PLAYLISTS[1].0, USER, loading_playlist),
        (RECORDS[0].title, ARTISTS[0], loading_album),
        (ARTISTS[0], "Artist", loading_artist),
    ];

    /// Where a frame of `view` puts its loading skeletons, which screen
    /// readers hear as Loading….
    fn loading_skeletons(
        ctx: &egui::Context,
        app: &mut App,
        view: fn(&mut App, &mut egui::Ui),
    ) -> Vec<egui::Rect> {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 2200.0),
                )),
                ..Default::default()
            },
            |ui| view(app, ui),
        );
        output.textures_delta.clear();
        let tree = output.platform_output.accesskit_update.unwrap();
        tree.nodes
            .iter()
            .filter(|(_, node)| {
                node.label() == Some("Loading…") || node.value() == Some("Loading…")
            })
            .filter_map(|(_, node)| node.bounds())
            .map(|rect| {
                egui::Rect::from_min_max(
                    egui::pos2(rect.x0 as f32, rect.y0 as f32),
                    egui::pos2(rect.x1 as f32, rect.y1 as f32),
                )
            })
            .collect()
    }

    /// A page opened from a list shows what that list already knew, from
    /// the first frame, above skeleton rows standing in for the songs to
    /// come rather than a spinner. The album here is known only from one of
    /// its songs, which does not say how many songs it has.
    #[test]
    fn loading_collections_keep_what_their_lists_knew() {
        let (ctx, mut app) = accessible_app("loading-collections");
        app.playlist_pages.remove("pl1");
        app.album_pages.remove("alb0");
        app.artist_pages.clear();
        app.library.albums.items.clear();
        app.home.newest_albums = Loadable::Loaded(Vec::new());
        app.home.frequent_albums = Loadable::Loaded(Vec::new());
        app.home.random_albums = Loadable::Loaded(Vec::new());
        app.search.results.get_mut().unwrap().albums = None;
        for (title, detail, view) in LOADING_CASES {
            let painted = view_frame(&ctx, &mut app, vec![], view);
            let at = |wanted: &str| {
                painted
                    .iter()
                    .find(|(text, _)| text == wanted)
                    .unwrap_or_else(|| panic!("{title}: {wanted} is not drawn"))
                    .1
            };
            let skeletons = loading_skeletons(&ctx, &mut app, view);
            let loading = skeletons.first().expect("a loading skeleton");
            assert!(at(title).bottom() < loading.top(), "{title}");
            assert!(at(detail).bottom() < loading.top(), "{title}");
            assert!(
                !painted.iter().any(|(text, _)| text == "Loading…"),
                "{title}: no spinner row"
            );
            assert!(
                !painted.iter().any(|(text, _)| text.starts_with("0 songs")),
                "{title}: an unknown count is left out"
            );
        }
        assert!(app.album_pages["alb0"].album.get().is_none());
        app.backend.shutdown();
    }

    /// While the details load, the header's controls are there but cannot
    /// act on what is not known yet; once the details land they can.
    #[test]
    fn loading_collections_disable_their_controls() {
        let (ctx, mut app) = accessible_app("loading-collection-controls");
        let playlist = app.playlist_pages["pl1"].playlist.get().unwrap().clone();
        app.playlist_pages.get_mut("pl1").unwrap().playlist = Loadable::Loading;
        app.open(Page::Playlist("pl1".into()));
        let disabled_play = |tree: &egui::accesskit::TreeUpdate| {
            tree.nodes.iter().any(|(_, node)| {
                node.label() == Some("Play")
                    && node.role() == egui::accesskit::Role::Button
                    && node.is_disabled()
            })
        };
        accessible_frame(&ctx, &mut app, vec![]);
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        assert!(disabled_play(&tree), "Play waits for the playlist");

        app.playlist_pages.get_mut("pl1").unwrap().playlist = Loadable::Loaded(playlist);
        accessible_frame(&ctx, &mut app, vec![]);
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        assert!(!disabled_play(&tree), "the loaded playlist can be played");
        app.backend.shutdown();
    }

    /// A playlist just created with songs waits for them behind skeleton
    /// rows; only one read to hold none says it is empty.
    #[test]
    fn a_playlist_waiting_for_its_first_songs_is_not_shown_as_empty() {
        let (ctx, mut app) = accessible_app("new-playlist-songs");
        let says_empty = |ctx: &egui::Context, app: &mut App| {
            view_frame(ctx, app, vec![], loading_playlist)
                .iter()
                .any(|(text, _)| text == "Nothing here yet")
        };
        let page = app.playlist_pages.get_mut("pl1").unwrap();
        page.items = crate::model::PagedList::default();
        page.pending_writes = 1;
        assert!(!says_empty(&ctx, &mut app));
        assert!(!loading_skeletons(&ctx, &mut app, loading_playlist).is_empty());

        let page = app.playlist_pages.get_mut("pl1").unwrap();
        page.pending_writes = 0;
        page.items.set_cached(Vec::new());
        assert!(says_empty(&ctx, &mut app));
        assert!(loading_skeletons(&ctx, &mut app, loading_playlist).is_empty());
        app.backend.shutdown();
    }

    /// While the server has not said what a playlist holds, because it is
    /// slow or cannot be reached, the songs saved on disk show. They play as
    /// the list on screen, and nothing offers to edit them or asks for more.
    #[test]
    fn a_playlists_saved_songs_show_and_play_until_the_server_answers() {
        use crate::model::{PagedList, RowContext, SavedPlaylist};
        use egui::accesskit::{Action as AccessibleAction, Role};
        let (ctx, mut app) = accessible_app("saved-playlist-songs");
        let details = app.playlist_pages["pl1"].playlist.clone();
        let rows = app.playlist_pages["pl1"].items.items[..3].to_vec();
        let last = rows[2].playable().unwrap().clone();
        let label = format!("Play {}, {}", last.name(), last.subtitle());
        let render = |app: &mut App, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 2200.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| loading_playlist(app, ui),
            );
            output.textures_delta.clear();
            output.platform_output.accesskit_update.unwrap()
        };
        let no_answer = || Some("The server did not answer".to_string());
        for (details, error) in [
            (Loadable::Loading, None),
            (Loadable::Failed(no_answer().unwrap()), None),
            (details.clone(), None),
            (details, no_answer()),
        ] {
            let failed = error.is_some() || matches!(details, Loadable::Failed(_));
            let page = app.playlist_pages.get_mut("pl1").unwrap();
            page.playlist = details;
            page.items = PagedList::default();
            page.items.loading = error.is_none();
            page.items.error = error;
            page.pending_cache = Some(SavedPlaylist::new("saved".into(), rows.clone(), u64::MAX));
            app.actions.clear();
            render(&mut app, vec![]);
            let tree = render(&mut app, vec![]);
            let row = accessible_node(&tree, &label, Role::Button);
            let asks = tree
                .nodes
                .iter()
                .any(|(_, node)| node.label() == Some("Retry"));
            assert_eq!(asks, failed);
            assert!(loading_skeletons(&ctx, &mut app, loading_playlist).is_empty());
            assert!(app.actions.is_empty(), "asks for nothing by itself");

            render(
                &mut app,
                vec![accessible_action(row, AccessibleAction::Click, None)],
            );
            let [
                crate::model::Action::PlayFromRow {
                    context:
                        RowContext::View {
                            uris,
                            context_uri,
                            editable_playlist: None,
                        },
                    uri,
                    index: 2,
                },
            ] = &app.actions[..]
            else {
                panic!("the row does not play the list on screen");
            };
            assert_eq!(uris.len(), 3);
            assert_eq!((&uris[2], uri.as_str()), (uri, last.uri()));
            assert_eq!(*context_uri, playlist_uri("pl1"));
        }
        app.backend.shutdown();
    }

    /// A playlist that changed elsewhere shows its new rows in the view the
    /// listener has of it: the same filter, sort and scroll position, and
    /// the same songs picked, wherever they are now.
    #[test]
    fn a_changed_playlist_keeps_its_view_and_picked_songs() {
        use crate::model::{FreshPlaylist, SortColumn, TableSort};
        let (ctx, mut app) = accessible_app("changed-playlist-view");
        let key = Page::Playlist("pl1".into());
        app.open(key.clone());
        let sort = TableSort {
            column: SortColumn::Title,
            ascending: false,
        };
        app.table_sorts.insert(key.clone(), sort);
        // All of them but "Pelota".
        app.playlist_pages.get_mut("pl1").unwrap().filter = "s".into();
        app.restore_scroll = Some((key.encode(), 120.0));
        accessible_frame(&ctx, &mut app, vec![]);
        accessible_frame(
            &ctx,
            &mut app,
            vec![egui::Event::Key {
                key: egui::Key::A,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            }],
        );
        app.selection.as_mut().unwrap().2.rows = [1, 3].into_iter().collect();

        let shown = |app: &App| -> Vec<String> {
            let rows = &app.playlist_pages["pl1"].items.items;
            let (page, drawn) = app.drawn_rows.as_ref().unwrap();
            assert_eq!(*page, key);
            drawn
                .iter()
                .map(|place| rows[*place].playable().unwrap().uri().to_string())
                .collect()
        };
        let picked = |app: &App| -> Vec<String> {
            let shown = shown(app);
            app.picked_rows(&key)
                .into_iter()
                .flatten()
                .map(|row| shown[*row].clone())
                .collect()
        };
        let refresh = |app: &mut App, rows: Vec<PlaylistItem>| {
            let page = app.playlist_pages.get_mut("pl1").unwrap();
            page.fresh = Some(FreshPlaylist {
                generation: page.generation,
                playlist: page.playlist.get().unwrap().clone(),
                rows,
                cover_repicked: false,
            });
            app.background_frame(&ctx);
            accessible_frame(&ctx, app, vec![]);
        };
        let picks = picked(&app);
        assert_eq!(picks.len(), 2);
        let held = app.playlist_pages["pl1"].items.items.clone();
        let song = |id: &str| Track {
            id: Some(id.into()),
            uri: track_uri(id),
            name: format!("Zephyrs {id}"),
            ..Track::default()
        };

        let mut rows = playlist_rows(vec![song("new1"), song("new2")]);
        rows.extend(held.iter().cloned());
        refresh(&mut app, rows.clone());
        assert_eq!(
            shown(&app)[..2],
            [track_uri("new2"), track_uri("new1")],
            "still sorted by title, last first"
        );
        assert_eq!(picked(&app), picks, "found again two rows further down");
        assert_eq!(shown(&app).len(), rows.len() - 1, "still filtered");
        assert_eq!(app.page_scroll, Some((key.encode(), 120.0)));

        rows.retain(|row| row.playable().unwrap().uri() != picks[0]);
        refresh(&mut app, rows);
        assert_eq!(picked(&app), picks[1..], "a song that left is let go");
        app.backend.shutdown();
    }

    /// A failed page keeps what was known above its Retry button; a link
    /// to something no list has shown has nothing to keep.
    #[test]
    fn failed_collections_keep_known_details_above_retry() {
        let (ctx, mut app) = accessible_app("failed-collections");
        fn failed<T>() -> Loadable<T> {
            Loadable::Failed("Connection interrupted".into())
        }
        app.playlist_pages.get_mut("pl1").unwrap().playlist = failed();
        app.album_pages.get_mut("alb0").unwrap().album = failed();
        app.artist_pages.get_mut("art0").unwrap().artist = failed();
        for (title, detail, view) in LOADING_CASES {
            let painted = view_frame(&ctx, &mut app, vec![], view);
            let at = |wanted: &str| {
                painted
                    .iter()
                    .find(|(text, _)| text == wanted)
                    .unwrap_or_else(|| panic!("{title}: {wanted} is not drawn"))
                    .1
            };
            let retry = at("Retry");
            assert!(at(title).bottom() < retry.top(), "{title}");
            assert!(at(detail).bottom() < retry.top(), "{title}");
            at("Connection interrupted");
        }

        fn unknown(app: &mut App, ui: &mut egui::Ui) {
            crate::ui::collection::album(app, ui, "alb-nowhere");
        }
        app.album_pages.insert(
            "alb-nowhere".into(),
            AlbumPage {
                album: failed(),
                ..AlbumPage::default()
            },
        );
        let painted = view_frame(&ctx, &mut app, vec![], unknown);
        assert!(painted.iter().any(|(text, _)| text == "Retry"));
        assert!(
            !painted.iter().any(|(text, _)| text == "Album"),
            "no header for an album nothing has described"
        );
        app.backend.shutdown();
    }

    /// `--demo-show collection-loading` puts the open page back to loading.
    #[cfg(feature = "demo")]
    #[test]
    fn the_collection_loading_demo_keeps_the_header() {
        let (ctx, mut app) = accessible_app("collection-loading-demo");
        apply_flags(&mut app, Some("album:alb0"), Some("collection-loading"));
        assert!(matches!(app.album_pages["alb0"].album, Loadable::Loading));
        let painted = view_frame(&ctx, &mut app, vec![], loading_album);
        assert!(painted.iter().any(|(text, _)| text == RECORDS[0].title));
        assert!(!loading_skeletons(&ctx, &mut app, loading_album).is_empty());
        app.backend.shutdown();
    }

    /// `--demo-show home-loading` holds Home's shelves in card and row
    /// skeletons, not spinner rows, each heard as Loading….
    #[cfg(feature = "demo")]
    #[test]
    fn loading_home_shelves_show_skeletons() {
        let (ctx, mut app) = accessible_app("loading-home");
        apply_flags(&mut app, Some("home"), Some("home-loading"));
        let view = crate::ui::home::show;
        view_frame(&ctx, &mut app, vec![], view);
        let painted = view_frame(&ctx, &mut app, vec![], view);
        assert!(!painted.iter().any(|(text, _)| text == "Loading…"));
        let shelves = [
            "Recently added",
            "Recently played",
            "Your top songs",
            "Most played",
            "Your top artists",
            "Something at random",
        ];
        for shelf in shelves {
            assert!(
                painted.iter().any(|(text, _)| text == shelf),
                "{shelf} keeps its title"
            );
        }
        let skeletons = loading_skeletons(&ctx, &mut app, view);
        assert_eq!(skeletons.len(), shelves.len(), "one per loading shelf");
        app.backend.shutdown();
    }

    /// A song's menu offers its radio, and so do an album's, an artist's
    /// and a playlist's; each opens the radio's page and plays nothing.
    #[test]
    fn radio_menu_items_open_radio_pages() {
        fn playlist(app: &mut App, ui: &mut egui::Ui) {
            crate::ui::collection::playlist(app, ui, "pl1");
        }
        fn albums(app: &mut App, ui: &mut egui::Ui) {
            crate::ui::library::show(app, ui, Page::Albums);
        }
        fn artists(app: &mut App, ui: &mut egui::Ui) {
            crate::ui::library::show(app, ui, Page::Artists);
        }
        let (ctx, mut app) = accessible_app("radio-menus");
        let song = app.playlist_pages["pl1"].items.items[0]
            .playable()
            .unwrap()
            .clone();
        let album = app.library.albums.items[0].album.clone();
        let artist = app.library.artists.items[0].clone();
        let sidebar_playlist = PLAYLISTS[1].0.to_string();
        type View = fn(&mut App, &mut egui::Ui);
        let cases: [(String, View, &str, String); 4] = [
            (
                song.name().to_string(),
                playlist,
                "Go to song radio",
                song.uri().to_string(),
            ),
            (album.name, albums, "Go to album radio", album.uri),
            (artist.name, artists, "Go to artist radio", artist.uri),
            (
                sidebar_playlist,
                crate::ui::sidebar::show,
                "Go to playlist radio",
                playlist_uri("pl1"),
            ),
        ];
        for (title, view, item, seed) in cases {
            view_frame(&ctx, &mut app, vec![], view);
            let text = view_frame(&ctx, &mut app, vec![], view);
            let at = |text: &[(String, egui::Rect)], wanted: &str| {
                text.iter()
                    .rev()
                    .find(|(text, _)| text == wanted)
                    .unwrap_or_else(|| panic!("{wanted} is not drawn"))
                    .1
                    .center()
            };
            let pos = at(&text, &title);
            view_frame(
                &ctx,
                &mut app,
                pointer_click(pos, egui::PointerButton::Secondary),
                view,
            );
            let text = view_frame(&ctx, &mut app, vec![], view);
            app.actions.clear();
            view_frame(
                &ctx,
                &mut app,
                pointer_click(at(&text, item), egui::PointerButton::Primary),
                view,
            );
            assert!(
                matches!(
                    app.actions.as_slice(),
                    [Action::Open(Page::Radio(asked)) | Action::OpenSongRadio { uri: asked, .. }]
                        if *asked == seed
                ),
                "{item}: {:?}",
                app.actions
            );
            app.actions.clear();
        }
        app.backend.shutdown();
    }

    /// Go to song radio from a list names the radio after its song and
    /// shows its cover at once, even for a song that never played or came
    /// back from a radio, instead of a page titled just "Radio".
    #[test]
    fn song_radio_from_liked_songs_is_named_after_the_song() {
        let (ctx, mut app) = accessible_app("liked-song-radio");
        let view = crate::ui::collection::liked;
        let song = app
            .library
            .liked
            .items
            .last()
            .expect("a liked song")
            .track
            .clone();
        let seed = song.uri.clone();
        assert!(
            !app.radio_pages.contains_key(&seed),
            "a radio not opened before"
        );
        // Only songs that played or came back from a radio are cached.
        app.track_cache.clear();
        view_frame(&ctx, &mut app, vec![], view);
        let text = view_frame(&ctx, &mut app, vec![], view);
        let row = text
            .iter()
            .rev()
            .find(|(text, _)| text == &song.name)
            .unwrap_or_else(|| panic!("{} in Liked Songs", song.name))
            .1
            .center();
        view_frame(
            &ctx,
            &mut app,
            pointer_click(row, egui::PointerButton::Secondary),
            view,
        );
        let text = view_frame(&ctx, &mut app, vec![], view);
        let radio = text
            .iter()
            .find(|(text, _)| text == "Go to song radio")
            .expect("the song's menu")
            .1
            .center();
        app.actions.clear();
        view_frame(
            &ctx,
            &mut app,
            pointer_click(radio, egui::PointerButton::Primary),
            view,
        );
        let actions = std::mem::take(&mut app.actions);
        assert!(
            matches!(actions.as_slice(), [Action::OpenSongRadio { uri, .. }] if uri == &seed),
            "the menu opens the song's radio: {actions:?}"
        );
        assert!(
            app.track_cache.is_empty(),
            "the menu leaves the cache to the action, applied after drawing"
        );
        for action in actions {
            app.apply(action, &ctx);
        }
        assert_eq!(app.page(), &Page::Radio(seed.clone()));
        assert_eq!(
            app.radio_name(&seed),
            Some(format!("{} Radio", song.name)),
            "the radio is named after the song"
        );
        assert_eq!(
            app.radio_images(&seed),
            song.album.as_ref().expect("the song's album").images,
            "the radio shows the song's cover"
        );
        app.backend.shutdown();
    }

    /// A click just past the end of the mini player's volume bar is near
    /// the balance slider, which egui would hand it to, but it leaves the
    /// balance alone; a click on the balance slider's own track still moves
    /// it (#804).
    #[cfg(feature = "demo")]
    #[test]
    fn a_click_beside_the_balance_slider_leaves_the_balance_centred() {
        let (ctx, mut app) = accessible_app("winamp-balance-halo");
        app.backend.set_offline(true);
        apply_flags(&mut app, None, Some("winamp"));
        let draw = |app: &mut App, events: Vec<egui::Event>| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(550.0, 232.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| app.frame_ui(ui),
            );
            output.textures_delta.clear();
        };
        draw(&mut app, Vec::new());
        draw(&mut app, Vec::new());
        // Two points per skin pixel. The volume bar ends at x 175 and the
        // balance slider starts at 177, both centred on y 63.5.
        let y = 63.5 * 2.0;
        for x in [175.6, 176.4, 176.9] {
            draw(
                &mut app,
                pointer_click(egui::pos2(x * 2.0, y), egui::PointerButton::Primary),
            );
            draw(&mut app, Vec::new());
            assert_eq!(app.settings.balance, 0.0, "a click at x {x}");
        }
        // Just outside the slider, above and below.
        for dy in [-8.0, 8.0] {
            draw(
                &mut app,
                pointer_click(
                    egui::pos2(200.0 * 2.0, y + dy * 2.0),
                    egui::PointerButton::Primary,
                ),
            );
            draw(&mut app, Vec::new());
            assert_eq!(app.settings.balance, 0.0, "a click {dy} skin pixels off");
        }
        // The right end of the balance track.
        draw(
            &mut app,
            pointer_click(egui::pos2(214.0 * 2.0, y), egui::PointerButton::Primary),
        );
        draw(&mut app, Vec::new());
        assert_eq!(app.settings.balance, 1.0);
        app.backend.shutdown();
    }

    /// A song already cached without its album's art, as an album's song
    /// list caches it, takes the row's album for the radio's cover, while
    /// what the cache already knows is kept.
    #[test]
    fn song_radio_takes_the_rows_album_art_for_a_cached_song() {
        let (ctx, mut app) = accessible_app("song-radio-album-art");
        let song = app
            .library
            .liked
            .items
            .last()
            .expect("a liked song")
            .track
            .clone();
        assert!(
            song.album
                .as_ref()
                .is_some_and(|album| !album.images.is_empty()),
            "the demo's liked song has album art"
        );
        let seed = song.uri.clone();
        let id = crate::util::uri_id(&seed).expect("a track id").to_owned();
        let mut cached = song.clone();
        cached.album = None;
        cached.name = "Cached name".into();
        app.track_cache.clear();
        app.track_cache.insert(id.clone(), cached);
        app.apply(
            Action::OpenSongRadio {
                uri: seed.clone(),
                track: Box::new(song.clone()),
            },
            &ctx,
        );
        assert_eq!(app.page(), &Page::Radio(seed.clone()));
        assert_eq!(
            app.radio_images(&seed),
            song.album.as_ref().unwrap().images,
            "the cover comes from the row's album"
        );
        assert_eq!(
            app.track_cache[&id].name, "Cached name",
            "the cached song is kept"
        );
        app.backend.shutdown();
    }

    /// The demo's radios draw as a server answers them: a song's and a
    /// playlist's with songs, and a bare server's, which has nothing to go
    /// with anything and says so instead of looking broken.
    #[test]
    fn a_radio_page_shows_its_songs_or_why_it_has_none() {
        fn song_radio(app: &mut App, ui: &mut egui::Ui) {
            crate::ui::radio::radio(app, ui, "sonic:track:trk0");
        }
        fn bare_radio(app: &mut App, ui: &mut egui::Ui) {
            crate::ui::radio::radio(app, ui, "sonic:artist:art0");
        }
        let (ctx, mut app) = accessible_app("radio-pages");
        let first = app.radio_pages["sonic:track:trk0"].songs.get().unwrap()[0]
            .name
            .clone();
        view_frame(&ctx, &mut app, vec![], song_radio);
        let text: Vec<String> = view_frame(&ctx, &mut app, vec![], song_radio)
            .into_iter()
            .map(|(text, _)| text)
            .collect();
        let title = format!("{} Radio", RECORDS[0].songs[0].0);
        for wanted in [title.as_str(), "Based on this song", first.as_str()] {
            assert!(text.iter().any(|text| text == wanted), "{wanted}: {text:?}");
        }
        assert!(!text.iter().any(|text| text == "No similar songs"));

        view_frame(&ctx, &mut app, vec![], bare_radio);
        let text: Vec<String> = view_frame(&ctx, &mut app, vec![], bare_radio)
            .into_iter()
            .map(|(text, _)| text)
            .collect();
        let title = format!("{} Radio", ARTISTS[0]);
        for wanted in [title.as_str(), "Based on this artist", "No similar songs"] {
            assert!(text.iter().any(|text| text == wanted), "{wanted}: {text:?}");
        }
        assert!(app.actions.is_empty(), "drawing asks for nothing");
        app.backend.shutdown();
    }

    #[test]
    fn search_top_results_open_their_item_menus() {
        for (kind, results, title) in [
            {
                let item = songs().0[0].clone();
                (
                    "track",
                    SearchResults {
                        tracks: Some(page(vec![item.clone()])),
                        ..Default::default()
                    },
                    item.name,
                )
            },
            {
                let item = artist(0);
                (
                    "artist",
                    SearchResults {
                        artists: Some(page(vec![item.clone()])),
                        ..Default::default()
                    },
                    item.name,
                )
            },
            {
                let item = album(0);
                (
                    "album",
                    SearchResults {
                        albums: Some(page(vec![item.clone()])),
                        ..Default::default()
                    },
                    item.name,
                )
            },
            {
                let all_songs = songs().0;
                let item = playlist(0, &all_songs);
                (
                    "playlist",
                    SearchResults {
                        playlists: Some(page(vec![item.clone()])),
                        ..Default::default()
                    },
                    item.name,
                )
            },
        ] {
            let (ctx, mut app) = accessible_app(&format!("top-result-{kind}"));
            app.search.results = Loadable::Loaded(results);
            view_frame(&ctx, &mut app, vec![], crate::ui::search::show);
            let text = view_frame(&ctx, &mut app, vec![], crate::ui::search::show);
            let pos = text
                .iter()
                .find(|(text, _)| text == &title)
                .expect("top result title")
                .1
                .center();
            app.actions.clear();
            view_frame(
                &ctx,
                &mut app,
                pointer_click(pos, egui::PointerButton::Secondary),
                crate::ui::search::show,
            );
            let text = view_frame(&ctx, &mut app, vec![], crate::ui::search::show);
            assert!(
                app.actions.is_empty(),
                "right-clicking {kind} must not play"
            );
            assert!(
                text.iter().any(|(text, _)| text == "Copy link"),
                "{kind} menu did not open"
            );
            app.backend.shutdown();
        }
    }

    /// A Liked Songs row plays the collection while its rows are still
    /// loading. It used to play only the loaded rows as a nameless list,
    /// which stopped after the last of them and named no context.
    #[test]
    fn a_liked_row_plays_the_collection_before_all_rows_load() {
        use egui::accesskit::{Action as AccessibleAction, Role};
        let (ctx, mut app) = accessible_app("liked-row-plays-collection");
        app.open(Page::LikedSongs);
        let liked = &mut app.library.liked;
        liked.next_offset = Some(liked.items.len() as u32);
        assert!(!app.library.liked.is_complete(), "more rows to load");
        let chosen =
            crate::api::models::PlayableItem::Track(app.library.liked.items[1].track.clone());
        let label = format!("Play {}, {}", chosen.name(), chosen.subtitle());
        // Only the page: its actions stay queued instead of being applied.
        let render = |app: &mut App, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 2200.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| crate::ui::collection::liked(app, ui),
            );
            output.textures_delta.clear();
            output
                .platform_output
                .accesskit_update
                .expect("screen-reader tree")
        };
        render(&mut app, vec![]);
        let tree = render(&mut app, vec![]);
        let row = accessible_node(&tree, &label, Role::Button);
        app.actions.clear();
        render(
            &mut app,
            vec![accessible_action(row, AccessibleAction::Click, None)],
        );
        let played = app.actions.iter().find_map(|action| match action {
            crate::model::Action::PlayFromRow {
                context: crate::model::RowContext::Context { uri: context, .. },
                uri,
                ..
            } => Some((context.clone(), uri.clone())),
            _ => None,
        });
        assert_eq!(
            played,
            Some((
                crate::api::subsonic::convert::COLLECTION_URI.to_string(),
                chosen.uri().to_string()
            ))
        );
        app.backend.shutdown();
    }

    /// Double-clicking a song in the results plays that song, not a list
    /// of the other results after it.
    #[test]
    fn a_search_result_song_plays_on_its_own_not_the_other_results() {
        use egui::accesskit::{Action as AccessibleAction, Role};
        let (ctx, mut app) = accessible_app("search-song-plays-alone");
        app.open(Page::Search);
        app.search.filter = crate::model::SearchFilter::Songs;
        let Loadable::Loaded(results) = &app.search.results else {
            panic!("demo search results");
        };
        let songs = results.tracks.as_ref().expect("demo songs").items.clone();
        assert!(songs.len() > 2, "the demo needs several results");
        let chosen = crate::api::models::PlayableItem::Track(songs[1].clone());
        let label = format!("Play {}, {}", chosen.name(), chosen.subtitle());
        // Only the search view: its actions stay queued instead of being applied.
        let render = |app: &mut App, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 2200.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| crate::ui::search::show(app, ui),
            );
            output.textures_delta.clear();
            output
                .platform_output
                .accesskit_update
                .expect("screen-reader tree")
        };
        render(&mut app, vec![]);
        let tree = render(&mut app, vec![]);
        let row = accessible_node(&tree, &label, Role::Button);
        app.actions.clear();
        render(
            &mut app,
            vec![accessible_action(row, AccessibleAction::Click, None)],
        );
        let played = app.actions.iter().find_map(|action| match action {
            crate::model::Action::PlayFromRow {
                context: crate::model::RowContext::Uris(uris),
                uri,
                ..
            } => Some((uris.to_vec(), uri.clone())),
            _ => None,
        });
        assert_eq!(
            played,
            Some((vec![chosen.uri().to_string()], chosen.uri().to_string())),
            "a search result is not a queue of the other results"
        );
        app.backend.shutdown();
    }

    /// Cmd+F selects what is already in the search field, so typing
    /// replaces the query rather than adding to it.
    #[test]
    fn cmd_f_selects_the_search_query() {
        let (ctx, mut app) = accessible_app("search-select-on-focus");
        app.open(Page::Home);
        let id = egui::Id::new("global-search");
        let press_cmd_f = || {
            vec![egui::Event::Key {
                key: egui::Key::F,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            }]
        };

        // The shortcut becomes an action in this frame; the top bar focuses
        // the field and selects the query on the next.
        accessible_frame(&ctx, &mut app, press_cmd_f());
        accessible_frame(&ctx, &mut app, vec![]);
        accessible_frame(&ctx, &mut app, vec![]);

        let range = egui::TextEdit::load_state(&ctx, id)
            .and_then(|state| state.cursor.char_range())
            .expect("the search field's cursor");
        assert_eq!(
            (range.secondary.index.0, range.primary.index.0),
            (0, 6),
            "the whole query is selected"
        );
        assert!(
            ctx.memory(|memory| memory.has_focus(id)),
            "the field keeps focus"
        );

        // A character in the frame after Cmd+F replaces the query, rather
        // than landing before the selection is made. The selection counts
        // characters, not bytes.
        for query in ["Bonobo", "Björk"] {
            app.search.query = query.into();
            let end = query.chars().count();
            let mut state = egui::TextEdit::load_state(&ctx, id).expect("the field's state");
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(
                    egui::text::CCursor::new(end),
                )));
            state.store(&ctx, id);
            accessible_frame(&ctx, &mut app, press_cmd_f());
            accessible_frame(&ctx, &mut app, vec![egui::Event::Text("a".into())]);
            assert_eq!(
                app.search.query, "a",
                "the first typed character replaces {query}"
            );
        }

        app.backend.shutdown();
    }

    #[test]
    fn the_cross_on_a_recent_search_forgets_only_that_query() {
        use egui::accesskit::{Action as AccessibleAction, Role};
        let (ctx, mut app) = accessible_app("search-history");
        app.open(Page::Search);
        // Recent searches stand in for results only while nothing is searched.
        app.search.query.clear();
        app.search.committed.clear();
        accessible_frame(&ctx, &mut app, vec![]);
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        let forget = accessible_node(&tree, "Remove ambient", Role::Button);
        accessible_frame(
            &ctx,
            &mut app,
            vec![accessible_action(forget, AccessibleAction::Click, None)],
        );
        assert_eq!(app.settings.search_history, ["Khruangbin", "immunity"]);
        assert!(
            app.search.committed.is_empty(),
            "the cross must forget a query without running it"
        );
        app.backend.shutdown();
    }

    #[test]
    fn song_top_result_artist_name_opens_the_available_profile_or_the_album() {
        for artist_id in [Some("artist-ween"), None] {
            let (ctx, mut app) = accessible_app("top-result-song-artist");
            let mut item = songs().0[0].clone();
            let album_id = item.album.as_ref().unwrap().id.clone();
            item.artists = vec![ArtistRef {
                id: artist_id.map(str::to_string),
                name: "Ween".into(),
                uri: artist_id.map(artist_uri),
            }];
            app.search.results = Loadable::Loaded(SearchResults {
                tracks: Some(page(vec![item])),
                ..Default::default()
            });
            view_frame(&ctx, &mut app, vec![], crate::ui::search::show);
            let text = view_frame(&ctx, &mut app, vec![], crate::ui::search::show);
            let songs_left = text
                .iter()
                .filter(|(text, _)| text == "Songs")
                .max_by(|(_, left), (_, right)| left.left().total_cmp(&right.left()))
                .expect("songs heading")
                .1
                .left();
            let artist = text
                .iter()
                .find(|(text, rect)| text == "Ween" && rect.left() < songs_left)
                .expect("top result artist name");
            app.actions.clear();
            view_frame(
                &ctx,
                &mut app,
                pointer_click(
                    egui::pos2(artist.1.right() - 4.0, artist.1.center().y),
                    egui::PointerButton::Primary,
                ),
                crate::ui::search::show,
            );
            if artist_id.is_some() {
                assert!(
                    matches!(app.actions.as_slice(), [Action::Open(Page::Artist(id))] if id == "artist-ween")
                );
            } else {
                assert!(
                    matches!(app.actions.as_slice(), [Action::Open(Page::Album(id))] if id == &album_id)
                );
            }
            app.backend.shutdown();
        }
    }

    #[test]
    fn home_cards_open_item_menus() {
        let (ctx, mut app) = accessible_app("home-card-menu");
        let title = songs().0[1].name.clone();
        view_frame(&ctx, &mut app, vec![], crate::ui::home::show);
        let text = view_frame(&ctx, &mut app, vec![], crate::ui::home::show);
        let below = text
            .iter()
            .find(|(text, _)| text == "Recently played")
            .expect("recent section")
            .1
            .bottom();
        let pos = text
            .iter()
            .find(|(text, rect)| text == &title && rect.top() >= below)
            .expect("recent card")
            .1
            .center();
        app.actions.clear();
        view_frame(
            &ctx,
            &mut app,
            pointer_click(pos, egui::PointerButton::Secondary),
            crate::ui::home::show,
        );
        let text = view_frame(&ctx, &mut app, vec![], crate::ui::home::show);
        assert!(app.actions.is_empty(), "right-clicking must not play");
        assert!(text.iter().any(|(text, _)| text == "Add to queue"));
        app.backend.shutdown();
    }

    #[test]
    fn playlist_filter_preserves_edit_permissions_and_keyboard_selection() {
        use egui::accesskit::Role;
        let (ctx, mut app) = accessible_app("playlist-filter");
        let owner = app.user_id().expect("demo user").to_string();
        let make = |id: &str, name: &str, owned: bool, collaborative| Playlist {
            id: id.into(),
            uri: format!("sonic:playlist:{id}"),
            name: name.into(),
            owner: Owner {
                id: Some(if owned {
                    owner.clone()
                } else {
                    "another-user".into()
                }),
                ..Default::default()
            },
            collaborative,
            ..Default::default()
        };
        app.library.playlists = Loadable::Loaded(vec![
            make("readonly", "Night locked", false, false),
            make("owned", "Night drive", true, false),
            make("shared", "Night together", false, true),
            make("day", "Daylight", true, false),
        ]);
        let selected = vec![(track_uri("trk0"), "First song".into())];
        let mut query = String::new();
        let draw = |app: &mut App, query: &mut String, focus: bool, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(760.0, 620.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let field =
                        crate::ui::widgets::playlist_picker(ui, app, &selected, query, None);
                    if focus {
                        field.request_focus();
                    }
                },
            );
            output.textures_delta.clear();
            output
        };
        draw(&mut app, &mut query, true, vec![]);
        let output = draw(
            &mut app,
            &mut query,
            false,
            vec![egui::Event::Text("  NiGhT  ".into())],
        );
        assert_eq!(query, "  NiGhT  ");
        let tree = output.platform_output.accesskit_update.unwrap();
        for name in ["Night locked", "Daylight"] {
            assert!(
                !tree
                    .nodes
                    .iter()
                    .any(|(_, node)| node.label() == Some(name)),
                "{name} must not be offered"
            );
        }
        let owned = accessible_node(&tree, "Night drive", Role::Button);
        accessible_node(&tree, "Night together", Role::Button);
        let mut reached = false;
        for _ in 0..6 {
            let output = draw(
                &mut app,
                &mut query,
                false,
                vec![keyboard(egui::Key::Tab, egui::Modifiers::NONE)],
            );
            if output.platform_output.accesskit_update.unwrap().focus == owned {
                reached = true;
                break;
            }
        }
        assert!(reached, "Tab must reach the filtered playlist");
        app.actions.clear();
        draw(
            &mut app,
            &mut query,
            false,
            vec![keyboard(egui::Key::Enter, egui::Modifiers::NONE)],
        );
        assert!(
            matches!(app.actions.as_slice(), [Action::AddToPlaylist { playlist_id, uris, .. }] if playlist_id == "owned" && uris == &[track_uri("trk0")])
        );
        app.backend.shutdown();
    }

    #[test]
    fn playlist_filter_arrows_choose_a_match_before_enter() {
        let (ctx, mut app) = accessible_app("playlist-filter-arrows");
        let songs = [(track_uri("trk0"), "First song".to_string())];
        let mut query = String::new();
        let draw = |app: &mut App, query: &mut String, focus, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(760.0, 620.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let field = crate::ui::widgets::playlist_picker(ui, app, &songs, query, None);
                    if focus {
                        field.request_focus();
                    }
                },
            );
            output.textures_delta.clear();
        };
        draw(&mut app, &mut query, true, vec![]);
        draw(
            &mut app,
            &mut query,
            false,
            vec![egui::Event::Text("night".into())],
        );
        draw(&mut app, &mut query, false, vec![]);
        draw(
            &mut app,
            &mut query,
            false,
            vec![keyboard(egui::Key::ArrowDown, egui::Modifiers::NONE)],
        );
        draw(
            &mut app,
            &mut query,
            false,
            vec![keyboard(egui::Key::Enter, egui::Modifiers::NONE)],
        );
        assert_eq!(query, "night");
        assert!(
            matches!(app.actions.as_slice(), [Action::AddToPlaylist { playlist_name, .. }] if playlist_name == "Berlin nights"),
            "{:?}",
            app.actions
        );
        app.backend.shutdown();
    }

    /// Two playlists of the demo user's, for the heart's checklist.
    fn checklist_playlists(app: &mut App) {
        let owner = app.user_id().expect("demo user").to_string();
        let make = |id: &str, name: &str| Playlist {
            id: id.into(),
            uri: playlist_uri(id),
            name: name.into(),
            owner: Owner {
                id: Some(owner.clone()),
                ..Default::default()
            },
            ..Default::default()
        };
        app.library.playlists = Loadable::Loaded(vec![
            make("drive", "Night drive"),
            make("day", "Daylight"),
            make("road", "Road trip"),
        ]);
    }

    fn accessible_checked(tree: &egui::accesskit::TreeUpdate, name: &str) -> bool {
        let id = accessible_node(tree, name, egui::accesskit::Role::CheckBox);
        let node = &tree.nodes.iter().find(|(node, _)| *node == id).unwrap().1;
        node.toggled() == Some(egui::accesskit::Toggled::True)
    }

    /// In the heart's checklist a click checks a playlist instead of adding
    /// to it, a playlist holding the song starts checked, one whose rows
    /// are not all held is marked as unknown rather than lacking the song,
    /// and Done adds to the newly checked and takes the song out of the
    /// unchecked. What Done did shows the next time the list opens.
    #[test]
    fn the_heart_checklist_adds_and_removes_only_on_done() {
        use crate::ui::widgets::{Mark, PlaylistChecks};
        use egui::accesskit::{Action as AccessibleAction, Role};

        let (ctx, mut app) = accessible_app("playlist-checklist");
        checklist_playlists(&mut app);
        let uri = track_uri("trk0");
        let row = PlaylistItem {
            item: Some(PlayableItem::Track(Track {
                uri: uri.clone(),
                ..Default::default()
            })),
            ..Default::default()
        };
        // Daylight's first rows hold the song, though more are to come.
        let mut day = PlaylistPage::default();
        day.items.items.push(row);
        day.items.loaded_once = true;
        day.items.next_offset = Some(100);
        app.playlist_pages.insert("day".into(), day);
        // Road trip is read in full and lacks it.
        let mut road = PlaylistPage::default();
        road.items.set_cached(Vec::new());
        app.playlist_pages.insert("road".into(), road);

        let songs = [(uri.clone(), "First song".to_string())];
        let mut checks = PlaylistChecks::new(&app, &uri);
        assert_eq!(checks.mark("drive"), Mark::Unknown, "never read");
        assert_eq!(checks.mark("road"), Mark::Unchecked, "all rows read");
        let mut query = String::new();
        let mut draw = |app: &mut App, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(760.0, 620.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    crate::ui::widgets::playlist_picker(
                        ui,
                        app,
                        &songs,
                        &mut query,
                        Some(&mut checks),
                    );
                },
            );
            output.textures_delta.clear();
            output.platform_output.accesskit_update.unwrap()
        };
        let tree = draw(&mut app, vec![]);
        assert!(accessible_checked(&tree, "Liked Songs"));
        assert!(accessible_checked(&tree, "Daylight"), "it holds the song");
        assert!(!accessible_checked(&tree, "Night drive"));
        assert!(!accessible_checked(&tree, "Road trip"));

        for name in ["Night drive", "Daylight"] {
            let row = accessible_node(&tree, name, Role::CheckBox);
            draw(
                &mut app,
                vec![accessible_action(row, AccessibleAction::Click, None)],
            );
        }
        let tree = draw(&mut app, vec![]);
        assert!(accessible_checked(&tree, "Night drive"));
        assert!(!accessible_checked(&tree, "Daylight"));
        assert!(app.actions.is_empty(), "nothing changes before Done");

        let changes = checks.changes(&app);
        assert!(
            matches!(
                &changes,
                Some(Action::UpdatePlaylists { uri: changed, add, remove })
                    if *changed == uri
                        && add == &[("drive".to_string(), "Night drive".to_string())]
                        && remove == &["day"]
            ),
            "{changes:?}"
        );

        app.apply(changes.unwrap(), &ctx);
        let reopened = PlaylistChecks::new(&app, &uri);
        assert_eq!(reopened.mark("drive"), Mark::Checked, "added at once");
        assert_eq!(reopened.mark("day"), Mark::Unchecked, "removed at once");
        app.backend.shutdown();
    }

    /// The player bar's heart applies its checks on Done, and a click
    /// outside drops them unapplied.
    #[test]
    fn the_hearts_done_applies_its_checks_and_a_click_outside_drops_them() {
        use crate::backend::ApiRequest;
        use egui::accesskit::{Action as AccessibleAction, Role};

        let (ctx, mut app) = accessible_app("heart-checklist-done");
        checklist_playlists(&mut app);
        let click = |app: &mut App, label: &str, role: Role| {
            let tree = accessible_frame(&ctx, app, vec![]);
            let node = accessible_node(&tree, label, role);
            accessible_frame(
                &ctx,
                app,
                vec![accessible_action(node, AccessibleAction::Click, None)],
            );
            // A menu's first frame only measures it.
            accessible_frame(&ctx, app, vec![]);
        };
        // Neither playlist was read, so both are checks to make.
        let check_both = |app: &mut App| {
            click(app, "Add to playlist", Role::Button);
            click(app, "Night drive", Role::CheckBox);
            click(app, "Daylight", Role::CheckBox);
        };
        let added = |app: &App| -> Vec<String> {
            app.backend
                .asked_api()
                .into_iter()
                .filter_map(|request| match request {
                    ApiRequest::AddToPlaylist { playlist_id, .. } => Some(playlist_id),
                    _ => None,
                })
                .collect()
        };
        accessible_frame(&ctx, &mut app, vec![]);
        let now = app.now_playing().unwrap().uri;
        assert_eq!(app.is_saved(&now), Some(true));
        app.backend.asked_api();

        check_both(&mut app);
        // The margin at the bar's left edge, beside the cover.
        let outside = egui::pos2(6.0, 796.0);
        accessible_frame(
            &ctx,
            &mut app,
            pointer_click(outside, egui::PointerButton::Primary),
        );
        accessible_frame(&ctx, &mut app, vec![]);
        assert!(added(&app).is_empty(), "a click outside changes nothing");

        // Kept checks would uncheck both here, and Done would add nothing.
        check_both(&mut app);
        click(&mut app, "Done", Role::Button);
        assert_eq!(added(&app), ["drive", "day"]);
        assert_eq!(app.is_saved(&now), Some(true), "it stays liked");

        click(&mut app, "Add to playlist", Role::Button);
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        assert!(accessible_checked(&tree, "Night drive"), "shown at once");
        assert!(accessible_checked(&tree, "Daylight"));
        assert!(!accessible_checked(&tree, "Road trip"));
        app.backend.shutdown();
    }

    /// Opening the heart's checklist looks for the song in the playlists not
    /// read yet, once, and the open list checks one that turns out to hold it.
    #[test]
    fn the_open_heart_checklist_checks_a_playlist_found_to_hold_the_song() {
        use crate::backend::ApiRequest;
        use egui::accesskit::{Action as AccessibleAction, Role};

        let (ctx, mut app) = accessible_app("heart-checklist-look");
        checklist_playlists(&mut app);
        let click = |app: &mut App, label: &str, role: Role| {
            let tree = accessible_frame(&ctx, app, vec![]);
            let node = accessible_node(&tree, label, role);
            accessible_frame(
                &ctx,
                app,
                vec![accessible_action(node, AccessibleAction::Click, None)],
            );
            // A menu's first frame only measures it.
            accessible_frame(&ctx, app, vec![]);
        };
        accessible_frame(&ctx, &mut app, vec![]);
        app.backend.asked_api();
        click(&mut app, "Add to playlist", Role::Button);
        accessible_frame(&ctx, &mut app, vec![]);
        let looked: Vec<(String, String)> = app
            .backend
            .asked_api()
            .into_iter()
            .filter_map(|request| match request {
                ApiRequest::PlaylistHolds { id, uri } => Some((id, uri)),
                _ => None,
            })
            .collect();
        let now = app.now_playing().unwrap().uri;
        let expected = ["drive", "day", "road"].map(|id| (id.to_string(), now.clone()));
        assert_eq!(looked, expected);

        let mut road = PlaylistPage::default();
        road.items.items = playlist_rows(vec![Track {
            uri: now.clone(),
            ..Default::default()
        }]);
        app.playlist_pages.insert("road".into(), road);
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        assert!(accessible_checked(&tree, "Road trip"), "known meanwhile");
        assert!(!accessible_checked(&tree, "Night drive"));
        assert!(!accessible_checked(&tree, "Daylight"));

        click(&mut app, "Road trip", Role::CheckBox);
        click(&mut app, "Done", Role::Button);
        let removed = app.backend.asked_api().into_iter().any(|request| {
            matches!(request, ApiRequest::RemoveFromPlaylist { playlist_id, .. } if playlist_id == "road")
        });
        assert!(removed, "it can be taken out of a playlist never opened");
        app.backend.shutdown();
    }

    /// The selection menu offers Play next, which asks for the picked songs
    /// in the order shown, a repeated one as often as it was picked.
    #[test]
    fn the_selection_menu_plays_the_picked_songs_next() {
        use egui::accesskit::{Action as Accessible, Role};
        let (ctx, mut app) = accessible_app("selection-play-next");
        app.backend.set_offline(true);
        let songs = vec![
            song(&track_uri("trk1"), "Second song"),
            song(&track_uri("trk0"), "First song"),
            song(&track_uri("trk1"), "Second song"),
        ];
        let draw = |app: &mut App, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(760.0, 620.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| crate::ui::widgets::picked_menu(ui, app, &songs, &[], None),
            );
            output.textures_delta.clear();
            output.platform_output.accesskit_update.unwrap()
        };
        let tree = draw(&mut app, vec![]);
        let next = accessible_node(&tree, "Play next", Role::Button);
        draw(
            &mut app,
            vec![accessible_action(next, Accessible::Click, None)],
        );
        let picked: Vec<String> = songs.iter().map(|item| item.uri().to_string()).collect();
        assert!(
            matches!(app.actions.as_slice(), [Action::PlayNext { items }]
                if items.iter().map(|item| item.uri()).eq(picked.iter().map(String::as_str))),
            "{:?}",
            app.actions
        );
        app.backend.shutdown();
    }

    /// One frame of `item`'s menu, drawn on its own.
    fn song_menu_frame(
        ctx: &egui::Context,
        app: &mut App,
        item: &PlayableItem,
        events: Vec<egui::Event>,
    ) -> egui::accesskit::TreeUpdate {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(760.0, 620.0),
                )),
                events,
                ..Default::default()
            },
            |ui| crate::ui::widgets::item_menu(ui, app, item, None, None),
        );
        output.textures_delta.clear();
        output.platform_output.accesskit_update.unwrap()
    }

    /// What the sleep timer's entry says in `item`'s menu, if it has one.
    fn sleep_timer_entry(tree: &egui::accesskit::TreeUpdate) -> Option<&str> {
        tree.nodes
            .iter()
            .filter_map(|(_, node)| node.label())
            .find(|label| label.starts_with("Sleep timer"))
    }

    /// `item`'s menu with the sleep timer's choices open.
    fn sleep_timer_choices(
        ctx: &egui::Context,
        app: &mut App,
        item: &PlayableItem,
    ) -> egui::accesskit::TreeUpdate {
        use egui::accesskit::{Action, Role};
        let tree = song_menu_frame(ctx, app, item, vec![]);
        let label = sleep_timer_entry(&tree)
            .expect("the sleep timer")
            .to_owned();
        let entry = accessible_node(&tree, &label, Role::Button);
        let click = accessible_action(entry, Action::Click, None);
        song_menu_frame(ctx, app, item, vec![click]);
        song_menu_frame(ctx, app, item, vec![]);
        song_menu_frame(ctx, app, item, vec![])
    }

    /// The sleep timer pauses what is playing, so that song's menu has it
    /// and no other does. Each choice goes to the engine, and what the menu
    /// shows is what the engine then says.
    #[test]
    fn only_the_playing_songs_menu_sets_the_sleep_timer() {
        use crate::engine::{PlayerCommand, SleepTimer};
        use egui::accesskit::{Action as Accessible, Role};
        use std::time::Duration;
        let (ctx, mut app) = accessible_app("sleep-timer-menu");
        app.backend.set_offline(true);
        let playing = app.now_playing_item().expect("the player bar's song");
        let other = song(&track_uri("trk5"), "Another song");
        let shown = |app: &mut App, item: &PlayableItem| {
            let tree = song_menu_frame(&ctx, app, item, vec![]);
            sleep_timer_entry(&tree).map(str::to_owned)
        };
        let choose = |app: &mut App, choice: &str| {
            let tree = sleep_timer_choices(&ctx, app, &playing);
            let choice = accessible_node(&tree, choice, Role::Button);
            let click = accessible_action(choice, Accessible::Click, None);
            song_menu_frame(&ctx, app, &playing, vec![click]);
            for action in std::mem::take(&mut app.actions) {
                app.apply(action, &ctx);
            }
            app.backend.asked()
        };
        let song_end = Some(SleepTimer::SongEnd);
        assert_eq!(shown(&mut app, &playing).as_deref(), Some("Sleep timer"));
        assert_eq!(shown(&mut app, &other), None);
        assert_eq!(
            choose(&mut app, "End of song"),
            [PlayerCommand::Sleep(song_end)]
        );
        assert_eq!(
            shown(&mut app, &playing).as_deref(),
            Some("Sleep timer"),
            "nothing is guessed at"
        );

        app.local.sleep = song_end;
        assert_eq!(
            shown(&mut app, &playing).as_deref(),
            Some("Sleep timer: End of song")
        );
        assert_eq!(shown(&mut app, &other), None);
        assert_eq!(
            choose(&mut app, "Cancel timer"),
            [PlayerCommand::Sleep(None)]
        );

        let asked = choose(&mut app, "45 min");
        let [PlayerCommand::Sleep(Some(SleepTimer::At(end)))] = asked[..] else {
            panic!("a countdown was asked for, not {asked:?}");
        };
        let left = end.saturating_duration_since(Instant::now());
        assert!(left > Duration::from_secs(44 * 60) && left <= Duration::from_secs(45 * 60));
        app.local.sleep = Some(SleepTimer::At(end));
        let running = shown(&mut app, &playing).expect("the timer that runs");
        assert!(
            running == "Sleep timer: 45:00" || running.starts_with("Sleep timer: 44:"),
            "{running}"
        );
        app.backend.shutdown();
    }

    /// The menu offers only what the engine can do: no end of a song that it
    /// has not begun, no timer before it is there, and nothing to cancel
    /// while none runs.
    #[test]
    fn the_sleep_timer_offers_what_the_engine_can_do() {
        use egui::accesskit::Role;
        let (ctx, mut app) = accessible_app("sleep-timer-choices");
        app.backend.set_offline(true);
        let playing = app.now_playing_item().expect("the player bar's song");
        let offers = |app: &mut App| {
            let tree = sleep_timer_choices(&ctx, app, &playing);
            // Closed again, for the next look to open.
            sleep_timer_choices(&ctx, app, &playing);
            let cancels = tree
                .nodes
                .iter()
                .any(|(_, node)| node.label() == Some("Cancel timer"));
            assert!(!cancels);
            ["5 min", "60 min", "End of song"].map(|choice| {
                let id = accessible_node(&tree, choice, Role::Button);
                let (_, node) = tree.nodes.iter().find(|(node, _)| *node == id).unwrap();
                // An entry fills its menu, which left to itself is 600 wide.
                let width = node.bounds().expect("a choice on screen").width();
                assert!((width - 200.0).abs() < 1.0, "{width} wide");
                !node.is_disabled()
            })
        };
        assert_eq!(offers(&mut app), [true, true, true]);

        // The song of the last session, before anything plays.
        app.resume_track = Some(playing.uri().to_owned());
        app.local = LocalState {
            connected: true,
            ..LocalState::default()
        };
        assert!(app.now_playing().is_some_and(|now| now.resuming));
        assert_eq!(offers(&mut app), [true, true, false]);
        app.local.connected = false;
        assert_eq!(offers(&mut app), [false, false, false]);
        app.backend.shutdown();
    }

    /// The time left counts down in an open menu, a frame a second. With no
    /// menu open, a timer leaves an idle window asleep.
    #[test]
    fn a_sleep_timer_redraws_only_an_open_menu() {
        use crate::engine::SleepTimer;
        use std::time::Duration;
        let (ctx, mut app) = accessible_app("sleep-timer-redraw");
        app.backend.set_offline(true);
        app.local.playback = Playback::Paused;
        let size = egui::vec2(1280.0, 800.0);
        let without = settled_delay(&ctx, &mut app, size);
        let end = Instant::now() + Duration::from_secs(590);
        app.local.sleep = Some(SleepTimer::At(end));
        let asleep = settled_delay(&ctx, &mut app, size);
        assert_eq!(asleep, without, "it draws no frames of its own");
        assert!(asleep > Duration::from_secs(2), "{asleep:?}");

        let frame = |app: &mut App, events| {
            view_frame_sized(&ctx, app, events, |app, ui| app.frame_ui(ui), size)
        };
        let title = app.now_playing().unwrap().title;
        let text = frame(&mut app, vec![]);
        let titles = text.iter().filter(|(text, _)| *text == title);
        let lowest = titles.max_by(|(_, a), (_, b)| a.top().total_cmp(&b.top()));
        let at = lowest.expect("the player bar's title").1.center();
        frame(&mut app, pointer_click(at, egui::PointerButton::Secondary));
        frame(&mut app, vec![]);
        let text = frame(&mut app, vec![]);
        let shown = |(text, _): &(String, _)| text.starts_with("Sleep timer: 9:");
        assert!(text.iter().any(shown), "the player bar's menu is open");
        let counting = settled_delay(&ctx, &mut app, size);
        assert!(
            counting > Duration::ZERO && counting <= Duration::from_millis(1_020),
            "the next second is drawn when it begins, not in {counting:?}"
        );
        app.backend.shutdown();
    }

    /// Home's tiles follow what was played from, newest first, each once,
    /// and the Library's playlists fill what that leaves; before anything
    /// is played, they are Liked Songs and the Library's first playlists.
    #[test]
    fn quick_access_tiles_follow_what_was_played() {
        let (_ctx, mut app) = accessible_app("recent-tiles");
        let pages = |app: &App| -> Vec<Page> {
            crate::ui::home::quick_access_tiles(app)
                .into_iter()
                .map(|tile| tile.page)
                .collect()
        };
        app.recent_contexts = vec![
            playlist_uri("pl1"),
            playlist_uri("gone"),
            album_uri("alb2"),
            crate::api::subsonic::convert::COLLECTION_URI.to_string(),
            playlist_uri("pl4"),
            album_uri("alb0"),
            playlist_uri("pl1"),
        ];
        let tiles = pages(&app);
        assert_eq!(tiles.len(), 8);
        assert_eq!(
            tiles[..5],
            [
                Page::Playlist("pl1".into()),
                Page::Album("alb2".into()),
                Page::LikedSongs,
                Page::Playlist("pl4".into()),
                Page::Album("alb0".into()),
            ],
            "newest first, each once, and a playlist no list knows passed over"
        );
        let unique: std::collections::HashSet<_> = tiles.iter().collect();
        assert_eq!(unique.len(), tiles.len());
        let library: Vec<Page> = app
            .library
            .playlists
            .get()
            .unwrap()
            .iter()
            .map(|playlist| Page::Playlist(playlist.id.clone()))
            .filter(|page| !tiles[..5].contains(page))
            .take(3)
            .collect();
        assert_eq!(tiles[5..], library[..], "the Library fills the rest");

        app.recent_contexts.clear();
        let tiles = pages(&app);
        assert_eq!(
            tiles[0],
            Page::LikedSongs,
            "the Library until something plays"
        );
        let first = app.library.playlists.get().unwrap()[0].id.clone();
        assert_eq!(tiles[1], Page::Playlist(first));
        app.backend.shutdown();
    }

    /// Surfaces set in any order never leave both side panels open: the
    /// queue wins, and in full-screen lyrics it is the queue column.
    #[cfg(feature = "demo")]
    #[test]
    fn demo_surfaces_keep_a_single_panel() {
        for (index, show) in [
            "lyrics,queue",
            "queue,lyrics",
            "lyrics-fullscreen,queue",
            "queue,lyrics-fullscreen",
        ]
        .into_iter()
        .enumerate()
        {
            let (_ctx, mut app) = accessible_app(&format!("single-panel-{index}"));
            apply_flags(&mut app, None, Some(show));
            assert!(
                !(app.show_queue_panel && app.show_lyrics_panel),
                "{show} leaves both panels open"
            );
            assert!(app.show_queue_panel, "{show} keeps the queue");
            app.backend.shutdown();
        }
    }

    /// The rolled-up player keeps the real analyser and its repaint cadence
    /// inside the skin's tiny display.
    #[cfg(feature = "demo")]
    #[test]
    fn the_collapsed_winamp_visualizer_draws_and_repaints_only_while_moving() {
        use crate::settings::VisMode;
        let (ctx, mut app) = accessible_app("winamp-shade-vis");
        app.backend.set_offline(true);
        apply_flags(&mut app, None, Some("winamp-bars,shade"));
        let mut frame = 0;
        let mut draw = |app: &mut App| {
            frame += 1;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    time: Some(f64::from(frame) / 60.0),
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(550.0, 28.0),
                    )),
                    ..Default::default()
                },
                |ui| crate::ui::winamp::show(app, ui),
            );
            output.textures_delta.clear();
            output
        };
        let display = egui::Rect::from_min_size(egui::pos2(158.0, 10.0), egui::vec2(76.0, 10.0));
        let pixels = |output: &egui::FullOutput| {
            output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect)
                        if display.contains_rect(rect.rect) && rect.rect != display =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let wants_frames = |output: &egui::FullOutput| {
            output.viewport_output[&egui::ViewportId::ROOT].repaint_delay
                < std::time::Duration::from_millis(100)
        };
        draw(&mut app);
        let bars = draw(&mut app);
        assert!(!pixels(&bars).is_empty(), "local sound draws compact bars");
        assert!(
            wants_frames(&bars),
            "shade mode must keep the animation cadence"
        );
        assert!(!app.winamp.analyser.settled());

        // A loading/live item can have no seek duration. That early return
        // must still report that the visualiser is moving.
        app.local.track.as_mut().unwrap().duration_ms = 0;
        assert!(wants_frames(&draw(&mut app)));

        app.settings.vis = VisMode::Scope;
        let wave = draw(&mut app);
        assert_ne!(pixels(&wave), pixels(&bars));
        assert!(wants_frames(&wave));
        assert!(
            pixels(&wave)
                .iter()
                .any(|rect| rect.top() != pixels(&wave)[0].top())
        );

        app.local.playback = Playback::Paused;
        draw(&mut app);
        let paused = draw(&mut app);
        let flat = pixels(&paused);
        assert!(!flat.is_empty());
        assert!(flat.iter().all(|rect| rect.top() == flat[0].top()));
        assert!(
            !wants_frames(&paused),
            "a paused scope needs no animation frames"
        );

        app.settings.vis = VisMode::Off;
        draw(&mut app);
        let off = draw(&mut app);
        assert!(pixels(&off).is_empty());
        assert!(!wants_frames(&off));

        app.backend.shutdown();
    }

    /// A play waiting for the engine has the pause button in the player bar,
    /// where a spinner used to take its place, and Pause cancels it.
    #[cfg(feature = "demo")]
    #[test]
    fn the_player_bar_offers_pause_while_a_play_waits() {
        use egui::accesskit::{Action as AccessibleAction, Role};
        let (ctx, mut app) = accessible_app("player-bar-held-play");
        app.backend.set_offline(true);
        apply_flags(&mut app, None, Some("resume"));
        let press = |app: &mut App, label: &str| {
            listeners_frame(&ctx, app, 1280.0, vec![]);
            let tree = listeners_frame(&ctx, app, 1280.0, vec![]);
            let button = accessible_node(&tree, label, Role::Button);
            let click = accessible_action(button, AccessibleAction::Click, None);
            listeners_frame(&ctx, app, 1280.0, vec![click]);
        };
        press(&mut app, "Play");
        assert!(app.play_held(), "it waits for the engine");
        press(&mut app, "Pause");
        assert!(!app.play_held(), "and Pause cancels it");
        press(&mut app, "Play");
        assert!(app.play_held());
        app.backend.shutdown();
    }

    /// The mini player's Play starts a playing song over. A play that still
    /// waits for the engine is starting already: another press leaves it, and
    /// the place it resumes from, alone.
    #[cfg(feature = "demo")]
    #[test]
    fn the_mini_players_play_leaves_a_waiting_play_alone() {
        use crate::skin::layout;
        let (ctx, mut app) = accessible_app("winamp-held-play");
        app.backend.set_offline(true);
        apply_flags(&mut app, None, Some("resume,winamp,shade"));
        let place = app.resume_position_ms;
        assert!(place > 0);
        let press = |app: &mut App, area: layout::Area| {
            // The demo wears its skin at twice the size.
            let at = egui::pos2(
                (area.x * 2 + area.width) as f32,
                (area.y * 2 + area.height) as f32,
            );
            let mut frames = vec![vec![], vec![egui::Event::PointerMoved(at)]];
            frames.extend([true, false].map(|pressed| {
                vec![egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }]
            }));
            frames.push(vec![egui::Event::PointerGone]);
            for events in frames {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(550.0, 28.0),
                    )),
                    time: Some(ctx.input(|input| input.time) + 0.1),
                    events,
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| app.frame_ui(ui));
                output.textures_delta.clear();
            }
        };
        press(&mut app, layout::SHADE_PLAY);
        assert!(app.play_held());
        press(&mut app, layout::SHADE_PLAY);
        assert!(app.play_held());
        assert_eq!(app.resume_position_ms, place);
        press(&mut app, layout::SHADE_PAUSE);
        assert!(!app.play_held(), "Pause cancels it here too");
        app.backend.shutdown();
    }

    /// How long a window rests between frames, where `frame` draws one and
    /// answers how long it asks to wait for the next. The first ones settle
    /// start-up work that asks for frames of its own. After those, a cover
    /// that has loaded or a thread that reports in still asks for one at
    /// once, however late a slow machine gets to it, so that one is drawn
    /// too. A window that never rests answers zero.
    fn settled(mut frame: impl FnMut() -> std::time::Duration) -> std::time::Duration {
        let mut delay = std::time::Duration::ZERO;
        for _ in 0..4 {
            delay = frame();
        }
        let start = Instant::now();
        while delay.is_zero() && start.elapsed() < std::time::Duration::from_secs(5) {
            delay = frame();
        }
        delay
    }

    /// Draws a window of `size` a second on from its last frame, so an easing
    /// is over by then, and answers how long it asks to wait for the next.
    fn next_frame_in(ctx: &egui::Context, app: &mut App, size: egui::Vec2) -> std::time::Duration {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            time: Some(ctx.input(|input| input.time) + 1.0),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| app.frame_ui(ui));
        output.textures_delta.clear();
        output.viewport_output[&egui::ViewportId::ROOT].repaint_delay
    }

    /// How long a window of `size` rests between frames.
    fn settled_delay(ctx: &egui::Context, app: &mut App, size: egui::Vec2) -> std::time::Duration {
        settled(|| next_frame_in(ctx, app, size))
    }

    /// A notice too long for the mini player's marquee moves through it
    /// with no song loaded, as a song's name does, until the notice leaves.
    #[cfg(feature = "demo")]
    #[test]
    fn a_long_notice_moves_through_the_mini_players_marquee() {
        let (ctx, mut app) = accessible_app("winamp-notice");
        app.backend.set_offline(true);
        apply_flags(&mut app, None, Some("winamp"));
        app.local.track = None;
        app.resume_track = None;
        assert!(app.now_playing().is_none());
        let size = crate::ui::winamp::initial_size(&app.settings, &app.winamp.skin);
        app.toast("Downloading MilkDrop preset packs, which takes a while");
        let moving = settled_delay(&ctx, &mut app, size);
        assert!(
            moving <= std::time::Duration::from_millis(250),
            "the marquee moves a character every 220 ms, not when the notice \
             leaves: asked for {moving:?}"
        );
        app.backend.shutdown();
    }

    /// Between its fades a toast leaves the window asleep, and while it
    /// fades it draws at the visualizers' frame rate.
    #[test]
    fn a_toast_draws_frames_only_while_it_fades() {
        use std::time::{Duration, Instant};
        let (ctx, mut app) = unpopulated_app("toast-frames");
        app.backend.set_offline(true);
        app.auth = AuthStatus::SignedOut;
        let mut delay_at = |age: f32| {
            app.toasts.clear();
            app.toast("Added to queue");
            settled(|| {
                // However long the frame before took.
                app.toasts[0].created = Instant::now() - Duration::from_secs_f32(age);
                next_frame_in(&ctx, &mut app, egui::vec2(1280.0, 800.0))
            })
        };
        let held = delay_at(1.0);
        assert!(held > Duration::from_secs(1), "between its fades: {held:?}");
        let fading = delay_at(2.9);
        assert!(
            fading <= Duration::from_millis(20),
            "fading at 60 frames a second: {fading:?}"
        );
        app.backend.shutdown();
    }

    #[cfg(feature = "demo")]
    #[test]
    fn clicking_the_collapsed_visualizer_cycles_without_unshading_or_seeking() {
        use crate::settings::VisMode;
        let (ctx, mut app) = accessible_app("winamp-shade-vis-click");
        app.backend.set_offline(true);
        apply_flags(&mut app, None, Some("winamp-bars,shade"));
        let draw = |app: &mut App, events: Vec<egui::Event>| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        crate::ui::winamp::initial_size(&app.settings, &app.winamp.skin),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| crate::ui::winamp::show(app, ui),
            );
            output.textures_delta.clear();
        };
        // The hit target scales with the skin, and remains active when off.
        for scale in 1..=4 {
            app.settings.skin_scale = Some(scale);
            for mode in [VisMode::Bars, VisMode::Scope, VisMode::Off] {
                app.settings.vis = mode;
                draw(&mut app, Vec::new());
                draw(&mut app, Vec::new());
                app.actions.clear();
                let at = egui::pos2(98.0, 7.0) * f32::from(scale);
                draw(&mut app, pointer_click(at, egui::PointerButton::Primary));
                assert!(matches!(app.actions.as_slice(), [Action::CycleVisualiser]));
                assert!(app.settings.winamp_shaded);
                assert!(!app.winamp.time_remaining);
            }
        }
        app.backend.shutdown();
    }

    #[test]
    fn playlist_submenu_stays_open_for_a_click_in_its_filter_and_grows_back_when_cleared() {
        use egui::accesskit::{Action, Role};
        let (ctx, mut app) = accessible_app("playlist-submenu-click");
        app.backend.set_offline(true);
        let songs = vec![song(&track_uri("trk0"), "First song")];
        let draw = |app: &mut App, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(760.0, 620.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| crate::ui::widgets::picked_menu(ui, app, &songs, &[], None),
            );
            output.textures_delta.clear();
            output.platform_output.accesskit_update.unwrap()
        };
        let tree = draw(&mut app, vec![]);
        let add = accessible_node(&tree, "Add to playlist", Role::Button);
        draw(&mut app, vec![accessible_action(add, Action::Click, None)]);
        draw(&mut app, vec![]);
        let tree = draw(&mut app, vec![]);
        let field = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Filter playlists"))
            .and_then(|(_, node)| node.bounds())
            .expect("the playlist filter");
        let center = egui::pos2(
            ((field.x0 + field.x1) / 2.0) as f32,
            ((field.y0 + field.y1) / 2.0) as f32,
        );
        let height = || {
            let layer = ctx.layer_id_at(center).expect("the submenu's layer");
            ctx.memory(|memory| memory.area_rect(layer.id))
                .expect("the submenu's area")
                .height()
        };
        let full = height();

        // #when the filter field is clicked
        draw(
            &mut app,
            pointer_click(center, egui::PointerButton::Primary),
        );
        let tree = draw(&mut app, vec![]);

        // #then the submenu stays open with every playlist
        assert!(egui::Popup::is_any_open(&ctx));
        accessible_node(&tree, "Sunday morning", Role::Button);

        // #when a filter narrows the list and is then cleared
        draw(&mut app, vec![egui::Event::Text("night".into())]);
        draw(&mut app, vec![]);
        assert!(height() < full, "the filter shrinks the submenu");
        draw(
            &mut app,
            vec![keyboard(egui::Key::Backspace, egui::Modifiers::NONE); 5],
        );
        draw(&mut app, vec![]);
        draw(&mut app, vec![]);

        // #then the submenu grows back to its full height
        assert_eq!(height(), full);
        app.backend.shutdown();
    }

    fn frame_events(ctx: &egui::Context, app: &mut App, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            app.frame_ui(ui);
        });
        output.textures_delta.clear();
    }

    /// A toast is wide enough to avoid wrapping every word.
    #[test]
    fn a_toast_is_wide_enough_to_read() {
        let root =
            std::env::temp_dir().join(format!("fastsonic-toast-test-{}", std::process::id()));
        let dirs = AppDirs {
            config: root.join("config"),
            state: root.join("state"),
            cache: root.join("cache"),
        };
        let ctx = egui::Context::default();
        let waker = crate::backend::Waker::default();
        waker.attach(&ctx);
        let mut app = App::new(
            &waker,
            dirs,
            Settings::default(),
            AppOptions {
                media_controls: false,
                tray: false,
            },
        );
        app.attach(&ctx);
        populate(&mut app);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };
        // A short toast first: the toasts area remembers its size, and a
        // long toast used to inherit the narrow width and wrap inside it.
        app.toast("Saved");
        for _ in 0..2 {
            frame(&ctx, &mut app);
        }
        app.toasts.clear();
        app.toast("Wish You Were Here added to queue");
        // Two frames: an area sizes itself on its first one.
        let mut first = ctx.run_ui(input.clone(), |ui| app.frame_ui(ui));
        first.textures_delta.clear();
        let mut output = ctx.run_ui(input, |ui| app.frame_ui(ui));
        output.textures_delta.clear();

        fn widest_toast_text(shape: &egui::epaint::Shape) -> Option<f32> {
            match shape {
                egui::epaint::Shape::Text(text)
                    if text.galley.job.text.contains("Wish You Were Here") =>
                {
                    Some(text.galley.rect.width())
                }
                egui::epaint::Shape::Vec(shapes) => {
                    shapes.iter().filter_map(widest_toast_text).next()
                }
                _ => None,
            }
        }
        let width = output
            .shapes
            .iter()
            .filter_map(|clipped| widest_toast_text(&clipped.shape))
            .next()
            .expect("the toast's text is painted");
        assert!(
            width > 150.0,
            "one word per line again: the toast text is only {width}px wide"
        );
        app.backend.shutdown();
    }

    /// The shortcuts are longer than a small window is tall, so the
    /// dialog scrolls them rather than running off the bottom with the
    /// Done button somewhere past the edge of the screen.
    #[test]
    fn the_shortcuts_dialog_fits_a_small_window() {
        let root =
            std::env::temp_dir().join(format!("fastsonic-shortcuts-test-{}", std::process::id()));
        let dirs = AppDirs {
            config: root.join("config"),
            state: root.join("state"),
            cache: root.join("cache"),
        };
        let ctx = egui::Context::default();
        let waker = crate::backend::Waker::default();
        waker.attach(&ctx);
        let mut app = App::new(
            &waker,
            dirs,
            Settings::default(),
            AppOptions {
                media_controls: false,
                tray: false,
            },
        );
        app.attach(&ctx);
        populate(&mut app);
        app.dialog = Some(Dialog::Shortcuts);

        let height = 420.0;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, height),
            )),
            ..Default::default()
        };
        // Two frames: the dialog sizes itself on the first.
        let mut first = ctx.run_ui(input.clone(), |ui| app.frame_ui(ui));
        first.textures_delta.clear();
        let mut output = ctx.run_ui(input, |ui| app.frame_ui(ui));
        output.textures_delta.clear();

        let dialog = app.dialog_rect.expect("the dialog drew itself");
        let bottom = dialog.max.y;
        assert!(
            bottom <= height + 1.0,
            "the dialog runs {} pixels past the bottom of a {height}-tall window",
            bottom - height
        );
        app.backend.shutdown();
    }

    #[test]
    fn a_playlist_cover_can_be_dropped_previewed_and_undone_before_save() {
        use egui::accesskit::{Action as AccessibleAction, Role};
        #[derive(Debug)]
        struct DropImage(std::path::PathBuf);
        impl egui::DroppedFile for DropImage {
            fn path(&self) -> &std::path::Path {
                &self.0
            }
            fn bytes(&self) -> Result<Vec<u8>, String> {
                std::fs::read(&self.0).map_err(|error| error.to_string())
            }
        }

        let (ctx, mut app) = accessible_app("playlist-cover");
        let playlist = app.playlist_pages["pl1"].playlist.get().unwrap().clone();
        let open = |app: &mut App| {
            app.open_playlist_editor(Box::new(PlaylistEditor::new(&playlist)));
            accessible_frame(&ctx, app, vec![]);
            accessible_frame(&ctx, app, vec![])
        };
        let tree = open(&mut app);
        let tile = accessible_node(&tree, "Choose playlist cover", Role::Button);
        accessible_node(&tree, "Change cover…", Role::Button);
        accessible_node(&tree, "Use default", Role::Link);
        let bounds = tree
            .nodes
            .iter()
            .find(|(id, _)| *id == tile)
            .unwrap()
            .1
            .bounds()
            .unwrap();
        assert_eq!(bounds.width(), bounds.height());
        let pos = egui::pos2(
            (bounds.x0 + bounds.x1) as f32 * 0.5,
            (bounds.y0 + bounds.y1) as f32 * 0.5,
        );
        let path = app.dirs.cache.join("chosen.png");
        image::RgbImage::new(16, 8).save(&path).unwrap();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            events: vec![egui::Event::PointerMoved(pos)],
            dropped_files: vec![Arc::new(DropImage(path.clone()))],
            ..Default::default()
        };
        // Make the drop frame carry an upload even if the preview isn't ready yet.
        let _cover = ctx.load_texture("cover", egui::ColorImage::example(), Default::default());
        let mut output = ctx.run_ui(input, |ui| app.frame_ui(ui));
        output.textures_delta.clear();
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while matches!(&app.dialog, Some(Dialog::EditPlaylist(editor)) if editor.choosing) {
            assert!(Instant::now() < deadline, "waiting for a local preview");
            std::thread::sleep(std::time::Duration::from_millis(5));
            app.background_frame(&ctx);
        }
        let Some(Dialog::EditPlaylist(editor)) = &app.dialog else {
            panic!("editor closed")
        };
        let CoverChange::Upload(upload) = &editor.change else {
            panic!("no preview: {editor:?}")
        };
        assert_eq!(upload.preview.size(), [16, 8]);
        assert_eq!(&*upload.bytes, std::fs::read(&path).unwrap());
        let click = |app: &mut App, label| {
            let tree = accessible_frame(&ctx, app, vec![]);
            let link = accessible_node(&tree, label, Role::Link);
            accessible_frame(
                &ctx,
                app,
                vec![accessible_action(link, AccessibleAction::Click, None)],
            );
        };
        click(&mut app, "Undo");
        click(&mut app, "Use default");
        assert!(
            matches!(&app.dialog, Some(Dialog::EditPlaylist(editor)) if matches!(editor.change, CoverChange::UseDefault))
        );
        accessible_frame(
            &ctx,
            &mut app,
            vec![keyboard(egui::Key::Escape, egui::Modifiers::NONE)],
        );
        assert!(app.dialog.is_none());
        assert!(
            !app.backend.asked_api().iter().any(|request| matches!(
                request,
                crate::backend::ApiRequest::UpdatePlaylist { .. }
            ))
        );
        app.navidrome = false;
        let tree = open(&mut app);
        assert!(
            !tree
                .nodes
                .iter()
                .any(|(_, node)| node.label() == Some("Change cover…"))
        );
        accessible_node(&tree, "Save", Role::Button);
        app.backend.shutdown();
    }

    /// Playlist forms stay sized to their content after the shared modal
    /// area has shown a taller dialog, even on a tall window.
    #[test]
    fn playlist_dialogs_stay_compact_after_a_taller_dialog() {
        for size in [egui::vec2(1280.0, 800.0), egui::vec2(720.0, 1600.0)] {
            for edit in [false, true] {
                for busy in [false, true] {
                    let (ctx, mut app) = accessible_app("compact-playlist-dialog");
                    app.playlist_busy = busy;
                    let input = egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                        ..Default::default()
                    };
                    let run = |app: &mut App| {
                        let mut output = ctx.run_ui(input.clone(), |ui| app.frame_ui(ui));
                        output.textures_delta.clear();
                    };
                    app.dialog = Some(Dialog::Shortcuts);
                    for _ in 0..3 {
                        run(&mut app);
                    }
                    app.dialog = None;
                    run(&mut app);
                    app.dialog = Some(if edit {
                        let mut editor =
                            PlaylistEditor::new(app.playlist_pages["pl1"].playlist.get().unwrap());
                        editor.name = "Long Way Home".into();
                        editor.description = "Songs for the road".into();
                        editor.uploaded = Loadable::Loaded(true);
                        Dialog::EditPlaylist(Box::new(editor))
                    } else {
                        Dialog::CreatePlaylist {
                            name: "Road trip".into(),
                            public: false,
                            add_uris: vec![track_uri("trk1")],
                        }
                    });
                    for _ in 0..3 {
                        run(&mut app);
                    }
                    let dialog = app.dialog_rect.expect("playlist dialog");
                    let limit = if edit { 600.0 } else { 360.0 };
                    assert!(
                        dialog.height() <= limit,
                        "edit={edit}, busy={busy}, size={size:?}: {dialog:?}"
                    );
                    assert!(dialog.top() >= 0.0 && dialog.bottom() <= size.y);
                    app.backend.shutdown();
                }
            }
        }
    }

    /// Rule: the interface zoom control puts minus on the left and plus
    /// on the right. The setting row's control is right-to-left, which
    /// used to reverse the two buttons.
    #[test]
    fn interface_zoom_puts_minus_on_the_left() {
        let root =
            std::env::temp_dir().join(format!("fastsonic-zoom-order-test-{}", std::process::id()));
        let dirs = AppDirs {
            config: root.join("config"),
            state: root.join("state"),
            cache: root.join("cache"),
        };
        let ctx = egui::Context::default();
        let waker = crate::backend::Waker::default();
        waker.attach(&ctx);
        let mut app = App::new(
            &waker,
            dirs,
            Settings::default(),
            AppOptions {
                media_controls: false,
                tray: false,
            },
        );
        app.attach(&ctx);
        populate(&mut app);
        app.settings.zoom = 1.0;
        app.open(Page::Settings);

        let mut placed: Vec<(String, f32, f32)> = Vec::new();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 4000.0),
            )),
            ..Default::default()
        };
        for _ in 0..2 {
            placed.clear();
            let mut output = ctx.run_ui(input.clone(), |ui| app.frame_ui(ui));
            output.textures_delta.clear();
            fn walk(shape: &egui::epaint::Shape, placed: &mut Vec<(String, f32, f32)>) {
                match shape {
                    egui::epaint::Shape::Text(text) => {
                        placed.push((text.galley.job.text.clone(), text.pos.x, text.pos.y))
                    }
                    egui::epaint::Shape::Vec(shapes) => {
                        shapes.iter().for_each(|shape| walk(shape, placed))
                    }
                    _ => {}
                }
            }
            for clipped in &output.shapes {
                walk(&clipped.shape, &mut placed);
            }
        }
        let percent = placed
            .iter()
            .find(|(text, _, _)| text == "100%")
            .unwrap_or_else(|| panic!("the zoom percent was never drawn: {placed:?}"));
        let on_row = |label: &str| -> f32 {
            placed
                .iter()
                .filter(|(text, _, y)| text == label && (y - percent.2).abs() < 8.0)
                .min_by(|a, b| (a.1 - percent.1).abs().total_cmp(&(b.1 - percent.1).abs()))
                .unwrap_or_else(|| panic!("{label} was never drawn next to 100%: {placed:?}"))
                .1
        };
        let minus = on_row("-");
        let plus = on_row("+");
        assert!(
            minus < percent.1 && percent.1 < plus,
            "zoom control should read minus, percent, plus; got - at {minus}, 100% at {}, + at {plus}",
            percent.1
        );
        app.backend.shutdown();
        let _ = std::fs::remove_dir_all(root);
    }

    /// Linux offers middle-click autoscroll as a switch that starts off and
    /// is saved; Windows always autoscrolls and macOS never does, so neither
    /// shows the row.
    #[test]
    fn the_linux_autoscroll_switch_starts_off_and_is_saved() {
        use egui::accesskit::{Role, Toggled};
        let (ctx, mut app) = accessible_app("autoscroll-setting");
        app.open(Page::Settings);
        let draw = |app: &mut App, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    // Tall enough to lay out the whole Appearance section.
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 4000.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| app.frame_ui(ui),
            );
            output.textures_delta.clear();
            output
                .platform_output
                .accesskit_update
                .expect("screen-reader tree")
        };
        let switch = |tree: &egui::accesskit::TreeUpdate, label: &str| {
            tree.nodes
                .iter()
                .find(|(_, node)| node.label() == Some(label) && node.role() == Role::CheckBox)
                .map(|(id, node)| (*id, node.toggled()))
        };
        draw(&mut app, vec![]);
        let tree = draw(&mut app, vec![]);
        assert!(
            switch(&tree, "Compact track list").is_some(),
            "the Appearance section is drawn"
        );
        let control = switch(&tree, "Middle-click autoscroll");
        assert_eq!(control.is_some(), cfg!(target_os = "linux"));
        let Some((control, toggled)) = control else {
            app.backend.shutdown();
            return;
        };
        assert_eq!(toggled, Some(Toggled::False));
        assert!(!app.settings.middle_click_autoscroll);
        draw(
            &mut app,
            vec![accessible_action(
                control,
                egui::accesskit::Action::Click,
                None,
            )],
        );
        assert!(app.settings.middle_click_autoscroll);
        let path = app.dirs.config.join("autoscroll-choice.json");
        app.settings.save(&path);
        app.settings = Settings::load(&path);
        assert!(app.settings.middle_click_autoscroll);
        app.backend.shutdown();
    }

    /// The frame rate is a dial with detents: it stops at the rates
    /// worth having, names the one it is on, and moving it one notch
    /// lands on the next of them rather than somewhere in between.
    #[cfg(feature = "milkdrop")]
    #[test]
    fn the_frame_rate_dial_steps_between_its_stops() {
        let root =
            std::env::temp_dir().join(format!("fastsonic-fps-dial-test-{}", std::process::id()));
        let dirs = AppDirs {
            config: root.join("config"),
            state: root.join("state"),
            cache: root.join("cache"),
        };
        let ctx = egui::Context::default();
        let waker = crate::backend::Waker::default();
        waker.attach(&ctx);
        let mut app = App::new(
            &waker,
            dirs,
            Settings::default(),
            AppOptions {
                media_controls: false,
                tray: false,
            },
        );
        app.attach(&ctx);
        populate(&mut app);
        app.settings.milkdrop_screen_hz = 144;
        app.settings.milkdrop_fps = 60;
        // The main window's screen is not MilkDrop's: its dial keeps
        // the rate MilkDrop reported.
        app.screen_hz = 60;
        app.open(Page::Settings);

        // Read labels from the real Settings page.
        let drawn = |app: &mut App, ctx: &egui::Context| -> Vec<String> {
            let input = egui::RawInput {
                // Draw the full Settings page, including MilkDrop.
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 4000.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| app.frame_ui(ui));
            output.textures_delta.clear();
            let mut said = Vec::new();
            fn walk(shape: &egui::epaint::Shape, said: &mut Vec<String>) {
                match shape {
                    egui::epaint::Shape::Text(text) => said.push(text.galley.job.text.clone()),
                    egui::epaint::Shape::Vec(shapes) => {
                        shapes.iter().for_each(|shape| walk(shape, said))
                    }
                    _ => {}
                }
            }
            for clipped in &output.shapes {
                walk(&clipped.shape, &mut said);
            }
            said
        };

        for _ in 0..3 {
            let said = drawn(&mut app, &ctx);
            assert!(
                said.iter().any(|text| text.contains("60 fps")),
                "the dial names the rate it is on: {said:?}"
            );
        }

        // Every stop can be reached, and each names itself.
        for (rate, expected) in [
            (144, "144 fps, your screen"),
            (0, "Uncapped"),
            (30, "30 fps"),
        ] {
            app.settings.milkdrop_fps = rate;
            let said = drawn(&mut app, &ctx);
            assert!(
                said.iter().any(|text| text == expected),
                "the dial on {rate} should read {expected}: {said:?}"
            );
        }
        app.backend.shutdown();
    }

    /// The visualizers' frame-rate dial names the rate of the screen showing
    /// the main window as the screen's with MilkDrop never opened, and
    /// MilkDrop's until the window's screen has said.
    #[test]
    fn the_visualizer_dial_knows_the_screen_without_milkdrop() {
        let root =
            std::env::temp_dir().join(format!("fastsonic-screen-dial-test-{}", std::process::id()));
        let dirs = AppDirs {
            config: root.join("config"),
            state: root.join("state"),
            cache: root.join("cache"),
        };
        let ctx = egui::Context::default();
        let waker = crate::backend::Waker::default();
        waker.attach(&ctx);
        let mut app = App::new(
            &waker,
            dirs,
            Settings::default(),
            AppOptions {
                media_controls: false,
                tray: false,
            },
        );
        app.attach(&ctx);
        populate(&mut app);
        app.open(Page::Settings);

        // Read labels from the real Settings page.
        let drawn = |app: &mut App, ctx: &egui::Context| -> Vec<String> {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 4000.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| app.frame_ui(ui));
            output.textures_delta.clear();
            let mut said = Vec::new();
            fn walk(shape: &egui::epaint::Shape, said: &mut Vec<String>) {
                match shape {
                    egui::epaint::Shape::Text(text) => said.push(text.galley.job.text.clone()),
                    egui::epaint::Shape::Vec(shapes) => {
                        shapes.iter().for_each(|shape| walk(shape, said))
                    }
                    _ => {}
                }
            }
            for clipped in &output.shapes {
                walk(&clipped.shape, &mut said);
            }
            said
        };

        assert_eq!(app.settings.milkdrop_screen_hz, 0, "MilkDrop never opened");
        app.screen_hz = 165;
        app.settings.visualizer_fps = 165;
        let mut said = Vec::new();
        for _ in 0..3 {
            said = drawn(&mut app, &ctx);
        }
        assert!(
            said.iter().any(|text| text == "165 fps, your screen"),
            "the dial names the window's screen: {said:?}"
        );

        app.screen_hz = 0;
        app.settings.milkdrop_screen_hz = 144;
        app.settings.visualizer_fps = 144;
        let said = drawn(&mut app, &ctx);
        assert!(
            said.iter().any(|text| text == "144 fps, your screen"),
            "MilkDrop's screen until the window's has said: {said:?}"
        );
        app.backend.shutdown();
        let _ = std::fs::remove_dir_all(root);
    }

    /// Rule: side-panel headers stay on one line at their narrowest width.
    #[test]
    fn the_narrowest_panels_keep_their_headers_on_one_row() {
        let root = std::env::temp_dir().join(format!(
            "fastsonic-queue-header-test-{}",
            std::process::id()
        ));
        let dirs = AppDirs {
            config: root.join("config"),
            state: root.join("state"),
            cache: root.join("cache"),
        };
        let ctx = egui::Context::default();
        let waker = crate::backend::Waker::default();
        waker.attach(&ctx);
        let mut app = App::new(
            &waker,
            dirs,
            Settings::default(),
            AppOptions {
                media_controls: false,
                tray: false,
            },
        );
        app.attach(&ctx);
        populate(&mut app);
        app.settings.queue_width = crate::theme::SIDE_PANEL_MIN_WIDTH;
        app.settings.lyrics_width = crate::theme::SIDE_PANEL_MIN_WIDTH;
        app.lyrics = Loadable::Loaded(Some(sample_lyrics()));
        app.lyrics_following = false;

        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };
        let drawn = |app: &mut App| {
            let mut placed = Vec::new();
            // A panel applies its requested width after the first frame.
            for _ in 0..2 {
                placed.clear();
                let mut output = ctx.run_ui(input.clone(), |ui| app.frame_ui(ui));
                output.textures_delta.clear();
                fn walk(shape: &egui::epaint::Shape, placed: &mut Vec<(String, egui::Rect)>) {
                    match shape {
                        egui::epaint::Shape::Text(text) => {
                            placed.push((text.galley.job.text.clone(), text.visual_bounding_rect()))
                        }
                        egui::epaint::Shape::Vec(shapes) => {
                            shapes.iter().for_each(|shape| walk(shape, placed))
                        }
                        _ => {}
                    }
                }
                for clipped in &output.shapes {
                    walk(&clipped.shape, &mut placed);
                }
            }
            placed
        };
        let assert_same_row = |placed: &[(String, egui::Rect)], left: &str, right: &str| {
            let at = |label: &str| {
                placed
                    .iter()
                    .find(|(text, _)| text == label)
                    .unwrap_or_else(|| panic!("{label} was never drawn: {placed:?}"))
                    .1
            };
            let (left_rect, right_rect) = (at(left), at(right));
            assert!(
                (left_rect.center().y - right_rect.center().y).abs() < 10.0
                    && (left_rect.right() <= right_rect.left()
                        || right_rect.right() <= left_rect.left()),
                "{left} and {right} should share a clear row at minimum width: {left_rect:?} vs {right_rect:?}"
            );
        };

        for (queue, lyrics) in [(false, false), (true, false), (false, true), (true, true)] {
            app.show_queue_panel = queue;
            app.show_lyrics_panel = lyrics;
            let placed = drawn(&mut app);
            if queue {
                assert_same_row(&placed, "Queue", "Recent");
            }
            if lyrics {
                assert_same_row(&placed, "Lyrics", "Follow");
            }
        }
        app.backend.shutdown();
    }

    /// Page Up and Page Down scroll the main page, Home and End jump to its
    /// ends. The selection, page, navigation history and playback stay put,
    /// at a normal and a narrow window in both themes, and an open dialog
    /// keeps the keys.
    #[test]
    fn page_navigation_scrolls_the_main_page() {
        let command = if cfg!(target_os = "macos") {
            egui::Modifiers::MAC_CMD | egui::Modifiers::COMMAND
        } else {
            egui::Modifiers::CTRL | egui::Modifiers::COMMAND
        };
        for (width, height) in [(1280.0, 800.0), (800.0, 600.0)] {
            for light in [false, true] {
                let (ctx, mut app) =
                    accessible_app(&format!("page-navigation-{width}x{height}-{light}"));
                let page = Page::Playlist("pl1".into());
                app.open(page.clone());
                app.settings.theme = if light {
                    crate::settings::ThemeChoice::Light
                } else {
                    crate::settings::ThemeChoice::Dark
                };
                app.actions.push(Action::SettingsChanged);
                let scrolled = egui::Id::new(("page-scrolled", page.encode()));
                let mut time = 0.0;
                let mut frame = |app: &mut App, events: Vec<egui::Event>| -> f32 {
                    time += 1.0 / 60.0;
                    let mut output = ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width, height),
                            )),
                            time: Some(time),
                            events,
                            ..Default::default()
                        },
                        |ui| app.frame_ui(ui),
                    );
                    output.textures_delta.clear();
                    ctx.data(|data| data.get_temp::<f32>(scrolled))
                        .unwrap_or(0.0)
                };
                let settle =
                    |app: &mut App, frame: &mut dyn FnMut(&mut App, Vec<egui::Event>) -> f32| {
                        let mut offset = 0.0;
                        for _ in 0..30 {
                            offset = frame(app, vec![]);
                        }
                        offset
                    };
                let press = |app: &mut App,
                             frame: &mut dyn FnMut(&mut App, Vec<egui::Event>) -> f32,
                             key: egui::Key| {
                    frame(app, vec![keyboard(key, egui::Modifiers::NONE)]);
                    settle(app, frame)
                };
                let case = format!("{width}x{height} light={light}");

                settle(&mut app, &mut frame);
                assert_eq!(frame(&mut app, vec![]), 0.0, "{case}");
                assert_eq!(app.palette.dark, !light, "{case}: the theme applied");

                // A real selection: Ctrl+A picks every song in the list.
                frame(&mut app, vec![keyboard(egui::Key::A, command)]);
                let selection = app.picked_rows(&page).cloned();
                assert!(
                    selection.as_ref().is_some_and(|rows| rows.len() > 10),
                    "{case}: the demo playlist selects"
                );
                let history = app.history.clone();
                let playing = app.now_playing().map(|now| (now.uri, now.playing));

                let first = press(&mut app, &mut frame, egui::Key::PageDown);
                assert!(first > 0.0, "{case}: Page Down scrolls");
                let second = press(&mut app, &mut frame, egui::Key::PageDown);
                assert!(second >= first, "{case}: another Page Down grows or clamps");
                let back = press(&mut app, &mut frame, egui::Key::PageUp);
                assert!(back < second, "{case}: Page Up moves back up");
                let bottom = press(&mut app, &mut frame, egui::Key::End);
                assert!(
                    bottom >= second && bottom > back,
                    "{case}: End reaches the bottom"
                );
                let again = press(&mut app, &mut frame, egui::Key::PageDown);
                assert_eq!(again, bottom, "{case}: Page Down past the bottom stays");
                let top = press(&mut app, &mut frame, egui::Key::Home);
                assert_eq!(top, 0.0, "{case}: Home returns to the top");

                assert_eq!(
                    app.picked_rows(&page).cloned(),
                    selection,
                    "{case}: scrolling keeps the selection"
                );
                assert_eq!(app.page(), &page, "{case}: scrolling keeps the page");
                assert_eq!(
                    app.history, history,
                    "{case}: scrolling keeps the navigation history"
                );
                assert_eq!(
                    app.now_playing().map(|now| (now.uri, now.playing)),
                    playing,
                    "{case}: scrolling leaves playback alone"
                );

                // An open dialog owns the keys.
                app.dialog = Some(Dialog::Shortcuts);
                let offset = press(&mut app, &mut frame, egui::Key::PageDown);
                assert_eq!(offset, 0.0, "{case}: a dialog keeps Page Down");
                app.dialog = None;
                app.backend.shutdown();
            }
        }
    }

    /// The same keys scroll Liked Songs and an album page.
    #[test]
    fn page_navigation_scrolls_liked_songs_and_albums() {
        for page in [Page::LikedSongs, Page::Album("alb0".into())] {
            let (ctx, mut app) = accessible_app(&format!("page-navigation-{}", page.encode()));
            app.open(page.clone());
            let scrolled = egui::Id::new(("page-scrolled", page.encode()));
            let mut time = 0.0;
            let mut frame = |app: &mut App, events: Vec<egui::Event>| -> f32 {
                time += 1.0 / 60.0;
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(800.0, 600.0),
                        )),
                        time: Some(time),
                        events,
                        ..Default::default()
                    },
                    |ui| app.frame_ui(ui),
                );
                output.textures_delta.clear();
                ctx.data(|data| data.get_temp::<f32>(scrolled))
                    .unwrap_or(0.0)
            };
            for _ in 0..5 {
                frame(&mut app, vec![]);
            }
            frame(
                &mut app,
                vec![keyboard(egui::Key::PageDown, egui::Modifiers::NONE)],
            );
            let mut offset = 0.0;
            for _ in 0..30 {
                offset = frame(&mut app, vec![]);
            }
            assert!(offset > 0.0, "{page:?}: Page Down scrolls the page");
            frame(
                &mut app,
                vec![keyboard(egui::Key::Home, egui::Modifiers::NONE)],
            );
            for _ in 0..30 {
                offset = frame(&mut app, vec![]);
            }
            assert_eq!(offset, 0.0, "{page:?}: Home returns to the top");
            app.backend.shutdown();
        }
    }

    /// Every page, panel, and dialog lays out without panicking.
    #[test]
    fn every_surface_renders_headless() {
        let root =
            std::env::temp_dir().join(format!("fastsonic-render-test-{}", std::process::id()));
        let dirs = AppDirs {
            config: root.join("config"),
            state: root.join("state"),
            cache: root.join("cache"),
        };
        let ctx = egui::Context::default();
        let waker = crate::backend::Waker::default();
        waker.attach(&ctx);
        let mut app = App::new(
            &waker,
            dirs,
            Settings::default(),
            AppOptions {
                media_controls: false,
                tray: false,
            },
        );
        app.attach(&ctx);
        populate(&mut app);

        let pages = [
            Page::Home,
            Page::TopSongs,
            Page::Search,
            Page::LikedSongs,
            Page::Albums,
            Page::Artists,
            Page::Playlist("pl1".into()),
            // Somebody else's public playlist, which offers no editing.
            Page::Playlist("pl0".into()),
            Page::Playlist("missing".into()),
            Page::Album("alb0".into()),
            // Two discs.
            Page::Album("alb5".into()),
            // A bare server's artist page: no Popular, no Fans also like.
            Page::Artist("art0".into()),
            // One with a Last.fm key, which has both.
            Page::Artist("art2".into()),
            // Songs of theirs you liked, and an artist with none.
            Page::ArtistLikedSongs("art0".into()),
            Page::ArtistLikedSongs("missing".into()),
            Page::Radio(track_uri("trk0")),
            Page::Radio(playlist_uri("pl1")),
            // A bare server's: nothing goes with anything.
            Page::Radio(artist_uri("art0")),
            Page::Queue,
            Page::Settings,
        ];
        for page in pages {
            app.open(page.clone());
            for _ in 0..3 {
                frame(&ctx, &mut app);
            }
            assert_eq!(app.page(), &page);
        }
        app.settings.sidebar_visible = false;
        frame(&ctx, &mut app);
        app.settings.sidebar_visible = true;
        app.show_queue_panel = true;
        frame(&ctx, &mut app);
        // The panel's other shape. `populate` leaves a hand-queued row on
        // top of the album; this is the album on its own, so there is no
        // Playing next section and nothing to empty.
        app.handle_queue(QueueSnapshot {
            current: Some(QueueRow {
                uri: track_uri("trk0"),
                track: None,
            }),
            queued: Vec::new(),
            upcoming: (1..8)
                .map(|index| QueueRow {
                    uri: track_uri(&format!("trk{index}")),
                    track: None,
                })
                .collect(),
            context_uri: Some(album_uri("alb0")),
            context_at: Some(track_uri("trk0")),
        });
        frame(&ctx, &mut app);
        for dialog in [
            Dialog::Shortcuts,
            Dialog::CreatePlaylist {
                name: "x".into(),
                public: true,
                add_uris: vec![],
            },
            Dialog::EditPlaylist(Box::new(PlaylistEditor::new(
                app.playlist_pages["pl1"].playlist.get().unwrap(),
            ))),
            Dialog::ConfirmDeletePlaylist {
                id: "pl1".into(),
                name: "x".into(),
                owned: true,
            },
        ] {
            app.dialog = Some(dialog);
            frame(&ctx, &mut app);
        }
        app.settings.theme = crate::settings::ThemeChoice::Light;
        app.actions.push(Action::SettingsChanged);
        app.open(Page::Home);
        for _ in 0..3 {
            frame(&ctx, &mut app);
        }
        assert!(!app.palette.dark);
        app.settings.player_bar_vis = crate::settings::PlayerBarVis::Spectrum;
        frame(&ctx, &mut app);
        app.settings.player_bar_vis = crate::settings::PlayerBarVis::Waveform;
        frame(&ctx, &mut app);
        app.lyrics = Loadable::Loaded(Some(sample_lyrics()));
        app.lyrics_fullscreen = Some(false);
        frame(&ctx, &mut app);
        app.lyrics = Loadable::Loaded(None);
        frame(&ctx, &mut app);
        app.backend.shutdown();
        let _ = std::fs::remove_dir_all(root);
    }

    fn sidebar_text(painted: &[(String, egui::Rect)], text: &str) -> egui::Rect {
        painted
            .iter()
            .find(|(painted, _)| painted == text)
            .map(|(_, rect)| *rect)
            .unwrap_or_else(|| panic!("{text:?} is not on screen"))
    }

    fn played_contexts(app: &App) -> Vec<String> {
        app.actions
            .iter()
            .filter_map(|action| match action {
                Action::PlayContext { uri, .. } => Some(uri.clone()),
                _ => None,
            })
            .collect()
    }

    /// Double-clicking a playable Library row plays its context, in both the
    /// normal and compact sidebar modes. The first click still opens the
    /// page, and a single click only does that.
    #[test]
    fn double_clicking_a_sidebar_row_plays_its_context() {
        for compact in [false, true] {
            let (ctx, mut app) = accessible_app(&format!("sidebar-double-click-{compact}"));
            app.settings.sidebar_compact = compact;
            let view = crate::ui::sidebar::show;
            view_frame(&ctx, &mut app, vec![], view);
            let painted = view_frame(&ctx, &mut app, vec![], view);
            let name = painted
                .iter()
                .find(|(text, _)| text == "Sunday morning")
                .map(|(_, rect)| rect.center())
                .expect("the playlist in the sidebar");
            app.actions.clear();
            view_frame(
                &ctx,
                &mut app,
                pointer_click(name, egui::PointerButton::Primary),
                view,
            );
            assert!(played_contexts(&app).is_empty(), "one click only opens");
            view_frame(
                &ctx,
                &mut app,
                pointer_click(name, egui::PointerButton::Primary),
                view,
            );
            assert_eq!(played_contexts(&app), ["sonic:playlist:pl2"]);
            assert!(
                app.actions.iter().any(
                    |action| matches!(action, Action::Open(Page::Playlist(id)) if id == "pl2")
                ),
                "double click must still open the page"
            );
            app.backend.shutdown();
        }
    }

    /// One frame of `view` alone, for its screen-reader tree.
    fn view_tree(
        ctx: &egui::Context,
        app: &mut App,
        events: Vec<egui::Event>,
        view: fn(&mut App, &mut egui::Ui),
    ) -> egui::accesskit::TreeUpdate {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 2200.0),
                )),
                events,
                ..Default::default()
            },
            |ui| view(app, ui),
        );
        output.textures_delta.clear();
        output
            .platform_output
            .accesskit_update
            .expect("screen-reader tree")
    }

    /// Makes `context` the one the engine has loaded, playing or paused on
    /// the song already playing.
    fn make_current(app: &mut App, context: &str, playback: Playback) {
        let track = app.local.track.clone().expect("the demo plays a song");
        app.handle_queue(QueueSnapshot {
            current: Some(QueueRow {
                uri: track.uri.clone(),
                track: Some(track.clone()),
            }),
            context_uri: Some(context.to_string()),
            context_at: Some(track.uri),
            ..Default::default()
        });
        let mut state = app.local.clone();
        state.playback = playback;
        app.handle_local(state);
    }

    /// The cover's control follows its row: the current playlist pauses
    /// while it plays and, paused, resumes where it was instead of starting
    /// over. Any other row's cover plays that row from the top.
    #[test]
    fn the_cover_of_the_current_playlist_pauses_and_resumes_it() {
        for playback in [Playback::Playing, Playback::Paused] {
            let (ctx, mut app) = accessible_app(&format!("sidebar-cover-{playback:?}"));
            make_current(&mut app, &playlist_uri("pl1"), playback);
            assert_eq!(app.believed_playing(), playback == Playback::Playing);
            let view = crate::ui::sidebar::show;
            view_frame(&ctx, &mut app, vec![], view);
            let painted = view_frame(&ctx, &mut app, vec![], view);
            let cover = |name: &str| {
                let name = sidebar_text(&painted, name);
                egui::pos2(name.left() - 34.0, name.center().y + 9.0)
            };
            let (current, other) = (cover("Late night focus"), cover("Sunday morning"));
            app.actions.clear();
            view_frame(
                &ctx,
                &mut app,
                pointer_click(current, egui::PointerButton::Primary),
                view,
            );
            assert!(
                app.actions
                    .iter()
                    .any(|action| matches!(action, Action::TogglePlay)),
                "{playback:?}: the current playlist's cover toggles playback"
            );
            assert!(
                played_contexts(&app).is_empty(),
                "{playback:?}: the current playlist must not start over"
            );
            app.actions.clear();
            // Far enough apart in time not to make a double click.
            for _ in 0..30 {
                view_frame(&ctx, &mut app, vec![], view);
            }
            view_frame(
                &ctx,
                &mut app,
                pointer_click(other, egui::PointerButton::Primary),
                view,
            );
            assert_eq!(played_contexts(&app), [playlist_uri("pl2")]);
            app.backend.shutdown();
        }
    }

    /// A card's play control follows its context the same way: pause while
    /// it plays, resume in place while paused, and every other card starts
    /// its own context.
    #[test]
    fn a_cards_play_control_pauses_and_resumes_its_context() {
        fn albums(app: &mut App, ui: &mut egui::Ui) {
            crate::ui::library::show(app, ui, Page::Albums);
        }
        let run = |ctx: &egui::Context, app: &mut App, events| view_tree(ctx, app, events, albums);
        let center = |tree: &egui::accesskit::TreeUpdate, label: &dyn Fn(&str) -> bool| {
            let bounds = tree
                .nodes
                .iter()
                .find(|(_, node)| node.label().is_some_and(label))
                .and_then(|(_, node)| node.bounds())
                .expect("the control on screen");
            egui::pos2(
                ((bounds.x0 + bounds.x1) / 2.0) as f32,
                ((bounds.y0 + bounds.y1) / 2.0) as f32,
            )
        };
        for (playback, glyph) in [(Playback::Playing, "Pause"), (Playback::Paused, "Play")] {
            let (ctx, mut app) = accessible_app(&format!("card-control-{playback:?}"));
            let current = app.library.albums.items[0].album.clone();
            let other = app.library.albums.items[1].album.clone();
            make_current(&mut app, &current.uri, playback);
            for (album, expected) in [(&current, glyph), (&other, "Play")] {
                let tree = run(&ctx, &mut app, vec![]);
                let prefix = format!("{}, ", album.name);
                let card = center(&tree, &|label| label.starts_with(&prefix));
                let tree = run(&ctx, &mut app, vec![egui::Event::PointerMoved(card)]);
                let button = center(&tree, &|label| label == expected);
                app.actions.clear();
                run(
                    &ctx,
                    &mut app,
                    pointer_click(button, egui::PointerButton::Primary),
                );
                if album.uri == current.uri {
                    assert!(
                        matches!(app.actions.as_slice(), [Action::TogglePlay]),
                        "{playback:?}: the current album toggles, got {:?}",
                        app.actions
                    );
                } else {
                    assert_eq!(played_contexts(&app), std::slice::from_ref(&other.uri));
                }
            }
            app.backend.shutdown();
        }
    }

    /// Colour from album art off leaves every page header untinted, Liked
    /// Songs included, whose colour is not drawn from any art.
    #[test]
    fn liked_songs_is_untinted_without_colour_from_album_art() {
        let (_ctx, mut app) = accessible_app("liked-songs-tint");
        app.open(Page::LikedSongs);
        app.settings.accent_from_art = true;
        assert!(crate::ui::page_tint(&mut app).is_some());
        app.settings.accent_from_art = false;
        assert_eq!(crate::ui::page_tint(&mut app), None);
        app.backend.shutdown();
    }

    /// A palette's tint washes the top of a page that art does not colour,
    /// with Colour from album art off too, and leaves with the header as
    /// the page scrolls instead of staying behind the songs.
    #[test]
    fn a_palettes_tint_washes_the_header_and_scrolls_away_with_it() {
        let (ctx, mut app) = accessible_app("palette-tint-wash");
        let mut palette = crate::theme::Palette::dark();
        palette.tint = egui::Color32::from_rgba_unmultiplied(0x12, 0x34, 0x56, 0x30);
        app.settings.custom_theme = Some("tinted.json".into());
        app.settings.custom_theme_cache = Some(crate::theme::custom::CustomTheme {
            filename: "tinted.json".into(),
            palette,
        });
        app.settings.accent_from_art = false;
        app.show_queue_panel = false;
        app.show_lyrics_panel = false;
        app.open(Page::Playlist("pl1".into()));
        // Long enough to scroll.
        let list = &mut app.playlist_pages.get_mut("pl1").unwrap().items;
        let songs = list.items.len();
        while list.items.len() < 40 {
            let again = list.items[list.items.len() % songs].clone();
            list.items.push(again);
        }
        list.revision += 1;

        let mut time = 0.0;
        let mut wash_top = |app: &mut App, events: Vec<egui::Event>| {
            time += 1.0 / 60.0;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 700.0),
                    )),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| app.frame_ui(ui),
            );
            output.textures_delta.clear();
            output
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Mesh(mesh) => mesh
                        .vertices
                        .first()
                        .filter(|vertex| vertex.color == palette.tint)
                        .map(|vertex| vertex.pos.y),
                    _ => None,
                })
        };
        wash_top(&mut app, vec![]);
        let unscrolled = wash_top(&mut app, vec![]).expect("the palette's wash");
        for _ in 0..30 {
            wash_top(
                &mut app,
                vec![
                    egui::Event::PointerMoved(egui::pos2(760.0, 400.0)),
                    egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, -40.0),
                        phase: egui::TouchPhase::Move,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        let scrolled = wash_top(&mut app, vec![]).expect("still the palette's wash");
        assert!(
            scrolled < unscrolled - 100.0,
            "the wash left with the header: {unscrolled} then {scrolled}"
        );

        app.settings.accent_from_art = true;
        app.open(Page::LikedSongs);
        wash_top(&mut app, vec![]);
        assert_eq!(
            wash_top(&mut app, vec![]),
            None,
            "a colour from art wins over the palette's"
        );
        app.backend.shutdown();
    }

    /// A toggle that is on stays green under the pointer: the header's
    /// shuffle and saved buttons, a liked song's heart on its row and in the
    /// player bar. Turning white or black on hover made a click look as if
    /// it had done nothing until the pointer moved away.
    #[test]
    fn toggles_that_are_on_stay_green_while_hovered() {
        // alb0 is saved, and its first song is liked and playing.
        type Pick = fn(&egui::accesskit::Rect) -> bool;
        let targets: [(&str, &str, Pick); 4] = [
            ("shuffle", "Shuffle off", |b| b.y1 < 700.0),
            ("album header", "Remove from Your Library", |_| true),
            ("song row", "Remove from Liked Songs", |b| b.y1 < 700.0),
            ("player bar", "Add to playlist", |b| b.y0 > 700.0),
        ];
        for theme in ["dark", "light"] {
            for (place, label, pick) in targets {
                let (ctx, mut app) = accessible_app(&format!("on-hover-{theme}-{place}"));
                app.open(Page::Album("alb0".into()));
                app.apply(Action::SetShuffle(true), &ctx);
                app.settings.theme = if theme == "light" {
                    crate::settings::ThemeChoice::Light
                } else {
                    crate::settings::ThemeChoice::Dark
                };
                app.actions.push(Action::SettingsChanged);
                let mut frame = |events| {
                    let mut output = ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(1280.0, 800.0),
                            )),
                            events,
                            ..Default::default()
                        },
                        |ui| app.frame_ui(ui),
                    );
                    output.textures_delta.clear();
                    output
                };
                frame(vec![]);
                let tree = frame(vec![])
                    .platform_output
                    .accesskit_update
                    .expect("screen-reader tree");
                let bounds = tree
                    .nodes
                    .iter()
                    .filter(|(_, node)| {
                        node.label() == Some(label) && node.role() == egui::accesskit::Role::Button
                    })
                    .filter_map(|(_, node)| node.bounds())
                    .find(pick)
                    .unwrap_or_else(|| panic!("missing {place} {label:?}"));
                let centre = egui::pos2(
                    (bounds.x0 + bounds.x1) as f32 / 2.0,
                    (bounds.y0 + bounds.y1) as f32 / 2.0,
                );
                frame(vec![egui::Event::PointerMoved(centre)]);
                let output = frame(vec![egui::Event::PointerMoved(centre)]);
                // Icons are textured rects tinted by their fill.
                let tints: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::Shape::Rect(rect)
                            if rect.brush.is_some() && rect.rect.contains(centre) =>
                        {
                            Some(rect.fill)
                        }
                        _ => None,
                    })
                    .collect();
                assert!(
                    tints.contains(&app.palette.accent_hover),
                    "a hovered {place} button in {theme} must still look on: {tints:?}"
                );
                assert!(!tints.contains(&app.palette.text), "{place} in {theme}");
                app.backend.shutdown();
            }
        }
    }

    /// The page's own Play resumes its paused playlist in place, and stays
    /// usable for it when a filter hides every song: there is nothing new
    /// to start, but there is something to resume.
    #[test]
    fn the_header_play_resumes_its_paused_playlist_even_when_filtered_empty() {
        use egui::accesskit::{Action as AccessibleAction, Role};
        fn playlist(app: &mut App, ui: &mut egui::Ui) {
            crate::ui::collection::playlist(app, ui, "pl1");
        }
        for filter in ["", "no song is called this"] {
            let (ctx, mut app) = accessible_app("header-resume");
            make_current(&mut app, &playlist_uri("pl1"), Playback::Paused);
            app.playlist_pages
                .get_mut("pl1")
                .expect("demo playlist")
                .filter = filter.into();
            view_tree(&ctx, &mut app, vec![], playlist);
            let tree = view_tree(&ctx, &mut app, vec![], playlist);
            let play = accessible_node(&tree, "Play", Role::Button);
            app.actions.clear();
            view_tree(
                &ctx,
                &mut app,
                vec![accessible_action(play, AccessibleAction::Click, None)],
                playlist,
            );
            assert!(
                matches!(app.actions.as_slice(), [Action::TogglePlay]),
                "filter {filter:?}: the paused playlist resumes, got {:?}",
                app.actions
            );
            app.backend.shutdown();
        }
    }

    /// The Library heading never runs under the header's buttons. It gives
    /// way in the narrowest sidebar, where the icon still names the section,
    /// and stays wherever there is room for it.
    #[test]
    fn the_library_heading_never_overlaps_its_buttons() {
        fn texts(shape: &egui::epaint::Shape, out: &mut Vec<(String, egui::Rect)>) {
            match shape {
                egui::epaint::Shape::Text(text) => out.push((
                    text.galley.job.text.clone(),
                    text.galley.rect.translate(text.pos.to_vec2()),
                )),
                egui::epaint::Shape::Vec(shapes) => {
                    shapes.iter().for_each(|shape| texts(shape, out));
                }
                _ => {}
            }
        }
        for width in [210.0, 230.0, 250.0, 380.0, 440.0] {
            let (ctx, mut app) = accessible_app(&format!("library-heading-{width}"));
            app.settings.sidebar_width = width;
            let mut last = None;
            for _ in 0..2 {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1280.0, 800.0),
                        )),
                        ..Default::default()
                    },
                    |ui| app.frame_ui(ui),
                );
                output.textures_delta.clear();
                last = Some(output);
            }
            let output = last.unwrap();
            let mut drawn = Vec::new();
            output
                .shapes
                .iter()
                .for_each(|shape| texts(&shape.shape, &mut drawn));
            let tree = output.platform_output.accesskit_update.unwrap();
            let button = |label: &str| {
                tree.nodes
                    .iter()
                    .find(|(_, node)| node.label() == Some(label))
                    .and_then(|(_, node)| node.bounds())
                    .unwrap_or_else(|| panic!("the {label} button"))
            };
            let search = button("Search Your Library");
            let label = drawn
                .iter()
                .find(|(text, rect)| text == "Library" && f64::from(rect.bottom()) > search.y0)
                .map(|(_, rect)| *rect)
                .filter(|rect| f64::from(rect.top()) < search.y1);
            if let Some(label) = label {
                assert!(
                    f64::from(label.right()) <= search.x0,
                    "at {width}: the heading ends at {} but the button starts at {}",
                    label.right(),
                    search.x0
                );
            }
            if width >= 250.0 {
                assert!(label.is_some(), "at {width}: the heading has room");
            }
            app.backend.shutdown();
        }
    }

    /// The list/grid switch is a labelled button, and the choice survives a
    /// restart through the settings file.
    #[test]
    fn library_grid_toggle_is_accessible_and_persistent() {
        use egui::accesskit::{Action as AccessibleAction, Role};
        let (ctx, mut app) = accessible_app("library-grid-toggle");
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        let grid = accessible_node(&tree, "Show as grid", Role::Button);
        accessible_frame(
            &ctx,
            &mut app,
            vec![accessible_action(grid, AccessibleAction::Click, None)],
        );
        assert!(app.settings.sidebar_grid);
        let path = app.dirs.config.join("library-grid.json");
        app.settings.save(&path);
        assert!(Settings::load(&path).sidebar_grid);

        let tree = accessible_frame(&ctx, &mut app, vec![]);
        let list = accessible_node(&tree, "Show as list", Role::Button);
        accessible_node(&tree, "Sunday morning", Role::Button);
        accessible_node(&tree, "Play Sunday morning", Role::Button);
        accessible_frame(
            &ctx,
            &mut app,
            vec![accessible_action(list, AccessibleAction::Click, None)],
        );
        assert!(!app.settings.sidebar_grid);
        app.backend.shutdown();
    }

    /// A click on a card opens it without playing; its corner button plays
    /// it, then pauses it while it is the one playing.
    #[test]
    fn library_grid_cards_navigate_and_their_corner_buttons_play() {
        use egui::accesskit::{Action as AccessibleAction, Role};
        let (ctx, mut app) = accessible_app("library-grid-card-actions");
        app.settings.sidebar_grid = true;
        app.open(Page::Search);

        let tree = accessible_frame(&ctx, &mut app, vec![]);
        let card = accessible_node(&tree, "Sunday morning", Role::Button);
        let previous_context = app.playing_context_uri();
        accessible_frame(
            &ctx,
            &mut app,
            vec![accessible_action(card, AccessibleAction::Click, None)],
        );
        assert_eq!(app.page(), &Page::Playlist("pl2".into()));
        assert_eq!(app.playing_context_uri(), previous_context);

        let tree = accessible_frame(&ctx, &mut app, vec![]);
        let play = accessible_node(&tree, "Play Sunday morning", Role::Button);
        accessible_frame(
            &ctx,
            &mut app,
            vec![accessible_action(play, AccessibleAction::Click, None)],
        );
        assert_eq!(
            app.playing_context_uri().as_deref(),
            Some(playlist_uri("pl2").as_str())
        );
        assert_eq!(app.page(), &Page::Playlist("pl2".into()));
        assert!(app.believed_playing());

        let tree = accessible_frame(&ctx, &mut app, vec![]);
        let pause = accessible_node(&tree, "Pause Sunday morning", Role::Button);
        accessible_frame(
            &ctx,
            &mut app,
            vec![accessible_action(pause, AccessibleAction::Click, None)],
        );
        assert!(!app.believed_playing());
        assert_eq!(
            app.playing_context_uri().as_deref(),
            Some(playlist_uri("pl2").as_str())
        );
        app.backend.shutdown();
    }

    /// In the grid a double click is two clicks that open the card; the
    /// corner button is the one that plays.
    #[test]
    fn double_clicking_a_library_grid_card_only_navigates() {
        let (ctx, mut app) = accessible_app("library-grid-double-click");
        app.settings.sidebar_grid = true;
        app.open(Page::Search);
        let view = crate::ui::sidebar::show;
        view_frame(&ctx, &mut app, vec![], view);
        let painted = view_frame(&ctx, &mut app, vec![], view);
        let card = sidebar_text(&painted, "Sunday morning").center();
        app.actions.clear();
        view_frame(
            &ctx,
            &mut app,
            pointer_click(card, egui::PointerButton::Primary),
            view,
        );
        view_frame(
            &ctx,
            &mut app,
            pointer_click(card, egui::PointerButton::Primary),
            view,
        );
        assert!(played_contexts(&app).is_empty());
        assert!(
            app.actions
                .iter()
                .any(|action| matches!(action, Action::Open(Page::Playlist(id)) if id == "pl2"))
        );
        app.backend.shutdown();
    }

    /// With the artwork expanded the grid scrolls under it, so a song or a
    /// card let go over the artwork must not land on the card beneath it.
    #[test]
    fn library_grid_ignores_song_and_card_drops_behind_expanded_art() {
        use egui::accesskit::Role;
        let (ctx, mut app) = accessible_app("library-grid-art-drops");
        app.settings.sidebar_grid = true;
        app.settings.art_expanded = true;
        assert!(app.now_playing().unwrap().art_url.is_some());
        let frame = |ctx: &egui::Context, app: &mut App, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 800.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| crate::ui::sidebar::show(app, ui),
            );
            output.textures_delta.clear();
            output
                .platform_output
                .accesskit_update
                .expect("sidebar tree")
        };
        let tree = frame(&ctx, &mut app, vec![]);
        let art = ctx
            .read_response(egui::Id::new("sidebar-art"))
            .expect("expanded artwork")
            .rect;
        let playlists = app.library.playlists.get().expect("demo playlists");
        let user = app.user_id().unwrap_or_default().to_string();
        // An owned card the artwork covers, wherever the fonts put it.
        let hidden = tree
            .nodes
            .iter()
            .find_map(|(_, node)| {
                let label = node.label()?;
                if node.role() != Role::Button
                    || !playlists
                        .iter()
                        .any(|playlist| playlist.name == label && playlist.owned_by(&user))
                {
                    return None;
                }
                let bounds = node.bounds()?;
                let card = egui::Rect::from_min_max(
                    egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
                    egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
                );
                let overlap = card.intersect(art);
                (overlap.width() > 16.0 && overlap.height() > 16.0).then(|| overlap.center())
            })
            .expect("an owned card behind the artwork");
        let visible = sidebar_row(&tree, "Liked Songs").left_top() + egui::vec2(24.0, 24.0);
        assert!(!art.contains(visible));
        let release = |app: &mut App, pos| {
            frame(&ctx, app, vec![egui::Event::PointerMoved(pos)]);
            frame(
                &ctx,
                app,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        };
        app.actions.clear();
        egui::DragAndDrop::set_payload(
            &ctx,
            DragTrack::song(&song(&track_uri("trk0"), "Rosewood"), None),
        );
        release(&mut app, hidden);
        assert!(!app.actions.iter().any(|action| matches!(
            action,
            Action::AddToPlaylist { .. } | Action::ToggleSaved(_)
        )));
        egui::DragAndDrop::clear_payload(&ctx);

        let drag_card = || {
            egui::DragAndDrop::set_payload(
                &ctx,
                DragEntry {
                    uri: playlist_uri("pl1"),
                    title: "Late night focus".into(),
                    image: None,
                },
            );
        };
        let rearranged = |app: &App| {
            app.actions
                .iter()
                .any(|action| matches!(action, Action::ArrangeLibrary { .. }))
        };
        drag_card();
        release(&mut app, hidden);
        assert!(!rearranged(&app), "a card dropped on the artwork moved");
        egui::DragAndDrop::clear_payload(&ctx);

        drag_card();
        release(&mut app, visible);
        assert!(rearranged(&app), "a card dropped on a visible card stayed");
        egui::DragAndDrop::clear_payload(&ctx);
        app.backend.shutdown();
    }

    /// While a song is held over a card that can take it, the card's cover
    /// is outlined. egui reports no hovers during a drag, so the outline
    /// has to follow the pointer.
    #[test]
    fn library_grid_highlights_a_song_drop_target_during_drag() {
        let (ctx, mut app) = accessible_app("library-grid-drop-highlight");
        app.settings.sidebar_grid = true;
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        let pos = sidebar_row(&tree, "Liked Songs").left_top() + egui::vec2(24.0, 24.0);
        egui::DragAndDrop::set_payload(
            &ctx,
            DragTrack::song(&song(&track_uri("trk0"), "Rosewood"), None),
        );
        let run = |app: &mut App, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 800.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| app.frame_ui(ui),
            );
            output.textures_delta.clear();
            output
        };
        // Hold the button down away from the card, as a real drag does.
        let start = egui::pos2(900.0, 400.0);
        run(
            &mut app,
            vec![
                egui::Event::PointerMoved(start),
                egui::Event::PointerButton {
                    pos: start,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        run(&mut app, vec![egui::Event::PointerMoved(pos)]);
        let output = run(&mut app, vec![egui::Event::PointerMoved(pos)]);
        assert!(ctx.input(|input| input.pointer.primary_down()));
        assert!(
            output.shapes.iter().any(|clipped| matches!(&clipped.shape,
                egui::epaint::Shape::Rect(rect)
                    if rect.stroke.width == 2.0
                        && rect.stroke.color == app.palette.accent
                        && rect.rect.contains(pos)
            )),
            "no accent outline on the drop target"
        );
        egui::DragAndDrop::clear_payload(&ctx);
        app.backend.shutdown();
    }

    /// Liked Songs has no URI of its own, so its row lights from the context
    /// it plays, the starred songs, as a playlist's row does from its own.
    #[test]
    fn the_liked_songs_row_lights_while_its_songs_play() {
        let (ctx, mut app) = accessible_app("liked-songs-playing");
        let lit = |ctx: &egui::Context, app: &mut App, name: &str| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 800.0),
                    )),
                    ..Default::default()
                },
                |ui| crate::ui::sidebar::show(app, ui),
            );
            output.textures_delta.clear();
            fn walk(shape: &egui::epaint::Shape, name: &str, found: &mut Vec<egui::Color32>) {
                match shape {
                    egui::epaint::Shape::Text(text) if text.galley.job.text == name => {
                        found.extend(text.galley.job.sections.iter().map(|s| s.format.color));
                    }
                    egui::epaint::Shape::Vec(shapes) => {
                        shapes.iter().for_each(|shape| walk(shape, name, found));
                    }
                    _ => {}
                }
            }
            let mut colors = Vec::new();
            for clipped in &output.shapes {
                walk(&clipped.shape, name, &mut colors);
            }
            assert!(!colors.is_empty(), "{name:?} is not in the sidebar");
            colors.iter().all(|color| *color == app.palette.accent)
        };
        accessible_frame(&ctx, &mut app, vec![]);
        assert!(!lit(&ctx, &mut app, "Liked Songs"));
        app.actions.push(Action::PlayContext {
            uri: crate::api::subsonic::convert::COLLECTION_URI.into(),
            offset_uri: None,
            offset_index: None,
        });
        accessible_frame(&ctx, &mut app, vec![]);
        assert!(app.believed_playing());
        assert!(lit(&ctx, &mut app, "Liked Songs"));
        assert!(!lit(&ctx, &mut app, "Sunday morning"));
        app.backend.shutdown();
    }

    /// The Library's order menu works from the keyboard and a screen reader,
    /// offers only the orders the section has data for, and switching away
    /// from the custom order and back finds the arrangement where it was.
    #[test]
    fn library_sort_menu_keeps_the_custom_order_and_works_from_the_keyboard() {
        use crate::settings::{LibraryShelf, LibrarySort};
        use egui::accesskit::{Action as AccessibleAction, Role};
        let (ctx, mut app) = accessible_app("library-sort");
        app.settings.sidebar_order = vec![playlist_uri("pl4"), playlist_uri("pl1")];
        let saved = app.settings.sidebar_order.clone();
        accessible_frame(&ctx, &mut app, vec![]);
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        let sort = accessible_node(&tree, "Custom order", Role::Button);
        accessible_frame(
            &ctx,
            &mut app,
            vec![accessible_action(sort, AccessibleAction::Click, None)],
        );
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        let labels: Vec<_> = tree
            .nodes
            .iter()
            .filter_map(|(_, node)| node.label())
            .collect();
        assert!(labels.contains(&"Creator"));
        for absent in ["Recently added", "Library order", "Artist"] {
            assert!(!labels.contains(&absent), "playlists offered {absent}");
        }
        let name = accessible_node(&tree, "Name", Role::Button);
        accessible_frame(
            &ctx,
            &mut app,
            vec![accessible_action(name, AccessibleAction::Focus, None)],
        );
        accessible_frame(
            &ctx,
            &mut app,
            vec![keyboard(egui::Key::Enter, egui::Modifiers::NONE)],
        );
        assert_eq!(
            app.settings.library_sort.get(&LibraryShelf::Playlists),
            Some(&LibrarySort::Name)
        );
        assert_eq!(app.settings.sidebar_order, saved);
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        let sort = accessible_node(&tree, "Name", Role::Button);
        accessible_frame(
            &ctx,
            &mut app,
            vec![accessible_action(sort, AccessibleAction::Click, None)],
        );
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        let custom = accessible_node(&tree, "Custom order", Role::Button);
        accessible_frame(
            &ctx,
            &mut app,
            vec![accessible_action(custom, AccessibleAction::Click, None)],
        );
        assert_eq!(
            app.settings.library_sort.get(&LibraryShelf::Playlists),
            Some(&LibrarySort::Local)
        );
        assert_eq!(app.settings.sidebar_order, saved);
        let path = app.dirs.config.join("library-sort.json");
        app.settings.save(&path);
        let restored = Settings::load(&path);
        assert_eq!(restored.library_sort, app.settings.library_sort);
        assert_eq!(restored.sidebar_order, saved);
        app.backend.shutdown();
    }

    /// Albums offer the star date and sort by artist; the order on screen
    /// follows the choice.
    #[test]
    fn albums_sort_by_star_date_and_by_artist() {
        use crate::settings::{LibraryShelf, LibrarySort};
        let (ctx, mut app) = accessible_app("library-sort-albums");
        let view = crate::ui::sidebar::show;
        view_frame(&ctx, &mut app, vec![], view);
        let painted = view_frame(&ctx, &mut app, vec![], view);
        let albums = sidebar_text(&painted, "Albums").center();
        view_frame(
            &ctx,
            &mut app,
            pointer_click(albums, egui::PointerButton::Primary),
            view,
        );
        let names = |app: &App| -> Vec<String> {
            app.library
                .albums
                .items
                .iter()
                .map(|saved| saved.album.name.clone())
                .collect()
        };
        let order = |painted: &[(String, egui::Rect)], names: &[String]| {
            let mut shown: Vec<_> = painted
                .iter()
                .filter(|(text, _)| names.contains(text))
                .map(|(text, rect)| (rect.top(), text.clone()))
                .collect();
            shown.sort_by(|a, b| a.0.total_cmp(&b.0));
            shown.dedup_by(|a, b| a.1 == b.1);
            shown.into_iter().map(|(_, text)| text).collect::<Vec<_>>()
        };
        let listed = names(&app);
        assert!(listed.len() > 2);
        let painted = view_frame(&ctx, &mut app, vec![], view);
        assert_eq!(order(&painted, &listed), listed, "the server's order");

        app.settings
            .library_sort
            .insert(LibraryShelf::Albums, LibrarySort::RecentlyAdded);
        let painted = view_frame(&ctx, &mut app, vec![], view);
        let newest: Vec<_> = listed.iter().rev().cloned().collect();
        assert_eq!(order(&painted, &listed), newest, "the newest star first");
        sidebar_text(&painted, "Recently added");

        app.settings
            .library_sort
            .insert(LibraryShelf::Albums, LibrarySort::Creator);
        let painted = view_frame(&ctx, &mut app, vec![], view);
        sidebar_text(&painted, "Artist");
        let mut by_artist: Vec<_> = app
            .library
            .albums
            .items
            .iter()
            .map(|saved| {
                (
                    crate::api::models::join_names(
                        saved
                            .album
                            .artists
                            .iter()
                            .map(|artist| artist.name.as_str()),
                    )
                    .to_lowercase(),
                    saved.album.name.to_lowercase(),
                    saved.album.name.clone(),
                )
            })
            .collect();
        by_artist.sort();
        let by_artist: Vec<_> = by_artist.into_iter().map(|(_, _, name)| name).collect();
        assert_eq!(order(&painted, &listed), by_artist);
        app.backend.shutdown();
    }

    /// Any order but the server's needs the whole section, so it pages on;
    /// a page that failed is not asked for again every frame.
    #[test]
    fn library_sorts_finish_paging_without_retrying_failed_pages() {
        use crate::settings::{LibraryShelf, LibrarySort};
        for (shelf, label, page) in [
            (LibraryShelf::Albums, "Albums", Page::Albums),
            (LibraryShelf::Artists, "Artists", Page::Artists),
        ] {
            let (ctx, mut app) = accessible_app(&format!("library-sort-paging-{shelf:?}"));
            let view = crate::ui::sidebar::show;
            app.settings.library_sort.insert(shelf, LibrarySort::Name);
            app.library.albums.next_offset = Some(50);
            app.library.artists.complete = false;
            app.library.artists.after = Some("50".into());
            view_frame(&ctx, &mut app, vec![], view);
            let painted = view_frame(&ctx, &mut app, vec![], view);
            let chip = sidebar_text(&painted, label).center();
            view_frame(
                &ctx,
                &mut app,
                pointer_click(chip, egui::PointerButton::Primary),
                view,
            );
            app.actions.clear();
            view_frame(&ctx, &mut app, vec![], view);
            assert!(
                app.actions
                    .iter()
                    .any(|action| matches!(action, Action::LoadMore(found) if *found == page))
            );
            app.actions.clear();
            app.library.albums.error = Some("Try again later".into());
            app.library.artists.error = Some("Try again later".into());
            for _ in 0..3 {
                view_frame(&ctx, &mut app, vec![], view);
                assert!(
                    !app.actions
                        .iter()
                        .any(|action| matches!(action, Action::LoadMore(found) if *found == page)),
                    "failed pages must not retry every frame"
                );
            }
            app.backend.shutdown();
        }
    }

    /// Holding a dragged song at the edge of a playlist scrolls it, so a song
    /// can be moved to a row beyond the viewport; leaving the edge stops.
    #[test]
    fn dragging_at_playlist_edges_reaches_rows_beyond_the_viewport() {
        for upwards in [false, true] {
            let (ctx, mut app) = accessible_app(&format!("drag-scroll-{upwards}"));
            app.open(Page::Playlist("pl1".into()));
            let list = &mut app.playlist_pages.get_mut("pl1").unwrap().items;
            // Long enough to scroll.
            let songs = list.items.len();
            while list.items.len() < 40 {
                let again = list.items[list.items.len() % songs].clone();
                list.items.push(again);
            }
            list.revision += 1;
            let items = &mut list.items;
            let count = items.len();
            for (index, name) in [(0, "First song"), (count - 1, "Last song")] {
                if let Some(PlayableItem::Track(track)) = &mut items[index].item {
                    track.name = name.into();
                }
            }
            let mut time = 0.0;
            let mut draw = |app: &mut App, events, offset: Option<f32>| {
                time += 1.0 / 60.0;
                let mut result = None;
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(760.0, 620.0),
                        )),
                        time: Some(time),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        let mut scroll = egui::ScrollArea::vertical()
                            .id_salt("drag-scroll-playlist")
                            .auto_shrink([false, false]);
                        if let Some(offset) = offset {
                            scroll = scroll.vertical_scroll_offset(offset);
                        }
                        let shown =
                            scroll.show(ui, |ui| crate::ui::collection::playlist(app, ui, "pl1"));
                        result = Some((shown.state.offset.y, shown.inner_rect));
                    },
                );
                output.textures_delta.clear();
                let (offset, viewport) = result.unwrap();
                (
                    offset,
                    viewport,
                    output.platform_output.accesskit_update.unwrap(),
                )
            };
            let row = |tree: &egui::accesskit::TreeUpdate, name: &str| {
                let prefix = format!("Play {name},");
                let bounds = tree
                    .nodes
                    .iter()
                    .find(|(_, node)| {
                        node.role() == egui::accesskit::Role::Button
                            && node.label().is_some_and(|label| label.starts_with(&prefix))
                    })
                    .unwrap_or_else(|| panic!("missing {name}"))
                    .1
                    .bounds()
                    .unwrap();
                egui::Rect::from_min_max(
                    egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
                    egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
                )
            };
            draw(
                &mut app,
                vec![],
                Some(if upwards { 100_000.0 } else { 0.0 }),
            );
            let (start, viewport, tree) = draw(&mut app, vec![], None);
            let source = row(&tree, if upwards { "Last song" } else { "First song" });
            let pos = egui::pos2(source.left() + 160.0, source.top() + 18.0);
            assert!(viewport.contains(pos));
            draw(
                &mut app,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                None,
            );
            draw(
                &mut app,
                vec![egui::Event::PointerMoved(pos + egui::vec2(12.0, 0.0))],
                None,
            );
            assert!(
                egui::DragAndDrop::has_payload_of_type::<DragTrack>(&ctx),
                "the row must start a real drag"
            );
            let edge = egui::pos2(
                pos.x,
                if upwards {
                    viewport.top() + 2.0
                } else {
                    viewport.bottom() - 2.0
                },
            );
            draw(&mut app, vec![egui::Event::PointerMoved(edge)], None);
            for _ in 0..30 {
                draw(&mut app, vec![], None);
            }
            let (moved, _, _) = draw(&mut app, vec![], None);
            assert!(
                if upwards {
                    start - moved > 200.0
                } else {
                    moved - start > 200.0
                },
                "holding a stationary pointer at an edge must scroll ({start} to {moved})"
            );
            draw(
                &mut app,
                vec![egui::Event::PointerMoved(viewport.center())],
                None,
            );
            let (paused, _, _) = draw(&mut app, vec![], None);
            for _ in 0..10 {
                draw(&mut app, vec![], None);
            }
            let (still, _, _) = draw(&mut app, vec![], None);
            assert_eq!(paused, still, "leaving the edge stops scrolling");
            app.backend.shutdown();
        }
    }

    #[test]
    fn compact_track_rows_leave_a_gap_before_the_added_date_separator() {
        fn rows(app: &mut App, ui: &mut egui::Ui) {
            use crate::model::RowContext;
            use crate::ui::widgets::{TrackRow, track_row};
            ui.set_max_width(520.0);
            for count in 1..=2 {
                let song = Track {
                    id: Some(format!("t{count}")),
                    name: format!("Song {count}"),
                    uri: format!("sonic:track:t{count}"),
                    duration_ms: 200_000,
                    artists: (0..count)
                        .map(|index| ArtistRef {
                            id: Some(format!("artist-{index}")),
                            name: format!("Artist {index}"),
                            uri: Some(format!("sonic:artist:artist-{index}")),
                        })
                        .collect(),
                    ..Track::default()
                };
                let item = PlayableItem::Track(song);
                let context = RowContext::Uris(std::sync::Arc::from([item.uri().to_owned()]));
                track_row(
                    ui,
                    app,
                    TrackRow {
                        index: count,
                        number: Some(count),
                        item: &item,
                        context: &context,
                        show_cover: false,
                        show_album: false,
                        added_at: Some("2026-01-01T00:00:00Z"),
                        added_by: None,
                        show_added_by: false,
                        compact: false,
                        thin: true,
                        shift: 0.0,
                        picked: false,
                        picked_songs: &[],
                        picked_positions: &[],
                        position: None,
                    },
                );
            }
        }
        let (ctx, mut app) = accessible_app("compact-artist-date-gap");
        for palette in [
            crate::theme::Palette::dark(),
            crate::theme::Palette::light(),
        ] {
            app.palette = palette;
            crate::theme::apply(&ctx, &palette);
            view_frame(&ctx, &mut app, vec![], rows);
            let text = view_frame(&ctx, &mut app, vec![], rows);
            let mut separated = 0;
            for (label, artist) in text
                .iter()
                .filter(|(label, _)| label.starts_with("Artist "))
            {
                let separator = text.iter().find(|(label, rect)| {
                    label == "•"
                        && (rect.center().y - artist.center().y).abs() < 3.0
                        && rect.left() >= artist.right() - 0.1
                });
                // Only the last artist in each row borders the date separator.
                if let Some((_, separator)) = separator {
                    separated += 1;
                    let gap = separator.left() - artist.right();
                    assert!(
                        gap >= 5.9,
                        "{label} needs a gap before the date bullet, got {gap}"
                    );
                }
            }
            assert!(separated >= 2, "each row's last artist borders the date");
        }
        app.backend.shutdown();
    }

    /// A row whose song was added days ago lets an idle window sleep until
    /// the date reads differently, wherever the row draws it: beside the
    /// artists in a thin row and an ordinary one, and in a column of its own.
    #[test]
    fn a_relative_date_lets_an_idle_window_sleep() {
        use crate::model::RowContext;
        use crate::ui::widgets::{TrackRow, track_row};
        let (ctx, mut app) = unpopulated_app("relative-date-sleep");
        app.backend.set_offline(true);
        let added = (Timestamp::now() - SignedDuration::from_hours(3 * 24 + 1)).to_string();
        let item = song("sonic:track:a", "A song");
        let context = RowContext::Uris(std::sync::Arc::from([item.uri().to_owned()]));
        for (width, thin) in [(520.0, true), (520.0, false), (900.0, false)] {
            let mut shown = false;
            let delay = settled(|| {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 400.0),
                    )),
                    time: Some(ctx.input(|input| input.time) + 1.0),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| {
                    track_row(
                        ui,
                        &mut app,
                        TrackRow {
                            index: 0,
                            number: Some(1),
                            item: &item,
                            context: &context,
                            show_cover: false,
                            show_album: false,
                            added_at: Some(&added),
                            added_by: None,
                            show_added_by: false,
                            compact: false,
                            thin,
                            shift: 0.0,
                            picked: false,
                            picked_songs: &[],
                            picked_positions: &[],
                            position: None,
                        },
                    );
                });
                output.textures_delta.clear();
                shown = output.shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Text(text)
                        if text.galley.job.text == "3 days ago")
                });
                output.viewport_output[&egui::ViewportId::ROOT].repaint_delay
            });
            assert!(shown, "the date is drawn at {width}, thin: {thin}");
            assert!(
                delay > std::time::Duration::from_secs(60 * 60),
                "at {width}, thin: {thin}, it asked for a frame in {delay:?}"
            );
        }
        app.backend.shutdown();
    }

    /// `--demo-show rtl` fills the playlist with right-to-left titles.
    #[cfg(feature = "demo")]
    #[test]
    fn the_rtl_demo_shows_right_to_left_titles() {
        fn playlist(app: &mut App, ui: &mut egui::Ui) {
            crate::ui::collection::playlist(app, ui, "pl1");
        }
        let (ctx, mut app) = accessible_app("rtl-titles");
        apply_flags(&mut app, Some("playlist:pl1"), Some("rtl"));
        view_frame(&ctx, &mut app, vec![], playlist);
        let painted = view_frame(&ctx, &mut app, vec![], playlist);
        for (title, artist, _) in RTL_TRACKS {
            let title = crate::bidi::display_text(title);
            let artist = crate::bidi::display_text(artist);
            assert!(
                painted.iter().any(|(text, _)| *text == title),
                "{title} is not drawn"
            );
            assert!(
                painted
                    .iter()
                    .any(|(text, _)| text.contains(artist.as_ref())),
                "{artist} is not drawn"
            );
        }
        app.backend.shutdown();
    }

    /// `--demo-show signed-out` and `connecting` draw the sign-in card.
    #[cfg(feature = "demo")]
    #[test]
    fn the_sign_in_card_shows_in_demo_mode() {
        fn whole(app: &mut App, ui: &mut egui::Ui) {
            app.frame_ui(ui);
        }
        let (ctx, mut app) = accessible_app("sign-in-card");
        apply_flags(&mut app, None, Some("signed-out"));
        view_frame(&ctx, &mut app, vec![], whole);
        let painted = view_frame(&ctx, &mut app, vec![], whole);
        assert!(painted.iter().any(|(text, _)| text == "Connect"));
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        accessible_node(&tree, "Connect", egui::accesskit::Role::Button);
        assert!(painted.iter().any(|(text, _)| text == "Extra headers…"));
        apply_flags(&mut app, None, Some("connecting"));
        assert!(matches!(app.auth, AuthStatus::Connecting) && app.user.is_none());
        view_frame(&ctx, &mut app, vec![], whole);
        app.backend.shutdown();
    }

    /// The spinner and its label are centred together, by the label's
    /// measured width rather than a guess.
    #[cfg(feature = "demo")]
    #[test]
    fn connection_status_centers_the_spinner_and_label_together() {
        let (ctx, mut app) = accessible_app("loading-status-centered");
        apply_flags(&mut app, None, Some("connecting"));
        for width in [760.0, 1280.0] {
            let texts = view_frame_sized(
                &ctx,
                &mut app,
                vec![],
                App::frame_ui,
                egui::vec2(width, 900.0),
            );
            let label = texts
                .iter()
                .find(|(text, _)| text == "Connecting to your server…")
                .expect("connection status drawn")
                .1;
            let gap = ctx.style_of(egui::Theme::Dark).spacing.item_spacing.x;
            let center = (label.left() - 18.0 - gap + label.right()) / 2.0;
            assert!(
                (center - width / 2.0).abs() < 1.0,
                "status at {width} centred at {center}"
            );
        }
        app.backend.shutdown();
    }

    /// A window shorter than the card scrolls it, and the version follows the
    /// card instead of being drawn over it.
    #[cfg(feature = "demo")]
    #[test]
    fn a_short_window_scrolls_the_sign_in_card_instead_of_covering_it() {
        fn whole(app: &mut App, ui: &mut egui::Ui) {
            app.frame_ui(ui);
        }
        let (ctx, mut app) = accessible_app("sign-in-short");
        apply_flags(&mut app, None, Some("sign-in-headers"));
        let size = egui::vec2(900.0, 520.0);
        view_frame_sized(&ctx, &mut app, vec![], whole, size);
        let painted = view_frame_sized(&ctx, &mut app, vec![], whole, size);
        let version = format!("Fastsonic {}", env!("CARGO_PKG_VERSION"));
        let find = |painted: &[(String, egui::Rect)], wanted: &str| {
            painted
                .iter()
                .find(|(text, _)| text.starts_with(wanted))
                .map(|(_, rect)| *rect)
        };
        let title = painted
            .iter()
            .find(|(text, _)| text == "Fastsonic")
            .map(|(_, rect)| *rect)
            .expect("the card's title");
        assert!(title.top() > 0.0, "the card starts inside the window");
        assert!(
            find(&painted, &version).is_none(),
            "the version waits below the card rather than over it"
        );

        let wheel = vec![
            egui::Event::PointerMoved(egui::pos2(450.0, 300.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -2000.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            },
        ];
        let mut painted = view_frame_sized(&ctx, &mut app, wheel, whole, size);
        for _ in 0..30 {
            painted = view_frame_sized(&ctx, &mut app, vec![], whole, size);
        }
        let note = find(&painted, "Your password").expect("the card's last line");
        let version = find(&painted, &version).expect("the version, scrolled to");
        assert!(
            version.top() > note.bottom(),
            "the version follows the card"
        );
        assert!(version.bottom() <= size.y, "and the scroll reaches it");
    }

    /// `--demo-show sign-in-headers` opens the box under the password; folded
    /// again, the link still says how many headers it holds.
    #[cfg(feature = "demo")]
    #[test]
    fn the_sign_in_card_holds_extra_headers() {
        fn whole(app: &mut App, ui: &mut egui::Ui) {
            app.frame_ui(ui);
        }
        let (ctx, mut app) = accessible_app("sign-in-headers");
        apply_flags(&mut app, None, Some("sign-in-headers"));
        view_frame(&ctx, &mut app, vec![], whole);
        let painted = view_frame(&ctx, &mut app, vec![], whole);
        let shown = |painted: &[(String, egui::Rect)], wanted: &str| {
            painted.iter().any(|(text, _)| text.contains(wanted))
        };
        assert!(shown(&painted, "Hide extra headers"));
        assert!(shown(&painted, "CF-Access-Client-Secret"));
        let connect = painted
            .iter()
            .find(|(text, _)| text == "Connect")
            .map(|(_, rect)| *rect)
            .expect("the button");
        let note = painted
            .iter()
            .find(|(text, _)| text.contains("sent only to this"))
            .map(|(_, rect)| *rect)
            .expect("where the headers go");
        assert!(note.bottom() < connect.top(), "the note sits above Connect");

        app.server_headers_open = false;
        view_frame(&ctx, &mut app, vec![], whole);
        let painted = view_frame(&ctx, &mut app, vec![], whole);
        assert!(shown(&painted, "Extra headers (2)"));
        assert!(!shown(&painted, "CF-Access-Client-Secret"));
        app.backend.shutdown();
    }

    /// In a wide window the cover moves aside only for words to read. While
    /// lyrics load, and when they fail or turn out to be missing, it stays
    /// centred with the reason under it, so a song without words never
    /// moves.
    #[test]
    fn full_screen_lyrics_keep_the_cover_centred_until_there_are_words() {
        let (ctx, mut app) = accessible_app("lyrics-cover-states");
        app.lyrics_fullscreen = Some(false);
        let song = app.track_cache.get_mut("trk0").expect("the playing song");
        song.artists.push(artist_ref(1));
        let now = app.now_playing().expect("the demo plays a song");
        let names: Vec<_> = now.artists.iter().map(|artist| &artist.name).collect();
        let draw = |app: &mut App| {
            view_frame(&ctx, app, Vec::new(), crate::ui::lyrics::fullscreen);
            view_frame(&ctx, app, Vec::new(), crate::ui::lyrics::fullscreen)
        };
        // The artists are a row of links of their own, centred as a whole.
        let centred = |text: &[(String, egui::Rect)]| {
            let middle = |shown: &dyn Fn(&String) -> bool| {
                let rects = text.iter().filter(|(text, _)| shown(text));
                let row = rects.fold(egui::Rect::NOTHING, |row, (_, rect)| row | *rect);
                (row.center().x - 640.0).abs() < 2.0
            };
            let title = middle(&|text| *text == now.title);
            let artists = middle(&|text| names.contains(&text));
            assert_eq!(title, artists, "the artists stay under the title");
            title
        };
        for (state, says) in [
            (Loadable::Loading, "Loading…"),
            (
                Loadable::Failed("boom".into()),
                "Couldn't fetch the lyrics: boom",
            ),
            (Loadable::Loaded(None), "No lyrics"),
        ] {
            app.lyrics = state;
            let text = draw(&mut app);
            assert!(centred(&text), "{says}: the cover stays in the middle");
            assert!(text.iter().any(|(shown, _)| shown == says), "{says}");
            assert_eq!(
                text.iter().any(|(shown, _)| shown == "Try again"),
                says.starts_with("Couldn't"),
                "{says}: only a failure offers to try again"
            );
        }
        app.lyrics = Loadable::Loaded(Some(sample_lyrics()));
        assert!(!centred(&draw(&mut app)), "words move the cover aside");
        app.backend.shutdown();
    }

    /// The title and artists by the full screen cover are links, as in the
    /// player bar, with the cover beside the words and in a narrow window's
    /// heading alike: the title opens the album, each artist their own page,
    /// and either leaves full screen.
    #[test]
    fn the_text_by_the_full_screen_cover_opens_the_album_and_the_artists() {
        use egui::accesskit::{Action as AccessibleAction, Role};
        let (ctx, mut app) = accessible_app("lyrics-cover-links");
        app.backend.set_offline(true);
        app.lyrics = Loadable::Loaded(Some(sample_lyrics()));
        let song = app.track_cache.get_mut("trk0").expect("the playing song");
        song.artists.push(artist_ref(1));
        let mut pages = vec![(song.name.clone(), Page::Album("alb0".into()))];
        pages.extend(song.artists.iter().map(|artist| {
            let id = artist.id.clone().expect("an artist page");
            (artist.name.clone(), Page::Artist(id))
        }));
        for width in [1280.0, 800.0] {
            for (label, page) in &pages {
                app.lyrics_fullscreen = Some(false);
                listeners_frame(&ctx, &mut app, width, vec![]);
                let tree = listeners_frame(&ctx, &mut app, width, vec![]);
                // The player bar at the bottom links the same words.
                let by_the_cover = |node: &egui::accesskit::Node| {
                    node.role() == Role::Link
                        && node.label() == Some(label)
                        && node.bounds().is_some_and(|bounds| bounds.y1 < 700.0)
                };
                let links = tree.nodes.iter().filter(|(_, node)| by_the_cover(node));
                let links: Vec<_> = links.map(|(id, _)| *id).collect();
                assert_eq!(links.len(), 1, "{label} by the cover at {width}");
                let click = accessible_action(links[0], AccessibleAction::Click, None);
                listeners_frame(&ctx, &mut app, width, vec![click]);
                assert_eq!(app.page(), page, "{label} at {width}");
                assert!(app.lyrics_fullscreen.is_none(), "{label} leaves the view");
            }
        }
        app.backend.shutdown();
    }

    /// A song the server names no album or artist pages for has nowhere to
    /// go, nor has one not looked up yet: its title and artist are plain
    /// text, by the full screen cover and in the player bar.
    #[test]
    fn a_song_with_no_pages_to_open_has_no_links() {
        use egui::accesskit::Role;
        let (ctx, mut app) = accessible_app("lyrics-cover-plain");
        app.backend.set_offline(true);
        app.lyrics = Loadable::Loaded(Some(sample_lyrics()));
        app.lyrics_fullscreen = Some(false);
        let song = app.track_cache.get_mut("trk0").expect("the playing song");
        song.album.as_mut().expect("its album").id.clear();
        song.artists[0].id = None;
        for looked_up in [true, false] {
            if !looked_up {
                app.track_cache.remove("trk0");
            }
            accessible_frame(&ctx, &mut app, vec![]);
            let tree = accessible_frame(&ctx, &mut app, vec![]);
            for text in ["Rosewood", "Bonobo"] {
                let shown = |role| {
                    let nodes = tree.nodes.iter().filter(|(_, node)| node.role() == role);
                    nodes
                        .filter(|(_, node)| [node.label(), node.value()].contains(&Some(text)))
                        .count()
                };
                assert_eq!(shown(Role::Link), 0, "{text} (looked up: {looked_up})");
                assert_eq!(shown(Role::Label), 2, "{text} by the cover and in the bar");
            }
        }
        app.backend.shutdown();
    }

    /// More artists than there is room for end where their column does, and
    /// do not run on towards the words or past a narrow window's heading.
    #[test]
    fn a_long_row_of_artists_ends_at_the_edge_of_its_column() {
        let (ctx, mut app) = accessible_app("lyrics-cover-many-artists");
        app.backend.set_offline(true);
        app.lyrics = Loadable::Loaded(Some(sample_lyrics()));
        app.lyrics_fullscreen = Some(false);
        let song = app.track_cache.get_mut("trk0").expect("the playing song");
        song.artists = (0..40).map(|_| artist_ref(0)).collect();
        for (width, edge) in [(1280.0, 513.0), (800.0, 688.0)] {
            let mut shown = Vec::new();
            for _ in 0..2 {
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 800.0));
                let input = egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                };
                let view = |ui: &mut egui::Ui| crate::ui::lyrics::fullscreen(&mut app, ui);
                let mut output = ctx.run_ui(input, view);
                output.textures_delta.clear();
                shown = output
                    .shapes
                    .iter()
                    .filter_map(|clipped| match &clipped.shape {
                        egui::Shape::Text(text) if text.galley.job.text == "Bonobo" => {
                            let rect = text.galley.rect.translate(text.pos.to_vec2());
                            Some(rect.intersect(clipped.clip_rect))
                        }
                        _ => None,
                    })
                    .filter(|visible| visible.is_positive())
                    .collect();
            }
            assert!(shown.len() > 3, "a row of names at {width}: {shown:?}");
            let end = shown.iter().map(|rect| rect.right()).fold(0.0, f32::max);
            assert!(end <= edge + 0.5, "{end} is past {edge} at {width}");
            assert!(end > edge - 60.0, "the row uses the room there is: {end}");
        }
        app.backend.shutdown();
    }

    /// Virtual queue rows and library cards still draw a long list, and the
    /// library still asks for the next page when the end is near.
    #[test]
    fn a_long_virtual_queue_and_library_still_draw() {
        let root =
            std::env::temp_dir().join(format!("fastsonic-virtual-long-{}", std::process::id()));
        let dirs = AppDirs {
            config: root.join("config"),
            state: root.join("state"),
            cache: root.join("cache"),
        };
        let ctx = egui::Context::default();
        let waker = crate::backend::Waker::default();
        waker.attach(&ctx);
        let mut app = App::new(
            &waker,
            dirs,
            Settings::default(),
            AppOptions {
                media_controls: false,
                tray: false,
            },
        );
        app.attach(&ctx);
        populate(&mut app);
        let seed = app.queue.queue.clone();
        app.queue.queue = seed.iter().cloned().cycle().take(200).collect();
        app.manual_queue = app
            .queue
            .queue
            .iter()
            .take(80)
            .map(|item| item.uri().to_string())
            .collect();
        app.show_queue_panel = true;
        for _ in 0..3 {
            frame(&ctx, &mut app);
        }
        app.library.albums.items = (0..80)
            .map(|index| SavedAlbum {
                added_at: None,
                album: album(index % 8),
            })
            .collect();
        app.library.albums.next_offset = Some(80);
        app.library.albums.loaded_once = true;
        app.open(Page::Albums);
        app.actions.clear();
        for _ in 0..3 {
            frame(&ctx, &mut app);
        }
        app.backend.shutdown();
        let _ = std::fs::remove_dir_all(root);
    }

    /// A drag in flight renders, and releasing it over an owned playlist
    /// row lands in the same add-to-playlist plumbing the row menu uses.
    #[test]
    fn dropping_a_song_on_a_sidebar_playlist_adds_it() {
        let root = std::env::temp_dir().join(format!("fastsonic-drag-test-{}", std::process::id()));
        let dirs = AppDirs {
            config: root.join("config"),
            state: root.join("state"),
            cache: root.join("cache"),
        };
        let ctx = egui::Context::default();
        let waker = crate::backend::Waker::default();
        waker.attach(&ctx);
        let mut app = App::new(
            &waker,
            dirs,
            Settings::default(),
            AppOptions {
                media_controls: false,
                tray: false,
            },
        );
        app.attach(&ctx);
        populate(&mut app);
        app.open(Page::Playlist("pl1".into()));
        for _ in 0..3 {
            frame(&ctx, &mut app);
        }

        // Sweep a held track down the sidebar; somewhere along the sweep
        // the pointer crosses an owned playlist row, and releasing there
        // must mark the playlist edit busy through the existing plumbing.
        // Where exactly the rows sit depends on the loaded fonts, so the
        // sweep does not hardcode a row position.
        let mut dropped = false;
        for step in 0..40 {
            let pos = egui::pos2(120.0, 120.0 + step as f32 * 15.0);
            egui::DragAndDrop::set_payload(
                &ctx,
                DragTrack::song(&song(&track_uri("trk0"), "Rosewood"), None),
            );
            frame_events(&ctx, &mut app, vec![egui::Event::PointerMoved(pos)]);
            frame_events(
                &ctx,
                &mut app,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            assert!(!egui::DragAndDrop::has_any_payload(&ctx));
            if app.playlist_busy {
                dropped = true;
                break;
            }
        }
        assert!(dropped, "no sweep position landed on an owned playlist row");
        app.backend.shutdown();
        let _ = std::fs::remove_dir_all(root);
    }

    /// The cover and title in the player bar are a song source, not just
    /// links, so the sidebar receives the playing song the same way it
    /// receives a dragged table row.
    #[test]
    fn dragging_the_now_playing_song_supplies_a_playlist_row() {
        let (ctx, mut app) = accessible_app("now-playing-drag");
        for _ in 0..3 {
            frame(&ctx, &mut app);
        }
        let playing = app.now_playing().expect("the demo plays a song").uri;
        // The bar's height follows the fonts, so feel for the cover rather
        // than hardcode where it sits.
        let payload = (0..12).find_map(|step| {
            let start = egui::pos2(40.0, 800.0 - 10.0 - step as f32 * 6.0);
            frame_events(
                &ctx,
                &mut app,
                vec![
                    egui::Event::PointerMoved(start),
                    egui::Event::PointerButton {
                        pos: start,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
            frame_events(
                &ctx,
                &mut app,
                vec![egui::Event::PointerMoved(start + egui::vec2(20.0, -10.0))],
            );
            let payload = egui::DragAndDrop::payload::<DragTrack>(&ctx);
            egui::DragAndDrop::clear_payload(&ctx);
            frame_events(
                &ctx,
                &mut app,
                vec![egui::Event::PointerButton {
                    pos: start,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            payload
        });
        let payload = payload.expect("dragging the player bar's song should carry it");
        assert_eq!(payload.uris(), vec![playing]);
        assert_eq!(
            payload.source_playlist, None,
            "this is an add, not a playlist move"
        );
        app.backend.shutdown();
    }

    /// Pins are pins: dropping a pinned row at the top of the block
    /// reorders the pins themselves, and the rest of the shelf stays in
    /// its automatic order.
    #[test]
    fn dragging_within_the_pinned_block_reorders_it() {
        let root =
            std::env::temp_dir().join(format!("fastsonic-reorder-test-{}", std::process::id()));
        let dirs = AppDirs {
            config: root.join("config"),
            state: root.join("state"),
            cache: root.join("cache"),
        };
        let ctx = egui::Context::default();
        let waker = crate::backend::Waker::default();
        waker.attach(&ctx);
        let mut app = App::new(
            &waker,
            dirs,
            Settings::default(),
            AppOptions {
                media_controls: false,
                tray: false,
            },
        );
        app.attach(&ctx);
        populate(&mut app);
        app.settings.pinned_contexts = vec![playlist_uri("pl2"), playlist_uri("pl4")];
        for _ in 0..3 {
            frame(&ctx, &mut app);
        }

        // Sweep from the top: the first slot inside the list drops the
        // dragged row above Liked Songs, itself a pin. Where the list begins
        // depends on the loaded fonts, so the sweep does not hardcode it.
        let mut dropped = false;
        for step in 0..40 {
            let pos = egui::pos2(120.0, 100.0 + step as f32 * 10.0);
            egui::DragAndDrop::set_payload(
                &ctx,
                DragEntry {
                    uri: playlist_uri("pl4"),
                    title: "New this month".into(),
                    image: None,
                },
            );
            frame_events(&ctx, &mut app, vec![egui::Event::PointerMoved(pos)]);
            frame_events(
                &ctx,
                &mut app,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            egui::DragAndDrop::clear_payload(&ctx);
            if app.settings.pinned_contexts.first().map(String::as_str)
                == Some(playlist_uri("pl4").as_str())
            {
                dropped = true;
                break;
            }
        }
        assert!(dropped, "no sweep position landed in the pinned block");
        assert_eq!(
            app.settings.pinned_contexts,
            vec![
                playlist_uri("pl4"),
                crate::settings::LIKED_SONGS_KEY.to_string(),
                playlist_uri("pl2")
            ],
        );
        assert!(app.settings.sidebar_order.is_empty());
        app.backend.shutdown();
        let _ = std::fs::remove_dir_all(root);
    }

    /// Reordering unpinned playlists creates a custom sidebar order.
    #[test]
    fn dropping_between_unpinned_playlists_creates_the_custom_order() {
        let root =
            std::env::temp_dir().join(format!("fastsonic-unpinned-test-{}", std::process::id()));
        let dirs = AppDirs {
            config: root.join("config"),
            state: root.join("state"),
            cache: root.join("cache"),
        };
        let ctx = egui::Context::default();
        let waker = crate::backend::Waker::default();
        waker.attach(&ctx);
        let mut app = App::new(
            &waker,
            dirs,
            Settings::default(),
            AppOptions {
                media_controls: false,
                tray: false,
            },
        );
        app.attach(&ctx);
        populate(&mut app);
        assert!(app.settings.pinned_contexts.is_empty());
        assert!(app.settings.sidebar_order.is_empty());
        for _ in 0..3 {
            frame(&ctx, &mut app);
        }

        // Sweep from the top. The first slots pin the row above Liked Songs,
        // and the lower edge of the pins keeps it pinned; the first slot
        // below them lands it after the first unpinned playlist.
        let mut dropped = false;
        for step in 0..40 {
            let pos = egui::pos2(120.0, 100.0 + step as f32 * 10.0);
            egui::DragAndDrop::set_payload(
                &ctx,
                DragEntry {
                    uri: playlist_uri("pl4"),
                    title: "New this month".into(),
                    image: None,
                },
            );
            frame_events(&ctx, &mut app, vec![egui::Event::PointerMoved(pos)]);
            frame_events(
                &ctx,
                &mut app,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            egui::DragAndDrop::clear_payload(&ctx);
            if !app.settings.sidebar_order.is_empty() {
                dropped = true;
                break;
            }
        }
        assert!(dropped, "no sweep position landed below the pins");
        let expected: Vec<String> = [0, 4]
            .into_iter()
            .chain((1..PLAYLISTS.len()).filter(|index| *index != 4))
            .map(|index| playlist_uri(&format!("pl{index}")))
            .collect();
        assert_eq!(app.settings.sidebar_order, expected);
        assert_eq!(
            app.settings.library_pins(),
            [crate::settings::LIKED_SONGS_KEY]
        );
        app.backend.shutdown();
        let _ = std::fs::remove_dir_all(root);
    }

    /// The bounds of a Library row, by its screen-reader label. Only the
    /// sidebar is searched: the same name can be a card on the page.
    fn sidebar_row(tree: &egui::accesskit::TreeUpdate, label: &str) -> egui::Rect {
        let bounds = tree
            .nodes
            .iter()
            .find(|(_, node)| {
                node.role() == egui::accesskit::Role::Button
                    && node.label() == Some(label)
                    && node.bounds().is_some_and(|bounds| bounds.x0 < 250.0)
            })
            .unwrap_or_else(|| panic!("missing sidebar row {label}"))
            .1
            .bounds()
            .unwrap();
        egui::Rect::from_min_max(
            egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
            egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
        )
    }

    /// By You hides the other account's playlist from the sidebar and keeps
    /// Liked Songs and this account's own; it is offered only beside the
    /// Playlists order and survives a trip to another section.
    #[test]
    fn by_you_hides_other_accounts_playlists_and_survives_switching_sections() {
        use egui::accesskit::{Action as AccessibleAction, Role};
        let in_sidebar = |tree: &egui::accesskit::TreeUpdate, label: &str| {
            tree.nodes.iter().any(|(_, node)| {
                node.role() == Role::Button
                    && node.label() == Some(label)
                    && node.bounds().is_some_and(|bounds| bounds.x0 < 250.0)
            })
        };
        let click = |ctx: &egui::Context, app: &mut App, label: &str| {
            let tree = accessible_frame(ctx, app, vec![]);
            let target = accessible_node(&tree, label, Role::Button);
            accessible_frame(
                ctx,
                app,
                vec![accessible_action(target, AccessibleAction::Click, None)],
            );
            accessible_frame(ctx, app, vec![])
        };
        let (ctx, mut app) = accessible_app("by-you");
        app.settings.art_expanded = false;
        accessible_frame(&ctx, &mut app, vec![]);
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        assert!(in_sidebar(&tree, "Everything ambient"));
        assert!(!app.settings.library_by_you);

        let tree = click(&ctx, &mut app, "By You");
        assert!(app.settings.library_by_you);
        assert!(in_sidebar(&tree, "Liked Songs"));
        assert!(in_sidebar(&tree, "Late night focus"));
        assert!(!in_sidebar(&tree, "Everything ambient"));

        let tree = click(&ctx, &mut app, "Albums");
        assert!(!in_sidebar(&tree, "By You"), "albums have no owner");
        let tree = click(&ctx, &mut app, "Playlists");
        assert!(app.settings.library_by_you);
        assert!(!in_sidebar(&tree, "Everything ambient"));

        let tree = click(&ctx, &mut app, "By You");
        assert!(!app.settings.library_by_you);
        assert!(in_sidebar(&tree, "Everything ambient"));
        app.backend.shutdown();
    }

    /// Liked Songs drags like a playlist: below the pins it unpins and takes
    /// its place in the custom order, which a restart keeps. Its menu pins
    /// it again after the other pins, and a song dropped on it is starred
    /// wherever it sits.
    #[test]
    fn dragging_liked_songs_moves_it_and_its_menu_can_pin_it_again() {
        use crate::settings::LIKED_SONGS_KEY;
        use egui::accesskit::{Action as AccessibleAction, Role};
        for compact in [false, true] {
            let (ctx, mut app) = accessible_app(&format!("liked-drag-{compact}"));
            app.settings.sidebar_compact = compact;
            app.settings.pinned_contexts = vec![playlist_uri("pl2")];
            app.settings.sidebar_order = (0..PLAYLISTS.len())
                .filter(|index| *index != 2)
                .map(|index| playlist_uri(&format!("pl{index}")))
                .collect();
            accessible_frame(&ctx, &mut app, vec![]);
            let tree = accessible_frame(&ctx, &mut app, vec![]);
            let source = sidebar_row(&tree, "Liked Songs").center();
            let target = sidebar_row(&tree, "Late night focus");
            let target = egui::pos2(source.x, target.top() + 1.0);
            accessible_frame(
                &ctx,
                &mut app,
                vec![
                    egui::Event::PointerMoved(source),
                    egui::Event::PointerButton {
                        pos: source,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
            accessible_frame(
                &ctx,
                &mut app,
                vec![egui::Event::PointerMoved(source + egui::vec2(12.0, 0.0))],
            );
            assert_eq!(
                egui::DragAndDrop::payload::<DragEntry>(&ctx).unwrap().uri,
                LIKED_SONGS_KEY
            );
            accessible_frame(&ctx, &mut app, vec![egui::Event::PointerMoved(target)]);
            accessible_frame(
                &ctx,
                &mut app,
                vec![egui::Event::PointerButton {
                    pos: target,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            assert!(!app.settings.liked_songs_pinned);
            assert_eq!(
                app.settings.sidebar_order[..3],
                [
                    playlist_uri("pl0"),
                    LIKED_SONGS_KEY.to_string(),
                    playlist_uri("pl1")
                ]
            );
            let expected = app.settings.sidebar_order.clone();
            let path = app.dirs.config.join("liked-placement.json");
            app.settings.save(&path);
            app.settings = Settings::load(&path);
            let tree = accessible_frame(&ctx, &mut app, vec![]);
            assert_eq!(app.settings.sidebar_order, expected);
            let top = |label| sidebar_row(&tree, label).top();
            assert!(top("Everything ambient") < top("Liked Songs"));
            assert!(top("Liked Songs") < top("Late night focus"));

            let source = sidebar_row(&tree, "Liked Songs").center();
            accessible_frame(
                &ctx,
                &mut app,
                pointer_click(source, egui::PointerButton::Secondary),
            );
            let tree = accessible_frame(&ctx, &mut app, vec![]);
            let pin = accessible_node(&tree, "Pin to top", Role::Button);
            accessible_frame(
                &ctx,
                &mut app,
                vec![accessible_action(pin, AccessibleAction::Click, None)],
            );
            assert_eq!(
                app.settings.library_pins(),
                [playlist_uri("pl2"), LIKED_SONGS_KEY.to_string()]
            );
            assert!(
                !app.settings
                    .sidebar_order
                    .iter()
                    .any(|key| key == LIKED_SONGS_KEY)
            );

            let tree = accessible_frame(&ctx, &mut app, vec![]);
            let source = sidebar_row(&tree, "Liked Songs").center();
            accessible_frame(
                &ctx,
                &mut app,
                pointer_click(source, egui::PointerButton::Secondary),
            );
            let tree = accessible_frame(&ctx, &mut app, vec![]);
            let unpin = accessible_node(&tree, "Unpin", Role::Button);
            accessible_frame(
                &ctx,
                &mut app,
                vec![accessible_action(unpin, AccessibleAction::Click, None)],
            );
            assert!(!app.settings.liked_songs_pinned);

            let tree = accessible_frame(&ctx, &mut app, vec![]);
            let liked = sidebar_row(&tree, "Liked Songs").center();
            app.saved.insert(track_uri("trk0"), false);
            egui::DragAndDrop::set_payload(
                &ctx,
                DragTrack::song(&song(&track_uri("trk0"), "Rosewood"), None),
            );
            accessible_frame(&ctx, &mut app, vec![egui::Event::PointerMoved(liked)]);
            accessible_frame(
                &ctx,
                &mut app,
                vec![egui::Event::PointerButton {
                    pos: liked,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            assert_eq!(
                app.is_saved(&track_uri("trk0")),
                Some(true),
                "a song dropped on the moved row is still starred"
            );
            app.backend.shutdown();
        }
    }

    /// Dragging a row within an owned playlist's table moves it through
    /// the same MoveInPlaylist action the menu's move items use: the slot
    /// is an insert-before position, which the handler mirrors locally
    /// before asking the server.
    #[test]
    fn dragging_a_row_within_a_playlist_reorders_it() {
        let root = std::env::temp_dir().join(format!("fastsonic-move-test-{}", std::process::id()));
        let dirs = AppDirs {
            config: root.join("config"),
            state: root.join("state"),
            cache: root.join("cache"),
        };
        let ctx = egui::Context::default();
        let waker = crate::backend::Waker::default();
        waker.attach(&ctx);
        let mut app = App::new(
            &waker,
            dirs,
            Settings::default(),
            AppOptions {
                media_controls: false,
                tray: false,
            },
        );
        app.attach(&ctx);
        populate(&mut app);
        app.open(Page::Playlist("pl1".into()));
        for _ in 0..3 {
            frame(&ctx, &mut app);
        }
        let order = |app: &App| -> Vec<String> {
            app.playlist_pages["pl1"]
                .items
                .items
                .iter()
                .filter_map(|item| item.playable().map(|playable| playable.uri().to_string()))
                .collect()
        };
        let original = order(&app);
        let from = 5usize;
        let held = |from: usize, uri: &str| {
            DragTrack::song(&song(uri, "Elysian"), Some(("pl1".into(), from as u32)))
        };

        // Sweep the held row down the page; above the table nothing
        // bites, and the first slot inside it lands the row above its old
        // place. Where the table begins depends on the loaded fonts, so
        // the sweep does not hardcode it.
        let mut landed = None;
        for step in 0..45 {
            let pos = egui::pos2(700.0, 120.0 + step as f32 * 15.0);
            egui::DragAndDrop::set_payload(&ctx, held(from, &original[from]));
            frame_events(&ctx, &mut app, vec![egui::Event::PointerMoved(pos)]);
            frame_events(
                &ctx,
                &mut app,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            egui::DragAndDrop::clear_payload(&ctx);
            if app.playlist_busy {
                landed = Some(pos);
                break;
            }
        }
        let landed = landed.expect("no sweep position landed inside the table");
        let drop_at = |ctx: &egui::Context, app: &mut App, payload: DragTrack| {
            egui::DragAndDrop::set_payload(ctx, payload);
            frame_events(ctx, app, vec![egui::Event::PointerMoved(landed)]);
            frame_events(
                ctx,
                app,
                vec![egui::Event::PointerButton {
                    pos: landed,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            egui::DragAndDrop::clear_payload(ctx);
        };
        // The handler mirrored the move locally: the dragged row moved
        // up, everything else kept its order.
        let now = order(&app);
        let to = now
            .iter()
            .position(|uri| *uri == original[from])
            .expect("the dragged row vanished");
        assert!(to < from, "the row should have moved up, not to {to}");
        let mut expected = original.clone();
        let moved = expected.remove(from);
        expected.insert(to, moved);
        assert_eq!(now, expected);

        // Dropping the row on the same slot again moves nothing: the slot
        // is insert-before, so a row's own edges are a no-op. A slot sent
        // one row out would move it here.
        app.playlist_busy = false;
        drop_at(&ctx, &mut app, held(to, &expected[to]));
        assert!(!app.playlist_busy, "a row dropped on its own slot moved");
        assert_eq!(order(&app), expected);

        // A sorted view refuses the move: positions on screen no longer
        // match the server's.
        app.table_sorts.insert(
            Page::Playlist("pl1".into()),
            TableSort {
                column: SortColumn::Title,
                ascending: true,
            },
        );
        frame(&ctx, &mut app);
        drop_at(&ctx, &mut app, held(to, &expected[to]));
        assert!(!app.playlist_busy, "a sorted view accepted a move");
        assert_eq!(order(&app), expected);
        app.backend.shutdown();
        let _ = std::fs::remove_dir_all(root);
    }

    /// A song from anywhere else dropped between an editable playlist's
    /// rows is copied in at that slot, at once; the playlist's own rows
    /// still move instead, and a sorted view takes nothing.
    #[test]
    fn dropping_a_song_into_an_open_playlist_inserts_it_at_the_slot() {
        let (ctx, mut app) = accessible_app("insert-drop");
        app.open(Page::Playlist("pl1".into()));
        for _ in 0..3 {
            frame(&ctx, &mut app);
        }
        let order = |app: &App| -> Vec<String> {
            app.playlist_pages["pl1"]
                .items
                .items
                .iter()
                .filter_map(|item| item.playable().map(|playable| playable.uri().to_string()))
                .collect()
        };
        let original = order(&app);
        let total = app.playlist_pages["pl1"].items.total;
        let stranger = song(&track_uri("from-elsewhere"), "Stranger");
        let drop_at = |ctx: &egui::Context, app: &mut App, pos: egui::Pos2, payload: DragTrack| {
            egui::DragAndDrop::set_payload(ctx, payload);
            frame_events(ctx, app, vec![egui::Event::PointerMoved(pos)]);
            frame_events(
                ctx,
                app,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            egui::DragAndDrop::clear_payload(ctx);
        };
        // Where the table begins depends on the loaded fonts; sweep down
        // until a drop lands.
        let landed = (0..45)
            .map(|step| egui::pos2(700.0, 120.0 + step as f32 * 15.0))
            .find(|pos| {
                drop_at(&ctx, &mut app, *pos, DragTrack::song(&stranger, None));
                app.playlist_busy
            })
            .expect("no sweep position landed inside the table");
        let now = order(&app);
        let at = now
            .iter()
            .position(|uri| *uri == track_uri("from-elsewhere"))
            .expect("the dropped song shows at once");
        let mut expected = original.clone();
        expected.insert(at, track_uri("from-elsewhere"));
        assert_eq!(now, expected, "the other rows keep their order");
        assert_eq!(
            app.playlist_pages["pl1"].items.total,
            total.map(|total| total + 1)
        );

        // The playlist's own songs whose rows are not known cannot move
        // when dropped back, and must not come back as copies.
        app.playlist_busy = false;
        let mut own = DragTrack::song(&song(&expected[0], "First"), None);
        own.items.push(song(&expected[1], "Second"));
        own.source_playlist = Some(("pl1".into(), Vec::new()));
        drop_at(&ctx, &mut app, landed, own);
        assert!(
            !app.playlist_busy,
            "a selection dropped back into its own playlist was added again"
        );
        assert_eq!(order(&app), expected);

        app.table_sorts.insert(
            Page::Playlist("pl1".into()),
            TableSort {
                column: SortColumn::Title,
                ascending: true,
            },
        );
        app.playlist_busy = false;
        frame(&ctx, &mut app);
        drop_at(&ctx, &mut app, landed, DragTrack::song(&stranger, None));
        assert!(
            !app.playlist_busy,
            "a sorted view accepted a positioned add"
        );
        assert_eq!(order(&app), expected);
        app.backend.shutdown();
    }

    /// An album is picked up wherever its name is shown: on a tile, on a card
    /// on Home, in Search, on its artist's page and in the Library, on its own
    /// page, and in a song's row.
    #[test]
    fn an_album_is_picked_up_wherever_its_name_is_shown() {
        use crate::ui::{artist, collection, home, library, search};
        type View = fn(&mut App, &mut egui::Ui);
        let (ctx, mut app) = accessible_app("album-pickup");
        let album = app.album_pages["alb0"].album.get().unwrap().clone();
        app.recent_contexts = vec![album.uri.clone()];
        // How many times each view shows it. Home has a tile and a card on
        // one shelf within the window.
        let views: [(&str, usize, View); 6] = [
            ("Home", 2, home::show),
            ("Search", 1, search::show),
            ("Artist", 1, |app, ui| artist::show(app, ui, "art0")),
            ("Library", 1, |app, ui| library::show(app, ui, Page::Albums)),
            ("Album", 1, |app, ui| collection::album(app, ui, "alb0")),
            ("Playlist", 1, |app, ui| {
                collection::playlist(app, ui, "pl1")
            }),
        ];
        let press = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        for (name, at_least, view) in views {
            view_frame(&ctx, &mut app, vec![], view);
            let shown: Vec<egui::Pos2> = view_frame(&ctx, &mut app, vec![], view)
                .iter()
                .filter(|(text, _)| *text == album.name)
                .map(|(_, rect)| rect.center())
                .collect();
            assert!(shown.len() >= at_least, "{name} shows it at {shown:?}");
            for start in shown {
                let over = vec![egui::Event::PointerMoved(start)];
                view_frame(&ctx, &mut app, over, view);
                view_frame(&ctx, &mut app, vec![press(start, true)], view);
                let end = start + egui::vec2(20.0, 0.0);
                let away = vec![egui::Event::PointerMoved(end)];
                view_frame(&ctx, &mut app, away, view);
                let held = egui::DragAndDrop::payload::<DragAlbum>(&ctx);
                view_frame(&ctx, &mut app, vec![press(end, false)], view);
                let held = held.unwrap_or_else(|| panic!("{name} at {start} carries nothing"));
                assert_eq!((held.id.as_str(), &held.title), ("alb0", &album.name));
            }
        }
        app.backend.shutdown();
    }

    fn primary_button(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// Presses what is at `from` and moves off far enough to pick it up.
    fn pick_up(ctx: &egui::Context, app: &mut App, from: egui::Pos2) {
        let away = from + egui::vec2(20.0, 0.0);
        frame_events(ctx, app, vec![egui::Event::PointerMoved(from)]);
        frame_events(ctx, app, vec![primary_button(from, true)]);
        frame_events(ctx, app, vec![egui::Event::PointerMoved(away)]);
    }

    /// Lets go of what is held at `to`.
    fn let_go(ctx: &egui::Context, app: &mut App, to: egui::Pos2) {
        frame_events(ctx, app, vec![egui::Event::PointerMoved(to)]);
        frame_events(ctx, app, vec![primary_button(to, false)]);
    }

    fn drag_and_drop(ctx: &egui::Context, app: &mut App, from: egui::Pos2, to: egui::Pos2) {
        pick_up(ctx, app, from);
        let_go(ctx, app, to);
    }

    /// The middle of the topmost control called `label` beside the sidebar.
    fn page_control(tree: &egui::accesskit::TreeUpdate, label: &str) -> egui::Pos2 {
        let bounds = tree
            .nodes
            .iter()
            .filter(|(_, node)| node.label() == Some(label))
            .filter_map(|(_, node)| node.bounds())
            .filter(|bounds| bounds.x0 > 250.0)
            .min_by(|a, b| a.y0.total_cmp(&b.y0))
            .unwrap_or_else(|| panic!("no {label} on the page"));
        egui::pos2(
            (bounds.x0 + bounds.x1) as f32 / 2.0,
            (bounds.y0 + bounds.y1) as f32 / 2.0,
        )
    }

    /// The cover of an album's page dropped on the sidebar, a list or a grid,
    /// adds the album's songs to the end of a playlist, or likes them.
    /// Somebody else's playlist takes none.
    #[test]
    fn an_album_dropped_on_the_sidebar_adds_its_songs() {
        use crate::backend::ApiRequest;
        for grid in [false, true] {
            let (ctx, mut app) = accessible_app("album-sidebar-drop");
            app.settings.sidebar_grid = grid;
            app.open(Page::Album("alb0".into()));
            accessible_frame(&ctx, &mut app, vec![]);
            let tree = accessible_frame(&ctx, &mut app, vec![]);
            let cover = page_control(&tree, "Enlarge cover");
            let tracks = &app.album_pages["alb0"].tracks.items;
            let songs: Vec<String> = tracks.iter().map(|song| song.uri.clone()).collect();
            app.backend.asked_api();
            let mut drop_on = |label: &str| {
                let row = sidebar_row(&tree, label).center();
                drag_and_drop(&ctx, &mut app, cover, row);
                app.backend.asked_api()
            };
            let asked = drop_on(PLAYLISTS[1].0);
            assert!(
                matches!(
                    asked.as_slice(),
                    [ApiRequest::AddToPlaylist { playlist_id, uris, position: None, .. }]
                        if playlist_id == "pl1" && *uris == songs
                ),
                "{asked:?}"
            );
            let asked = drop_on("Liked Songs");
            assert!(
                matches!(
                    asked.as_slice(),
                    [ApiRequest::SetSaved { uris, saved: true }] if *uris == songs
                ),
                "{asked:?}"
            );
            assert_eq!(drop_on(PLAYLISTS[0].0).len(), 0);
            app.backend.shutdown();
        }
    }

    /// The album named in a song's row, dropped between the rows of an open
    /// playlist, goes in there whole.
    #[test]
    fn an_album_dropped_between_playlist_songs_goes_in_there() {
        let (ctx, mut app) = accessible_app("album-row-drop");
        app.open(Page::Playlist("pl1".into()));
        accessible_frame(&ctx, &mut app, vec![]);
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        let order = |app: &App| -> Vec<String> {
            let items = &app.playlist_pages["pl1"].items.items;
            let songs = items.iter().filter_map(PlaylistItem::playable);
            songs.map(|song| song.uri().to_string()).collect()
        };
        let mut expected = order(&app);
        let name = app.playlist_pages["pl1"].items.items[0]
            .playable()
            .and_then(|PlayableItem::Track(song)| Some(song.album.as_ref()?.name.clone()))
            .unwrap();
        // The first row's album, dropped a row and a half further down.
        let from = page_control(&tree, &name);
        let to = from + egui::vec2(0.0, 1.4 * crate::theme::ROW_HEIGHT);
        drag_and_drop(&ctx, &mut app, from, to);
        let album = &app.album_pages["alb0"].tracks.items;
        let songs: Vec<String> = album.iter().map(|song| song.uri.clone()).collect();
        expected.splice(2..2, songs);
        assert_eq!(order(&app), expected);
        app.backend.shutdown();
    }

    /// Picking rows with Cmd/Ctrl-click and dragging one of them carries
    /// the whole selection in the order shown, however it was picked, and
    /// each song's place in the playlist it leaves.
    #[test]
    fn dragging_a_picked_row_carries_every_picked_song_in_table_order() {
        use egui::accesskit::Role;
        let (ctx, mut app) = accessible_app("drag-selection");
        app.open(Page::Playlist("pl1".into()));
        accessible_frame(&ctx, &mut app, vec![]);
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        let mut rows: Vec<(String, egui::Pos2)> =
            tree.nodes
                .iter()
                .filter(|(_, node)| node.role() == Role::Button)
                .filter_map(|(_, node)| {
                    let label = node.label()?;
                    let bounds = node.bounds()?;
                    (label.starts_with("Play ") && label.contains(',') && bounds.width() > 400.0)
                        .then(|| {
                            (
                                label.to_string(),
                                egui::pos2(bounds.x0 as f32 + 200.0, bounds.y0 as f32 + 10.0),
                            )
                        })
                })
                .filter(|(_, pos)| pos.y > 100.0 && pos.y < 650.0)
                .collect();
        rows.sort_by(|a, b| a.1.y.total_cmp(&b.1.y));
        assert!(rows.len() >= 3, "the playlist shows its rows");
        // egui takes held modifiers from ModifiersChanged, not the click,
        // and holds the last one for the whole frame.
        let click = |pos: egui::Pos2| {
            vec![
                egui::Event::ModifiersChanged(egui::Modifiers::COMMAND),
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::COMMAND,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::COMMAND,
                },
            ]
        };
        // Picked bottom row first, to show the drag uses table order.
        accessible_frame(&ctx, &mut app, click(rows[2].1));
        accessible_frame(&ctx, &mut app, click(rows[0].1));
        let start = rows[2].1;
        accessible_frame(
            &ctx,
            &mut app,
            vec![
                egui::Event::ModifiersChanged(egui::Modifiers::NONE),
                egui::Event::PointerMoved(start),
                egui::Event::PointerButton {
                    pos: start,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        accessible_frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(start + egui::vec2(-60.0, -30.0))],
        );
        let payload = egui::DragAndDrop::payload::<DragTrack>(&ctx).expect("a song drag");
        let names: Vec<String> = payload
            .items
            .iter()
            .map(|item| format!("Play {}, {}", item.name(), item.subtitle()))
            .collect();
        assert_eq!(names, [rows[0].0.clone(), rows[2].0.clone()]);
        assert_eq!(
            payload.source_playlist,
            Some(("pl1".into(), vec![0, 2])),
            "the selection remembers its rows in the playlist it left"
        );
        egui::DragAndDrop::clear_payload(&ctx);
        app.backend.shutdown();
    }

    /// Rows picked with Cmd/Ctrl-click and dragged together move within
    /// their own playlist to where they are dropped, in playlist order and
    /// at once. The server hears of one move, naming the very copies that
    /// were picked, and the selection lets go of rows that now hold other
    /// songs.
    #[test]
    fn dragging_picked_rows_within_a_playlist_moves_them_together() {
        use crate::api::models::PickedRow;
        use crate::backend::ApiRequest;
        use egui::accesskit::Role;
        let (ctx, mut app) = accessible_app("picked-move");
        let page = Page::Playlist("pl1".into());
        app.open(page.clone());
        // The song at 1 is in the playlist again at 5.
        let rows = &mut app.playlist_pages.get_mut("pl1").unwrap().items.items;
        rows[5] = rows[1].clone();
        let order = |app: &App| -> Vec<String> {
            app.playlist_pages["pl1"]
                .items
                .items
                .iter()
                .filter_map(|item| item.playable().map(|playable| playable.uri().to_string()))
                .collect()
        };
        let original = order(&app);
        // Tall enough to draw every row the test touches.
        let draw = |app: &mut App, modifiers, mut events: Vec<egui::Event>| {
            events.insert(0, egui::Event::ModifiersChanged(modifiers));
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 1600.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| app.frame_ui(ui),
            );
            output.textures_delta.clear();
            output.platform_output.accesskit_update.unwrap()
        };
        let none = egui::Modifiers::NONE;
        draw(&mut app, none, vec![]);
        let tree = draw(&mut app, none, vec![]);
        let mut shown: Vec<egui::Rect> = tree
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::Button)
            .filter(|(_, node)| {
                node.label()
                    .is_some_and(|label| label.starts_with("Play ") && label.contains(','))
            })
            .filter_map(|(_, node)| node.bounds())
            .filter(|bounds| bounds.width() > 400.0)
            .map(|bounds| {
                egui::Rect::from_min_max(
                    egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
                    egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
                )
            })
            .collect();
        shown.sort_by(|a, b| a.top().total_cmp(&b.top()));
        assert!(shown.len() > 6, "only {} rows are drawn", shown.len());
        let at = |row: usize| shown[row].left_top() + egui::vec2(200.0, 10.0);
        let press = |pos, pressed, modifiers| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        let command = egui::Modifiers::COMMAND;
        for row in [5, 3] {
            draw(
                &mut app,
                command,
                vec![
                    egui::Event::PointerMoved(at(row)),
                    press(at(row), true, command),
                    press(at(row), false, command),
                ],
            );
        }
        assert_eq!(app.picked_rows(&page), Some(&[3, 5].into()));
        app.backend.asked_api();

        let drag = |app: &mut App, from: usize, to: egui::Pos2| {
            let start = at(from);
            draw(
                app,
                none,
                vec![
                    egui::Event::PointerMoved(start),
                    press(start, true, egui::Modifiers::NONE),
                ],
            );
            draw(
                app,
                none,
                vec![egui::Event::PointerMoved(start + egui::vec2(20.0, 0.0))],
            );
            assert!(egui::DragAndDrop::has_payload_of_type::<DragTrack>(&ctx));
            draw(app, none, vec![egui::Event::PointerMoved(to)]);
            draw(app, none, vec![press(to, false, egui::Modifiers::NONE)]);
        };
        // Onto the line above row 2.
        drag(&mut app, 5, shown[2].left_top() + egui::vec2(200.0, 2.0));
        let mut expected = original.clone();
        let (last, first) = (expected.remove(5), expected.remove(3));
        expected.splice(2..2, [first, last]);
        assert_eq!(order(&app), expected);
        let requests = app.backend.asked_api();
        let [
            ApiRequest::ReorderPlaylist {
                playlist_id,
                rows,
                insert_before: 2,
                ..
            },
        ] = requests.as_slice()
        else {
            panic!("one move, not {requests:?}");
        };
        assert_eq!(playlist_id, "pl1");
        assert_eq!(
            *rows,
            [
                PickedRow {
                    uri: original[3].clone(),
                    position: 3,
                    copy: 0,
                },
                PickedRow {
                    uri: original[1].clone(),
                    position: 5,
                    copy: 1,
                },
            ]
        );
        draw(&mut app, none, vec![]);
        assert_eq!(app.picked_rows(&page), None, "the selection clears");

        // Dropped back on its own edges, a block of rows moves nothing, asks
        // for nothing and stays picked.
        for row in [2, 3] {
            draw(
                &mut app,
                command,
                vec![
                    egui::Event::PointerMoved(at(row)),
                    press(at(row), true, command),
                    press(at(row), false, command),
                ],
            );
        }
        app.backend.asked_api();
        drag(&mut app, 2, shown[4].left_top() + egui::vec2(200.0, 2.0));
        assert_eq!(order(&app), expected);
        assert!(app.backend.asked_api().is_empty());
        draw(&mut app, none, vec![]);
        assert_eq!(app.picked_rows(&page), Some(&[2, 3].into()));
        app.backend.shutdown();
    }

    /// Rule 10: a "Playing next" row dragged to another slot asks the
    /// engine to move it, a song from elsewhere dropped there asks for it
    /// at that slot, Next up takes nothing, and the Queue button queues at
    /// the end.
    #[test]
    fn songs_dragged_onto_playing_next_move_or_go_in_at_the_slot() {
        use crate::engine::{LocalTrack, PlayerCommand, QueueRow, QueueSnapshot};
        use egui::accesskit::Role;
        let (ctx, mut app) = accessible_app("queue-drag");
        app.show_queue_panel = true;
        let row = |id: &str| QueueRow {
            uri: track_uri(id),
            track: Some(LocalTrack {
                uri: track_uri(id),
                title: format!("Song {id}"),
                ..Default::default()
            }),
        };
        app.handle_queue(QueueSnapshot {
            current: Some(row("trk0")),
            queued: ["q1", "q2", "q3"].map(row).to_vec(),
            upcoming: vec![row("u1")],
            context_uri: Some("sonic:album:x".into()),
            context_at: Some(track_uri("trk0")),
        });
        accessible_frame(&ctx, &mut app, vec![]);
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        let bounds = |label: &str| -> egui::Rect {
            tree.nodes
                .iter()
                .find(|(_, node)| {
                    node.label().is_some_and(|text| text.starts_with(label))
                        && matches!(node.role(), Role::Button)
                })
                .and_then(|(_, node)| node.bounds())
                .map(|rect| {
                    egui::Rect::from_min_max(
                        egui::pos2(rect.x0 as f32, rect.y0 as f32),
                        egui::pos2(rect.x1 as f32, rect.y1 as f32),
                    )
                })
                .unwrap_or_else(|| panic!("no {label:?} on screen"))
        };
        let (q1, q2, q3, u1) = (
            bounds("Play Song q1"),
            bounds("Play Song q2"),
            bounds("Play Song q3"),
            bounds("Play Song u1"),
        );
        // The player bar's button, not the panel's Queue tab above it.
        let queue_button = tree
            .nodes
            .iter()
            .filter(|(_, node)| node.label() == Some("Queue"))
            .filter_map(|(_, node)| node.bounds())
            .max_by(|a, b| a.y0.total_cmp(&b.y0))
            .map(|rect| {
                egui::pos2(
                    ((rect.x0 + rect.x1) / 2.0) as f32,
                    ((rect.y0 + rect.y1) / 2.0) as f32,
                )
            })
            .expect("the player bar's Queue button");
        let release = |ctx: &egui::Context, app: &mut App, at: egui::Pos2| {
            frame_events(ctx, app, vec![egui::Event::PointerMoved(at)]);
            frame_events(
                ctx,
                app,
                vec![egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            egui::DragAndDrop::clear_payload(ctx);
        };
        app.backend.asked();

        // A real drag of the last queued row up to the top slot.
        let start = q3.center();
        frame_events(
            &ctx,
            &mut app,
            vec![
                egui::Event::PointerMoved(start),
                egui::Event::PointerButton {
                    pos: start,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        frame_events(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(start - egui::vec2(0.0, 20.0))],
        );
        let held = egui::DragAndDrop::payload::<DragTrack>(&ctx).expect("a held queue row");
        assert_eq!(held.queued, Some(2));
        release(&ctx, &mut app, egui::pos2(q1.center().x, q1.top() + 2.0));
        assert_eq!(
            app.backend.asked(),
            [PlayerCommand::MoveQueued {
                from: 2,
                to: 0,
                uri: track_uri("q3"),
            }]
        );

        // A song from a list, dropped between the first two rows.
        let stranger = song(&track_uri("new"), "Stranger");
        egui::DragAndDrop::set_payload(&ctx, DragTrack::song(&stranger, None));
        release(&ctx, &mut app, egui::pos2(q2.center().x, q2.top() + 2.0));
        assert_eq!(
            app.backend.asked(),
            [PlayerCommand::InsertQueued {
                uris: vec![track_uri("new")],
                at: 1,
            }]
        );

        // Next up plays from the album; nothing lands there.
        egui::DragAndDrop::set_payload(&ctx, DragTrack::song(&stranger, None));
        release(&ctx, &mut app, u1.center());
        assert!(app.backend.asked().is_empty());

        // The Queue button queues at the end.
        egui::DragAndDrop::set_payload(&ctx, DragTrack::song(&stranger, None));
        release(&ctx, &mut app, queue_button);
        assert_eq!(
            app.backend.asked(),
            [PlayerCommand::AddToQueue(track_uri("new"))]
        );

        // A Next up row is queued already, so only the button takes it.
        drag_and_drop(&ctx, &mut app, u1.center(), q2.left_top());
        assert!(app.backend.asked().is_empty());
        drag_and_drop(&ctx, &mut app, u1.center(), queue_button);
        assert_eq!(
            app.backend.asked(),
            [PlayerCommand::AddToQueue(track_uri("u1"))]
        );
        app.backend.shutdown();
    }

    /// Rule 10: where the whole panel takes a drop, a song from elsewhere is
    /// queued, but never a row of the queue again: not one whose song started
    /// while it was held and left the queue empty, nor one of the queue a
    /// closed session left.
    #[test]
    fn a_queue_row_dropped_back_on_the_queue_is_not_queued_again() {
        use crate::engine::{LocalTrack, PlayerCommand, QueueRow, QueueSnapshot};
        for case in ["queued", "next up", "remembered"] {
            let (ctx, mut app) = accessible_app("queue-row-again");
            app.show_queue_panel = true;
            let row = |id: &str| QueueRow {
                uri: track_uri(id),
                track: Some(LocalTrack {
                    uri: track_uri(id),
                    title: format!("Song {id}"),
                    ..Default::default()
                }),
            };
            let playing = |id: &str, queued: &[&str], upcoming: &[&str]| QueueSnapshot {
                current: Some(row(id)),
                queued: queued.iter().map(|id| row(id)).collect(),
                upcoming: upcoming.iter().map(|id| row(id)).collect(),
                context_uri: Some("sonic:album:x".into()),
                context_at: Some(track_uri("trk0")),
            };
            match case {
                "queued" => app.handle_queue(playing("trk0", &["last"], &[])),
                "next up" => app.handle_queue(playing("trk0", &[], &["last"])),
                _ => app.set_remembered_queue(vec![song(&track_uri("last"), "Song last")], 1),
            }
            accessible_frame(&ctx, &mut app, vec![]);
            let tree = accessible_frame(&ctx, &mut app, vec![]);
            let last = tree
                .nodes
                .iter()
                .filter(|(_, node)| {
                    node.label()
                        .is_some_and(|text| text.starts_with("Play Song last"))
                })
                .find_map(|(_, node)| node.bounds())
                .unwrap_or_else(|| panic!("{case}: no row"));
            let last = egui::pos2(last.x0 as f32 + 80.0, (last.y0 + last.y1) as f32 / 2.0);
            let lower = last + egui::vec2(0.0, 120.0);

            pick_up(&ctx, &mut app, last);
            let held = egui::DragAndDrop::payload::<DragTrack>(&ctx);
            assert!(held.is_some_and(|held| held.from_queue), "{case}");
            if case != "remembered" {
                app.handle_queue(playing("last", &[], &[]));
            }
            app.backend.asked();
            let_go(&ctx, &mut app, lower);
            assert_eq!(app.backend.asked(), [], "{case}");

            let stranger = song(&track_uri("new"), "Stranger");
            egui::DragAndDrop::set_payload(&ctx, DragTrack::song(&stranger, None));
            let_go(&ctx, &mut app, lower);
            assert_eq!(
                app.backend.asked(),
                [PlayerCommand::AddToQueue(track_uri("new"))],
                "{case}"
            );
            app.backend.shutdown();
        }
    }

    /// Rule 11: right-clicking a song under Playing next offers to take it
    /// out of the queue, which asks the engine for that row alone; a Next
    /// up row, which plays from the album, offers no such entry.
    #[test]
    fn a_queued_rows_menu_removes_it_from_the_queue() {
        use crate::engine::{LocalTrack, PlayerCommand, QueueRow, QueueSnapshot};
        use egui::accesskit::Role;
        let (ctx, mut app) = accessible_app("queue-remove");
        app.show_queue_panel = true;
        let row = |id: &str, title: &str| QueueRow {
            uri: track_uri(id),
            track: Some(LocalTrack {
                uri: track_uri(id),
                title: title.into(),
                ..Default::default()
            }),
        };
        app.handle_queue(QueueSnapshot {
            current: Some(row("trk0", "Playing")),
            queued: vec![
                row("q1", "Queued one"),
                row("q2", "Queued two"),
                row("q1", "Queued one"),
            ],
            upcoming: vec![row("u1", "Album song")],
            context_uri: Some("sonic:album:x".into()),
            context_at: Some(track_uri("trk0")),
        });
        accessible_frame(&ctx, &mut app, vec![]);
        let center = |tree: &egui::accesskit::TreeUpdate, label: &str, nth: usize| {
            let mut rows: Vec<_> = tree
                .nodes
                .iter()
                .filter(|(_, node)| {
                    node.role() == Role::Button
                        && node.label().is_some_and(|text| text.starts_with(label))
                })
                .filter_map(|(_, node)| node.bounds())
                .collect();
            rows.sort_by(|a, b| a.y0.total_cmp(&b.y0));
            let rect = *rows
                .get(nth)
                .unwrap_or_else(|| panic!("no {label:?} on screen"));
            egui::pos2(
                ((rect.x0 + rect.x1) / 2.0) as f32,
                ((rect.y0 + rect.y1) / 2.0) as f32,
            )
        };
        let offers_removal = |tree: &egui::accesskit::TreeUpdate| {
            tree.nodes
                .iter()
                .any(|(_, node)| node.label() == Some("Remove from queue"))
        };

        let tree = accessible_frame(&ctx, &mut app, vec![]);
        let next_up = center(&tree, "Play Album song", 0);
        accessible_frame(
            &ctx,
            &mut app,
            pointer_click(next_up, egui::PointerButton::Secondary),
        );
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        accessible_node(&tree, "Add to queue", Role::Button);
        assert!(!offers_removal(&tree), "a Next up row cannot be removed");
        accessible_frame(
            &ctx,
            &mut app,
            vec![keyboard(egui::Key::Escape, egui::Modifiers::NONE)],
        );

        // The second copy of the first song, at row 2.
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        let queued = center(&tree, "Play Queued one", 1);
        accessible_frame(
            &ctx,
            &mut app,
            pointer_click(queued, egui::PointerButton::Secondary),
        );
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        let remove = accessible_node(&tree, "Remove from queue", Role::Button);
        app.backend.asked();
        accessible_frame(
            &ctx,
            &mut app,
            vec![accessible_action(
                remove,
                egui::accesskit::Action::Click,
                None,
            )],
        );
        assert_eq!(
            app.backend.asked(),
            [PlayerCommand::RemoveQueued(vec![(2, track_uri("q1"))])]
        );
        app.backend.shutdown();
    }

    /// The update badge stays clear of Search: spelled out in a wide
    /// window, an icon chip with the same accessible name once the queue
    /// panel leaves the bar short of room.
    #[test]
    fn the_update_badge_stays_clear_of_search_in_a_narrow_bar() {
        use egui::accesskit::Role;
        let (ctx, mut app) = accessible_app("topbar-fit");
        app.update = Some(crate::updates::Release {
            version: "9.9.9".into(),
            url: "https://github.com/rwojsznis/fastsonic/releases".into(),
        });
        let bounds = |tree: &egui::accesskit::TreeUpdate, label: &str, role: Role| {
            let id = accessible_node(tree, label, role);
            tree.nodes
                .iter()
                .find(|(node, _)| *node == id)
                .and_then(|(_, node)| node.bounds())
                .expect("a laid out control")
        };
        let search_field = |tree: &egui::accesskit::TreeUpdate| {
            tree.nodes
                .iter()
                .filter(|(_, node)| node.role() == Role::TextInput)
                .filter_map(|(_, node)| node.bounds())
                .min_by(|a, b| a.y0.total_cmp(&b.y0))
                .expect("the search field")
        };
        for (width, queue) in [(1600.0, false), (1000.0, true)] {
            app.show_queue_panel = queue;
            let draw = |app: &mut App| {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 800.0),
                        )),
                        ..Default::default()
                    },
                    |ui| app.frame_ui(ui),
                );
                output.textures_delta.clear();
                output.platform_output.accesskit_update.expect("a tree")
            };
            draw(&mut app);
            let tree = draw(&mut app);
            let badge = bounds(&tree, "Update to 9.9.9", Role::Button);
            let search = search_field(&tree);
            assert!(
                search.x1 <= badge.x0,
                "at {width} px the badge starts at {} inside a field ending at {}",
                badge.x0,
                search.x1
            );
            let chip = (badge.width() - badge.height()).abs() < 1.0;
            assert_eq!(
                chip, queue,
                "at {width} px the badge should be a chip: {queue}"
            );
        }
        app.backend.shutdown();
    }

    /// A shelf hidden in settings is not drawn, and the others keep their
    /// order.
    #[test]
    fn hidden_home_shelves_are_left_out_and_the_rest_keep_their_order() {
        let (ctx, mut app) = accessible_app("home-shelves");
        let titles = |app: &mut App| -> Vec<String> {
            let shelves = [
                "Recently added",
                "Recently played",
                "Your top songs",
                "Most played",
                "Your top artists",
                "Something at random",
            ];
            view_frame(&ctx, app, vec![], crate::ui::home::show);
            view_frame(&ctx, app, vec![], crate::ui::home::show)
                .into_iter()
                .map(|(text, _)| text)
                .filter(|text| shelves.contains(&text.as_str()))
                .collect()
        };
        let all = titles(&mut app);
        assert!(all.contains(&"Something at random".to_string()), "{all:?}");
        assert!(all.contains(&"Your top artists".to_string()), "{all:?}");
        app.settings.home.random.visible = false;
        app.settings.home.top_artists.visible = false;
        let expected: Vec<String> = all
            .iter()
            .filter(|title| *title != "Something at random" && *title != "Your top artists")
            .cloned()
            .collect();
        assert_eq!(titles(&mut app), expected);
        app.backend.shutdown();
    }

    /// The custom order is a setting like any other: it survives the trip
    /// through the settings file, and older files without it stay in the
    /// automatic order.
    #[test]
    fn custom_sidebar_order_round_trips_through_settings() {
        let settings = Settings {
            sidebar_order: vec![playlist_uri("pl4"), playlist_uri("pl0")],
            ..Settings::default()
        };
        let json = serde_json::to_string(&settings).unwrap();
        let restored: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.sidebar_order, settings.sidebar_order);
        let older: Settings = serde_json::from_str("{}").unwrap();
        assert!(older.sidebar_order.is_empty());
    }

    /// Clicking the search icon in the library header reveals and focuses
    /// the sidebar search field.
    #[test]
    fn clicking_search_in_library_shelf_focuses_search_field() {
        let root = std::env::temp_dir().join(format!(
            "fastsonic-sidebar-search-focus-test-{}",
            std::process::id()
        ));
        let dirs = AppDirs {
            config: root.join("config"),
            state: root.join("state"),
            cache: root.join("cache"),
        };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let waker = crate::backend::Waker::default();
        waker.attach(&ctx);
        let mut app = App::new(
            &waker,
            dirs,
            Settings::default(),
            AppOptions {
                media_controls: false,
                tray: false,
            },
        );
        app.attach(&ctx);
        populate(&mut app);

        // Use the button's own bounds: the header can gain controls without
        // changing which button this pointer test presses.
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        let search = accessible_node(&tree, "Search Your Library", egui::accesskit::Role::Button);
        let bounds = tree
            .nodes
            .iter()
            .find(|(id, _)| *id == search)
            .and_then(|(_, node)| node.bounds())
            .expect("Search Your Library bounds");
        let search_pos = egui::pos2(
            ((bounds.x0 + bounds.x1) / 2.0) as f32,
            ((bounds.y0 + bounds.y1) / 2.0) as f32,
        );

        // Click on the search button in the Library shelf header.
        frame_events(
            &ctx,
            &mut app,
            vec![
                egui::Event::PointerMoved(search_pos),
                egui::Event::PointerButton {
                    pos: search_pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: search_pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );

        // Advance one frame so the focused widget processes events.
        frame(&ctx, &mut app);

        // Verify the search field is shown and has keyboard focus.
        let search_id = egui::Id::new("sidebar-search");
        let has_focus = ctx.memory(|m| m.has_focus(search_id));
        assert!(
            has_focus,
            "sidebar-search must have keyboard focus after clicking the search icon"
        );

        app.backend.shutdown();
        let _ = std::fs::remove_dir_all(root);
    }

    fn wait_for_themes(ctx: &egui::Context, app: &mut App) {
        let deadline = Instant::now() + std::time::Duration::from_secs(3);
        while app.custom_themes.loading() {
            app.poll_custom_themes(ctx);
            assert!(Instant::now() < deadline, "the theme scan never ended");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// The painted rect of a label drawn below `below`.
    fn painted_below(painted: &[(String, egui::Rect)], label: &str, below: f32) -> egui::Rect {
        painted
            .iter()
            .find(|(text, rect)| text == label && rect.center().y > below)
            .map(|(_, rect)| *rect)
            .unwrap_or_else(|| panic!("{label:?} was never drawn below {below}: {painted:?}"))
    }

    /// The Theme picker lists Follow system, Light and Dark, then the files
    /// in the themes folder. Picking one shows it at once, and a screen
    /// reader hears the picker's name and what it shows.
    #[test]
    fn the_theme_picker_lists_the_built_in_themes_then_the_palette_files() {
        let (ctx, mut app) = accessible_app("custom-theme-picker");
        app.backend.shutdown();
        let themes = app.dirs.themes_dir();
        std::fs::create_dir_all(&themes).unwrap();
        std::fs::write(
            themes.join("local.json"),
            r##"{"base":"light","colors":{"accent":"#8c3fa5"}}"##,
        )
        .unwrap();
        app.open(Page::Settings);
        wait_for_themes(&ctx, &mut app);
        let view = App::frame_ui;
        for _ in 0..3 {
            view_frame(&ctx, &mut app, vec![], view);
        }
        let painted = view_frame(&ctx, &mut app, vec![], view);
        let theme_row = painted_below(&painted, "Theme", 0.0).center().y;
        let picker = painted_below(&painted, "Dark", theme_row - 20.0).center();
        view_frame(
            &ctx,
            &mut app,
            pointer_click(picker, egui::PointerButton::Primary),
            view,
        );
        assert!(
            app.custom_themes.loading(),
            "opening the picker lists the folder again"
        );
        wait_for_themes(&ctx, &mut app);
        let painted = view_frame(&ctx, &mut app, vec![], view);
        let entry = |name: &str| painted_below(&painted, name, picker.y + 1.0).center();
        assert!(entry("Follow system").y < entry("Light").y);
        assert!(entry("Light").y < entry("Dark").y);
        // Listed by name, without `.json`.
        assert!(entry("Dark").y < entry("local").y);
        view_frame(
            &ctx,
            &mut app,
            pointer_click(entry("local"), egui::PointerButton::Primary),
            view,
        );
        let mut palette = crate::theme::Palette::light();
        palette.accent = egui::Color32::from_rgb(0x8c, 0x3f, 0xa5);
        assert_eq!(app.settings.custom_theme.as_deref(), Some("local.json"));
        assert_eq!(app.palette, palette);
        assert_eq!(app.settings.cached_palette(), Some(palette));
        assert_eq!(ctx.theme(), egui::Theme::Light);

        let tree = accessible_frame(&ctx, &mut app, vec![]);
        let id = accessible_node(&tree, "Theme", egui::accesskit::Role::ComboBox);
        let node = &tree.nodes.iter().find(|(node, _)| *node == id).unwrap().1;
        assert_eq!(node.value(), Some("local"), "read out as shown");
        wait_for_themes(&ctx, &mut app);
        let _ = std::fs::remove_dir_all(themes);
    }

    /// Follow system offers a light and a dark mode theme, each listing
    /// only the palettes of its base; a fixed choice hides them.
    #[test]
    fn follow_system_offers_a_light_and_a_dark_theme_of_their_own_base() {
        let (ctx, mut app) = accessible_app("theme-pair-picker");
        app.backend.shutdown();
        app.open(Page::Settings);
        wait_for_themes(&ctx, &mut app);
        app.settings.theme = crate::settings::ThemeChoice::System;
        let theme = |filename: &str, palette| crate::theme::custom::CustomTheme {
            filename: filename.into(),
            palette,
        };
        app.custom_themes = crate::theme::custom::Catalog::from_themes(vec![
            theme("Latte.json", crate::theme::Palette::light()),
            theme("Mocha.json", crate::theme::Palette::dark()),
        ]);
        let view = crate::ui::settings::show;
        for _ in 0..3 {
            view_frame(&ctx, &mut app, vec![], view);
        }
        let painted = view_frame(&ctx, &mut app, vec![], view);
        let title = painted_below(&painted, "Light mode theme", 0.0);
        assert!(painted_below(&painted, "Dark mode theme", 0.0).top() > title.top());
        // The picker beside the title shows Fastsonic's own Light.
        let picker = painted
            .iter()
            .find(|(text, rect)| {
                text == "Light" && (rect.center().y - title.center().y).abs() < 30.0
            })
            .map(|(_, rect)| rect.center())
            .expect("light mode picker");
        view_frame(
            &ctx,
            &mut app,
            pointer_click(picker, egui::PointerButton::Primary),
            view,
        );
        let painted = view_frame(&ctx, &mut app, vec![], view);
        assert!(
            painted.iter().all(|(text, _)| text != "Mocha"),
            "a dark palette is not offered for light mode"
        );
        let latte = painted_below(&painted, "Latte", picker.y + 1.0).center();
        app.actions.clear();
        view_frame(
            &ctx,
            &mut app,
            pointer_click(latte, egui::PointerButton::Primary),
            view,
        );
        let chosen = app
            .actions
            .drain(..)
            .find(|action| matches!(action, Action::SetPairTheme { .. }))
            .expect("choosing Latte asks for it");
        app.apply(chosen, &ctx);
        assert_eq!(app.settings.theme_pair.filename(false), Some("Latte.json"));
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        let id = accessible_node(&tree, "Light mode theme", egui::accesskit::Role::ComboBox);
        let node = &tree.nodes.iter().find(|(node, _)| *node == id).unwrap().1;
        assert_eq!(node.value(), Some("Latte"), "read out as shown");

        app.apply(Action::SetTheme(crate::settings::ThemeChoice::Dark), &ctx);
        let painted = view_frame(&ctx, &mut app, vec![], view);
        assert!(
            painted.iter().all(|(text, _)| text != "Light mode theme"),
            "a fixed theme has no light and dark mode themes"
        );
        assert_eq!(
            app.settings.theme_pair.filename(false),
            Some("Latte.json"),
            "kept for when Follow system comes back"
        );
    }

    /// Beside the themes folder, a button opens the guide to writing a
    /// theme. Only the page is drawn, so the click's action is collected
    /// and never opens a browser.
    #[test]
    fn the_theme_row_links_to_the_guide_to_making_a_theme() {
        let (ctx, mut app) = accessible_app("theme-guide");
        app.backend.shutdown();
        let view = crate::ui::settings::show;
        for _ in 0..3 {
            view_frame(&ctx, &mut app, vec![], view);
        }
        let painted = view_frame(&ctx, &mut app, vec![], view);
        let guide = painted_below(&painted, "How to make a theme", 0.0).center();
        let folder = painted_below(&painted, "Open themes folder", 0.0).center();
        assert!((guide.y - folder.y).abs() < 1.0, "side by side");
        assert!(
            folder.x < guide.x,
            "the guide at the edge, like Skin Museum"
        );
        app.actions.clear();
        view_frame(
            &ctx,
            &mut app,
            pointer_click(guide, egui::PointerButton::Primary),
            view,
        );
        assert!(app.actions.iter().any(|action| matches!(action,
            Action::OpenUrl(url) if url == "https://github.com/rwojsznis/fastsonic/blob/main/docs/_reference/settings-and-files.md#custom-themes")));
    }

    /// The folder button looks and reads like the Winamp skins one, and
    /// only asks for the folder: drawing never creates or opens it.
    #[test]
    fn the_themes_folder_button_asks_to_open_the_folder() {
        let (ctx, mut app) = accessible_app("themes-folder-button");
        app.backend.shutdown();
        let view = crate::ui::settings::show;
        for _ in 0..3 {
            view_frame(&ctx, &mut app, vec![], view);
        }
        let painted = view_frame(&ctx, &mut app, vec![], view);
        let button = painted_below(&painted, "Open themes folder", 0.0).center();
        app.actions.clear();
        view_frame(
            &ctx,
            &mut app,
            pointer_click(button, egui::PointerButton::Primary),
            view,
        );
        assert!(matches!(app.actions.as_slice(), [Action::OpenThemesFolder]));
        app.actions.clear();
        app.open(Page::Settings);
        accessible_frame(&ctx, &mut app, vec![]);
        let tree = accessible_frame(&ctx, &mut app, vec![]);
        accessible_node(&tree, "Open themes folder", egui::accesskit::Role::Button);
        wait_for_themes(&ctx, &mut app);
        assert!(
            !app.dirs.themes_dir().exists(),
            "drawing cannot open or create folders"
        );
    }

    /// Settings offers Off, the window and the tray for a start at login,
    /// and a pick is an action; a run that cannot register shows no row.
    #[test]
    fn start_with_computer_offers_three_choices_and_asks_for_the_pick() {
        use crate::autostart::{Start, State};
        let (ctx, mut app) = accessible_app("start-with-computer");
        app.backend.shutdown();
        let view = crate::ui::settings::show;
        for _ in 0..3 {
            view_frame(&ctx, &mut app, vec![], view);
        }
        let painted = view_frame(&ctx, &mut app, vec![], view);
        sidebar_text(&painted, "Start with your computer");
        sidebar_text(&painted, "With the window");
        let hidden = if cfg!(target_os = "macos") {
            "In the menu bar"
        } else {
            "In the tray"
        };
        let tray = sidebar_text(&painted, hidden).center();
        app.actions.clear();
        view_frame(
            &ctx,
            &mut app,
            pointer_click(tray, egui::PointerButton::Primary),
            view,
        );
        assert!(matches!(
            app.actions.as_slice(),
            [Action::SetStartWithComputer(Some(Start::Hidden))]
        ));
        app.actions.clear();

        // Off keeps the tray out of reach: the row says the window opens.
        app.autostart.state = Some(State::On(Start::Hidden));
        app.settings.keep_playing_in_background = false;
        let painted = view_frame(&ctx, &mut app, vec![], view);
        assert!(painted.iter().any(|(text, _)| {
            text.starts_with("Starting in the")
                && text.contains("needs Keep music playing when the window closes.")
        }));

        app.autostart.state = Some(State::Unsupported);
        let painted = view_frame(&ctx, &mut app, vec![], view);
        assert!(
            !painted.iter().any(|(text, _)| text == hidden),
            "nothing to offer where nothing can be registered"
        );
    }

    /// `wmp-skin=` pointed at the real skins folder must leave it whole: it
    /// once truncated a skin by copying it through a link onto itself.
    #[cfg(unix)]
    #[test]
    fn placing_a_demo_skin_never_writes_through_a_link_or_onto_its_source() {
        use std::os::unix::fs::symlink;
        let root = std::env::temp_dir().join(format!("fastsonic-demo-skin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let real = root.join("real");
        std::fs::create_dir_all(&real).unwrap();
        let skin = real.join("skin.wmz");
        std::fs::write(&skin, b"the skin").unwrap();
        let read = |path: &std::path::Path| std::fs::read(path).unwrap();

        // A plain copy, and the source stays put.
        let plain = root.join("plain/skins");
        assert_eq!(place_skin(&skin, &plain).unwrap(), "skin.wmz");
        assert_eq!(read(&plain.join("skin.wmz")), b"the skin");

        // The folder the skin is already in: nothing to write.
        assert_eq!(place_skin(&skin, &real).unwrap(), "skin.wmz");
        assert_eq!(read(&skin), b"the skin");

        // A linked skins folder is refused, even though the source is there.
        let linked = root.join("linked");
        std::fs::create_dir_all(&linked).unwrap();
        symlink(&real, linked.join("skins")).unwrap();
        assert!(place_skin(&skin, &linked.join("skins")).is_err());
        assert_eq!(read(&skin), b"the skin");

        // So is a linked config folder above it.
        symlink(&root, root.join("config")).unwrap();
        assert!(place_skin(&skin, &root.join("config/real")).is_err());
        assert_eq!(read(&skin), b"the skin");

        // A link where the copy goes is replaced; what it points at is not
        // touched, however that file is reached.
        let other = root.join("other.wmz");
        std::fs::write(&other, b"another skin").unwrap();
        let folder = root.join("links");
        std::fs::create_dir_all(&folder).unwrap();
        symlink(&other, folder.join("skin.wmz")).unwrap();
        assert_eq!(place_skin(&skin, &folder).unwrap(), "skin.wmz");
        assert_eq!(read(&other), b"another skin");
        assert!(
            !std::fs::symlink_metadata(folder.join("skin.wmz"))
                .unwrap()
                .file_type()
                .is_symlink()
        );

        // A link back to the source itself: nothing to write.
        let looped = root.join("looped");
        std::fs::create_dir_all(&looped).unwrap();
        symlink(&skin, looped.join("skin.wmz")).unwrap();
        assert_eq!(place_skin(&skin, &looped).unwrap(), "skin.wmz");
        assert_eq!(read(&skin), b"the skin");

        // A hard link shares the source's contents; it is replaced too.
        let hard = root.join("hard");
        std::fs::create_dir_all(&hard).unwrap();
        std::fs::hard_link(&skin, hard.join("skin.wmz")).unwrap();
        assert_eq!(place_skin(&skin, &hard).unwrap(), "skin.wmz");
        assert_eq!(read(&skin), b"the skin");
        assert_eq!(read(&hard.join("skin.wmz")), b"the skin");

        let _ = std::fs::remove_dir_all(root);
    }

    /// A Windows Media Player skin is listed under its own title, even from
    /// a `.zip`, each kind of skin has its own source, and choosing one asks
    /// for it.
    #[test]
    fn the_mini_player_settings_give_each_kind_of_skin_its_own_source() {
        let (ctx, mut app) = accessible_app("settings-media-player-skin");
        app.backend.shutdown();
        let folder = app.dirs.skins_dir();
        std::fs::create_dir_all(&folder).unwrap();
        let archive = crate::skin::zip::write(&[(
            "chrome.wms",
            br#"<VIEW width="30" height="20"/>"#.as_slice(),
            false,
        )]);
        std::fs::write(folder.join("chrome.zip"), archive).unwrap();
        let view = crate::ui::settings::show;
        let size = egui::vec2(1280.0, 6000.0);
        // The folder is listed on another thread.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut painted = view_frame_sized(&ctx, &mut app, vec![], view, size);
        while !painted.iter().any(|(text, _)| text == "chrome") {
            assert!(
                std::time::Instant::now() < deadline,
                "the skins were not listed: {painted:?}"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
            painted = view_frame_sized(&ctx, &mut app, vec![], view, size);
        }
        let player = sidebar_text(&painted, "Windows Media Player");
        let chip = sidebar_text(&painted, "chrome");
        assert!(chip.top() > player.top(), "listed under its own title");
        // Only the Mini player section: MilkDrop has a folder of its own.
        let section =
            sidebar_text(&painted, "Mini player").top()..sidebar_text(&painted, "MilkDrop").top();
        let count = |wanted: &str| {
            painted
                .iter()
                .filter(|(text, rect)| text == wanted && section.contains(&rect.top()))
                .count()
        };
        assert_eq!(count("Winamp"), 1);
        assert_eq!(count("Windows Media Player"), 1);
        assert_eq!(count("chrome"), 1);
        assert_eq!(count("Skin Museum"), 1);
        assert_eq!(count("Windows Media Player Skins Collection"), 1);
        // One folder holds both kinds, so one button opens it, on its own row.
        assert_eq!(count("Skins folder"), 1);
        assert_eq!(count("Open folder"), 1);
        app.actions.clear();
        view_frame_sized(
            &ctx,
            &mut app,
            pointer_click(chip.center(), egui::PointerButton::Primary),
            view,
            size,
        );
        // The tall page shows Storage too, which asks for its sizes.
        app.actions
            .retain(|action| !matches!(action, Action::MeasureStorage));
        assert!(matches!(
            app.actions.as_slice(),
            [Action::SetSkin(Some(name))] if name == "chrome.zip"
        ));
        let _ = std::fs::remove_dir_all(folder.parent().unwrap().parent().unwrap());
    }

    /// The mini player draws a Windows Media Player skin at its own size,
    /// one skin pixel per screen pixel by default, and its buttons run
    /// their `onClick` scripts.
    #[test]
    fn a_media_player_skin_fills_the_mini_player_and_its_buttons_play() {
        let (ctx, mut app) = accessible_app("winamp-media-player-skin");
        app.backend.set_offline(true);
        let picture = |width: u32, height: u32| {
            let image = image::RgbImage::from_pixel(width, height, image::Rgb([40, 40, 40]));
            let mut png = std::io::Cursor::new(Vec::new());
            image.write_to(&mut png, image::ImageFormat::Png).unwrap();
            png.into_inner()
        };
        let definition = br#"<THEME><VIEW backgroundImage="back.png">
            <BUTTON id="play" left="10" top="10" image="button.png"
                onClick="player.controls.play();"/>
            <BUTTON id="next" left="40" top="10" image="button.png"
                onClick="player.controls.next();"/>
            </VIEW></THEME>"#;
        let archive = crate::skin::zip::write(&[
            ("chrome.wms", definition.as_slice(), false),
            ("back.png", &picture(120, 60), false),
            ("button.png", &picture(20, 20), false),
        ]);
        let skin = crate::skin::Skin::from_archive("chrome", &archive).unwrap();
        app.winamp
            .wear(Some("chrome.wmz".into()), std::sync::Arc::new(skin));
        app.settings.winamp_window = true;
        app.settings.skin = Some("chrome.wmz".into());
        let size = crate::ui::winamp::initial_size(&app.settings, &app.winamp.skin);
        assert_eq!(size, egui::vec2(120.0, 60.0));
        // The skin runs once a frame, as the app's update runs it, and
        // hears the pointer through the actions the view leaves.
        let draw = |app: &mut App, events: Vec<egui::Event>| {
            app.run_wmp_skin(&ctx);
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    events,
                    ..Default::default()
                },
                |ui| crate::ui::winamp::show(app, ui),
            );
            output.textures_delta.clear();
            let (heard, others): (Vec<_>, Vec<_>) = std::mem::take(&mut app.actions)
                .into_iter()
                .partition(|action| matches!(action, Action::WmpInput { .. }));
            app.actions = others;
            for action in heard {
                app.apply(action, &ctx);
            }
            app.run_wmp_skin(&ctx);
            output
        };
        fn pictures(shape: &egui::epaint::Shape) -> usize {
            match shape {
                egui::epaint::Shape::Mesh(_) => 1,
                egui::epaint::Shape::Vec(shapes) => shapes.iter().map(pictures).sum(),
                _ => 0,
            }
        }
        // Pictures are decoded on the skin's worker and drawn once there.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut drawn = 0;
        while drawn < 3 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
            let output = draw(&mut app, Vec::new());
            drawn = output
                .shapes
                .iter()
                .map(|clipped| pictures(&clipped.shape))
                .sum();
        }
        assert_eq!(drawn, 3, "the background and both buttons");
        app.actions.clear();
        draw(
            &mut app,
            pointer_click(egui::pos2(50.0, 20.0), egui::PointerButton::Primary),
        );
        assert!(matches!(app.actions.as_slice(), [Action::Next]));
        app.backend.shutdown();
    }

    /// Settings > Storage names each size beside its row, measured in the
    /// background, and measures again after each clear. Only the Settings
    /// page is drawn, and without the sample library: its playing song's
    /// cover would download into the artwork cache under test, for the
    /// media controls and the accent colour, whenever the network answers.
    #[test]
    fn storage_shows_measured_sizes_and_refreshes_after_clearing() {
        use crate::storage::Size;
        let (ctx, mut app) = unpopulated_app("storage-sizes");
        app.backend.set_offline(true);
        app.offline = true;
        app.audio_cache = None;
        let _ = std::fs::remove_dir_all(app.dirs.art_cache_dir());
        let _ = std::fs::remove_dir_all(app.dirs.audio_cache_dir());
        std::fs::create_dir_all(&app.dirs.state).unwrap();
        std::fs::create_dir_all(app.dirs.art_cache_dir()).unwrap();
        std::fs::create_dir_all(app.dirs.audio_cache_dir().join("nested")).unwrap();
        std::fs::write(app.dirs.art_cache_dir().join("sample"), [0; 13]).unwrap();
        std::fs::write(app.dirs.audio_cache_dir().join("nested/sample"), [0; 27]).unwrap();
        std::fs::write(app.dirs.history_file(), [b' '; 1_500]).unwrap();
        // One frame of the page, without taking the backend's answers.
        let painted = |app: &mut App| -> Vec<String> {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 20_000.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| crate::ui::settings::show(app, ui));
            output.textures_delta.clear();
            for action in std::mem::take(&mut app.actions) {
                app.apply(action, &ctx);
            }
            let mut said = Vec::new();
            fn walk(shape: &egui::epaint::Shape, said: &mut Vec<String>) {
                match shape {
                    egui::epaint::Shape::Text(text) => said.push(text.galley.job.text.clone()),
                    egui::epaint::Shape::Vec(shapes) => {
                        shapes.iter().for_each(|shape| walk(shape, said))
                    }
                    _ => {}
                }
            }
            for clipped in &output.shapes {
                walk(&clipped.shape, &mut said);
            }
            said
        };
        let wait = |app: &mut App, expected: [Size; 3]| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                painted(app);
                app.background_frame(&ctx);
                if app.storage_usage.sizes == expected {
                    break painted(app);
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "expected {expected:?}, got {:?}",
                    app.storage_usage.sizes
                );
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };

        let said = wait(
            &mut app,
            [Size::Bytes(13), Size::Bytes(27), Size::Bytes(1_500)],
        );
        for label in [
            "Artwork cache · 13 B",
            "Audio cache · 27 B",
            "Play history · 1.5 kB",
        ] {
            assert!(said.iter().any(|text| text == label), "{label}: {said:?}");
        }

        app.apply(Action::ClearArtCache, &ctx);
        let said = painted(&mut app);
        assert!(
            said.iter().any(|text| text == "Artwork cache · Checking…"),
            "{said:?}"
        );
        wait(
            &mut app,
            [Size::Bytes(0), Size::Bytes(27), Size::Bytes(1_500)],
        );

        app.apply(Action::ClearAudioCache, &ctx);
        assert!(painted(&mut app).iter().any(|text| text == "Clearing…"));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while app.clearing_audio_cache {
            assert!(
                std::time::Instant::now() < deadline,
                "audio clear timed out"
            );
            app.background_frame(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(painted(&mut app).iter().any(|text| text == "Clear audio"));
        wait(
            &mut app,
            [Size::Bytes(0), Size::Bytes(0), Size::Bytes(1_500)],
        );
        app.backend.shutdown();
    }

    /// Discography placeholders fill the old grid, including any space
    /// below it such as a Load more button's, at every width.
    #[test]
    fn discography_placeholders_fill_the_previous_grid_height() {
        use crate::ui::widgets;

        let (ctx, mut app) = accessible_app("discography-placeholder-height");
        for light in [false, true] {
            ctx.set_theme(if light {
                egui::Theme::Light
            } else {
                egui::Theme::Dark
            });
            for width in [760.0, 1280.0] {
                for count in [1, 8, 20] {
                    for footer in [0.0, 32.0] {
                        let input = || egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width, 6000.0),
                            )),
                            ..Default::default()
                        };
                        let mut loaded_height = 0.0;
                        let mut output = ctx.run_ui(input(), |ui| {
                            ui.set_width(width - 298.0);
                            loaded_height = ui
                                .scope(|ui| {
                                    widgets::grid(ui, |ui| {
                                        for index in 0..count {
                                            let album = super::album(index % RECORDS.len());
                                            widgets::card(
                                                ui,
                                                &mut app,
                                                None,
                                                &album.name,
                                                "2026 • Album",
                                                widgets::CardCover::square(false),
                                            );
                                        }
                                    });
                                    ui.add_space(footer);
                                })
                                .response
                                .rect
                                .height();
                        });
                        output.textures_delta.clear();
                        let palette = app.palette;
                        let mut skeleton_height = 0.0;
                        let mut output = ctx.run_ui(input(), |ui| {
                            ui.set_width(width - 298.0);
                            skeleton_height = ui
                                .scope(|ui| {
                                    widgets::grid(ui, |ui| {
                                        widgets::skeleton_cards_filling(
                                            ui,
                                            &palette,
                                            count,
                                            false,
                                            loaded_height,
                                        );
                                    });
                                })
                                .response
                                .rect
                                .height();
                        });
                        output.textures_delta.clear();
                        assert!(
                            (skeleton_height - loaded_height).abs() <= 1.0,
                            "{width}px, light={light}, {count} cards, footer={footer}: \
                             loaded {loaded_height}, skeletons {skeleton_height}"
                        );
                    }
                }
            }
        }
        app.backend.shutdown();
    }

    /// Choosing a discography category for the first time must not move the
    /// page: placeholders replace the old category and keep its height
    /// until the chosen category arrives.
    #[test]
    fn a_discography_category_keeps_the_page_scrolled_while_it_loads() {
        for width in [760.0, 1280.0] {
            for light in [false, true] {
                check_discography_category_scroll(width, light);
            }
        }
    }

    /// The category change at one window width and theme.
    fn check_discography_category_scroll(width: f32, light: bool) {
        use egui::accesskit::Role;

        let (ctx, mut app) = accessible_app(&format!("discography-filter-scroll-{width}-{light}"));
        app.settings.theme = if light {
            crate::settings::ThemeChoice::Light
        } else {
            crate::settings::ThemeChoice::Dark
        };
        let releases = |name: &str| -> PagedList<Album> {
            let mut list = PagedList::default();
            list.absorb(
                0,
                super::page(
                    (0..20)
                        .map(|index| {
                            let mut album = super::album(index % RECORDS.len());
                            album.name = format!("{name} {index}");
                            album.uri = album_uri(&format!("{name}-{index}"));
                            album
                        })
                        .collect(),
                ),
            );
            list
        };
        // More than six placeholders' worth: keeping the old height must
        // work for a long discography too.
        app.artist_pages.get_mut("art0").unwrap().albums.insert(
            DiscographyFilter::All.groups().to_string(),
            releases("Previous release"),
        );
        let page = Page::Artist("art0".into());
        app.open(page.clone());
        let scrolled_id = egui::Id::new(("page-scrolled", page.encode()));
        let singles = DiscographyFilter::Singles.label();
        let screen = egui::vec2(width, 900.0);
        let mut time = 0.0;
        let mut draw = |app: &mut App, events: Vec<egui::Event>| {
            time += 1.0 / 60.0;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| app.frame_ui(ui),
            );
            output.textures_delta.clear();
            let offset = ctx
                .data(|data| data.get_temp::<f32>(scrolled_id))
                .unwrap_or(0.0);
            let tree = output.platform_output.accesskit_update.unwrap();
            (offset, tree)
        };
        for _ in 0..4 {
            draw(&mut app, Vec::new());
        }
        let wheel = |notches: f32| {
            vec![
                egui::Event::PointerMoved(egui::pos2(550.0, 400.0)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: egui::vec2(0.0, -notches),
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        let chip_bounds = |tree: &egui::accesskit::TreeUpdate| {
            tree.nodes
                .iter()
                .find(|(_, node)| node.role() == Role::Button && node.label() == Some(singles))
                .and_then(|(_, node)| node.bounds())
        };
        // egui smooths a wheel notch over a few frames, so let the page come
        // to rest after each one before reading the chip's position.
        macro_rules! settle {
            () => {{
                let mut last = f32::NAN;
                let mut still = 0;
                let mut offset = 0.0;
                for _ in 0..120 {
                    offset = draw(&mut app, Vec::new()).0;
                    if (offset - last).abs() < 0.01 {
                        still += 1;
                    } else {
                        still = 0;
                    }
                    last = offset;
                    if still >= 3 {
                        break;
                    }
                }
                offset
            }};
        }
        // Scroll until the chips sit near the top, with the long grid
        // below them filling the rest of the window.
        let mut at = None;
        let mut before = 0.0;
        let mut direction = 1.0;
        for _ in 0..20 {
            let (offset, tree) = draw(&mut app, Vec::new());
            let Some(bounds) = chip_bounds(&tree) else {
                draw(&mut app, wheel(direction));
                settle!();
                continue;
            };
            if bounds.y0 >= 60.0 && bounds.y1 <= 200.0 {
                before = offset;
                at = Some(egui::pos2(
                    ((bounds.x0 + bounds.x1) / 2.0) as f32,
                    ((bounds.y0 + bounds.y1) / 2.0) as f32,
                ));
                break;
            }
            direction = if bounds.y0 < 60.0 { -1.0 } else { 1.0 };
            draw(&mut app, wheel(direction));
            settle!();
        }
        let at = at.unwrap_or_else(|| panic!("no visible {singles:?} chip"));
        assert!(before > 0.0, "the page must be scrolled to show the jump");
        draw(
            &mut app,
            vec![
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        let after = settle!();
        assert_eq!(
            app.artist_pages["art0"].filter,
            DiscographyFilter::Singles,
            "the click must select the chip"
        );
        assert!(
            (after - before).abs() <= 1.0,
            "selecting {singles:?} moved the page from {before} to {after}"
        );

        let (_, tree) = draw(&mut app, Vec::new());
        assert!(
            tree.nodes.iter().any(|(_, node)| {
                node.label() == Some("Loading…") || node.value() == Some("Loading…")
            }),
            "the chosen category shows loading placeholders"
        );
        assert!(
            tree.nodes.iter().all(|(_, node)| {
                !node
                    .label()
                    .is_some_and(|label| label.starts_with("Previous release "))
            }),
            "the previous category's cards must disappear while loading"
        );

        // The answer arrives with as many cards as the list it replaces, so
        // taking its place must leave the reader where they were.
        app.artist_pages.get_mut("art0").unwrap().albums.insert(
            DiscographyFilter::Singles.groups().to_string(),
            releases("Chosen single"),
        );
        let loaded = settle!();
        assert!(
            (loaded - before).abs() <= 1.0,
            "loading {singles:?} moved the page from {before} to {loaded}"
        );
        let (_, tree) = draw(&mut app, Vec::new());
        assert!(
            tree.nodes.iter().any(|(_, node)| {
                node.label()
                    .is_some_and(|label| label.starts_with("Chosen single "))
            }),
            "the chosen category replaces the placeholders"
        );
        app.backend.shutdown();
    }

    #[test]
    fn song_menu_copies_the_title_and_artists_from_a_submenu() {
        let (ctx, mut app) = accessible_app("song-menu-copy-details");
        let mut item = songs().0[0].clone();
        item.artists = vec![
            ArtistRef {
                id: Some("first".into()),
                name: "Lumen".into(),
                uri: Some(artist_uri("first")),
            },
            ArtistRef {
                id: None,
                name: "Guest".into(),
                uri: None,
            },
        ];
        let title = item.name.clone();
        app.search.results = Loadable::Loaded(SearchResults {
            tracks: Some(page(vec![item])),
            ..Default::default()
        });
        let search = crate::ui::search::show;
        for (label, expected) in [
            ("Song title", title.clone()),
            ("Artist", "Lumen, Guest".to_string()),
            ("Artist and song title", format!("Lumen, Guest - {title}")),
        ] {
            view_frame(&ctx, &mut app, vec![], search);
            let text = view_frame(&ctx, &mut app, vec![], search);
            let pos = text
                .iter()
                .find(|(text, _)| text == &title)
                .expect("top result title")
                .1
                .center();
            view_frame(
                &ctx,
                &mut app,
                pointer_click(pos, egui::PointerButton::Secondary),
                search,
            );
            let text = view_frame(&ctx, &mut app, vec![], search);
            assert!(
                !text.iter().any(|(text, _)| text == "Song title"),
                "the copy entries stay inside the submenu"
            );
            let details = text
                .iter()
                .find(|(text, _)| text == "Copy details")
                .expect("the song menu offers Copy details")
                .1
                .center();
            view_frame(
                &ctx,
                &mut app,
                pointer_click(details, egui::PointerButton::Primary),
                search,
            );
            view_frame(&ctx, &mut app, vec![], search);
            let text = view_frame(&ctx, &mut app, vec![], search);
            let entry = text
                .iter()
                .rev()
                .find(|(text, _)| text == label)
                .unwrap_or_else(|| panic!("Copy details is missing {label}"))
                .1
                .center();
            app.actions.clear();
            view_frame(
                &ctx,
                &mut app,
                pointer_click(entry, egui::PointerButton::Primary),
                search,
            );
            assert!(
                matches!(app.actions.as_slice(), [Action::CopyText(text)] if text == &expected),
                "{label}: {:?}",
                app.actions
            );
        }
        app.backend.shutdown();
    }

    /// A song can come without a title or artist, so each entry needs only
    /// what it copies, and a song with neither has no submenu.
    #[test]
    fn copy_details_offers_only_what_the_song_has() {
        for (case, title, artist, offered) in [
            ("no-title", "", "Lumen", &["Artist"][..]),
            ("no-artist", "Fragments", "", &["Song title"][..]),
            ("neither", "", "", &[][..]),
        ] {
            let (ctx, mut app) = accessible_app(&format!("song-menu-copy-{case}"));
            let mut song = songs().0[0].clone();
            song.name = title.into();
            song.artists = (!artist.is_empty())
                .then(|| ArtistRef {
                    name: artist.into(),
                    ..Default::default()
                })
                .into_iter()
                .collect();
            let song = PlayableItem::Track(song);
            let draw = |app: &mut App, events| {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1280.0, 800.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| crate::ui::widgets::item_menu(ui, app, &song, None, None),
                );
                output.textures_delta.clear();
                fn walk(shape: &egui::epaint::Shape, text: &mut Vec<(String, egui::Rect)>) {
                    match shape {
                        egui::epaint::Shape::Text(shape) => text.push((
                            shape.galley.job.text.clone(),
                            shape.galley.rect.translate(shape.pos.to_vec2()),
                        )),
                        egui::epaint::Shape::Vec(shapes) => {
                            shapes.iter().for_each(|shape| walk(shape, text));
                        }
                        _ => {}
                    }
                }
                let mut text = Vec::new();
                for shape in &output.shapes {
                    walk(&shape.shape, &mut text);
                }
                text
            };
            draw(&mut app, vec![]);
            let text = draw(&mut app, vec![]);
            let details = text.iter().find(|(text, _)| text == "Copy details");
            let Some((_, details)) = details else {
                assert!(offered.is_empty(), "{case}: Copy details is missing");
                app.backend.shutdown();
                continue;
            };
            assert!(
                !offered.is_empty(),
                "{case}: Copy details has nothing to copy"
            );
            draw(
                &mut app,
                pointer_click(details.center(), egui::PointerButton::Primary),
            );
            draw(&mut app, vec![]);
            let text = draw(&mut app, vec![]);
            for label in ["Song title", "Artist", "Artist and song title"] {
                assert_eq!(
                    text.iter().any(|(text, _)| text == label),
                    offered.contains(&label),
                    "{case}: {label}"
                );
            }
            let entry = text
                .iter()
                .find(|(text, _)| text == offered[0])
                .expect("the submenu's entry")
                .1
                .center();
            app.actions.clear();
            draw(&mut app, pointer_click(entry, egui::PointerButton::Primary));
            let expected = if title.is_empty() { artist } else { title };
            assert!(
                matches!(app.actions.as_slice(), [Action::CopyText(text)] if text == expected),
                "{case}: {:?}",
                app.actions
            );
            app.backend.shutdown();
        }
    }

    /// Hovering the player bar's play button with a custom dark theme fills
    /// it in the theme's text colour, never a hard-coded white.
    #[test]
    fn the_play_buttons_hover_follows_a_custom_theme() {
        let (ctx, mut app) = accessible_app("player-bar-play-hover");
        app.palette = crate::theme::Palette {
            text: egui::Color32::from_rgb(0xff, 0x00, 0x3c),
            accent: egui::Color32::from_rgb(0xff, 0x00, 0x3c),
            accent_hover: egui::Color32::from_rgb(0xff, 0x29, 0x5b),
            on_accent: egui::Color32::from_rgb(0x06, 0x04, 0x00),
            ..crate::theme::Palette::dark()
        };
        let mut time = 0.0;
        let mut draw = |app: &mut App, pos: egui::Pos2| {
            time += 1.0;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 800.0),
                    )),
                    time: Some(time),
                    events: vec![egui::Event::PointerMoved(pos)],
                    ..Default::default()
                },
                |ui| crate::ui::player_bar::show(app, ui),
            );
            output.textures_delta.clear();
            // The play disc is the bar's only circle this large.
            fn discs(shape: &egui::epaint::Shape, found: &mut Vec<egui::Color32>) {
                match shape {
                    egui::epaint::Shape::Circle(circle) if circle.radius > 17.0 => {
                        found.push(circle.fill);
                    }
                    egui::epaint::Shape::Vec(shapes) => {
                        shapes.iter().for_each(|shape| discs(shape, found));
                    }
                    _ => {}
                }
            }
            let mut found = Vec::new();
            output
                .shapes
                .iter()
                .for_each(|clipped| discs(&clipped.shape, &mut found));
            found
        };

        // #when the pointer rests on the play button
        let play = egui::pos2(640.0, 800.0 - crate::theme::PLAYER_BAR_HEIGHT / 2.0 - 10.0);
        for _ in 0..3 {
            draw(&mut app, play);
        }
        let fills = draw(&mut app, play);

        // #then the disc grows in the theme's own hover, not white
        assert_eq!(fills, vec![app.palette.text_hover()]);
        assert_ne!(fills[0], egui::Color32::WHITE);
        app.backend.shutdown();
    }

    /// A search page filtered to one kind asks for the next page as it
    /// nears the end of the first, shows it loading at the end, and asks
    /// for no other meanwhile; All asks for none.
    #[test]
    fn a_filtered_search_page_asks_for_more_as_it_nears_the_end() {
        use crate::backend::ApiRequest;
        let (ctx, mut app) = accessible_app("search-load-more");
        app.open(Page::Search);
        let Loadable::Loaded(results) = &mut app.search.results else {
            panic!("demo search results");
        };
        let songs = results.tracks.as_mut().expect("demo songs");
        let shown = songs.items.len() as u32;
        songs.next = Some(shown.to_string());
        let asks = |app: &mut App| {
            app.actions.clear();
            view_frame(&ctx, app, vec![], crate::ui::search::show);
            let asked = app
                .actions
                .iter()
                .any(|action| matches!(action, Action::LoadMore(Page::Search)));
            app.actions.clear();
            asked
        };
        let painted = |app: &mut App, text: &str| {
            let frame = view_frame(&ctx, app, vec![], crate::ui::search::show);
            frame.iter().any(|(painted, _)| painted.contains(text))
        };

        assert!(!asks(&mut app), "All shows the first set");
        app.search.filter = SearchFilter::Songs;
        assert!(asks(&mut app));
        app.apply(Action::LoadMore(Page::Search), &ctx);
        let asked: Vec<_> = app
            .backend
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
            .collect();
        assert_eq!(asked, [("Bonobo".to_string(), SearchFilter::Songs, shown)]);
        assert!(painted(&mut app, "Loading…"));
        assert!(!asks(&mut app), "one page at a time");

        app.search.filter = SearchFilter::All;
        assert!(!painted(&mut app, "Loading…"), "All is not loading");

        app.search.filter = SearchFilter::Songs;
        app.search.more = None;
        app.search.more_error = Some("network error: offline".into());
        assert!(painted(&mut app, "Couldn't load more results"));
        assert!(!asks(&mut app), "a failed page is not asked for again");
        app.backend.shutdown();
    }

    /// The format the engine reports for the song playing shows under its
    /// artist at every window width, clear of the heart and the transport,
    /// and a format it holds for another song is never drawn under this one.
    #[test]
    fn the_songs_format_shows_in_a_narrow_window_too() {
        let (ctx, mut app) = accessible_app("format-line");
        let format = |tree: &egui::accesskit::TreeUpdate| {
            tree.nodes.iter().find_map(|(_, node)| {
                (node.role() == egui::accesskit::Role::Label
                    && node.value() == Some("FLAC 24/44.1"))
                .then(|| node.bounds())
                .flatten()
            })
        };
        for width in (760..=1600).step_by(40) {
            let width = width as f32;
            listeners_frame(&ctx, &mut app, width, vec![]);
            let tree = listeners_frame(&ctx, &mut app, width, vec![]);
            let shown = format(&tree).unwrap_or_else(|| panic!("no format at {width}"));
            let heart = button_bounds(&tree, "Add to playlist").expect("the heart");
            let previous = button_bounds(&tree, "Previous").expect("Previous");
            assert!(shown.y0 > 700.0, "in the player bar at {width}");
            assert!(shown.x1 <= heart.x0, "beside the heart at {width}");
            assert!(heart.x1 <= previous.x0, "clear of the transport at {width}");
        }

        if let Some(format) = &mut app.local.format {
            format.uri = "sonic:track:another".into();
        }
        listeners_frame(&ctx, &mut app, 1280.0, vec![]);
        let tree = listeners_frame(&ctx, &mut app, 1280.0, vec![]);
        assert!(format(&tree).is_none(), "another song's format");
        app.backend.shutdown();
    }

    /// A song still opening has no format yet. Its title waits where it will
    /// be once it has one, so skipping to it does not move the words twice;
    /// with no format to come, the title and artist sit centred.
    #[test]
    fn a_song_still_opening_keeps_room_for_its_format() {
        let (ctx, mut app) = accessible_app("format-room");
        let title = app.now_playing().expect("the demo plays a song").title;
        let top = |app: &mut App| {
            let text = view_frame(&ctx, app, vec![], crate::ui::player_bar::show);
            let title = text.iter().find(|(text, _)| *text == title);
            title.expect("the title is drawn").1.top()
        };
        let playing = top(&mut app);
        app.local.format = None;
        app.local.playback = Playback::Loading;
        assert_eq!(top(&mut app), playing, "still opening");
        app.local.playback = Playback::Paused;
        assert_eq!(top(&mut app), playing + 8.5, "centred without a format");
        app.backend.shutdown();
    }
}
