//! The artist page.

use std::sync::Arc;

use egui::{Rect, Sense, Vec2, pos2, vec2};

use crate::api::models::{Artist, PlayableItem, pick_image};
use crate::api::subsonic::convert;
use crate::app::App;
use crate::model::{Action, DiscographyFilter, DragAlbum, Loadable, Page, RowContext};
use crate::theme::{self, Icon};
use crate::util;

use super::collection::{
    Actions, Hero, Table, actions_row, hero, hero_images, liked_row, prepare_table_view,
    remember_table_items, table, table_items_hit, total_duration,
};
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

            // Until all the liked songs are here to be counted, one of theirs
            // among those that are, or a liked one under Popular, is enough to
            // know there is a list.
            let liked = app.liked_count_by(id);
            let known = || {
                let popular = page.top_tracks.get().into_iter().flatten();
                app.liked_songs_by(id).next().is_some()
                    || popular
                        .into_iter()
                        .any(|track| app.is_saved(&track.uri) == Some(true))
            };
            if liked.map_or_else(known, |count| count > 0) {
                liked_songs_row(app, ui, artist, liked);
                ui.add_space(20.0);
            }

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

/// The way to the artist's liked songs. `count` is `None` until all the liked
/// songs are here to be counted.
fn liked_songs_row(app: &mut App, ui: &mut egui::Ui, artist: &Artist, count: Option<usize>) {
    let palette = app.palette;
    let count = count.map(|count| format!("You've liked {}", songs(count)));
    let size = vec2(ui.available_width().min(440.0), 64.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        let label = match &count {
            Some(count) => format!("Liked Songs, {count}"),
            None => "Liked Songs".into(),
        };
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    theme::focus_ring(ui, &response);
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, f32::from(theme::RADIUS), palette.surface_hover);
    }
    let picture = Rect::from_min_size(rect.min + Vec2::splat(8.0), Vec2::splat(48.0));
    widgets::paint_cover(
        ui,
        &palette,
        pick_image(&artist.images, 64),
        picture,
        24.0,
        Icon::User,
        Some(app.backend.art()),
    );
    // A heart on the picture's edge tells the row from the artist's own.
    let badge = Rect::from_center_size(picture.max - Vec2::splat(6.0), Vec2::splat(20.0));
    ui.painter()
        .circle_filled(badge.center(), 10.0, palette.accent);
    theme::paint_icon(ui, Icon::HeartFilled, badge, 11.0, palette.on_accent);
    let mut text = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(
                pos2(picture.right() + 14.0, rect.top()),
                rect.max - vec2(12.0, 0.0),
            ))
            .layout(egui::Layout::top_down(egui::Align::LEFT)),
    );
    text.spacing_mut().item_spacing.y = 2.0;
    text.add_space(if count.is_some() { 13.0 } else { 23.0 });
    theme::text(
        &mut text,
        "Liked Songs",
        theme::semibold(15.0),
        palette.text,
    );
    if let Some(count) = count {
        theme::text(&mut text, count, theme::regular(13.0), palette.secondary);
    }
    if response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        app.actions
            .push(Action::Open(Page::ArtistLikedSongs(artist.id.clone())));
    }
}

/// "1 song", "2 songs".
fn songs(count: usize) -> String {
    let songs = if count == 1 { "song" } else { "songs" };
    format!("{} {songs}", util::format_count(count as u64))
}

/// The liked songs that credit an artist, in liked order: Liked Songs cut
/// down to them, and played as a list of their own.
pub fn liked_songs(app: &mut App, ui: &mut egui::Ui, id: &str) {
    let key = Page::ArtistLikedSongs(id.to_string());
    let revision = app.library.liked.revision;
    let names = app.user_names_revision;
    let items = match table_items_hit(app, &key, revision, revision, names) {
        Some(items) => items,
        None => {
            let rows = app.liked_songs_by(id).map(liked_row).collect();
            remember_table_items(app, key.clone(), revision, revision, names, rows)
        }
    };
    let title = app.liked_title_by(id);
    let artist = app
        .artist_pages
        .get(id)
        .and_then(|page| page.artist.get())
        .or_else(|| app.known_artist(id))
        .cloned();
    let count = app.liked_count_by(id).filter(|count| *count > 0);
    let mut byline = Vec::new();
    if let Some(artist) = &artist {
        byline.push((artist.name.clone(), Some(Page::Artist(id.to_string()))));
    }
    if let Some(count) = count {
        let duration = util::format_total_ms(total_duration(&items));
        byline.push((format!("{}, {duration}", songs(count)), None));
    }
    let images = artist.as_ref().map_or(&[][..], |artist| &artist.images);
    hero(
        app,
        ui,
        Hero {
            images: hero_images(images, None),
            album: None,
            liked: images.is_empty(),
            kind: "Liked Songs",
            title: &title,
            description: None,
            byline,
            byline_tooltip: None,
            round: !images.is_empty(),
        },
    );

    let uri = convert::artist_liked_uri(id);
    let filter_id = egui::Id::new(("artist-liked-filter", id));
    let mut filter = ui
        .data(|data| data.get_temp::<String>(filter_id))
        .unwrap_or_default();
    let needle = filter.trim().to_lowercase();
    let sort = app.table_sorts.get(&key).copied();
    let shown = prepare_table_view(ui, app, &key, &items, &needle, sort, revision);
    // With none to play, Play is disabled like a filter's that matches none.
    let nothing = || items.is_empty().then(|| Arc::from([]));
    actions_row(
        app,
        ui,
        Actions {
            play_uri: Some(uri.clone()),
            view: shown.view_uris.clone().or_else(nothing),
            saved: None,
            saved_icons: (Icon::Heart, Icon::HeartFilled),
            saved_tooltips: ("", ""),
            owned_playlist: None,
            reload: None,
            name: &title,
        },
        Some(&mut filter),
    );
    ui.data_mut(|data| data.insert_temp(filter_id, filter.clone()));

    let liked = &app.library.liked;
    if items.is_empty() && liked.is_complete() {
        theme::subtle(ui, &app.palette, "No liked songs by this artist.");
        return;
    }
    let error = liked.error.clone();
    table(
        app,
        ui,
        Table {
            items: &items,
            context: RowContext::Context {
                uri,
                editable_playlist: None,
            },
            show_album: true,
            show_cover: true,
            show_added: true,
            show_added_by: false,
            page: key,
            // The rest comes by itself, whatever part of the list is on
            // screen, until a read fails.
            loading: !app.library.liked.is_complete() && error.is_none(),
            error: error.as_deref(),
            can_load_more: false,
            filter: &filter,
            items_revision: revision,
            disc_titles: &[],
        },
    );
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
