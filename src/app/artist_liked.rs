//! An artist's liked songs: the ones in Liked Songs that credit them, how
//! many there are for the artist's page, and playing them.
//!
//! `getStarred2` answers with every starred song at once, and the client
//! keeps the answer while Liked Songs is paged through. Having them all
//! costs one request however many there are, so an artist's page asks for
//! all of them and its count is exact.

use super::*;

impl App {
    /// Loads what the page now open shows. An artist's page and their liked
    /// songs need all of Liked Songs, and a read of it that failed is tried
    /// again by the next page to need it.
    pub(super) fn load_opened(&mut self, page: Page) {
        if self.is_connected() {
            let liked = &self.library.liked;
            match &page {
                Page::LikedSongs if liked.error.is_none() => {}
                Page::LikedSongs | Page::Artist(_) | Page::ArtistLikedSongs(_) => {
                    self.library.liked.error = None;
                    self.load_more(Page::LikedSongs);
                }
                _ => {}
            }
            // The name and picture at the top.
            if let Page::ArtistLikedSongs(id) = &page {
                self.ensure_loaded(Page::Artist(id.clone()));
            }
        }
        self.ensure_loaded(page);
    }

    /// Whether something is waiting for all of Liked Songs rather than the
    /// part a list has scrolled to: the list being sorted, or read again over
    /// rows that are out of date, an artist's page, or an artist's liked songs
    /// that Next and Previous step through before the last session is resumed.
    pub(super) fn every_liked_song_wanted(&self) -> bool {
        self.table_sorts.contains_key(&Page::LikedSongs)
            || self.library.liked.refreshing
            || matches!(self.page(), Page::Artist(_) | Page::ArtistLikedSongs(_))
            || (self.resume_only()
                && self
                    .resume_context
                    .as_deref()
                    .is_some_and(|context| convert::id_of(context, Kind::ArtistLiked).is_some()))
    }

    /// The liked songs loaded so far that credit an artist, newest first.
    pub fn liked_songs_by<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a SavedTrack> {
        self.library
            .liked
            .items
            .iter()
            .filter(move |saved| saved.track.credits(id))
    }

    /// How many liked songs credit an artist, once every liked song has been
    /// counted. While the list is read again after that, the count stays
    /// what it was, so that it changes in one step.
    pub fn liked_count_by(&mut self, id: &str) -> Option<usize> {
        let liked = &self.library.liked;
        let revision = liked.revision;
        if liked.is_complete()
            && !matches!(&self.liked_count, Some((at, of, _)) if *at == revision && of == id)
        {
            let count = self.liked_songs_by(id).count();
            self.liked_count = Some((revision, id.to_string(), count));
        }
        self.liked_count
            .as_ref()
            .filter(|(_, of, _)| of == id)
            .map(|(_, _, count)| *count)
    }

    /// What an artist's liked songs are called, on their page and in the
    /// queue.
    pub fn liked_title_by(&self, id: &str) -> String {
        let name = self
            .artist_pages
            .get(id)
            .and_then(|page| page.artist.get())
            .or_else(|| self.known_artist(id))
            .map(|artist| artist.name.clone())
            .or_else(|| {
                let song = self.liked_songs_by(id).next()?;
                let credited = |artist: &&ArtistRef| artist.id.as_deref() == Some(id);
                let artist = song.track.artists.iter().find(credited)?;
                Some(artist.name.clone())
            })
            .filter(|name| !name.is_empty());
        match name {
            Some(name) => format!("Liked songs by {name}"),
            None => "Liked Songs".into(),
        }
    }

    /// Lists songs the server has just starred, the last one on top. A list
    /// that is all here takes a song the app can describe as its newest, and
    /// the server is not asked for every liked song over one heart. Otherwise
    /// it is read again, its rows staying on screen until the answer replaces
    /// them.
    pub(super) fn list_new_likes(&mut self, uris: &[&String]) {
        if uris.is_empty() || !self.library.liked.loaded_once {
            return;
        }
        let mut read_again = false;
        for uri in uris {
            let list = &self.library.liked;
            // One already listed moves up.
            let new = list.is_complete() && !list.items.iter().any(|item| item.track.uri == **uri);
            match self.credited_song(uri).filter(|_| new) {
                Some(track) => {
                    let added_at = Some(jiff::Timestamp::now().to_string());
                    let song = SavedTrack { added_at, track };
                    self.library.liked.insert(0, [song]);
                }
                None => read_again = true,
            }
        }
        if read_again {
            let list = &mut self.library.liked;
            // A page on its way is dropped when it comes, and only then is
            // the list asked for.
            let loading = list.loading;
            list.reload();
            list.loading = loading;
            if matches!(
                self.page(),
                Page::LikedSongs | Page::Artist(_) | Page::ArtistLikedSongs(_)
            ) {
                self.load_more(Page::LikedSongs);
            }
        }
    }

    /// A song with its artists' ids, from an artist's Popular songs or the
    /// details of a song that has played.
    fn credited_song(&self, uri: &str) -> Option<Track> {
        self.artist_pages
            .values()
            .filter_map(|page| page.top_tracks.get())
            .flatten()
            .find(|track| track.uri == uri)
            .or_else(|| self.track_cache.get(convert::id_of(uri, Kind::Track)?))
            .filter(|track| track.artists.iter().all(|artist| artist.id.is_some()))
            .cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::models::Artist;
    use egui::accesskit::{Action as AccessibleAction, ActionRequest, TreeId, TreeUpdate};

    fn headless_app() -> App {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let count = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "fastsonic-artist-liked-{}-{count}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let mut app = App::new(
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
        );
        app.local_ready = true;
        app.auth = AuthStatus::Connected {
            username: "test".into(),
        };
        app.backend.set_offline(true);
        for (id, name) in [("a1", "Kestrel"), ("a2", "Merlin"), ("a3", "Osprey")] {
            app.artist_pages.insert(
                id.into(),
                ArtistPage {
                    artist: Loadable::Loaded(Artist {
                        id: id.into(),
                        name: name.into(),
                        uri: convert::artist_uri(id),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            );
        }
        app
    }

    fn song(id: &str, artists: &[&str]) -> Track {
        Track {
            id: Some(id.into()),
            uri: convert::track_uri(id),
            name: format!("Song {id}"),
            duration_ms: 200_000,
            artists: artists
                .iter()
                .map(|artist| ArtistRef {
                    id: Some((*artist).into()),
                    name: (*artist).into(),
                    uri: Some(convert::artist_uri(artist)),
                })
                .collect(),
            ..Default::default()
        }
    }

    fn liked(track: Track) -> SavedTrack {
        SavedTrack {
            added_at: Some("2026-09-02T16:22:48Z".into()),
            track,
        }
    }

    /// `count` liked songs, every tenth of them by a1 as a guest of a2, and
    /// the others by a2 alone.
    fn library(count: usize) -> Vec<SavedTrack> {
        (0..count)
            .map(|index| {
                let artists: &[&str] = match index % 10 {
                    0 => &["a2", "a1"],
                    _ => &["a2"],
                };
                liked(song(&format!("s{index}"), artists))
            })
            .collect()
    }

    /// The offsets of the pages of Liked Songs asked for since the last call.
    fn asked(app: &App) -> Vec<u32> {
        app.backend
            .asked_api()
            .into_iter()
            .filter_map(|request| match request {
                ApiRequest::SavedTracks { offset, .. } => Some(offset),
                _ => None,
            })
            .collect()
    }

    fn answer(app: &mut App, library: &[SavedTrack], offset: u32) {
        let page = convert::slice(library, offset, PLAYLIST_PAGE_SIZE);
        app.handle_api(ApiResponse::SavedTracks {
            offset,
            generation: app.library.generation,
            result: Ok(page),
        });
    }

    fn fail(app: &mut App, offset: u32) {
        app.handle_api(ApiResponse::SavedTracks {
            offset,
            generation: app.library.generation,
            result: Err(crate::api::subsonic::ApiError::Network("down".into())),
        });
    }

    /// Answers every page asked for until no more are, and says which.
    fn answer_all(app: &mut App, library: &[SavedTrack]) -> Vec<u32> {
        let mut offsets = Vec::new();
        loop {
            let asked = asked(app);
            if asked.is_empty() {
                return offsets;
            }
            for offset in asked {
                answer(app, library, offset);
                offsets.push(offset);
            }
        }
    }

    /// The server's word that a song was liked or unliked.
    fn change(app: &mut App, id: &str, saved: bool) {
        app.handle_api(ApiResponse::SavedChanged {
            uris: vec![convert::track_uri(id)],
            saved,
            done: 1,
            result: Ok(()),
        });
    }

    fn uris(rows: &[SavedTrack]) -> Vec<&str> {
        rows.iter().map(|row| row.track.uri.as_str()).collect()
    }

    fn accessible_ctx() -> egui::Context {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::theme::install(&ctx);
        ctx
    }

    /// Draws the open page, one of an artist's, and leaves what it asked for
    /// in `app.actions`.
    fn draw(ctx: &egui::Context, app: &mut App, events: Vec<egui::Event>) -> TreeUpdate {
        app.actions.clear();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1240.0, 1200.0),
                )),
                events,
                ..Default::default()
            },
            |ui| match app.page().clone() {
                Page::Artist(id) => crate::ui::artist::show(app, ui, &id),
                Page::ArtistLikedSongs(id) => crate::ui::artist::liked_songs(app, ui, &id),
                page => panic!("not an artist's page: {page:?}"),
            },
        );
        output.textures_delta.clear();
        output.platform_output.accesskit_update.unwrap()
    }

    /// What the open page says, to a screen reader as on screen.
    fn said(ctx: &egui::Context, app: &mut App) -> Vec<String> {
        draw(ctx, app, Vec::new());
        draw(ctx, app, Vec::new())
            .nodes
            .iter()
            .filter_map(|(_, node)| node.label().or(node.value()))
            .map(str::to_string)
            .collect()
    }

    fn says(ctx: &egui::Context, app: &mut App, text: &str) -> bool {
        said(ctx, app).iter().any(|said| said == text)
    }

    fn click(ctx: &egui::Context, app: &mut App, label: &str) {
        let tree = draw(ctx, app, Vec::new());
        let id = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some(label))
            .unwrap_or_else(|| panic!("a {label} control"))
            .0;
        draw(
            ctx,
            app,
            vec![egui::Event::AccessKitActionRequest(ActionRequest {
                target_tree: TreeId::ROOT,
                target_node: id,
                action: AccessibleAction::Click,
                data: None,
            })],
        );
    }

    /// Opens an artist's page with every liked song here.
    fn opened(app: &mut App, library: &[SavedTrack], id: &str) {
        app.open(Page::Artist(id.into()));
        answer_all(app, library);
        assert!(app.library.liked.is_complete());
    }

    /// The server answers with the whole starred library at once, so an
    /// artist's page has all of it read, once, and then counts. Nothing says
    /// how many before that.
    #[test]
    fn an_artists_page_reads_all_of_liked_songs_once_and_then_counts() {
        let ctx = accessible_ctx();
        let mut app = headless_app();
        let library = library(120);
        app.open(Page::Artist("a1".into()));
        assert_eq!(asked(&app), [0]);
        assert!(
            !said(&ctx, &mut app)
                .iter()
                .any(|text| text.contains("Liked Songs"))
        );

        answer(&mut app, &library, 0);
        assert_eq!(app.liked_count_by("a1"), None, "more may be on the way");
        assert!(says(&ctx, &mut app, "Liked Songs"), "one of them is here");

        assert_eq!(answer_all(&mut app, &library), [50, 100]);
        assert_eq!(app.liked_count_by("a1"), Some(12));
        assert!(says(&ctx, &mut app, "Liked Songs, You've liked 12 songs"));

        app.open(Page::Artist("a2".into()));
        assert_eq!(app.liked_count_by("a2"), Some(120));
        app.open(Page::Artist("a3".into()));
        assert_eq!(app.liked_count_by("a3"), Some(0));
        assert!(
            !said(&ctx, &mut app)
                .iter()
                .any(|text| text.contains("Liked Songs"))
        );
        assert_eq!(asked(&app), [0; 0], "Liked Songs is not read again");
        app.backend.shutdown();
    }

    /// An artist's page left open last time counts as well, once the app has
    /// signed in.
    #[test]
    fn a_page_restored_at_the_start_reads_liked_songs() {
        for page in ["artist:a1", "artist-liked:a1"] {
            let mut app = headless_app();
            app.history = vec![Page::decode(page).expect(page)];
            app.handle_api(ApiResponse::Me(Ok(User::default())));
            assert_eq!(answer_all(&mut app, &library(120)), [0, 50, 100]);
            assert_eq!(app.liked_count_by("a1"), Some(12), "{page}");
            app.backend.shutdown();
        }
    }

    #[test]
    fn a_song_counts_once_for_every_artist_it_credits() {
        let mut app = headless_app();
        let library = [
            liked(song("one", &["a1"])),
            liked(song("two", &["a2", "a1", "a1"])),
            liked(song("three", &["a2"])),
        ];
        opened(&mut app, &library, "a1");
        assert_eq!(app.liked_count_by("a1"), Some(2));
        assert_eq!(app.liked_count_by("a2"), Some(2));
        assert_eq!(app.liked_count_by("a1"), Some(2));

        change(&mut app, "one", false);
        assert_eq!(app.liked_count_by("a1"), Some(1));
        assert_eq!(asked(&app), [0; 0]);

        app.reset_data();
        assert_eq!(app.liked_count_by("a1"), None, "another account's songs");
        app.backend.shutdown();
    }

    /// Before the liked songs are here, a heart under Popular tells that
    /// there is a list, though not how long it is.
    #[test]
    fn a_liked_popular_song_leads_to_the_list_before_it_has_loaded() {
        let ctx = accessible_ctx();
        let mut app = headless_app();
        let popular = song("hit", &["a1"]);
        app.artist_pages.get_mut("a1").unwrap().top_tracks = Loadable::Loaded(vec![popular]);
        app.open(Page::Artist("a1".into()));
        assert!(!says(&ctx, &mut app, "Liked Songs"));
        app.saved.insert(convert::track_uri("hit"), true);
        assert!(says(&ctx, &mut app, "Liked Songs"));

        click(&ctx, &mut app, "Liked Songs");
        assert!(matches!(
            app.actions.as_slice(),
            [Action::Open(Page::ArtistLikedSongs(id))] if id == "a1"
        ));
        app.backend.shutdown();
    }

    /// A read that fails is no error of the artist's page, which does not
    /// repeat it either. The next page to need the songs asks again, and on
    /// their own list the error shows, with Retry.
    #[test]
    fn a_failed_read_is_quiet_on_the_artists_page() {
        let ctx = accessible_ctx();
        let mut app = headless_app();
        let library = library(120);
        app.open(Page::Artist("a1".into()));
        assert_eq!(asked(&app), [0]);
        fail(&mut app, 0);
        let page = said(&ctx, &mut app);
        assert!(!page.iter().any(|text| text.contains("down")), "{page:?}");
        for _ in 0..3 {
            app.tick(&ctx);
        }
        assert_eq!(asked(&app), [0; 0]);

        app.open(Page::LikedSongs);
        assert_eq!(asked(&app), [0], "not left with another page's error");
        fail(&mut app, 0);
        app.apply(Action::Back, &ctx);
        assert_eq!(app.page(), &Page::Artist("a1".into()));
        assert_eq!(asked(&app), [0], "nor is the page gone back to");
        fail(&mut app, 0);

        app.open(Page::ArtistLikedSongs("a1".into()));
        assert_eq!(asked(&app), [0], "the list needs them");
        answer(&mut app, &library, 0);
        assert_eq!(asked(&app), [50]);
        fail(&mut app, 50);
        assert_eq!(asked(&app), [0; 0], "a failure waits for Retry");
        let list = said(&ctx, &mut app);
        assert!(list.iter().any(|text| text.contains("down")), "{list:?}");
        assert!(list.iter().any(|text| text.starts_with("Play Song s0,")));
        click(&ctx, &mut app, "Retry");
        app.apply_actions(&ctx);
        assert_eq!(answer_all(&mut app, &library), [50, 100]);
        assert_eq!(app.liked_count_by("a1"), Some(12));
        app.backend.shutdown();
    }

    /// Liking a song on the artist's page lists it at once: its details are
    /// on screen and the liked songs are all here, so the server is not
    /// asked for the whole library over one heart.
    #[test]
    fn a_popular_song_joins_the_list_when_it_is_liked() {
        let ctx = accessible_ctx();
        let mut app = headless_app();
        let popular = ["hit", "other"].map(|id| song(id, &["a1"]));
        app.artist_pages.get_mut("a1").unwrap().top_tracks = Loadable::Loaded(popular.to_vec());
        opened(&mut app, &library(20), "a1");
        assert!(says(&ctx, &mut app, "Liked Songs, You've liked 2 songs"));

        // As an album dropped on Liked Songs may, one song is named twice.
        let uris = ["hit", "other", "hit"].map(convert::track_uri).to_vec();
        app.set_saved(uris.clone(), true);
        app.handle_api(ApiResponse::SavedChanged {
            uris,
            saved: true,
            done: 3,
            result: Ok(()),
        });
        let listed = &app.library.liked;
        let top: Vec<&str> = listed.items[..3]
            .iter()
            .map(|saved| saved.track.id.as_deref().unwrap())
            .collect();
        assert_eq!(top, ["other", "hit", "s0"], "the last one liked is on top");
        assert!(listed.items[0].added_at.is_some());
        assert_eq!(listed.total, Some(22));
        assert_eq!(asked(&app), [0; 0]);
        assert!(says(&ctx, &mut app, "Liked Songs, You've liked 4 songs"));
        app.backend.shutdown();
    }

    /// The list is read again after a like of a song the app cannot describe.
    /// Until the answer is here the rows and the count stand, so nothing on
    /// the page goes away and comes back.
    #[test]
    fn a_like_that_needs_the_list_read_again_takes_nothing_off_the_page() {
        let ctx = accessible_ctx();
        let mut app = headless_app();
        let mut library = library(120);
        opened(&mut app, &library, "a1");
        assert!(says(&ctx, &mut app, "Liked Songs, You've liked 12 songs"));
        change(&mut app, "new", true);
        library.insert(0, liked(song("new", &["a1"])));
        for offset in [0, 50, 100] {
            assert_eq!(asked(&app), [offset]);
            assert!(app.library.liked.items.len() >= 120, "no row goes");
            assert!(says(&ctx, &mut app, "Liked Songs, You've liked 12 songs"));
            answer(&mut app, &library, offset);
        }
        assert_eq!(asked(&app), [0; 0]);
        assert!(says(&ctx, &mut app, "Liked Songs, You've liked 13 songs"));

        // The playing song's details say too little when an artist is only a
        // name, so that song is read from the server as well.
        let mut nameless = song("queued", &["a1"]);
        nameless.artists[0].id = None;
        app.track_cache.insert("queued".into(), nameless);
        change(&mut app, "queued", true);
        assert_eq!(asked(&app), [0]);
        app.backend.shutdown();
    }

    /// A page that was on its way while songs were liked may have left the
    /// server before that. It is dropped, and the list asked for once it has
    /// come: two requests for the same page could not be told apart, and the
    /// older answer would be taken for the newer one.
    #[test]
    fn a_page_on_its_way_during_a_like_is_dropped() {
        for loaded in [&[][..], &[0], &[0, 50]] {
            let mut app = headless_app();
            let mut library = library(120);
            app.open(Page::Artist("a1".into()));
            assert_eq!(asked(&app), [0]);
            for offset in loaded {
                answer(&mut app, &library, *offset);
                asked(&app);
            }
            let before = library.clone();
            for id in ["first", "second"] {
                library.insert(0, liked(song(id, &["a1"])));
                change(&mut app, id, true);
                assert_eq!(asked(&app), [0; 0], "after {loaded:?}");
            }
            let rows = loaded.len() * 50;
            answer(&mut app, &before, rows as u32);
            assert_eq!(app.library.liked.items.len(), rows, "not taken in");
            assert_eq!(answer_all(&mut app, &library), [0, 50, 100]);
            assert_eq!(uris(&app.library.liked.items), uris(&library));
            assert_eq!(app.liked_count_by("a1"), Some(14));
            app.backend.shutdown();
        }
    }

    /// Liked Songs itself, too, is read to its end after such a like, or the
    /// rows below the first page would stay as they were, one song short.
    #[test]
    fn liked_songs_is_read_again_to_its_end() {
        let mut app = headless_app();
        let mut library = library(120);
        opened(&mut app, &library, "a1");
        app.open(Page::LikedSongs);
        library.insert(0, liked(song("new", &["a1"])));
        change(&mut app, "new", true);
        assert_eq!(answer_all(&mut app, &library), [0, 50, 100]);
        assert_eq!(uris(&app.library.liked.items), uris(&library));

        // Read for its own page alone, it loads no further than it is
        // scrolled.
        let mut app = headless_app();
        app.open(Page::LikedSongs);
        assert_eq!(answer_all(&mut app, &library), [0]);
        app.backend.shutdown();
    }

    /// An unliked song leaves a list that is still loading one shorter on the
    /// server too. The next page starts one row sooner, or the song that
    /// moved up over the gap would be passed by and never counted.
    #[test]
    fn unliking_a_song_while_the_list_loads_passes_no_other_by() {
        let mut app = headless_app();
        let mut library = library(120);
        app.open(Page::Artist("a1".into()));
        answer(&mut app, &library, 0);
        assert_eq!(asked(&app), [0, 50]);
        let before = library.clone();
        library.remove(3);
        change(&mut app, "s3", false);
        answer(&mut app, &before, 50);
        assert_eq!(answer_all(&mut app, &library), [49, 99]);
        assert_eq!(uris(&app.library.liked.items), uris(&library));
        assert_eq!(app.liked_count_by("a1"), Some(12));
        app.backend.shutdown();
    }

    /// A page of the list never fills a heart again that was just emptied.
    /// It may say what was so before the click, whether it comes before the
    /// server's answer to that or after.
    #[test]
    fn a_page_of_liked_songs_leaves_a_heart_just_changed_alone() {
        for answered_first in [false, true] {
            let mut app = headless_app();
            let mut library = library(3);
            app.open(Page::Artist("a1".into()));
            assert_eq!(asked(&app), [0]);
            let uri = convert::track_uri("s0");
            app.saved.insert(uri.clone(), true);
            app.set_saved(vec![uri.clone()], false);
            if answered_first {
                change(&mut app, "s0", false);
            }
            answer(&mut app, &library, 0);
            assert_eq!(app.is_saved(&uri), Some(false), "{answered_first}");
            if !answered_first {
                change(&mut app, "s0", false);
            }
            library.remove(0);
            answer_all(&mut app, &library);
            assert_eq!(app.is_saved(&uri), Some(false), "{answered_first}");
            assert_eq!(app.is_saved(&convert::track_uri("s1")), Some(true));
            assert_eq!(app.liked_count_by("a1"), Some(0));
            app.backend.shutdown();
        }
    }

    /// The page lists the artist's liked songs and plays them as a list of
    /// their own, which the engine reads from the server by its name, as it
    /// does Liked Songs. The queue names it and leads back to it.
    #[test]
    fn an_artists_liked_songs_play_as_a_list_of_their_own() {
        let ctx = accessible_ctx();
        let mut app = headless_app();
        opened(&mut app, &library(120), "a1");
        app.open(Page::ArtistLikedSongs("a1".into()));
        assert_eq!(asked(&app), [0; 0]);
        let page = said(&ctx, &mut app);
        for text in [
            "Liked songs by Kestrel",
            "12 songs, 40 min 0 sec",
            "Kestrel",
        ] {
            assert!(page.iter().any(|said| said == text), "{text}: {page:?}");
        }
        let rows = page.iter().filter(|said| said.starts_with("Play Song"));
        assert_eq!(rows.count(), 12);
        let menus = page.iter().filter(|said| *said == "More");
        assert_eq!(menus.count(), 12, "one for each row and none for the list");

        let context = "sonic:artist-liked:a1";
        click(&ctx, &mut app, "Play");
        app.apply_actions(&ctx);
        let request = app.queued_play.clone().expect("a play request");
        assert_eq!(request.context_uri.as_deref(), Some(context));
        assert!(request.uris.is_empty(), "the engine reads the list");
        assert_eq!(
            app.playing_from(),
            Some(PlayingFrom {
                name: "Liked songs by Kestrel".into(),
                page: Page::ArtistLikedSongs("a1".into()),
            })
        );
        assert!(app.recent_contexts.is_empty(), "not a tile on Home");

        // Shuffled, it starts at one of the artist's songs.
        app.shuffle_wanted = true;
        for _ in 0..20 {
            app.apply(
                Action::PlayContext {
                    uri: context.into(),
                    offset_uri: None,
                    offset_index: None,
                },
                &ctx,
            );
            let start = app.queued_play.clone().unwrap().offset_uri.unwrap();
            assert!(
                app.liked_songs_by("a1")
                    .any(|saved| saved.track.uri == start)
            );
        }
        app.backend.shutdown();
    }

    /// Nothing to play is said as such, once it is certain.
    #[test]
    fn a_list_without_songs_says_so_only_once_all_have_loaded() {
        const NONE: &str = "No liked songs by this artist.";
        let ctx = accessible_ctx();
        let mut app = headless_app();
        let library = library(120);
        app.open(Page::ArtistLikedSongs("a3".into()));
        assert!(!says(&ctx, &mut app, NONE));
        answer(&mut app, &library, 0);
        assert!(!says(&ctx, &mut app, NONE));
        answer_all(&mut app, &library);
        assert!(says(&ctx, &mut app, NONE));
        click(&ctx, &mut app, "Play");
        assert!(app.actions.is_empty(), "{:?}", app.actions);
        app.backend.shutdown();
    }

    /// The row a song was started from keeps its marker when a song above it
    /// is unliked, as in Liked Songs.
    #[test]
    fn the_playing_row_moves_up_with_its_song() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        opened(&mut app, &library(120), "a1");
        let context = RowContext::Context {
            uri: convert::artist_liked_uri("a1"),
            editable_playlist: None,
        };
        let song = convert::track_uri("s20");
        app.apply(
            Action::PlayFromRow {
                context: context.clone(),
                uri: song.clone(),
                index: 2,
            },
            &ctx,
        );
        assert!(app.row_is_played_copy(&context, 2, &song));
        assert!(!app.row_is_played_copy(&context, 1, &song));
        let first = convert::track_uri("s0");
        app.library.liked.retain(|saved| saved.track.uri != first);
        assert!(app.row_is_played_copy(&context, 1, &song));
        app.backend.shutdown();
    }

    /// Before the last session is resumed, Next and Previous step through the
    /// artist's songs, for which all of Liked Songs is read whatever page is
    /// open. The session is resumed as the list, not as the song alone.
    #[test]
    fn the_last_session_goes_on_through_an_artists_liked_songs() {
        let ctx = egui::Context::default();
        let mut app = headless_app();
        let library = library(120);
        app.resume_track = Some(convert::track_uri("s100"));
        app.resume_context = Some(convert::artist_liked_uri("a1"));
        app.ensure_resume_context_loaded();
        assert_eq!(app.page(), &Page::Home);
        assert_eq!(answer_all(&mut app, &library), [0, 50, 100]);
        app.apply(Action::Next, &ctx);
        assert_eq!(app.resume_track, Some(convert::track_uri("s110")));
        app.apply(Action::TogglePlay, &ctx);
        let request = app.queued_play.clone().expect("a play request");
        assert_eq!(request.context_uri, app.resume_context);
        assert_eq!(request.offset_uri, app.resume_track);
        app.backend.shutdown();

        // A read that fails is not repeated on every pass.
        let mut app = headless_app();
        app.resume_track = Some(convert::track_uri("s100"));
        app.resume_context = Some(convert::artist_liked_uri("a1"));
        app.ensure_resume_context_loaded();
        assert_eq!(asked(&app), [0]);
        fail(&mut app, 0);
        app.ensure_resume_context_loaded();
        assert_eq!(asked(&app), [0; 0]);
        app.backend.shutdown();
    }

    #[test]
    fn an_artists_liked_songs_are_a_page_of_their_own() {
        // Ids are opaque and may hold a colon.
        for id in ["a1", "a:1"] {
            let page = Page::ArtistLikedSongs(id.into());
            assert_eq!(page.encode(), format!("artist-liked:{id}"));
            assert_eq!(Page::decode(&page.encode()), Some(page));
        }
    }
}
