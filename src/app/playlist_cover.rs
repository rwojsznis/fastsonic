//! Brings what changes with a playlist's songs, its cover, count and version,
//! to its page and to the lists that show it, after its songs were changed
//! here.
//!
//! The rows of the playlist on screen are read again after a change, and the
//! same answer has its details. For any other, and for a cover still to come,
//! the list of playlists is asked. Navidrome up to 0.63 names a playlist's
//! cover after the time the playlist changed, so the first answer has the new
//! one. From 0.64 on it makes the cover in the background, a few seconds
//! after the change, and names it after what it shows.

use super::*;
use crate::api::models::Image;

/// When the list of playlists is asked about the covers awaited, counted
/// from the last change.
const COVER_READS: [Duration; 4] = [
    Duration::ZERO,
    Duration::from_secs(2),
    Duration::from_secs(8),
    Duration::from_secs(30),
];

/// The covers that playlists changed here are to get, by playlist id.
#[derive(Default)]
pub(super) struct AwaitedCovers {
    playlists: HashMap<String, AwaitedCover>,
    /// When the last of the changes was answered.
    changed_at: Option<Instant>,
    /// How many of [`COVER_READS`] are over since.
    reads: usize,
}

struct AwaitedCover {
    /// The cover the playlist had when it was last looked at.
    cover: Option<String>,
    /// Whether the change came while the cover of an earlier one was still
    /// awaited. That one may then come first, and is not the last.
    overtook: bool,
    /// Whether the server has said anything about it since the change.
    told: bool,
    /// The generation the change was answered in. A read asked for by then
    /// may be from before it.
    since: u64,
}

impl AwaitedCovers {
    /// Expects no cover for a playlist that was given its own, or is gone.
    pub(super) fn forget(&mut self, id: &str) {
        self.playlists.remove(id);
    }

    /// Makes nothing more of what was asked about a playlist by `generation`.
    pub(super) fn outdate(&mut self, id: &str, generation: u64) {
        if let Some(awaited) = self.playlists.get_mut(id) {
            awaited.since = generation;
        }
    }
}

impl App {
    /// Expects a new cover for a playlist whose songs were just changed.
    pub(super) fn await_playlist_cover(&mut self, id: &str) {
        let cover = self
            .playlist_pages
            .get(id)
            .and_then(|page| page.playlist.get())
            .or_else(|| self.known_playlist(id))
            .and_then(|known| pick_image(&known.images, 64))
            .map(str::to_string);
        // The rows on screen are read again anyway, and tell its cover.
        let shown = matches!(self.page(), Page::Playlist(open) if open == id);
        let over = usize::from(shown);
        let covers = &mut self.awaited_covers;
        covers.reads = if covers.playlists.is_empty() {
            over
        } else {
            covers.reads.min(over)
        };
        covers.changed_at = Some(Instant::now());
        let overtook = covers.playlists.contains_key(id);
        covers.playlists.insert(
            id.to_string(),
            AwaitedCover {
                cover,
                overtook,
                told: false,
                since: self.load_generation,
            },
        );
        // A read of the Library under way may be from before the change.
        if self.library.playlists.is_loading() {
            self.library.playlists = Loadable::NotLoaded;
            self.load_playlists();
        }
    }

    /// Asks for the covers still awaited when that is due.
    pub(super) fn poll_awaited_covers(&mut self, ctx: &egui::Context, now: Instant) {
        if self.awaited_covers.playlists.is_empty() || !self.is_reachable() {
            return;
        }
        let covers = &mut self.awaited_covers;
        let Some(changed_at) = covers.changed_at else {
            return;
        };
        let age = now.saturating_duration_since(changed_at);
        let over = COVER_READS.iter().filter(|wait| **wait <= age).count();
        if let Some(wait) = COVER_READS.get(over) {
            ctx.request_repaint_after(*wait - age);
        }
        // One read makes up for all that were due while the server was gone.
        if covers.reads < over {
            covers.reads = over;
            self.load_generation += 1;
            self.backend.api(ApiRequest::ListedPlaylists {
                generation: self.load_generation,
            });
        }
    }

    /// Takes what the list of playlists, asked for in the generation `asked`,
    /// says about the ones changed here.
    pub(super) fn take_awaited_playlists(&mut self, asked: u64, listed: &[Playlist]) {
        for fresh in listed {
            let awaited = self.awaited_covers.playlists.get(&fresh.id);
            if awaited.is_some_and(|awaited| awaited.since < asked) {
                self.take_listed_playlist(fresh.clone());
                self.cover_told(&fresh.id, pick_image(&fresh.images, 64), asked);
            }
        }
        if self.awaited_covers.reads == COVER_READS.len() {
            self.awaited_covers.playlists.clear();
        }
    }

    /// Takes one entry of the list of playlists: all of it for the lists that
    /// show it, and its cover for its page, where the rest has to go with the
    /// rows.
    pub(super) fn take_listed_playlist(&mut self, listed: Playlist) {
        self.relist_playlist(&listed);
        if let Some(page) = self.playlist_pages.get_mut(&listed.id)
            && let Some(held) = page.playlist.get_mut()
            // A server may leave the covers out of this list.
            && !listed.images.is_empty()
        {
            replace_cover(self.backend.art(), &held.images, &listed.images);
            held.images = listed.images;
        }
    }

    /// Takes a playlist's details as the server gave them to a read of the
    /// generation `asked`, for its page and for the lists that show it.
    pub(super) fn take_playlist_details(&mut self, fresh: Playlist, asked: u64) {
        let id = fresh.id.clone();
        let cover = pick_image(&fresh.images, 64).map(str::to_string);
        self.tint_for(cover.as_deref());
        self.relist_playlist(&fresh);
        if let Some(page) = self.playlist_pages.get_mut(&id) {
            if let Some(held) = page.playlist.get() {
                replace_cover(self.backend.art(), &held.images, &fresh.images);
            }
            page.playlist = Loadable::Loaded(fresh);
        }
        self.settle_saved_playlist(&id);
        self.cover_told(&id, cover.as_deref(), asked);
    }

    /// Puts a playlist's new details in the lists that show it, where it is.
    pub(super) fn relist_playlist(&mut self, fresh: &Playlist) {
        let library = self.library.playlists.get_mut().into_iter().flatten();
        let found = self
            .search
            .results
            .get_mut()
            .and_then(|results| results.playlists.as_mut())
            .into_iter()
            .flat_map(|playlists| &mut playlists.items);
        for listed in library.chain(found).filter(|listed| listed.id == fresh.id) {
            replace_cover(self.backend.art(), &listed.images, &fresh.images);
            listed.clone_from(fresh);
        }
    }

    /// Takes in which cover the server names for a playlist that awaits one.
    fn cover_told(&mut self, id: &str, cover: Option<&str>, asked: u64) {
        let Some(awaited) = self
            .awaited_covers
            .playlists
            .get_mut(id)
            .filter(|awaited| awaited.since < asked)
        else {
            return;
        };
        let first = !std::mem::replace(&mut awaited.told, true);
        let same = cover == awaited.cover.as_deref();
        let last = !(first && awaited.overtook);
        awaited.cover = cover.map(str::to_string);
        match cover {
            Some(_) if !same && last => self.awaited_covers.forget(id),
            // The server may have another picture under the id it had.
            Some(url) if same && first => self.backend.api(ApiRequest::RecheckCover {
                url: url.to_string(),
            }),
            _ => {}
        }
    }

    /// Takes in whether a cover that kept its id has another picture now.
    pub(super) fn cover_rechecked(&mut self, url: &str, changed: bool) {
        if changed {
            self.awaited_covers
                .playlists
                .retain(|_, awaited| awaited.cover.as_deref() != Some(url));
            self.reread_tint(url);
        }
    }

    /// Reads the colours of a cover whose id may have had another picture
    /// before. The ones known stay until then.
    pub(super) fn reread_tint(&mut self, url: &str) {
        self.accent_missing.remove(url);
        self.accent_failed.remove(url);
        if self.accent_pending.insert(url.to_string()) {
            self.backend.send(Command::Accent {
                url: url.to_string(),
            });
        }
    }
}

/// Lets the cover in `held` stand in for the one in `fresh` until that is
/// there to paint.
pub(super) fn replace_cover(art: &crate::images::ArtLoader, held: &[Image], fresh: &[Image]) {
    if let (Some(old), Some(new)) = (pick_image(held, 64), pick_image(fresh, 64)) {
        art.replace_cover(old, new);
    }
}
