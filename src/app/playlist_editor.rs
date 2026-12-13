//! An editor owns one draft until Save succeeds or the user dismisses it.
//! Its generation also identifies a file picker that outlives the dialog.

use super::*;
use crate::backend::PlaylistUpdateError;

impl PlaylistEditor {
    fn changes(&self) -> (Option<String>, Option<String>, Option<bool>) {
        playlist_changes(
            Some(&self.original),
            self.name.trim().into(),
            self.description.trim().into(),
            self.public,
        )
    }
}

impl App {
    pub(crate) fn open_playlist_editor(&mut self, mut editor: Box<PlaylistEditor>) {
        self.load_generation += 1;
        editor.generation = self.load_generation;
        if self.navidrome {
            if self.offline {
                editor.uploaded = Loadable::Loaded(true);
            } else {
                editor.uploaded = Loadable::Loading;
                self.backend.api(ApiRequest::PlaylistCover {
                    id: editor.original.id.clone(),
                    generation: editor.generation,
                });
            }
        }
        self.dialog = Some(Dialog::EditPlaylist(editor));
    }

    pub(super) fn playlist_editor(&mut self, generation: u64) -> Option<&mut PlaylistEditor> {
        match &mut self.dialog {
            Some(Dialog::EditPlaylist(editor)) if editor.generation == generation => Some(editor),
            _ => None,
        }
    }

    pub(super) fn save_playlist_editor(&mut self) {
        let Some(Dialog::EditPlaylist(editor)) = &mut self.dialog else {
            return;
        };
        if editor.choosing || editor.saving || editor.name.trim().is_empty() {
            return;
        }
        let (name, description, public) = editor.changes();
        if name.is_none()
            && description.is_none()
            && public.is_none()
            && matches!(editor.change, CoverChange::Unchanged)
        {
            self.dialog = None;
            return;
        }
        editor.saving = true;
        editor.error = None;
        let generation = editor.generation;
        self.backend.api(ApiRequest::UpdatePlaylist {
            generation,
            id: editor.original.id.clone(),
            previous_cover: pick_image(&editor.original.images, 64).map(str::to_string),
            name,
            description,
            public,
            cover: editor.change.clone(),
        });
        if self.offline {
            self.playlist_updated(generation, Ok(None));
        }
    }

    pub(super) fn playlist_updated(
        &mut self,
        generation: u64,
        result: Result<Option<Playlist>, PlaylistUpdateError>,
    ) {
        let Some(editor) = self.playlist_editor(generation).filter(|edit| edit.saving) else {
            return;
        };
        editor.saving = false;
        let outcome = match result {
            Err(PlaylistUpdateError::Details(error)) => {
                editor.error = Some(format!("Couldn't save playlist details. {error}"));
                return;
            }
            Err(PlaylistUpdateError::Cover(error)) => Err(error),
            Ok(fresh) => Ok(fresh),
        };

        // Metadata is written first. On a partial save, advance the baseline
        // so Retry sends only the cover and any newer changes.
        let (name, description, public) = editor.changes();
        let changed = name.is_some() || description.is_some() || public.is_some();
        let mut updated = editor.original.as_ref().clone();
        if let Some(name) = name {
            updated.name = name;
        }
        if let Some(description) = description {
            updated.description = Some(description);
        }
        if let Some(public) = public {
            updated.public = Some(public);
        }
        match outcome {
            Err(error) => {
                let prefix = if changed { "Details saved. " } else { "" };
                editor.error = Some(format!(
                    "{prefix}Couldn't save the cover. {}",
                    error.cover_message()
                ));
                editor.original = std::sync::Arc::new(updated.clone());
            }
            Ok(fresh) => {
                if let Some(fresh) = fresh {
                    updated.images = fresh.images;
                    updated.snapshot_id = fresh.snapshot_id;
                }
                if let CoverChange::Upload(upload) = &editor.change {
                    let preview = upload.preview.clone();
                    self.backend.art().show_upload(&updated.images, preview);
                }
                self.dialog = None;
                self.toast("Playlist updated");
            }
        }
        // Keep the loaded rows, scroll position and sidebar in place.
        if let Some(page) = self.playlist_pages.get_mut(&updated.id) {
            page.details_saved_at = Some(page.generation);
            page.playlist = Loadable::Loaded(updated.clone());
        }
        if let Some(list) = self.library.playlists.get_mut()
            && let Some(item) = list.iter_mut().find(|p| p.id == updated.id)
        {
            item.clone_from(&updated);
        }
        if let Some(results) = self.search.results.get_mut()
            && let Some(list) = &mut results.playlists
            && let Some(item) = list.items.iter_mut().find(|p| p.id == updated.id)
        {
            item.clone_from(&updated);
        }
        if self.library.playlists.is_loading() {
            self.library.playlists = Loadable::NotLoaded;
            self.load_playlists();
        }
    }
}
