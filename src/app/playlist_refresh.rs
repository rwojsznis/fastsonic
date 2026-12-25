//! Keeps the playlist on screen up to date with changes made elsewhere.
//!
//! A check asks for the list of playlists, which says when each one last
//! changed, how many songs it has and which cover, without reading any of
//! their songs. Only when the songs may differ from what the page holds is
//! the playlist read again, whole, as one `getPlaylist` answers it, and it
//! takes the page's place in one step: the filter, the sort, the scroll
//! position and the picked songs stay as they are.
//!
//! Each check starts a generation of its own, so an edit, a saved change of
//! details or a Refresh since then makes its answers stale like any other.
//!
//! A smart playlist is the exception to "changed": the server picks its
//! songs only when it is read, and says that it changed then or, in Navidrome
//! before 0.60.2, whenever it is asked about. Navidrome has sent `validUntil`
//! since, for smart playlists only, which says when a read would pick again.
//! Either way it is read once a check, and never because of what a read said.

use std::collections::BTreeSet;

use super::*;
use crate::api::models::PlaylistItem;
use crate::backend::ApiResult;
use crate::model::{FreshPlaylist, MOVED_ROWS, PagedList};

/// How often the playlist on screen is checked.
pub(super) const PLAYLIST_CHECK: Duration = Duration::from_secs(5 * 60);
/// A playlist checked this recently is current enough to play from.
pub(super) const PLAYLIST_PLAY_CHECK: Duration = Duration::from_secs(60);

impl PlaylistPage {
    /// Whether a read of `generation` still says what the playlist is.
    fn is_current(&self, generation: u64) -> bool {
        self.generation == generation
            && self.details_saved_at != Some(generation)
            && self.pending_writes == 0
    }
}

impl App {
    /// Shows what the server said about the playlist on screen, and checks
    /// it again when that is due.
    pub(super) fn poll_open_playlist(&mut self, ctx: &egui::Context, now: Instant) {
        let Page::Playlist(id) = self.page().clone() else {
            return;
        };
        if self
            .playlist_pages
            .get(&id)
            .is_some_and(|page| page.fresh.is_some() || page.pending_cache.is_some())
        {
            self.rows_held = self.rows_in_use(ctx);
            if self.rows_held {
                ctx.request_repaint_after(Duration::from_millis(100));
            } else {
                self.settle_saved_playlist(&id);
                self.show_fresh_playlist(&id);
            }
        }
        if let Some(due) = self.check_playlist(&id, PLAYLIST_CHECK, now) {
            ctx.request_repaint_after(due);
        }
    }

    /// Checks the playlist on screen when a song is played from it: the
    /// server gives the engine the list as it is now, and the rows should
    /// show that one.
    pub(super) fn check_played_playlist(&mut self, context_uri: &str) {
        if let Some(id) = convert::id_of(context_uri, Kind::Playlist) {
            self.check_playlist(id, PLAYLIST_PLAY_CHECK, Instant::now());
        }
    }

    /// Asks whether the playlist changed, unless that was asked within
    /// `after`, and then answers how long until it is due. Nothing is asked
    /// while nobody can see the page or the network is gone, or while its
    /// rows are being read or edited.
    fn check_playlist(&mut self, id: &str, after: Duration, now: Instant) -> Option<Duration> {
        let shown = matches!(self.page(), Page::Playlist(open) if open == id)
            && self.budget != crate::power::Budget::Background
            && !self.settings.winamp_window
            && self.lyrics_fullscreen.is_none();
        let reachable = self.is_connected()
            && !self.offline
            && (self.network_online || !self.follows_reachability);
        if !shown || !reachable {
            return None;
        }
        let page = self.playlist_pages.get_mut(id)?;
        if page.playlist.get().is_none()
            || !page.items.loaded_once
            || page.items.loading
            || page.items.error.is_some()
            || page.pending_writes > 0
            || page.fresh.is_some()
        {
            return None;
        }
        let age = now.saturating_duration_since(*page.checked_at.get_or_insert(now));
        if age < after {
            return Some(after - age);
        }
        self.load_generation += 1;
        page.generation = self.load_generation;
        page.checked_at = Some(now);
        self.backend.api(ApiRequest::ListedPlaylists {
            generation: page.generation,
        });
        None
    }

    /// Compares the page that a check was for with what the server lists,
    /// and reads the playlist again when its songs may have changed.
    pub(super) fn playlists_listed(&mut self, generation: u64, result: ApiResult<Vec<Playlist>>) {
        let listed = match result {
            Ok(listed) => listed,
            Err(error) => {
                log::debug!("couldn't check a playlist for changes: {error}");
                return;
            }
        };
        let Some((id, page)) = self
            .playlist_pages
            .iter_mut()
            .find(|(_, page)| page.is_current(generation))
        else {
            return;
        };
        let (Some(listed), Some(held)) = (
            listed.into_iter().find(|listed| listed.id == *id),
            page.playlist.get_mut(),
        ) else {
            return;
        };
        let changed = listed.snapshot_id.is_some() && listed.snapshot_id != held.snapshot_id
            || listed.track_total() != held.track_total();
        if changed || listed.is_outdated(jiff::Timestamp::now()) {
            page.listed = Some(listed);
            let id = id.clone();
            self.backend
                .api(ApiRequest::WholePlaylist { id, generation });
        } else if listed.valid_until.is_none() && !listed.images.is_empty() {
            // Navidrome from 0.64 on gives a playlist its new cover some
            // seconds after the change that called for one.
            replace_images(self.backend.art(), &mut held.images, listed.images);
        }
    }

    /// Keeps the changed playlist for the page to show. A read that failed
    /// leaves the page as it is, for the next check to find it changed.
    pub(super) fn playlist_reread(
        &mut self,
        id: &str,
        generation: u64,
        result: ApiResult<(Playlist, Vec<PlaylistItem>)>,
    ) {
        match result {
            Ok((playlist, rows)) => {
                if let Some(page) = self
                    .playlist_pages
                    .get_mut(id)
                    .filter(|page| page.is_current(generation))
                {
                    page.fresh = Some(FreshPlaylist {
                        generation,
                        cover_repicked: page
                            .listed
                            .take()
                            .is_some_and(|listed| cover_repicked(&listed, &playlist)),
                        playlist,
                        rows,
                    });
                }
            }
            Err(error) => log::debug!("couldn't read a changed playlist again: {error}"),
        }
    }

    /// Whether something acts on the rows on screen: a press, a double-click
    /// with its second click to come, a drag, a menu or a dialog.
    pub(super) fn rows_in_use(&self, ctx: &egui::Context) -> bool {
        let double_click = ctx.options(|options| options.input_options.max_double_click_delay);
        self.dialog.is_some()
            || egui::Popup::is_any_open(ctx)
            || egui::DragAndDrop::has_any_payload(ctx)
            || ctx.input(|input| {
                input.pointer.any_down()
                    || f64::from(input.pointer.time_since_last_click()) < double_click
            })
    }

    /// Puts the changed playlist in the page's place.
    fn show_fresh_playlist(&mut self, id: &str) {
        let Some(page) = self.playlist_pages.get_mut(id) else {
            return;
        };
        let Some(FreshPlaylist {
            generation,
            mut playlist,
            rows,
            cover_repicked,
        }) = page.fresh.take()
        else {
            return;
        };
        if !page.is_current(generation) {
            return;
        }
        if let Some(held) = page.playlist.get_mut() {
            // Another pick from the same songs is no better than the cover on
            // screen, which stays. Any other is one that somebody changed.
            if !cover_repicked || !same_songs(&page.items, &rows) {
                let fresh = std::mem::take(&mut playlist.images);
                replace_images(self.backend.art(), &mut held.images, fresh);
            }
            playlist.images = std::mem::take(&mut held.images);
        }
        page.playlist = Loadable::Loaded(playlist);
        let held = (page.items.items != rows).then(|| std::mem::take(&mut page.items.items));
        self.note_saved(starred_flags(&rows));
        if let Some(held) = held {
            self.take_whole_playlist(id, rows);
            self.store_whole_playlist(id);
            self.keep_picked_songs(id, &held);
        }
    }

    /// Finds the songs picked in a playlist's list as it was, `held`, in the
    /// one that took its place, for the table to pick when it next draws.
    pub(super) fn keep_picked_songs(&mut self, id: &str, held: &[PlaylistItem]) {
        let key = Page::Playlist(id.to_string());
        if let Some(picked) = self.picked_places(&key) {
            let places = places_of(held, &self.playlist_pages[id].items.items, &picked);
            self.pick_rows(&key, MOVED_ROWS, places);
        }
    }

    /// The places in its list of the rows picked on a playlist's page.
    pub(super) fn picked_places(&self, key: &Page) -> Option<BTreeSet<usize>> {
        let (_, view, picked) = self.selection.as_ref().filter(|(page, ..)| page == key)?;
        if view == MOVED_ROWS {
            return Some(picked.rows.clone());
        }
        let (_, drawn) = self.drawn_rows.as_ref().filter(|(page, _)| page == key)?;
        let place = |row: &usize| drawn.get(*row).copied();
        Some(picked.rows.iter().filter_map(place).collect())
    }
}

/// Whether the cover a playlist was read with may be nothing but another
/// pick from its songs: Navidrome up to 0.63 composes a smart playlist's anew,
/// from albums picked at random, each time reading it picks its songs. `listed`
/// is what the list of playlists said just before the read.
fn cover_repicked(listed: &Playlist, read: &Playlist) -> bool {
    if read.valid_until.is_none() {
        // Of a playlist that nobody changes, only a smart one's change time
        // moves between the two.
        return read.snapshot_id != listed.snapshot_id;
    }
    // A server that picked the songs again and left the cover as it was does
    // not pick covers again. With no new pick there is no telling.
    let picked_again = read.valid_until != listed.valid_until;
    !picked_again || read.images != listed.images
}

/// Gives a playlist its new cover. The one it had stands in for it until the
/// new one is there to paint.
fn replace_images(
    art: &crate::images::ArtLoader,
    held: &mut Vec<crate::api::models::Image>,
    fresh: Vec<crate::api::models::Image>,
) {
    if let (Some(old), Some(new)) = (pick_image(held, 64), pick_image(&fresh, 64)) {
        art.replace_cover(old, new);
    }
    *held = fresh;
}

/// Whether `rows` holds the songs of `held`, in the same order. Rows of
/// `held` not loaded yet count by their number.
fn same_songs(held: &PagedList<PlaylistItem>, rows: &[PlaylistItem]) -> bool {
    held.total == Some(rows.len() as u32)
        && held
            .items
            .iter()
            .map(song_uri)
            .eq(rows.iter().take(held.items.len()).map(song_uri))
}

fn song_uri(row: &PlaylistItem) -> Option<&str> {
    row.playable().map(PlayableItem::uri)
}

/// Where the rows of `old` at `picked` are in `new`: the same copy of the
/// same song, for each that is still there.
fn places_of(
    old: &[PlaylistItem],
    new: &[PlaylistItem],
    picked: &BTreeSet<usize>,
) -> BTreeSet<usize> {
    let mut copies: HashMap<Option<&str>, std::collections::VecDeque<usize>> = HashMap::new();
    for (place, row) in new.iter().enumerate() {
        copies.entry(song_uri(row)).or_default().push_back(place);
    }
    // Each old copy of a song takes the next new one, picked or not.
    old.iter()
        .enumerate()
        .filter_map(|(index, row)| Some((index, copies.get_mut(&song_uri(row))?.pop_front()?)))
        .filter(|(index, _)| picked.contains(index))
        .map(|(_, place)| place)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cover counts as another pick only when reading the playlist is what
    /// may have changed it. One changed by somebody is listed already, and a
    /// server that leaves it alone when it picks the songs again has a new
    /// one for no other reason.
    #[test]
    fn only_a_smart_playlists_cover_counts_as_picked_again() {
        let playlist = |changed: &str, until: Option<&str>, cover: &str| Playlist {
            snapshot_id: Some(changed.into()),
            valid_until: until.map(Into::into),
            images: convert::art_images_for(cover),
            ..Playlist::default()
        };
        for (listed, read, repicked, name) in [
            (("1", None, "a"), ("1", None, "a"), false, "an ordinary one"),
            (("1", None, "a"), ("2", None, "b"), true, "before 0.60.2"),
            (
                ("1", None, "a"),
                ("2", Some("7"), "b"),
                true,
                "never picked",
            ),
            (("1", Some("6"), "a"), ("2", Some("7"), "b"), true, "0.63"),
            (
                ("2", Some("7"), "b"),
                ("2", Some("7"), "b"),
                true,
                "just picked",
            ),
            (("1", Some("6"), "a"), ("2", Some("7"), "a"), false, "0.64"),
        ] {
            let [listed, read] = [listed, read].map(|(at, until, id)| playlist(at, until, id));
            assert_eq!(cover_repicked(&listed, &read), repicked, "{name}");
        }
    }

    /// Of a song held twice, the copy that was picked is the one found, and
    /// a picked song or copy that is gone is not.
    #[test]
    fn picked_rows_are_found_again_as_the_same_copies() {
        let rows = |songs: &str| -> Vec<PlaylistItem> {
            songs
                .chars()
                .map(|song| PlaylistItem {
                    item: Some(PlayableItem::Track(Track {
                        uri: format!("sonic:track:{song}"),
                        ..Track::default()
                    })),
                    ..PlaylistItem::default()
                })
                .collect()
        };
        let found = |old: &str, new: &str, picked: &[usize]| -> Vec<usize> {
            let picked = picked.iter().copied().collect();
            places_of(&rows(old), &rows(new), &picked)
                .into_iter()
                .collect()
        };
        assert_eq!(found("abca", "xabca", &[0, 2]), [1, 3]);
        assert_eq!(found("abca", "acba", &[3]), [3], "the second copy");
        assert_eq!(found("abca", "xbca", &[3]), [] as [usize; 0], "one is left");
        assert_eq!(found("abca", "cba", &[1, 2]), [0, 1]);
        assert_eq!(found("abca", "ca", &[1]), [] as [usize; 0]);
    }
}
