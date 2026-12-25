//! The artist page.

use std::sync::Arc;

use crate::api::models::{Artist, PlayableItem, pick_image};
use crate::app::App;
use crate::model::{Action, DiscographyFilter, DragAlbum, Loadable, Page, RowContext};
use crate::theme::{self, Icon};
use crate::util;

use super::collection::{Hero, hero, hero_images};
use super::widgets::{self, TrackRow};

pub fn show(app: &mut App, ui: &mut egui::Ui, id: &str) {
    if !app.artist_pages.contains_key(id) {
        app.ensure_loaded(Page::Artist(id.to_string()));
    }
    let Some(page) = app.artist_pages.remove(id) else {
        return;
    };
    let preview =
        super::loading_preview(ui.ctx(), id, &page.artist, || app.known_artist(id).cloned());
    let palette = app.palette;
    match &page.artist {
        Loadable::Loaded(artist) => {
            artist_hero(app, ui, artist, preview.as_deref());
            artist_actions(app, ui, artist);

            // Last.fm-backed on Navidrome, so a server without it configured
            // gets no empty section pretending something failed.
            if !matches!(&page.top_tracks, Loadable::Loaded(tracks) if tracks.is_empty()) {
                theme::section_title(ui, &palette, "Popular");
                ui.add_space(4.0);
                match &page.top_tracks {
                    Loadable::Loaded(tracks) if !tracks.is_empty() => {
                        let uris: Arc<[String]> = tracks
                            .iter()
                            .map(|track| track.uri.clone())
                            .collect::<Vec<_>>()
                            .into();
                        let context = RowContext::Uris(Arc::clone(&uris));
                        let items: Vec<PlayableItem> =
                            tracks.iter().cloned().map(PlayableItem::Track).collect();
                        let limit = if page.show_all_top { items.len() } else { 5 };
                        for (index, item) in items.iter().take(limit).enumerate() {
                            widgets::track_row(
                                ui,
                                app,
                                TrackRow {
                                    index,
                                    number: Some(index + 1),
                                    item,
                                    context: &context,
                                    show_cover: !app.settings.tracklist_compact,
                                    show_album: false,
                                    added_at: None,
                                    added_by: None,
                                    show_added_by: false,
                                    compact: false,
                                    thin: app.settings.tracklist_compact,
                                    shift: 0.0,
                                    picked: false,
                                    picked_songs: &[],
                                    picked_positions: &[],
                                    position: None,
                                },
                            );
                        }
                        if items.len() > 5 {
                            ui.add_space(6.0);
                            if theme::soft_button(
                                ui,
                                &palette,
                                None,
                                if page.show_all_top {
                                    "Show less"
                                } else {
                                    "See more"
                                },
                                false,
                            )
                            .clicked()
                            {
                                app.actions.push(Action::ToggleShowAllTop(id.to_string()));
                            }
                        }
                    }
                    Loadable::Loaded(_) => {}
                    Loadable::Loading | Loadable::NotLoaded => {
                        widgets::skeleton_rows(ui, &palette, 5)
                    }
                    Loadable::Failed(error) => {
                        let error = error.clone();
                        widgets::error_row(ui, app, &error, None);
                    }
                }
                ui.add_space(20.0);
            }

            // Discography.
            theme::section_title(ui, &palette, "Discography");
            ui.add_space(6.0);
            let options: Vec<(DiscographyFilter, &str)> = DiscographyFilter::ALL
                .iter()
                .map(|f| (*f, f.label()))
                .collect();
            if let Some(filter) = widgets::chips(ui, &palette, &options, page.filter) {
                app.actions.push(Action::SetDiscographyFilter {
                    artist_id: id.to_string(),
                    filter,
                });
            }
            ui.add_space(10.0);
            // A category chosen for the first time keeps the previous
            // list's height while it loads, so the page does not shrink
            // under the reader and scroll them somewhere else. Its cards
            // go at once, so what shows always matches the chip.
            let height_id = ui.make_persistent_id(("discography-height", id));
            let list = page.albums.get(page.filter.groups());
            let loading = list.is_none_or(|list| !list.loaded_once && list.error.is_none());
            let previous = ui
                .ctx()
                .data(|data| data.get_temp::<(f32, usize)>(height_id));
            let discography = ui.scope(|ui| match list {
                _ if loading => {
                    let height = previous.map_or(0.0, |(height, _)| height);
                    ui.set_min_height(height);
                    let count = previous.map_or(6, |(_, count)| count.max(1));
                    widgets::grid(ui, |ui| {
                        widgets::skeleton_cards_filling(ui, &palette, count, false, height);
                    });
                    count
                }
                Some(list) => {
                    let mut seen = std::collections::HashSet::new();
                    let albums: Vec<_> = list
                        .items
                        .iter()
                        .filter(|album| seen.insert(album.name.to_lowercase()))
                        .collect();
                    widgets::grid(ui, |ui| {
                        for album in &albums {
                            let subtitle =
                                format!("{} • {}", album.year().unwrap_or(""), album.kind_label());
                            let control = widgets::ContextControl::of(app, &album.uri);
                            let card = widgets::card(
                                ui,
                                app,
                                pick_image(&album.images, 300),
                                &album.name,
                                subtitle.trim_start_matches(" • "),
                                widgets::CardCover::album(control.playing),
                            );
                            if card.play {
                                control.press(app, &album.uri);
                            }
                            if card.clicked {
                                app.actions
                                    .push(Action::Open(Page::Album(album.id.clone())));
                            }
                            widgets::carry_album(ui, &card.response, || DragAlbum::of(album));
                            egui::Popup::context_menu(&card.response)
                                .id(ui.make_persistent_id(("discography-menu", &album.uri)))
                                .frame(widgets::menu_frame(&palette))
                                .show(|ui| {
                                    widgets::context_menu_items(
                                        ui,
                                        app,
                                        &album.uri,
                                        &album.name,
                                        None,
                                    )
                                });
                        }
                    });
                    if list.loading {
                        widgets::loading_row(ui, &palette);
                    } else if let Some(error) = &list.error {
                        let error = error.clone();
                        widgets::error_row(ui, app, &error, None);
                    } else if list.items.is_empty() {
                        theme::subtle(ui, &palette, "Nothing in this category.");
                    } else if list.can_load_more() {
                        ui.add_space(8.0);
                        if theme::soft_button(ui, &palette, None, "Load more", false).clicked() {
                            app.actions
                                .push(Action::LoadMoreArtistAlbums(id.to_string()));
                        }
                    }
                    albums.len()
                }
                None => 0,
            });
            if !loading {
                ui.ctx().data_mut(|data| {
                    data.insert_temp(
                        height_id,
                        (discography.response.rect.height(), discography.inner),
                    );
                });
            }
            ui.add_space(20.0);

            // Related.
            if let Loadable::Loaded(related) = &page.related
                && !related.is_empty()
            {
                widgets::shelf(ui, &palette, "related", "Fans also like", |ui| {
                    for artist in related {
                        let control = widgets::ContextControl::of(app, &artist.uri);
                        let card = widgets::card(
                            ui,
                            app,
                            pick_image(&artist.images, 300),
                            &artist.name,
                            "Artist",
                            widgets::CardCover::portrait(control.playing),
                        );
                        if card.play {
                            control.press(app, &artist.uri);
                        }
                        if card.clicked {
                            app.actions
                                .push(Action::Open(Page::Artist(artist.id.clone())));
                        }
                        egui::Popup::context_menu(&card.response)
                            .id(ui.make_persistent_id(("related-artist-menu", &artist.uri)))
                            .frame(widgets::menu_frame(&palette))
                            .show(|ui| {
                                widgets::context_menu_items(
                                    ui,
                                    app,
                                    &artist.uri,
                                    &artist.name,
                                    None,
                                )
                            });
                    }
                });
            }
        }
        Loadable::Loading | Loadable::NotLoaded => {
            artist_preview(app, ui, preview.as_deref());
            widgets::skeleton_rows(ui, &palette, 5);
        }
        Loadable::Failed(error) => {
            let error = error.clone();
            artist_preview(app, ui, preview.as_deref());
            widgets::error_row(ui, app, &error, Some(Page::Artist(id.to_string())));
        }
    }
    app.artist_pages.insert(id.to_string(), page);
}

/// What a list already said about an artist whose details are not here,
/// with controls that need those details disabled.
fn artist_preview(app: &mut App, ui: &mut egui::Ui, artist: Option<&Artist>) {
    let Some(artist) = artist else {
        ui.add_space(40.0);
        return;
    };
    artist_hero(app, ui, artist, None);
    ui.add_enabled_ui(false, |ui| artist_actions(app, ui, artist));
}

fn artist_hero(app: &mut App, ui: &mut egui::Ui, artist: &Artist, preview: Option<&Artist>) {
    let mut byline = Vec::new();
    if let Some(followers) = &artist.followers {
        byline.push((
            format!("{} followers", util::format_count(followers.total)),
            None,
        ));
    }
    if !artist.genres.is_empty() {
        byline.push((
            artist
                .genres
                .iter()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join(", "),
            None,
        ));
    }
    let images = hero_images(
        &artist.images,
        preview.map(|artist| artist.images.as_slice()),
    );
    hero(
        app,
        ui,
        Hero {
            images,
            album: None,
            liked: false,
            kind: "Artist",
            title: &artist.name,
            description: None,
            byline,
            byline_tooltip: None,
            round: true,
        },
    );
}

fn artist_actions(app: &mut App, ui: &mut egui::Ui, artist: &Artist) {
    let palette = app.palette;
    let following = app.is_saved(&artist.uri).unwrap_or(false);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 18.0;
        if app.play_pending(&artist.uri) {
            theme::circle_spinner(ui, 56.0, palette.accent, palette.on_accent, "Starting…");
        } else if theme::circle_button(
            ui,
            Icon::PlayFilled,
            56.0,
            palette.accent,
            palette.accent_hover,
            palette.on_accent,
            "Play",
        )
        .clicked()
        {
            app.actions.push(Action::PlayContext {
                uri: artist.uri.clone(),
                offset_uri: None,
                offset_index: None,
            });
        }
        if theme::pill_button(
            ui,
            &palette,
            if following {
                "In your library"
            } else {
                "Add to library"
            },
            false,
        )
        .clicked()
        {
            app.actions.push(Action::ToggleSaved(artist.uri.clone()));
        }
        let more = theme::icon_button(
            ui,
            Icon::Ellipsis,
            26.0,
            palette.secondary,
            palette.text,
            "More",
        );
        egui::Popup::menu(&more)
            .frame(widgets::menu_frame(&palette))
            .show(|ui| widgets::context_menu_items(ui, app, &artist.uri, &artist.name, None));
    });
    ui.add_space(20.0);
}
