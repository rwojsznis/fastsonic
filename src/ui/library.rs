//! Full-page library grids: albums and artists.

use crate::api::models::{join_names, pick_image};
use crate::app::App;
use crate::model::{Action, DragAlbum, Page};
use crate::theme::{self, Icon};

use super::widgets;

pub fn show(app: &mut App, ui: &mut egui::Ui, page: Page) {
    let palette = app.palette;
    ui.add_space(8.0);
    let (title, empty_title, empty_body) = match page {
        Page::Albums => ("Albums", "No saved albums", "Saved albums appear here."),
        Page::Artists => ("Artists", "No saved artists", "Saved artists appear here."),
        _ => ("Artists", "No saved artists", "Saved artists appear here."),
    };
    theme::text(ui, title, theme::bold(28.0), palette.text);
    ui.add_space(14.0);
    match page {
        Page::Albums => {
            let card_height = widgets::card_row_height(ui);
            let count = app.library.albums.items.len();
            widgets::warm_card_covers(ui, app, count, card_height, |index| {
                pick_image(&app.library.albums.items.get(index)?.album.images, 300)
            });
            widgets::virtual_wrapped_cards(ui, count, card_height, |ui, index| {
                let album = app.library.albums.items[index].album.clone();
                let id = album.id.clone();
                let uri = album.uri.clone();
                let subtitle = join_names(album.artists.iter().map(|artist| artist.name.as_str()));
                let control = widgets::ContextControl::of(app, &uri);
                let card = widgets::card(
                    ui,
                    app,
                    pick_image(&album.images, 300),
                    &album.name,
                    &subtitle,
                    widgets::CardCover::album(control.playing),
                );
                if card.play {
                    control.press(app, &uri);
                }
                if card.clicked {
                    app.actions.push(Action::Open(Page::Album(id)));
                }
                widgets::carry_album(ui, &card.response, || DragAlbum::of(&album));
                egui::Popup::context_menu(&card.response)
                    .id(ui.make_persistent_id(("library-album-menu", &album.uri)))
                    .frame(widgets::menu_frame(&palette))
                    .show(|ui| widgets::context_menu_items(ui, app, &album.uri, &album.name, None));
            });
            let list = &app.library.albums;
            let (loading, error, can_load, empty) = (
                list.loading,
                list.error.clone(),
                list.can_load_more(),
                list.items.is_empty() && list.loaded_once,
            );
            footer(
                app,
                ui,
                page,
                loading,
                error,
                can_load,
                empty,
                empty_title,
                empty_body,
                Icon::Disc,
            );
        }
        Page::Artists => {
            let card_height = widgets::card_row_height(ui);
            let count = app.library.artists.items.len();
            widgets::warm_card_covers(ui, app, count, card_height, |index| {
                pick_image(&app.library.artists.items.get(index)?.images, 300)
            });
            widgets::virtual_wrapped_cards(ui, count, card_height, |ui, index| {
                let artist = app.library.artists.items[index].clone();
                let id = artist.id.clone();
                let uri = artist.uri.clone();
                let control = widgets::ContextControl::of(app, &uri);
                let card = widgets::card(
                    ui,
                    app,
                    pick_image(&artist.images, 300),
                    &artist.name,
                    "Artist",
                    widgets::CardCover::portrait(control.playing),
                );
                if card.play {
                    control.press(app, &uri);
                }
                if card.clicked {
                    app.actions.push(Action::Open(Page::Artist(id)));
                }
                egui::Popup::context_menu(&card.response)
                    .id(ui.make_persistent_id(("library-artist-menu", &artist.uri)))
                    .frame(widgets::menu_frame(&palette))
                    .show(|ui| {
                        widgets::context_menu_items(ui, app, &artist.uri, &artist.name, None)
                    });
            });
            let list = &app.library.artists;
            let (loading, error, can_load, empty) = (
                list.loading,
                list.error.clone(),
                list.can_load_more(),
                list.items.is_empty() && list.loaded_once,
            );
            footer(
                app,
                ui,
                page,
                loading,
                error,
                can_load,
                empty,
                empty_title,
                empty_body,
                Icon::Users,
            );
        }
        _ => unreachable!("library grid only draws albums and artists"),
    }
}

#[allow(clippy::too_many_arguments)]
fn footer(
    app: &mut App,
    ui: &mut egui::Ui,
    page: Page,
    loading: bool,
    error: Option<String>,
    can_load: bool,
    empty: bool,
    empty_title: &str,
    empty_body: &str,
    icon: Icon,
) {
    let palette = app.palette;
    if loading {
        ui.add_space(8.0);
        widgets::loading_row(ui, &palette);
    }
    if let Some(error) = error {
        widgets::error_row(ui, app, &error, Some(page.clone()));
    }
    if empty && !loading {
        widgets::empty_state(ui, &palette, icon, empty_title, empty_body);
    }
    widgets::load_more_when_near_end(ui, app, page, can_load && !loading);
}
