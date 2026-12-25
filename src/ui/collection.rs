//! Playlist, album, and Liked Songs pages: a hero, actions, and a track table.

use std::sync::Arc;

use egui::{Align, Layout, Rect, Sense, Vec2, pos2, vec2};

use crate::api::models::{Album, DiscTitle, Image, PlayableItem, Playlist, SavedTrack, pick_image};
use crate::api::subsonic::convert;
use crate::app::App;
use crate::model::{
    Action, AlbumTarget, Dialog, DragAlbum, DragTrack, Loadable, Page, PagedList, RowContext,
    RowPick, SortColumn, TableItem, TableRowsCache, TableSort,
};
use crate::theme::{self, Icon, Palette};
use crate::util;

use super::widgets::{self, TrackRow};

pub struct Hero<'a> {
    pub images: HeroImages<'a>,
    /// The page's album, picked up by dragging the cover or the title.
    pub album: Option<&'a Album>,
    pub liked: bool,
    pub kind: &'a str,
    pub title: &'a str,
    pub description: Option<String>,
    pub byline: Vec<(String, Option<Page>)>,
    /// Hover text for the byline entry at an index.
    pub byline_tooltip: Option<(usize, String)>,
    pub round: bool,
}

/// The header's cover, and what stands in for it until it is ready.
#[derive(Default)]
pub struct HeroImages<'a> {
    pub image: Option<&'a str>,
    /// The largest artwork named, which clicking the cover shows.
    pub enlarged: Option<&'a str>,
    /// A cover of the same item already loaded, kept until `image` is ready.
    pub previous: Option<&'a str>,
    /// A small rendition, softened and enlarged while nothing better is ready.
    pub thumbnail: Option<&'a str>,
}

// Which of an item's images the header and its stand-ins are drawn from.
// For cover art they only name the picture: the size asked of the server
// follows the pixels the cover covers (`images::request_for`).

/// The header's cover is up to 212 points square, sharp on a HiDPI screen.
const HERO_ART: u32 = 640;
/// What cards ask for; one already drawn previews the header for free.
const CARD_ART: u32 = 300;
/// What sidebar rows ask for.
const THUMBNAIL_ART: u32 = 64;

/// The header's covers for `images`, given the `preview` the page showed
/// while its details loaded.
pub fn hero_images<'a>(images: &'a [Image], preview: Option<&'a [Image]>) -> HeroImages<'a> {
    let image = pick_image(images, HERO_ART);
    HeroImages {
        image,
        enlarged: pick_image(images, u32::MAX),
        previous: image.and_then(|image| {
            preview
                .and_then(|images| pick_image(images, HERO_ART))
                .filter(|previous| *previous != image)
                .or_else(|| pick_image(images, CARD_ART).filter(|smaller| *smaller != image))
        }),
        thumbnail: image
            .and_then(|_| preview.and_then(|images| pick_image(images, THUMBNAIL_ART)))
            .or_else(|| pick_image(images, THUMBNAIL_ART))
            // An image offered in one size only stands in for nothing.
            .filter(|thumbnail| Some(*thumbnail) != image),
    }
}

pub fn hero(app: &mut App, ui: &mut egui::Ui, hero: Hero<'_>) {
    let palette = app.palette;
    let art = app.backend.art().clone();
    let softened = hero
        .images
        .thumbnail
        .and_then(|uri| app.softened_covers.texture(ui.ctx(), &art, uri));
    ui.add_space(12.0);
    let cover_size = if ui.available_width() > 720.0 {
        212.0
    } else {
        160.0
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 24.0;
        // Clicking the cover shows it enlarged. Liked Songs' drawn cover has
        // nothing to enlarge.
        let enlarged = hero.images.enlarged.filter(|_| !hero.liked);
        let mut sense = if enlarged.is_some() {
            Sense::click()
        } else {
            Sense::hover()
        };
        if hero.album.is_some() {
            sense |= Sense::DRAG;
        }
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(cover_size), sense);
        if let Some(album) = hero.album {
            widgets::carry_album(ui, &response, || DragAlbum::of(album));
        }
        if let Some(url) = enlarged {
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Enlarge cover")
            });
            theme::focus_ring(ui, &response);
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                app.actions.push(Action::ShowDialog(Dialog::CoverArt {
                    url: url.to_string(),
                    shown: hero.images.image.map(str::to_string),
                    title: hero.title.to_string(),
                }));
            }
        }
        let radius = if hero.round { cover_size / 2.0 } else { 6.0 };
        widgets::paint_shadow(ui, &palette, rect, radius);
        if hero.liked {
            super::sidebar::liked_cover(ui, rect, radius);
        } else {
            widgets::paint_cover_with_thumbnail(
                ui,
                &palette,
                widgets::CoverSources {
                    requested: hero.images.image,
                    previous: hero.images.previous,
                    softened: softened.as_ref(),
                    thumbnail: hero.images.thumbnail,
                },
                rect,
                radius,
                if hero.round { Icon::User } else { Icon::Music },
                Some(&art),
            );
        }
        ui.vertical(|ui| {
            let width = ui.available_width();
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.add_space(cover_size * 0.08);
            theme::text(ui, hero.kind, theme::medium(12.5), palette.text);
            let mut size = if cover_size > 200.0 { 56.0 } else { 40.0 };
            // Measured on the display text: the same glyphs, in the order
            // they are drawn.
            let display_title = crate::bidi::display_text(hero.title);
            loop {
                let galley = ui.painter().layout_no_wrap(
                    display_title.to_string(),
                    theme::bold(size),
                    palette.text,
                );
                if galley.size().x <= width || size <= 22.0 {
                    break;
                }
                size -= 6.0;
            }
            let title = theme::text(ui, hero.title, theme::bold(size), palette.text);
            if let Some(album) = hero.album {
                let title = title.interact(Sense::DRAG);
                widgets::carry_album(ui, &title, || DragAlbum::of(album));
            }
            if let Some(description) = &hero.description
                && !description.is_empty()
            {
                hero_description(app, ui, &palette, description);
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (index, (text, page)) in hero.byline.iter().enumerate() {
                    if index > 0 {
                        theme::text(ui, "•", theme::regular(13.5), palette.secondary);
                    }
                    let response = match page {
                        Some(page) => {
                            let response =
                                theme::link(ui, text, theme::semibold(13.5), palette.text);
                            if response.clicked() {
                                app.actions.push(Action::Open(page.clone()));
                            }
                            response
                        }
                        None => theme::text(ui, text, theme::regular(13.5), palette.secondary),
                    };
                    if let Some((at, tooltip)) = &hero.byline_tooltip
                        && *at == index
                    {
                        response.on_hover_text(tooltip);
                    }
                }
            });
        });
    });
    ui.add_space(20.0);
}

/// A description on one line, its web links clickable: each stands out
/// from the text around it and opens in the browser.
fn hero_description(app: &mut App, ui: &mut egui::Ui, palette: &Palette, html: &str) {
    let (text, links) = util::html_links(html);
    let font = theme::regular(13.5);
    // Right-to-left text is reordered for display, which the link ranges
    // cannot follow; it stays plain.
    if links.is_empty() || crate::bidi::has_rtl(&text) {
        theme::text(ui, text, font, palette.secondary);
        return;
    }
    let mut job = egui::text::LayoutJob::default();
    let mut at = 0;
    for (range, _) in &links {
        let plain = egui::TextFormat::simple(font.clone(), palette.secondary);
        job.append(&text[at..range.start], 0.0, plain);
        let link = egui::TextFormat::simple(font.clone(), palette.text);
        job.append(&text[range.clone()], 0.0, link);
        at = range.end;
    }
    job.append(
        &text[at..],
        0.0,
        egui::TextFormat::simple(font, palette.secondary),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(ui.available_width());
    let galley = ui.painter().layout_job(job);
    let response = ui.add(
        egui::Label::new(galley.clone())
            .selectable(false)
            .sense(Sense::click()),
    );
    let Some(pointer) = response.hover_pos() else {
        return;
    };
    // The character under the pointer, not the nearest gap between two.
    let origin = response.rect.left_top();
    let cursor = galley.cursor_from_pos(pointer - origin);
    let mut index = cursor.index.0;
    if index > 0 && pointer.x < origin.x + galley.pos_from_cursor(cursor).min.x {
        index -= 1;
    }
    let Some((byte, _)) = text.char_indices().nth(index) else {
        return;
    };
    let Some((range, href)) = links.iter().find(|(range, _)| range.contains(&byte)) else {
        return;
    };
    let edge = |byte: usize| {
        let cursor = egui::text::CCursor::new(text[..byte].chars().count());
        origin.x + galley.pos_from_cursor(cursor).min.x
    };
    ui.painter().hline(
        edge(range.start)..=edge(range.end),
        response.rect.bottom() - 1.0,
        egui::Stroke::new(1.0, palette.text),
    );
    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    if response.clicked() {
        app.actions.push(Action::OpenUrl(href.clone()));
    }
}

pub struct Actions<'a> {
    pub play_uri: Option<String>,
    /// A sorted or filtered view: the exact list on screen, which the big
    /// button plays instead of the context's own order.
    pub view: Option<Arc<[String]>>,
    pub saved: Option<(String, bool)>,
    pub saved_icons: (Icon, Icon),
    pub saved_tooltips: (&'a str, &'a str),
    pub owned_playlist: Option<Playlist>,
    /// A playlist page can be refreshed from its More menu, and says
    /// whether it is loading.
    pub reload: Option<(Page, bool)>,
    pub name: &'a str,
}

/// The big play button and its neighbours; returns the filter text if a
/// filter field was shown.
pub fn actions_row(
    app: &mut App,
    ui: &mut egui::Ui,
    actions: Actions<'_>,
    filter: Option<&mut String>,
) {
    let palette = app.palette;
    // The server picks a radio afresh each time it is asked, so a radio
    // plays the songs on screen, saves them, and has no item menu.
    let radio = actions.play_uri.as_deref().and_then(convert::radio_seed);
    let has_songs = actions.view.as_ref().is_some_and(|uris| !uris.is_empty());
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 18.0;
        if let Some(uri) = &actions.play_uri {
            let context_here = app.playing_context_uri().as_deref() == Some(uri.as_str());
            let now_playing_here = context_here && app.believed_playing();
            let icon = if now_playing_here {
                Icon::PauseFilled
            } else {
                Icon::PlayFilled
            };
            // A filter that matches nothing has nothing to play, and must
            // not fall back to playing everything it hid.
            let can_start = actions.view.as_ref().is_none_or(|uris| !uris.is_empty());
            if app.play_pending(uri) {
                theme::circle_spinner(ui, 56.0, palette.accent, palette.on_accent, "Starting…");
            } else if ui
                .add_enabled_ui(context_here || can_start, |ui| {
                    theme::circle_button(
                        ui,
                        icon,
                        56.0,
                        palette.accent,
                        palette.accent_hover,
                        palette.on_accent,
                        if now_playing_here { "Pause" } else { "Play" },
                    )
                })
                .inner
                .on_disabled_hover_text("No songs in this view")
                .clicked()
            {
                let is_filtered = filter.as_ref().is_some_and(|f| !f.trim().is_empty());
                // The context this page belongs to resumes where it was,
                // paused or playing; only another context starts over.
                if context_here {
                    app.actions.push(Action::TogglePlay);
                } else if let Some(uris) = actions.view.clone()
                    && (radio.is_some()
                        || should_play_view(app.playing_context_shuffle(), is_filtered))
                {
                    app.actions.push(Action::PlayFromRow {
                        context: RowContext::View {
                            uris: Arc::clone(&uris),
                            context_uri: uri.clone(),
                            // Header playback needs no edit rights; row
                            // menus carry theirs via the table conversion.
                            editable_playlist: None,
                        },
                        uri: String::new(),
                        index: 0,
                    });
                } else {
                    app.actions.push(Action::PlayContext {
                        uri: uri.clone(),
                        offset_uri: None,
                        offset_index: None,
                    });
                }
            }
            // The mode, not a way to start this collection: chosen here it
            // applies to whatever plays, and to the next Play if nothing does.
            let shuffle = app.playing_context_shuffle();
            if theme::icon_button(
                ui,
                Icon::Shuffle,
                26.0,
                if shuffle {
                    palette.accent
                } else {
                    palette.secondary
                },
                // Keep shuffle green under the pointer, or turning it on
                // looks like nothing happened until the pointer leaves.
                if shuffle {
                    palette.accent_hover
                } else {
                    palette.text
                },
                if shuffle { "Shuffle off" } else { "Shuffle" },
            )
            .clicked()
            {
                app.actions.push(Action::SetShuffle(!shuffle));
            }
        }
        if let Some((uri, saved)) = &actions.saved {
            // A saved button stays green under the pointer, like shuffle.
            let (icon, tooltip, color, hover) = if *saved {
                (
                    actions.saved_icons.1,
                    actions.saved_tooltips.1,
                    palette.accent,
                    palette.accent_hover,
                )
            } else {
                (
                    actions.saved_icons.0,
                    actions.saved_tooltips.0,
                    palette.secondary,
                    palette.text,
                )
            };
            if theme::icon_button(ui, icon, 26.0, color, hover, tooltip).clicked() {
                app.actions.push(Action::ToggleSaved(uri.clone()));
            }
        }
        if let Some(seed) = &radio
            && ui
                .add_enabled_ui(has_songs, |ui| {
                    theme::icon_button(
                        ui,
                        Icon::ListPlus,
                        26.0,
                        palette.secondary,
                        palette.text,
                        "Save as playlist",
                    )
                })
                .inner
                .clicked()
        {
            app.actions.push(Action::SaveRadio(seed.clone()));
        }
        // An artist's liked songs are nothing the server knows: they cannot
        // be saved, linked to or based a radio on.
        if let Some(uri) = &actions.play_uri
            && convert::id_of(uri, convert::Kind::ArtistLiked).is_none()
        {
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
                .show(|ui| {
                    if let Some(seed) = &radio {
                        // As narrow as every other item menu.
                        ui.set_min_width(200.0);
                        ui.set_max_width(300.0);
                        if widgets::menu_item_enabled(
                            ui,
                            &palette,
                            Some(Icon::ListPlus),
                            "Save as playlist",
                            has_songs,
                        ) {
                            app.actions.push(Action::SaveRadio(seed.clone()));
                        }
                    } else {
                        widgets::context_menu_items(
                            ui,
                            app,
                            uri,
                            actions.name,
                            actions.owned_playlist.as_ref(),
                        );
                    }
                    if let Some((page, loading)) = &actions.reload {
                        widgets::menu_separator(ui, &palette);
                        let clicked = ui
                            .add_enabled_ui(!loading, |ui| {
                                widgets::menu_item(
                                    ui,
                                    &palette,
                                    Some(Icon::Refresh),
                                    if *loading { "Refreshing…" } else { "Refresh" },
                                )
                            })
                            .inner;
                        if clicked {
                            app.actions.push(Action::Reload(page.clone()));
                        }
                    }
                });
        }
        if let Some(filter) = filter {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                widgets::search_field(
                    ui,
                    &palette,
                    egui::Id::new(("collection-filter", actions.name)),
                    filter,
                    "Filter",
                    220.0,
                );
            });
        }
    });
    ui.add_space(14.0);
}

/// A filtered collection has no server-side equivalent, so shuffle must use
/// its visible rows. A merely sorted collection lets the engine shuffle the
/// whole context instead of freezing the displayed order into a list.
fn should_play_view(shuffling: bool, filtered: bool) -> bool {
    !shuffling || filtered
}

/// A track table with virtualised rows and paging.
pub struct Table<'a> {
    pub items: &'a [TableItem],
    pub context: RowContext,
    pub show_album: bool,
    pub show_cover: bool,
    pub show_added: bool,
    pub show_added_by: bool,
    pub page: Page,
    pub loading: bool,
    pub error: Option<&'a str>,
    pub can_load_more: bool,
    pub filter: &'a str,
    pub items_revision: u64,
    /// The titles of an album's discs, for the headings above their songs;
    /// empty for any other list.
    pub disc_titles: &'a [DiscTitle],
}

#[derive(Clone)]
pub struct TableCache {
    pub sort: Option<TableSort>,
    pub needle: String,
    pub items_revision: u64,
    pub user_names_revision: u64,
    pub visible: Arc<[usize]>,
    pub view_uris: Option<Arc<[String]>>,
}

pub fn table_items_hit(
    app: &App,
    page: &Page,
    generation: u64,
    items_revision: u64,
    user_names_revision: u64,
) -> Option<Arc<[TableItem]>> {
    app.table_rows.get(page).and_then(|cached| {
        (cached.generation == generation
            && cached.items_revision == items_revision
            && cached.user_names_revision == user_names_revision)
            .then(|| Arc::clone(&cached.items))
    })
}

pub fn remember_table_items(
    app: &mut App,
    page: Page,
    generation: u64,
    items_revision: u64,
    user_names_revision: u64,
    items: Vec<TableItem>,
) -> Arc<[TableItem]> {
    let items: Arc<[TableItem]> = items.into();
    app.table_rows.insert(
        page.clone(),
        TableRowsCache {
            generation,
            items_revision,
            user_names_revision,
            items: Arc::clone(&items),
        },
    );
    app.retain_table_rows(&page);
    items
}

/// Cached table rows for one page. Rebuilt only when the source list,
/// contributor names, or page generation change, not every frame.
///
/// The cache lives on `App`, not in egui temp data. It is dropped when the
/// page is evicted, when the account resets, and when more than two tables
/// would be retained. Recreated pages get a new generation, so an old
/// revision number cannot resurrect stale rows.
pub fn cached_table_items(
    app: &mut App,
    page: Page,
    generation: u64,
    items_revision: u64,
    user_names_revision: u64,
    build: impl FnOnce() -> Vec<TableItem>,
) -> Arc<[TableItem]> {
    if let Some(items) =
        table_items_hit(app, &page, generation, items_revision, user_names_revision)
    {
        app.retain_table_rows(&page);
        return items;
    }
    remember_table_items(
        app,
        page,
        generation,
        items_revision,
        user_names_revision,
        build(),
    )
}

pub fn prepare_table_view(
    ui: &mut egui::Ui,
    app: &App,
    page: &Page,
    items: &[TableItem],
    needle: &str,
    sort: Option<TableSort>,
    items_revision: u64,
) -> Arc<TableCache> {
    let cache_id = egui::Id::new("table-view-cache").with(page);
    let cached = ui.data(|d| d.get_temp::<Arc<TableCache>>(cache_id));

    let is_valid = cached.as_ref().is_some_and(|c| {
        c.sort == sort
            && c.needle == needle
            && c.items_revision == items_revision
            && c.user_names_revision == app.user_names_revision
    });

    if let Some(entry) = cached.filter(|_| is_valid) {
        entry
    } else {
        let visible = view_indices(items, needle, sort);
        let view_uris = view_uris(items, &visible, needle, sort);
        let entry = Arc::new(TableCache {
            sort,
            needle: needle.to_string(),
            items_revision,
            user_names_revision: app.user_names_revision,
            visible: visible.into(),
            view_uris,
        });
        ui.data_mut(|d| d.insert_temp(cache_id, Arc::clone(&entry)));
        entry
    }
}

/// The songs a sorted or filtered view plays, in the order it shows them.
/// A filter is a view too: playing it plays the matching songs, not the
/// whole collection they were found in.
fn view_uris(
    items: &[TableItem],
    visible: &[usize],
    needle: &str,
    sort: Option<TableSort>,
) -> Option<Arc<[String]>> {
    (sort.is_some() || !needle.is_empty()).then(|| {
        visible
            .iter()
            .map(|&index| items[index].0.uri().to_string())
            .collect()
    })
}

/// Select all, Cut, Copy, Paste, Delete, and the queue keys on a song list.
/// Cut copies the picked songs and removes them from a playlist the account
/// can edit, Delete only removes them, Paste adds copied songs to one, and
/// Shift+Q and Shift+N queue them or play them next. A focused text field
/// keeps these keys for its own text, and an open dialog keeps them from
/// the list behind it.
fn list_shortcuts(
    ui: &egui::Ui,
    app: &mut App,
    table: &Table<'_>,
    view: &str,
    visible: &[usize],
    picked_songs: &[PlayableItem],
    picked_positions: &[u32],
) {
    if ui.ctx().text_edit_focused() || app.dialog.is_some() {
        return;
    }
    let editable = match &table.context {
        RowContext::Context {
            editable_playlist: Some((id, _)),
            ..
        }
        | RowContext::View {
            editable_playlist: Some((id, _)),
            ..
        } => Some(id.clone()),
        _ => None,
    };
    let can_delete = editable.is_some()
        && app.picked_rows(&table.page).is_some()
        && !egui::Popup::is_any_open(ui.ctx());
    let queue_keys = !picked_songs.is_empty() && !egui::Popup::is_any_open(ui.ctx());
    let (select_all, cut, copy, pasted, delete, queue, play_next) = ui.input_mut(|input| {
        // The platform's Cut, Copy and Paste keys arrive as these events,
        // not as key presses.
        let cut = editable.is_some()
            && !picked_songs.is_empty()
            && input.events.contains(&egui::Event::Cut);
        let copy = !picked_songs.is_empty() && input.events.contains(&egui::Event::Copy);
        let pasted = editable.as_ref().and_then(|_| {
            input.events.iter().find_map(|event| match event {
                egui::Event::Paste(text) => Some(text.clone()),
                _ => None,
            })
        });
        input.events.retain(|event| match event {
            egui::Event::Cut => !cut,
            egui::Event::Copy => !copy,
            egui::Event::Paste(_) => pasted.is_none(),
            _ => true,
        });
        (
            input.consume_key(egui::Modifiers::COMMAND, egui::Key::A),
            cut,
            copy,
            pasted,
            can_delete
                && (input.consume_key(egui::Modifiers::NONE, egui::Key::Delete)
                    || (cfg!(target_os = "macos")
                        && input.consume_key(egui::Modifiers::NONE, egui::Key::Backspace))),
            queue_keys && first_shift_press(input, egui::Key::Q),
            queue_keys && first_shift_press(input, egui::Key::N),
        )
    });
    // As the selection's menu.
    if queue {
        app.actions.push(Action::QueueMany {
            songs: picked_songs
                .iter()
                .map(|song| (song.uri().to_string(), song.name().to_string()))
                .collect(),
        });
    }
    if play_next {
        app.actions.push(Action::PlayNext {
            items: picked_songs.to_vec(),
        });
    }
    if select_all {
        let all = (0..visible.len())
            .filter(|row| {
                table
                    .items
                    .get(visible[*row])
                    .is_some_and(|(item, _, _)| !item.uri().is_empty())
            })
            .collect();
        app.pick_rows(&table.page, view, all);
    }
    let uris = || {
        picked_songs
            .iter()
            .map(|item| item.uri().to_string())
            .collect()
    };
    if let (true, Some(playlist_id)) = (delete, &editable) {
        app.actions.push(Action::RemoveFromPlaylist {
            playlist_id: playlist_id.clone(),
            uris: uris(),
            positions: picked_positions.to_vec(),
        });
    }
    if let (true, Some(playlist_id)) = (cut, &editable) {
        app.actions.push(Action::CopySongs(uris()));
        app.actions.push(Action::RemoveFromPlaylist {
            playlist_id: playlist_id.clone(),
            uris: uris(),
            positions: picked_positions.to_vec(),
        });
    } else if copy {
        app.actions.push(Action::CopySongs(uris()));
    }
    if let (Some(playlist_id), Some(text)) = (editable, pasted) {
        app.actions.push(Action::PasteSongs { playlist_id, text });
    }
}

/// Whether Shift+`key` was pressed, taking its presses. The repeats of a held
/// key count for nothing, so holding it does not queue the songs over and over.
fn first_shift_press(input: &mut egui::InputState, key: egui::Key) -> bool {
    let first = input.events.iter().any(|event| {
        matches!(event, egui::Event::Key { key: pressed, pressed: true, repeat: false, modifiers, .. }
            if *pressed == key && modifiers.shift_only())
    });
    input.consume_key(egui::Modifiers::SHIFT, key) && first
}

/// Arrow keys follow display order, independent of the positions of the
/// artist links, heart buttons and other controls inside each song row.
/// Answers the rows it moved from and to, and whether Shift was held to
/// extend the selection.
fn navigate_song_rows(
    ui: &egui::Ui,
    rows: &[(usize, egui::Response)],
) -> Option<(usize, usize, bool)> {
    if egui::Popup::is_any_open(ui.ctx()) {
        return None;
    }
    let current = rows.iter().position(|(_, response)| response.has_focus())?;
    let (down, up, extend) = ui.input_mut(|input| {
        // Consume Shift first: egui's plain-key matcher also accepts Shift.
        let down = input.count_and_consume_key(egui::Modifiers::SHIFT, egui::Key::ArrowDown);
        let up = input.count_and_consume_key(egui::Modifiers::SHIFT, egui::Key::ArrowUp);
        let extend = down + up > 0;
        (
            down + input.count_and_consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
            up + input.count_and_consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
            extend,
        )
    });
    if down + up == 0 {
        return None;
    }
    let movement = down as isize - up as isize;
    let next = current.saturating_add_signed(movement).min(rows.len() - 1);
    // Cancel egui's spatial search at the end of this pass, including on the
    // first key after gaining focus. Tab still reaches child controls.
    ui.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
    rows[next].1.request_focus();
    rows[next].1.scroll_to_me(None);
    ui.ctx().request_repaint();
    Some((rows[current].0, rows[next].0, extend))
}

fn view_context(base: &RowContext, view_uris: Option<&Arc<[String]>>) -> RowContext {
    if let Some(uris) = view_uris {
        match base {
            RowContext::Context {
                uri,
                editable_playlist,
            } => RowContext::View {
                uris: Arc::clone(uris),
                context_uri: uri.clone(),
                editable_playlist: editable_playlist.clone(),
            },
            // A sorted radio is still the radio.
            RowContext::View {
                context_uri,
                editable_playlist,
                ..
            } => RowContext::View {
                uris: Arc::clone(uris),
                context_uri: context_uri.clone(),
                editable_playlist: editable_playlist.clone(),
            },
            _ => RowContext::Uris(Arc::clone(uris)),
        }
    } else {
        base.clone()
    }
}

pub fn table(app: &mut App, ui: &mut egui::Ui, table: Table<'_>) {
    let palette = app.palette;
    let needle = table.filter.trim().to_lowercase();
    let sort = app.table_sorts.get(&table.page).copied();
    let entry = prepare_table_view(
        ui,
        app,
        &table.page,
        table.items,
        &needle,
        sort,
        table.items_revision,
    );
    let thin = app.settings.tracklist_compact;
    let show_cover = !thin && table.show_cover;
    let row_height = if thin {
        theme::THIN_ROW_HEIGHT
    } else {
        theme::ROW_HEIGHT
    };

    if !table.items.is_empty()
        && let Some(column) = widgets::table_header(
            ui,
            &palette,
            table.show_album,
            table.show_added,
            table.show_added_by,
            show_cover,
            sort,
        )
    {
        match next_sort(sort, column) {
            Some(sort) => {
                app.table_sorts.insert(table.page.clone(), sort);
                app.note_session_change();
                // A sort covers the whole list, so the rest must load.
                app.actions.push(Action::LoadMore(table.page.clone()));
            }
            None => {
                app.table_sorts.remove(&table.page);
                app.note_session_change();
            }
        }
    }
    // What is displayed is what plays: a sorted view plays in its own
    // order, as a plain list of tracks, and its rows cannot edit server
    // positions that no longer match the screen.
    let context = view_context(&table.context, entry.view_uris.as_ref());
    let sorted = sort.is_some();
    // Positional playlist edits need the rows on screen to match the
    // server's order.
    let move_playlist = (sort.is_none() && needle.is_empty())
        .then(|| match &table.context {
            RowContext::Context {
                editable_playlist: Some((id, _)),
                ..
            } => Some(id.clone()),
            _ => None,
        })
        .flatten();
    let dragging_songs = widgets::dragging_songs(ui.ctx());
    if move_playlist.is_some() && dragging_songs {
        widgets::scroll_during_drag(ui);
    }
    // Calculate the nearest drop slot from fixed row height because virtualized
    // rows are not all available during drawing.
    let list_top = ui.cursor().top();
    let move_slot = move_playlist.as_ref().and_then(|playlist_id| {
        // Rows of this playlist that came without their positions cannot
        // move, and inserting them would add copies, so refuse the drop.
        if !dragging_songs
            || egui::DragAndDrop::payload::<DragTrack>(ui.ctx())
                .is_some_and(|held| own_rows(&held, playlist_id).is_some_and(<[u32]>::is_empty))
        {
            return None;
        }
        let pos = ui
            .ctx()
            .pointer_latest_pos()
            .filter(|pos| ui.clip_rect().contains(*pos))?;
        let row = (pos.y - list_top) / row_height;
        // The blank space after the last row takes an append, which is
        // also how an empty playlist gets its first song.
        (row >= 0.0).then(|| (row.round() as usize).min(entry.visible.len()))
    });
    // Selection uses display indices. Clear it when the view or items change,
    // including a refresh that replaces songs without changing the row count.
    let view = format!(
        "{sort:?}|{needle}|{}|{}",
        entry.visible.len(),
        table.items_revision
    );
    app.find_moved_rows(&table.page, &view, &entry.visible);
    app.keep_picked_rows_for(&table.page, &view);
    app.drawn_rows = Some((table.page.clone(), Arc::clone(&entry.visible)));
    let picked: std::collections::BTreeSet<usize> =
        app.picked_rows(&table.page).cloned().unwrap_or_default();
    let picked_songs: Vec<PlayableItem> = picked
        .iter()
        .filter_map(|row| entry.visible.get(*row))
        .filter_map(|index| table.items.get(*index))
        .map(|(item, _, _)| item.clone())
        .collect();
    let picked_positions = picked_positions(&table, &picked, &entry.visible);
    let rows = entry.visible.len();
    // An album in its own order numbers each song within its disc, and one on
    // several discs heads each disc's songs. A heading takes the height of a
    // row between them. The songs keep their rows, which the selection, the
    // keys and playback go by.
    let discs = (matches!(table.page, Page::Album(_)) && entry.view_uris.is_none())
        .then(|| disc_starts(table.items))
        .flatten();
    let numbered_by_disc = discs.is_some();
    let discs = discs.unwrap_or_default();
    let heading_slots: Vec<usize> = discs
        .iter()
        .enumerate()
        .map(|(above, (row, _))| row + above)
        .collect();
    let mut pick = None;
    let mut row_responses = Vec::new();
    // Past a heading at the edge there has to be a song for the keyboard to
    // go to.
    let past = usize::from(!discs.is_empty());
    widgets::virtual_rows_past(ui, rows + discs.len(), row_height, past, |ui, slot| {
        let row = match heading_slots.binary_search(&slot) {
            Ok(heading) => {
                let label = disc_label(discs[heading].1, table.disc_titles);
                widgets::disc_heading(ui, &palette, row_height, &label);
                return;
            }
            Err(above) => slot - above,
        };
        let index = entry.visible[row];
        let (item, added_at, added_by) = &table.items[index];
        let PlayableItem::Track(track) = item;
        let tagged = track.track_number.filter(|number| *number > 0);
        let number = match tagged.filter(|_| numbered_by_disc) {
            Some(number) => number as usize,
            None if sorted => row + 1,
            None => index + 1,
        };
        // Shift neighboring rows around the current drop slot.
        let shift = ui.ctx().animate_value_with_time(
            ui.id().with(("table-move-shift", row)),
            match move_slot {
                Some(slot) if row < slot => -4.0,
                Some(_) => 4.0,
                None => 0.0,
            },
            crate::motion::seconds(ui.ctx(), 0.12),
        );
        let (response, asked) = widgets::track_row_response(
            ui,
            app,
            TrackRow {
                index: if entry.view_uris.is_some() {
                    row
                } else {
                    index
                },
                number: Some(number),
                item,
                context: &context,
                show_cover,
                show_album: table.show_album,
                added_at: added_at.as_deref(),
                added_by: added_by.as_deref(),
                show_added_by: table.show_added_by,
                compact: false,
                thin,
                shift,
                picked: picked.contains(&row),
                picked_songs: &picked_songs,
                picked_positions: &picked_positions,
                position: playlist_position(&table, index),
            },
        );
        row_responses.push((row, response));
        if let Some(asked) = asked {
            pick = Some((row, asked));
        }
    });
    if app.dialog.is_none()
        && let Some((current, next, extend)) = navigate_song_rows(ui, &row_responses)
    {
        if extend {
            if app.picked_rows(&table.page).is_none() {
                app.pick_rows(&table.page, &view, [current].into_iter().collect());
            }
            app.pick_row(&table.page, &view, next, RowPick::Range, rows);
        } else {
            app.pick_rows(&table.page, &view, [next].into_iter().collect());
        }
    }
    if let Some((row, asked)) = pick {
        app.pick_row(&table.page, &view, row, asked, rows);
    }
    list_shortcuts(
        ui,
        app,
        &table,
        &view,
        &entry.visible,
        &picked_songs,
        &picked_positions,
    );
    // Escape clears the current selection, unless it is closing a dialog.
    if app.dialog.is_none()
        && !picked.is_empty()
        && ui.input(|input| input.key_pressed(egui::Key::Escape))
    {
        app.clear_picked_rows();
    }
    if let Some(slot) = move_slot {
        // Draw the destination line between shifted rows.
        let y = list_top + slot as f32 * row_height;
        ui.painter().hline(
            ui.max_rect().x_range().shrink(8.0),
            y,
            egui::Stroke::new(2.0, palette.accent),
        );
        if ui.input(|input| input.pointer.button_released(egui::PointerButton::Primary))
            && let Some(playlist_id) = move_playlist
        {
            // The slot is an insert-before position, exactly what the
            // actions' handlers send.
            let to = slot as u32;
            if let Some(album) = egui::DragAndDrop::payload::<DragAlbum>(ui.ctx()) {
                let name = app
                    .playlist_pages
                    .get(&playlist_id)
                    .and_then(|page| page.playlist.get())
                    .map(|playlist| playlist.name.clone());
                app.actions.push(Action::AddAlbum {
                    album: DragAlbum::clone(&album),
                    target: AlbumTarget::Playlist {
                        id: playlist_id,
                        name: name.unwrap_or_default(),
                        position: Some(to),
                    },
                });
            } else if let Some(track) = egui::DragAndDrop::payload::<DragTrack>(ui.ctx()) {
                app.actions.push(match own_rows(&track, &playlist_id) {
                    Some(rows) => Action::MoveInPlaylist {
                        rows: rows.to_vec(),
                        playlist_id,
                        to,
                    },
                    // Anything else is a copy, and the source keeps its song.
                    None => Action::InsertInPlaylist {
                        playlist_id,
                        position: to,
                        items: track.items.clone(),
                    },
                });
            }
            egui::DragAndDrop::clear_payload(ui.ctx());
        }
    }
    if table.loading {
        // The songs to come stand as skeleton rows; a list loading more at
        // its end keeps its Loading… row.
        if table.items.is_empty() {
            widgets::skeleton_rows(ui, &palette, 8);
        } else {
            ui.add_space(8.0);
            widgets::loading_row(ui, &palette);
        }
    }
    if let Some(error) = table.error {
        ui.add_space(8.0);
        widgets::error_row(ui, app, error, Some(table.page.clone()));
    }
    if table.items.is_empty() && !table.loading && table.error.is_none() {
        widgets::empty_state(
            ui,
            &palette,
            Icon::Music,
            "Nothing here yet",
            "Added songs appear here.",
        );
    } else if entry.visible.is_empty()
        && !needle.is_empty()
        && table.can_load_more
        && !table.loading
    {
        // Filtering a partially loaded list: keep fetching so matches appear.
        app.actions.push(Action::LoadMore(table.page));
    } else {
        widgets::load_more_when_near_end(
            ui,
            app,
            table.page,
            table.can_load_more && !table.loading,
        );
    }
}

/// Where each disc of an album starts, as the row of its first song and its
/// number; empty when the album is all on its first. A song with no disc
/// number heads nothing and stays where the server listed it: before the
/// first disc's heading, or among the songs of the disc above it.
///
/// `None` when a disc comes back after another, which nothing keeps a server
/// from listing: no one heading has its songs under it then, and their
/// numbers would repeat with nothing to tell them apart.
fn disc_starts(items: &[TableItem]) -> Option<Vec<(usize, u32)>> {
    let mut starts: Vec<(usize, u32)> = Vec::new();
    for (row, (PlayableItem::Track(track), _, _)) in items.iter().enumerate() {
        let Some(disc) = track.disc_number.filter(|disc| *disc > 0) else {
            continue;
        };
        if starts.last().is_some_and(|(_, above)| *above == disc) {
            continue;
        }
        if starts.iter().any(|(_, headed)| *headed == disc) {
            return None;
        }
        starts.push((row, disc));
    }
    if matches!(starts[..], [(_, 1)]) {
        starts.clear();
    }
    Some(starts)
}

/// What a disc's heading says: `Disc 2`, and the disc's title if it has one.
fn disc_label(disc: u32, titles: &[DiscTitle]) -> String {
    match titles.iter().find(|title| title.disc == disc) {
        Some(DiscTitle { title, .. }) => format!("Disc {disc}: {title}"),
        None => format!("Disc {disc}"),
    }
}

/// The positions of the held rows in `playlist_id`, when it is the playlist
/// they were dragged out of: a drop between its rows moves them. Empty when
/// they came without them, and `None` for songs from anywhere else.
fn own_rows<'a>(held: &'a DragTrack, playlist_id: &str) -> Option<&'a [u32]> {
    let (source, rows) = held.source_playlist.as_ref()?;
    let known = rows.len() == held.items.len();
    (source == playlist_id).then_some(if known { rows } else { &[] })
}

/// The playlist positions of the picked songs, in the order `picked_songs`
/// lists them, so removing one copy of a repeated song leaves the others;
/// none outside a playlist.
fn picked_positions(
    table: &Table<'_>,
    picked: &std::collections::BTreeSet<usize>,
    visible: &[usize],
) -> Vec<u32> {
    picked
        .iter()
        .filter_map(|row| visible.get(*row))
        .filter(|index| table.items.get(**index).is_some())
        .map(|&index| playlist_position(table, index))
        .collect::<Option<_>>()
        .unwrap_or_default()
}

/// The playlist position of the table's item at `index`, which the view's
/// sort or filter does not change: a playlist's items are its entries in
/// the server's order. `None` outside a playlist.
fn playlist_position(table: &Table<'_>, index: usize) -> Option<u32> {
    let (RowContext::Context { uri, .. }
    | RowContext::View {
        context_uri: uri, ..
    }) = &table.context
    else {
        return None;
    };
    convert::id_of(uri, convert::Kind::Playlist)?;
    u32::try_from(index).ok()
}

/// The sort after a click on `column`'s heading: ascending, descending,
/// then back to the list's own order. Title passes through artist A–Z and
/// Z–A before the list's order.
fn next_sort(sort: Option<TableSort>, column: SortColumn) -> Option<TableSort> {
    match sort {
        Some(sort) if sort.column.heading() == column && sort.ascending => Some(TableSort {
            ascending: false,
            ..sort
        }),
        Some(sort) if sort.column == SortColumn::Title && column == SortColumn::Title => {
            Some(TableSort {
                column: SortColumn::Artist,
                ascending: true,
            })
        }
        Some(sort) if sort.column.heading() == column => None,
        // The # stands for the list's own order: from any other sort
        // it returns there rather than layering a sort of its own.
        Some(_) if column == SortColumn::Index => None,
        // Ascending by # is the list's own order, a click that would
        // change nothing; the first click on # reverses instead.
        _ => Some(TableSort {
            column,
            ascending: column != SortColumn::Index,
        }),
    }
}

fn sort_by_text_key<K: Ord>(visible: &mut [usize], ascending: bool, key: impl Fn(usize) -> K) {
    if ascending {
        visible.sort_by_cached_key(|&index| key(index));
    } else {
        visible.sort_by_cached_key(|&index| std::cmp::Reverse(key(index)));
    }
}

/// Orders rows by album name and keeps each album's songs together in disc
/// and track order. Albums that share a name stay apart, in the order they
/// first appear, and a descending sort reverses the albums, not the songs
/// inside each one.
fn sort_by_album(visible: &mut [usize], ascending: bool, items: &[TableItem]) {
    let mut first_seen = std::collections::HashMap::new();
    let mut keyed: Vec<_> = visible
        .iter()
        .enumerate()
        .map(|(position, &index)| {
            let PlayableItem::Track(track) = &items[index].0;
            let (name, id) = track
                .album
                .as_ref()
                .map(|album| {
                    // A row's album can come without its ID; its URI still
                    // tells two albums of the same name apart.
                    let id = if album.id.is_empty() {
                        album.uri.as_str()
                    } else {
                        album.id.as_str()
                    };
                    (album.name.to_lowercase(), id)
                })
                .unwrap_or_default();
            let album = *first_seen.entry((name.clone(), id)).or_insert(position);
            let disc = track.disc_number.unwrap_or(0);
            let number = track.track_number.unwrap_or(0);
            (name, album, disc, number, index)
        })
        .collect();
    keyed.sort_by(|a, b| {
        let names = if ascending {
            a.0.cmp(&b.0)
        } else {
            b.0.cmp(&a.0)
        };
        names
            .then(a.1.cmp(&b.1))
            .then(a.2.cmp(&b.2))
            .then(a.3.cmp(&b.3))
    });
    for (slot, key) in visible.iter_mut().zip(keyed) {
        *slot = key.4;
    }
}

/// The indices of `items` as a view presents them: filtered by `needle`
/// (already lowercased), then ordered by `sort`.
fn view_indices(items: &[TableItem], needle: &str, sort: Option<TableSort>) -> Vec<usize> {
    let mut visible: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, (item, _, _))| {
            if needle.is_empty() {
                return true;
            }
            let haystack = match item {
                PlayableItem::Track(track) => format!(
                    "{} {} {}",
                    track.name,
                    track.artist_names(),
                    track
                        .album
                        .as_ref()
                        .map(|album| album.name.as_str())
                        .unwrap_or("")
                ),
            };
            haystack.to_lowercase().contains(needle)
        })
        .map(|(index, _)| index)
        .collect();
    if let Some(sort) = sort {
        match sort.column {
            SortColumn::Title => sort_by_text_key(&mut visible, sort.ascending, |index| {
                items[index].0.name().to_lowercase()
            }),
            SortColumn::Artist => {
                // The artist pass is stable, so songs stay A–Z by album
                // and title even when artists go Z–A.
                sort_by_text_key(&mut visible, true, |index| {
                    let PlayableItem::Track(track) = &items[index].0;
                    let album = track.album.as_ref().map_or("", |album| &album.name);
                    [album, &track.name].map(str::to_lowercase)
                });
                sort_by_text_key(&mut visible, sort.ascending, |index| {
                    items[index].0.subtitle().to_lowercase()
                });
            }
            SortColumn::Album => sort_by_album(&mut visible, sort.ascending, items),
            SortColumn::AddedBy => sort_by_text_key(&mut visible, sort.ascending, |index| {
                items[index].2.as_deref().unwrap_or_default().to_lowercase()
            }),
            SortColumn::Added | SortColumn::Index | SortColumn::Duration => {
                visible.sort_by(|a, b| {
                    let ordering = match sort.column {
                        SortColumn::Added => items[*a].1.cmp(&items[*b].1),
                        SortColumn::Index => a.cmp(b),
                        SortColumn::Duration => {
                            items[*a].0.duration_ms().cmp(&items[*b].0.duration_ms())
                        }
                        _ => unreachable!("text columns are handled above"),
                    };
                    if sort.ascending {
                        ordering
                    } else {
                        ordering.reverse()
                    }
                });
            }
        }
    }
    visible
}

pub(super) fn total_duration(items: &[TableItem]) -> u64 {
    items
        .iter()
        .map(|(item, _, _)| item.duration_ms() as u64)
        .sum()
}

fn items_of(
    rows: &[crate::api::models::PlaylistItem],
    owner_id: Option<&str>,
    owner_name: &str,
    names: &std::collections::HashMap<String, Option<String>>,
) -> Vec<TableItem> {
    rows.iter()
        .filter_map(|item| {
            let playable = item.playable().cloned()?;
            let adder = item
                .added_by
                .as_ref()
                .and_then(|user| user.id.as_deref())
                .map(|id| {
                    if Some(id) == owner_id {
                        owner_name.to_string()
                    } else {
                        names
                            .get(id)
                            .and_then(|name| name.clone())
                            .unwrap_or_else(|| id.to_string())
                    }
                });
            Some((playable, item.added_at.clone(), adder))
        })
        .collect()
}

/// A complete, ranked view of the listener's current top tracks.
pub fn top_songs(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    ui.add_space(12.0);
    theme::text(ui, "Your top songs", theme::bold(30.0), palette.text);
    ui.add_space(4.0);
    theme::text(
        ui,
        "Your most-played tracks from the last four weeks.",
        theme::regular(13.5),
        palette.secondary,
    );
    ui.add_space(18.0);

    let tracks = match &app.home.top_songs {
        Loadable::Loaded(tracks) => tracks,
        Loadable::Loading | Loadable::NotLoaded => {
            widgets::skeleton_rows(ui, &palette, 10);
            return;
        }
        Loadable::Failed(error) => {
            let error = error.clone();
            widgets::error_row(ui, app, &error, Some(Page::TopSongs));
            return;
        }
    };
    let generation = app.home.top_songs_generation;
    let names = app.user_names_revision;
    let items =
        if let Some(items) = table_items_hit(app, &Page::TopSongs, generation, generation, names) {
            items
        } else {
            let rows = tracks
                .iter()
                .cloned()
                .map(|track| (PlayableItem::Track(track), None, None))
                .collect();
            remember_table_items(app, Page::TopSongs, generation, generation, names, rows)
        };
    let uris: Arc<[String]> = items
        .iter()
        .map(|(item, _, _)| item.uri().to_string())
        .collect::<Vec<_>>()
        .into();
    table(
        app,
        ui,
        Table {
            items: &items,
            context: RowContext::Uris(Arc::clone(&uris)),
            show_album: true,
            show_cover: true,
            show_added: false,
            show_added_by: false,
            page: Page::TopSongs,
            loading: app.home.top_songs_loading,
            error: None,
            can_load_more: false,
            filter: "",
            items_revision: app.home.top_songs_generation,
            disc_titles: &[],
        },
    );
}

pub fn playlist(app: &mut App, ui: &mut egui::Ui, id: &str) {
    if !app.playlist_pages.contains_key(id) {
        app.ensure_loaded(Page::Playlist(id.to_string()));
    }
    let Some(mut page) = app.playlist_pages.remove(id) else {
        return;
    };
    let preview = super::loading_preview(ui.ctx(), id, &page.playlist, || {
        app.known_playlist(id).cloned()
    });
    let palette = app.palette;
    let user_id = app.user_id().unwrap_or("").to_string();
    let saved = page
        .pending_cache
        .as_ref()
        .filter(|saved| !saved.rows.is_empty());
    match &page.playlist {
        Loadable::Loaded(playlist) => {
            let generation = page.generation;
            let (rows, revision) = match saved {
                Some(saved) => (&saved.rows, saved.revision),
                None => (&page.items.items, page.items.revision),
            };
            let names = app.user_names_revision;
            let key = Page::Playlist(id.to_string());
            let items = if let Some(items) = table_items_hit(app, &key, generation, revision, names)
            {
                items
            } else {
                let rows = items_of(
                    rows,
                    playlist.owner.id.as_deref(),
                    playlist.owner_name(),
                    &app.user_names,
                );
                remember_table_items(app, key, generation, revision, names, rows)
            };
            let count = playlist.track_total().max(page.items.items.len() as u32);
            let owner_id = playlist.owner.id.as_deref();
            let others = page
                .contributors
                .iter()
                .filter(|id| !id.is_empty() && Some(id.as_str()) != owner_id)
                .count();
            let made_together = playlist.collaborative || others > 0;
            let mut byline = vec![(playlist.owner_name().to_string(), None)];
            if others > 0 {
                let named: Vec<String> = page
                    .contributors
                    .iter()
                    .filter(|id| Some(id.as_str()) != owner_id)
                    .filter_map(|id| app.user_names.get(id)?.clone())
                    .collect();
                byline.push((
                    if named.len() == others && others <= 2 {
                        format!("with {}", named.join(" and "))
                    } else if others == 1 {
                        "and 1 other".to_string()
                    } else {
                        format!("and {others} others")
                    },
                    None,
                ));
            }
            let count_text = if page.items.is_complete() {
                format!(
                    "{} songs, {}",
                    util::format_count(count as u64),
                    util::format_total_ms(total_duration(&items))
                )
            } else {
                format!("{} songs", util::format_count(count as u64))
            };
            byline.push((count_text, None));
            let images = hero_images(
                &playlist.images,
                preview
                    .as_deref()
                    .map(|playlist| playlist.images.as_slice()),
            );
            playlist_hero(app, ui, playlist, images, byline, made_together);
            let owned = playlist.owned_by(&user_id);
            let needle = page.filter.trim().to_lowercase();
            let sort = app
                .table_sorts
                .get(&Page::Playlist(id.to_string()))
                .copied();
            let table_view = prepare_table_view(
                ui,
                app,
                &Page::Playlist(id.to_string()),
                &items,
                &needle,
                sort,
                revision,
            );
            let view_play = table_view.view_uris.as_ref().map(Arc::clone);
            actions_row(
                app,
                ui,
                playlist_actions(
                    playlist,
                    owned,
                    view_play,
                    Some((Page::Playlist(id.to_string()), page.items.loading)),
                ),
                Some(&mut page.filter),
            );
            if let Some(saved) = saved {
                if let Some(error) = &page.items.error {
                    widgets::error_row(ui, app, error, Some(Page::Playlist(id.to_string())));
                }
                saved_playlist_rows(app, ui, id, generation, saved, &page.filter);
            } else {
                let editable = (owned || playlist.collaborative)
                    .then(|| (playlist.id.clone(), playlist.snapshot_id.clone()));
                table(
                    app,
                    ui,
                    Table {
                        items: &items,
                        context: RowContext::Context {
                            uri: playlist.uri.clone(),
                            editable_playlist: editable,
                        },
                        show_album: true,
                        show_cover: true,
                        show_added: false,
                        show_added_by: made_together,
                        page: Page::Playlist(id.to_string()),
                        // A new playlist's rows are read once the songs it was
                        // created with are in; until then it is not empty.
                        loading: page.items.loading
                            || (items.is_empty()
                                && !page.items.loaded_once
                                && page.pending_writes > 0),
                        error: page.items.error.as_deref(),
                        can_load_more: page.items.can_load_more(),
                        filter: &page.filter,
                        items_revision: page.items.revision,
                        disc_titles: &[],
                    },
                );
            }
        }
        Loadable::Loading | Loadable::NotLoaded => {
            playlist_preview(app, ui, preview.as_deref(), &mut page.filter);
            match saved {
                Some(saved) => {
                    saved_playlist_rows(app, ui, id, page.generation, saved, &page.filter);
                }
                None => widgets::skeleton_rows(ui, &palette, 8),
            }
        }
        Loadable::Failed(error) => {
            let error = error.clone();
            playlist_preview(app, ui, preview.as_deref(), &mut page.filter);
            widgets::error_row(ui, app, &error, Some(Page::Playlist(id.to_string())));
            if let Some(saved) = saved {
                saved_playlist_rows(app, ui, id, page.generation, saved, &page.filter);
            }
        }
    }
    app.playlist_pages.insert(id.to_string(), page);
}

/// Draws the songs saved on disk, while the server has not said what is in
/// the playlist. They can be read and played, as the list on screen, but
/// nothing says that their places are the ones on the server, so none can be
/// moved or removed, and no further page is asked for.
fn saved_playlist_rows(
    app: &mut App,
    ui: &mut egui::Ui,
    id: &str,
    generation: u64,
    saved: &crate::model::SavedPlaylist,
    filter: &str,
) {
    let key = Page::Playlist(id.to_string());
    let names = app.user_names_revision;
    let items = cached_table_items(app, key.clone(), generation, saved.revision, names, || {
        items_of(&saved.rows, None, "", &std::collections::HashMap::new())
    });
    table(
        app,
        ui,
        Table {
            items: &items,
            context: RowContext::View {
                uris: Arc::clone(&saved.uris),
                context_uri: convert::uri(convert::Kind::Playlist, id),
                editable_playlist: None,
            },
            show_album: true,
            show_cover: true,
            show_added: false,
            show_added_by: false,
            page: key,
            loading: false,
            error: None,
            can_load_more: false,
            filter,
            items_revision: saved.revision,
            disc_titles: &[],
        },
    );
}

/// What a list already said about a playlist whose details are not here,
/// with controls that need those details disabled.
fn playlist_preview(
    app: &mut App,
    ui: &mut egui::Ui,
    playlist: Option<&Playlist>,
    filter: &mut String,
) {
    let Some(playlist) = playlist else {
        ui.add_space(40.0);
        return;
    };
    let mut byline = vec![(playlist.owner_name().to_string(), None)];
    let count = playlist.track_total();
    if count > 0 {
        byline.push((format!("{} songs", util::format_count(count as u64)), None));
    }
    let images = hero_images(&playlist.images, None);
    playlist_hero(app, ui, playlist, images, byline, playlist.collaborative);
    let owned = app
        .user_id()
        .is_some_and(|user_id| playlist.owned_by(user_id));
    ui.add_enabled_ui(false, |ui| {
        actions_row(
            app,
            ui,
            playlist_actions(playlist, owned, None, None),
            Some(filter),
        )
    });
}

/// What a playlist's header calls it. Navidrome leaves `public` out rather
/// than say that a playlist is not, so one with an owner is private then. A
/// server that names neither does not say.
fn playlist_kind(playlist: &Playlist, collaborative: bool) -> &'static str {
    if collaborative {
        "Collaborative Playlist"
    } else if playlist.public == Some(true) {
        "Public Playlist"
    } else if playlist.public == Some(false) || playlist.owner.id.is_some() {
        "Private Playlist"
    } else {
        "Playlist"
    }
}

fn playlist_hero<'a>(
    app: &mut App,
    ui: &mut egui::Ui,
    playlist: &'a Playlist,
    images: HeroImages<'a>,
    byline: Vec<(String, Option<Page>)>,
    collaborative: bool,
) {
    hero(
        app,
        ui,
        Hero {
            images,
            album: None,
            liked: false,
            kind: playlist_kind(playlist, collaborative),
            title: &playlist.name,
            description: playlist.description.clone(),
            byline,
            byline_tooltip: None,
            round: false,
        },
    );
}

fn playlist_actions<'a>(
    playlist: &'a Playlist,
    owned: bool,
    view: Option<Arc<[String]>>,
    reload: Option<(Page, bool)>,
) -> Actions<'a> {
    Actions {
        play_uri: Some(playlist.uri.clone()),
        view,
        // A playlist is yours or it is public; there is no following it
        // and nothing to star (`01-api-mapping.md`).
        saved: None,
        saved_icons: (Icon::CirclePlus, Icon::CircleCheck),
        saved_tooltips: ("Add to Your Library", "Remove from Your Library"),
        owned_playlist: owned.then(|| playlist.clone()),
        reload,
        name: &playlist.name,
    }
}

fn album_actions<'a>(album: &'a Album, saved: bool, view: Option<Arc<[String]>>) -> Actions<'a> {
    Actions {
        play_uri: Some(album.uri.clone()),
        view,
        saved: Some((album.uri.clone(), saved)),
        saved_icons: (Icon::CirclePlus, Icon::CircleCheck),
        saved_tooltips: ("Save to Your Library", "Remove from Your Library"),
        owned_playlist: None,
        reload: None,
        name: &album.name,
    }
}

pub fn album(app: &mut App, ui: &mut egui::Ui, id: &str) {
    if !app.album_pages.contains_key(id) {
        app.ensure_loaded(Page::Album(id.to_string()));
    }
    let Some(page) = app.album_pages.remove(id) else {
        return;
    };
    let preview =
        super::loading_preview(ui.ctx(), id, &page.album, || app.known_album(id).cloned());
    let palette = app.palette;
    match &page.album {
        Loadable::Loaded(album) => {
            album_hero(app, ui, album, &page.tracks, preview.as_deref());
            let generation = page.generation;
            let revision = page.tracks.revision;
            let names = app.user_names_revision;
            let key = Page::Album(id.to_string());
            let items = if let Some(items) = table_items_hit(app, &key, generation, revision, names)
            {
                items
            } else {
                let rows = page
                    .tracks
                    .items
                    .iter()
                    .cloned()
                    .map(|mut track| {
                        if track.album.is_none() {
                            track.album = Some(Album {
                                id: album.id.clone(),
                                name: album.name.clone(),
                                uri: album.uri.clone(),
                                images: album.images.clone(),
                                ..Album::default()
                            });
                        }
                        (PlayableItem::Track(track), None, None)
                    })
                    .collect();
                remember_table_items(app, key, generation, revision, names, rows)
            };
            let saved = app.is_saved(&album.uri).unwrap_or(false);
            let sort = app.table_sorts.get(&Page::Album(id.to_string())).copied();
            let table_view = prepare_table_view(
                ui,
                app,
                &Page::Album(id.to_string()),
                &items,
                "",
                sort,
                page.tracks.revision,
            );
            let album_view = table_view.view_uris.as_ref().map(Arc::clone);
            actions_row(app, ui, album_actions(album, saved, album_view), None);
            table(
                app,
                ui,
                Table {
                    items: &items,
                    context: RowContext::Context {
                        uri: album.uri.clone(),
                        editable_playlist: None,
                    },
                    show_album: false,
                    show_cover: false,
                    show_added: false,
                    show_added_by: false,
                    page: Page::Album(id.to_string()),
                    loading: page.tracks.loading,
                    error: page.tracks.error.as_deref(),
                    can_load_more: page.tracks.can_load_more(),
                    filter: "",
                    items_revision: page.tracks.revision,
                    disc_titles: &album.disc_titles,
                },
            );
            ui.add_space(24.0);
            if let Some(date) = &album.release_date {
                theme::text(
                    ui,
                    util::format_date(date),
                    theme::regular(12.5),
                    palette.secondary,
                );
            }
            // Labels file the same line under both kinds of copyright;
            // one line wearing both marks reads better than the line twice.
            let mut credits: Vec<(String, Vec<&str>)> = Vec::new();
            for copyright in &album.copyrights {
                let core = copyright
                    .text
                    .trim_start_matches(['©', '℗'])
                    .trim_start_matches("(C)")
                    .trim_start_matches("(P)")
                    .trim()
                    .to_string();
                let mark = if copyright.kind == "P" { "℗" } else { "©" };
                match credits.iter_mut().find(|(held, _)| *held == core) {
                    Some((_, marks)) => {
                        if !marks.contains(&mark) {
                            marks.push(mark);
                        }
                    }
                    None => credits.push((core, vec![mark])),
                }
            }
            for (core, marks) in credits {
                theme::text(
                    ui,
                    format!("{} {core}", marks.join(" ")),
                    theme::regular(11.5),
                    palette.dim,
                );
            }
        }
        Loadable::Loading | Loadable::NotLoaded => {
            album_preview(app, ui, preview.as_deref(), &page.tracks);
            widgets::skeleton_rows(ui, &palette, 8);
        }
        Loadable::Failed(error) => {
            let error = error.clone();
            album_preview(app, ui, preview.as_deref(), &page.tracks);
            widgets::error_row(ui, app, &error, Some(Page::Album(id.to_string())));
        }
    }
    app.album_pages.insert(id.to_string(), page);
}

/// What a list already said about an album whose details are not here, with
/// controls that need those details disabled.
fn album_preview(
    app: &mut App,
    ui: &mut egui::Ui,
    album: Option<&Album>,
    tracks: &PagedList<crate::api::models::Track>,
) {
    let Some(album) = album else {
        ui.add_space(40.0);
        return;
    };
    album_hero(app, ui, album, tracks, None);
    let saved = app.is_saved(&album.uri).unwrap_or(false);
    ui.add_enabled_ui(false, |ui| {
        actions_row(app, ui, album_actions(album, saved, None), None)
    });
}

fn album_hero(
    app: &mut App,
    ui: &mut egui::Ui,
    album: &Album,
    tracks: &PagedList<crate::api::models::Track>,
    preview: Option<&Album>,
) {
    let mut byline: Vec<(String, Option<Page>)> = album
        .artists
        .iter()
        .map(|artist| (artist.name.clone(), artist.id.clone().map(Page::Artist)))
        .collect();
    let mut byline_tooltip = None;
    if let Some(year) = album.year() {
        // The whole day when the server knows it, else the year again.
        let date = album
            .release_date
            .as_deref()
            .filter(|date| date.len() >= 10)
            .unwrap_or(year);
        byline_tooltip = Some((byline.len(), util::format_date(date)));
        byline.push((year.to_string(), None));
    }
    let count = album.total_tracks.unwrap_or(tracks.items.len() as u32);
    let duration: u64 = tracks
        .items
        .iter()
        .map(|track| track.duration_ms as u64)
        .sum();
    let count_text = if tracks.is_complete() {
        format!("{count} songs, {}", util::format_total_ms(duration))
    } else {
        format!("{count} songs")
    };
    // An album known only from one of its songs has not said how many
    // there are yet.
    if count > 0 || tracks.is_complete() {
        byline.push((count_text, None));
    }
    let images = hero_images(&album.images, preview.map(|album| album.images.as_slice()));
    hero(
        app,
        ui,
        Hero {
            images,
            album: Some(album),
            liked: false,
            kind: album.kind_label(),
            title: &album.name,
            description: None,
            byline,
            byline_tooltip,
            round: false,
        },
    );
}

pub(super) fn liked_row(saved: &SavedTrack) -> TableItem {
    (
        PlayableItem::Track(saved.track.clone()),
        saved.added_at.clone(),
        None,
    )
}

pub fn liked(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let revision = app.library.liked.revision;
    let names = app.user_names_revision;
    let items =
        if let Some(items) = table_items_hit(app, &Page::LikedSongs, revision, revision, names) {
            items
        } else {
            let rows = app.library.liked.items.iter().map(liked_row).collect();
            remember_table_items(app, Page::LikedSongs, revision, revision, names, rows)
        };
    let total = app.library.liked.total.unwrap_or(items.len() as u32);
    let user = app
        .user
        .as_ref()
        .map(|user| user.name().to_string())
        .unwrap_or_default();
    let count_text = if app.library.liked.is_complete() {
        format!(
            "{} songs, {}",
            util::format_count(total as u64),
            util::format_total_ms(total_duration(&items))
        )
    } else {
        format!("{} songs", util::format_count(total as u64))
    };
    hero(
        app,
        ui,
        Hero {
            images: HeroImages::default(),
            album: None,
            liked: true,
            kind: "Playlist",
            title: "Liked Songs",
            description: None,
            byline: vec![(user, None), (count_text, None)],
            byline_tooltip: None,
            round: false,
        },
    );
    let collection_uri = Some(crate::api::subsonic::convert::COLLECTION_URI.to_string());
    let filter_id = egui::Id::new("liked-filter");
    let mut filter = ui
        .data(|data| data.get_temp::<String>(filter_id))
        .unwrap_or_default();
    let needle = filter.trim().to_lowercase();
    let sort = app.table_sorts.get(&Page::LikedSongs).copied();
    let table_view = prepare_table_view(
        ui,
        app,
        &Page::LikedSongs,
        &items,
        &needle,
        sort,
        app.library.liked.revision,
    );
    let liked_view = table_view.view_uris.as_ref().map(Arc::clone);
    actions_row(
        app,
        ui,
        Actions {
            play_uri: collection_uri.clone(),
            view: liked_view,
            saved: None,
            saved_icons: (Icon::Heart, Icon::HeartFilled),
            saved_tooltips: ("", ""),
            owned_playlist: None,
            reload: None,
            name: "Liked Songs",
        },
        Some(&mut filter),
    );
    ui.data_mut(|data| data.insert_temp(filter_id, filter.clone()));
    // The engine asks the server for every starred song, so a row plays
    // the whole collection even before the rest of its rows are loaded.
    let context = RowContext::Context {
        uri: convert::COLLECTION_URI.to_string(),
        editable_playlist: None,
    };
    let loading = app.library.liked.loading;
    let error = app.library.liked.error.clone();
    let can_load_more = app.library.liked.can_load_more();
    let _ = &palette;
    table(
        app,
        ui,
        Table {
            items: &items,
            context,
            show_album: true,
            show_cover: true,
            // Unlike a playlist entry, a starred song knows when it was
            // starred, so this column has something in it.
            show_added: true,
            show_added_by: false,
            page: Page::LikedSongs,
            loading,
            error: error.as_deref(),
            can_load_more,
            filter: &filter,
            items_revision: app.library.liked.revision,
            disc_titles: &[],
        },
    );
}

#[allow(dead_code)]
fn rect_after(ui: &egui::Ui, height: f32) -> Rect {
    let cursor = ui.cursor();
    Rect::from_min_size(
        pos2(cursor.left(), cursor.top()),
        vec2(ui.available_width(), height),
    )
}

#[allow(dead_code)]
fn palette_of(app: &App) -> Palette {
    app.palette
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A playlist that is not public is called private, also when the server
    /// says so by leaving `public` out, as Navidrome does.
    #[test]
    fn a_playlists_header_says_whether_others_see_it() {
        for (sent, collaborative, kind) in [
            (r#"{"owner":"me","public":true}"#, false, "Public Playlist"),
            (
                r#"{"owner":"me","public":false}"#,
                false,
                "Private Playlist",
            ),
            (r#"{"owner":"me"}"#, false, "Private Playlist"),
            ("{}", false, "Playlist"),
            (r#"{"owner":"me"}"#, true, "Collaborative Playlist"),
        ] {
            let sent: crate::api::subsonic::types::Playlist = serde_json::from_str(sent).unwrap();
            let playlist = crate::api::subsonic::convert::playlist(&sent);
            assert_eq!(playlist_kind(&playlist, collaborative), kind, "{sent:?}");
        }
    }

    #[test]
    fn hero_images_keep_the_previous_art_until_the_new_cover_is_ready() {
        let image = |url: &str, width| Image {
            url: url.into(),
            width: Some(width),
            height: Some(width),
        };
        let current = vec![image("current-large", 640), image("current-small", 64)];
        let preview = vec![image("preview-large", 640), image("preview-small", 64)];
        let ctx = egui::Context::default();
        let loading = Loadable::Loading;
        let loading_preview =
            super::super::loading_preview(&ctx, "collection", &loading, || Some(preview.clone()));
        assert_eq!(
            loading_preview.as_deref().map(Vec::as_slice),
            Some(preview.as_slice())
        );

        let loaded = Loadable::Loaded(current.clone());
        let retained = super::super::loading_preview(&ctx, "collection", &loaded, || {
            panic!("loaded pages must not scan known metadata")
        });
        assert!(Arc::ptr_eq(
            loading_preview.as_ref().unwrap(),
            retained.as_ref().unwrap()
        ));
        let images = hero_images(
            loaded.get().unwrap(),
            retained.as_deref().map(Vec::as_slice),
        );
        assert_eq!(images.image, Some("current-large"));
        assert_eq!(images.previous, Some("preview-large"));
        assert_eq!(images.thumbnail, Some("preview-small"));
        assert!(
            super::super::loading_preview(&ctx, "other", &loaded, || None).is_none(),
            "another page must not inherit the retained cover"
        );

        let images = hero_images(&current, Some(&current));
        assert_eq!(images.previous, None, "the same cover is not loaded twice");

        // A card's cover of the same item stands in without a download.
        let all_sizes = vec![
            image("all-large", 640),
            image("all-card", 300),
            image("all-small", 64),
        ];
        let images = hero_images(&all_sizes, None);
        assert_eq!(images.image, Some("all-large"));
        assert_eq!(images.previous, Some("all-card"));
        assert_eq!(images.thumbnail, Some("all-small"));

        // An artist picture comes in one size, which stands in for nothing.
        let single = vec![Image {
            url: "picture".into(),
            width: None,
            height: None,
        }];
        let images = hero_images(&single, Some(&single));
        assert_eq!(images.image, Some("picture"));
        assert_eq!(images.previous, None);
        assert_eq!(images.thumbnail, None);

        let images = hero_images(&[], Some(&preview));
        assert_eq!(images.image, None);
        assert_eq!(
            images.previous, None,
            "missing artwork keeps its placeholder"
        );
        assert_eq!(images.thumbnail, None);
    }

    #[test]
    fn a_filter_alone_is_a_view_that_plays_only_its_matches() {
        let items = make_test_tracks();
        let uri = |index: usize| items[index].0.uri().to_string();
        assert_eq!(view_uris(&items, &[0, 1, 2, 3], "", None), None);
        let filtered = view_indices(&items, "soda", None);
        assert_eq!(
            view_uris(&items, &filtered, "soda", None).as_deref(),
            Some(&[uri(1)][..])
        );
        let sorted = Some(TableSort {
            column: SortColumn::Title,
            ascending: false,
        });
        let order = view_indices(&items, "", sorted);
        assert_eq!(
            view_uris(&items, &order, "", sorted).as_deref(),
            Some(&order.iter().map(|&index| uri(index)).collect::<Vec<_>>()[..])
        );
        assert_eq!(
            view_uris(&items, &[], "nothing matches", None).as_deref(),
            Some(&[][..]),
            "an empty view is still a view, so Play does not fall back"
        );
    }

    struct KeyboardTable {
        ctx: egui::Context,
        app: App,
        items: Vec<TableItem>,
        filter: String,
        height: f32,
        editable: bool,
        items_revision: u64,
        page: Page,
        disc_titles: Vec<DiscTitle>,
    }

    impl KeyboardTable {
        fn new() -> Self {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            theme::install(&ctx);
            Self {
                ctx,
                app: test_app(),
                items: make_test_tracks(),
                filter: String::new(),
                height: 600.0,
                editable: false,
                items_revision: 0,
                page: Page::Playlist("test".into()),
                disc_titles: Vec::new(),
            }
        }

        /// The page of an album of `songs`, as `(disc, track number)`.
        fn album(songs: &[(u32, u32)]) -> Self {
            Self {
                items: disc_tracks(songs),
                page: Page::Album("test".into()),
                ..Self::new()
            }
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> egui::accesskit::TreeUpdate {
            let output = self.run(events);
            output.platform_output.accesskit_update.unwrap()
        }

        /// The texts on screen from the top down, each with the middle of
        /// its line, without the filter field and the headings of the columns.
        fn texts(&mut self) -> Vec<(String, f32)> {
            fn collect(shape: &egui::epaint::Shape, found: &mut Vec<(String, f32)>) {
                match shape {
                    egui::epaint::Shape::Text(text) => found.push((
                        text.galley.text().to_string(),
                        text.pos.y + text.galley.rect.center().y,
                    )),
                    egui::epaint::Shape::Vec(shapes) => {
                        shapes.iter().for_each(|shape| collect(shape, found));
                    }
                    _ => {}
                }
            }
            self.run(vec![]);
            let output = self.run(vec![]);
            let mut found = Vec::new();
            for clipped in &output.shapes {
                collect(&clipped.shape, &mut found);
            }
            let top = found
                .iter()
                .find_map(|(text, y)| (text == "#").then_some(*y))
                .expect("the headings of the columns");
            found.retain(|(text, y)| *y > top + 10.0 && !text.is_empty());
            found.sort_by(|a, b| a.1.total_cmp(&b.1));
            found
        }

        /// The number each song on screen has, from the top down.
        fn numbers(&mut self) -> Vec<u32> {
            self.texts()
                .iter()
                .filter_map(|(text, _)| text.parse().ok())
                .collect()
        }

        fn run(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
            let mut output = self.ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        pos2(0.0, 0.0),
                        vec2(1000.0, self.height),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    widgets::search_field(
                        ui,
                        &self.app.palette,
                        egui::Id::new("keyboard-filter"),
                        &mut self.filter,
                        "Filter",
                        220.0,
                    );
                    egui::ScrollArea::vertical().animated(false).show(ui, |ui| {
                        table(
                            &mut self.app,
                            ui,
                            Table {
                                items: &self.items,
                                context: RowContext::Context {
                                    uri: match &self.page {
                                        Page::Album(id) => convert::album_uri(id),
                                        _ => "sonic:playlist:test".into(),
                                    },
                                    editable_playlist: self
                                        .editable
                                        .then(|| ("test".to_string(), None)),
                                },
                                show_album: true,
                                show_cover: true,
                                show_added: false,
                                show_added_by: false,
                                page: self.page.clone(),
                                loading: false,
                                error: None,
                                can_load_more: false,
                                filter: &self.filter,
                                items_revision: self.items_revision,
                                disc_titles: &self.disc_titles,
                            },
                        );
                    });
                },
            );
            output.textures_delta.clear();
            output
        }

        fn focus_song(&mut self, name: &str) -> egui::accesskit::NodeId {
            let tree = self.frame(vec![]);
            // The topmost, when a song is in the list more than once.
            let id = tree
                .nodes
                .iter()
                .filter(|(_, node)| {
                    node.label()
                        .is_some_and(|label| label.starts_with(&format!("Play {name},")))
                })
                .min_by(|(_, a), (_, b)| {
                    let top = |node: &egui::accesskit::Node| node.bounds().map_or(0.0, |b| b.y0);
                    top(a).total_cmp(&top(b))
                })
                .expect("song row")
                .0;
            self.frame(vec![egui::Event::AccessKitActionRequest(
                egui::accesskit::ActionRequest {
                    action: egui::accesskit::Action::Focus,
                    target_tree: egui::accesskit::TreeId::ROOT,
                    target_node: id,
                    data: None,
                },
            )]);
            id
        }

        fn key(&mut self, key: egui::Key) -> egui::accesskit::TreeUpdate {
            self.modified_key(key, egui::Modifiers::NONE)
        }

        fn modified_key(
            &mut self,
            key: egui::Key,
            modifiers: egui::Modifiers,
        ) -> egui::accesskit::TreeUpdate {
            self.frame(vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }])
        }

        fn focused_label(&mut self) -> String {
            let tree = self.frame(vec![]);
            tree.nodes
                .iter()
                .find(|(id, _)| *id == tree.focus)
                .unwrap()
                .1
                .label()
                .unwrap()
                .to_string()
        }
    }

    #[test]
    fn keyboard_arrows_follow_song_rows_and_enter_plays_the_focused_song() {
        let mut table = KeyboardTable::new();
        table.focus_song("Bohemian Rhapsody");
        table.key(egui::Key::ArrowUp);
        assert!(table.focused_label().starts_with("Play Bohemian Rhapsody,"));
        // Consecutive key frames cover repeat without relying on an idle pass
        // to establish a focus lock on each new row.
        table.key(egui::Key::ArrowDown);
        table.key(egui::Key::ArrowDown);
        assert!(table.focused_label().starts_with("Play Despacito,"));
        table.key(egui::Key::ArrowDown);
        table.key(egui::Key::ArrowDown);
        assert!(table.focused_label().starts_with("Play Ubermensch,"));
        table.key(egui::Key::ArrowUp);
        table.app.actions.clear();
        table.key(egui::Key::Enter);
        assert!(
            matches!(table.app.actions.as_slice(), [Action::PlayFromRow { uri, index: 2, .. }] if uri == "sonic:track:t_2")
        );
    }

    #[test]
    fn keyboard_arrows_follow_the_filtered_sorted_view() {
        let mut table = KeyboardTable::new();
        for index in [1, 3] {
            let PlayableItem::Track(track) = &mut table.items[index].0;
            track.artists[0].name = "Shared artist".into();
        }
        table.filter = "Shared artist".into();
        table.app.table_sorts.insert(
            Page::Playlist("test".into()),
            TableSort {
                column: SortColumn::Title,
                ascending: false,
            },
        );
        table.focus_song("Ubermensch");
        table.key(egui::Key::ArrowDown);
        assert!(table.focused_label().starts_with("Play Cancion Animal,"));
        table.app.actions.clear();
        table.key(egui::Key::Enter);
        assert!(
            matches!(table.app.actions.as_slice(), [Action::PlayFromRow { context: RowContext::View { uris, .. }, uri, index: 1 }] if uri == "sonic:track:t_1" && uris.as_ref() == ["sonic:track:t_3", "sonic:track:t_1"])
        );
        table.filter = "Queen".into();
        table.focus_song("Bohemian Rhapsody");
        table.key(egui::Key::ArrowDown);
        assert!(table.focused_label().starts_with("Play Bohemian Rhapsody,"));
    }

    /// The Title heading leads on to the artist sort and is named for it, and
    /// a heading worked from the keyboard keeps the focus as its name changes.
    #[test]
    fn the_title_heading_leads_on_to_the_artist_sort_and_keeps_the_focus() {
        let mut table = KeyboardTable::new();
        let page = Page::Playlist("test".into());
        let tree = table.frame(vec![]);
        let heading = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Sort by TITLE"))
            .expect("the Title heading")
            .0;
        table.frame(vec![egui::Event::AccessKitActionRequest(
            egui::accesskit::ActionRequest {
                action: egui::accesskit::Action::Focus,
                target_tree: egui::accesskit::TreeId::ROOT,
                target_node: heading,
                data: None,
            },
        )]);
        for (label, sort) in [
            ("Sort by TITLE", Some((SortColumn::Title, true))),
            ("Sort by TITLE", Some((SortColumn::Title, false))),
            ("Sort by ARTIST", Some((SortColumn::Artist, true))),
            ("Sort by ARTIST", Some((SortColumn::Artist, false))),
            ("Sort by TITLE", None),
        ] {
            table.key(egui::Key::Enter);
            let chosen = table
                .app
                .table_sorts
                .get(&page)
                .map(|sort| (sort.column, sort.ascending));
            assert_eq!(chosen, sort);
            assert_eq!(table.focused_label(), label);
        }
    }

    #[test]
    fn keyboard_arrows_work_after_clicking_a_song_body() {
        let mut table = KeyboardTable::new();
        let tree = table.frame(vec![]);
        let bounds = tree
            .nodes
            .iter()
            .find(|(_, node)| {
                node.label()
                    .is_some_and(|label| label.starts_with("Play Bohemian Rhapsody,"))
            })
            .unwrap()
            .1
            .bounds()
            .unwrap();
        let pos = pos2(bounds.x0 as f32 + 180.0, bounds.y0 as f32 + 8.0);
        for pressed in [true, false] {
            table.frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
        }
        assert!(table.app.actions.is_empty(), "a body click only selects");
        let page = Page::Playlist("test".into());
        assert_eq!(
            table.app.picked_rows(&page),
            Some(&[0].into_iter().collect())
        );
        table.key(egui::Key::ArrowDown);
        assert!(table.focused_label().starts_with("Play Cancion Animal,"));
        assert_eq!(
            table.app.picked_rows(&page),
            Some(&[1].into_iter().collect()),
            "the arrows select only the song they land on"
        );
        table.key(egui::Key::Enter);
        assert!(matches!(
            table.app.actions.as_slice(),
            [Action::PlayFromRow { index: 1, .. }]
        ));
    }

    /// Shift+Q queues the picked songs in list order, once however long the
    /// key is held, and does nothing without a pick (#1110).
    #[test]
    fn shift_q_queues_the_picked_songs() {
        let mut table = KeyboardTable::new();
        let shift_q = |pressed| egui::Event::Key {
            key: egui::Key::Q,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::SHIFT,
        };

        table.frame(vec![shift_q(true), shift_q(false)]);
        assert!(table.app.actions.is_empty(), "nothing is picked");

        table.focus_song("Bohemian Rhapsody");
        table.key(egui::Key::ArrowDown);
        table.modified_key(egui::Key::ArrowDown, egui::Modifiers::SHIFT);
        table.frame(vec![shift_q(true)]);
        let [Action::QueueMany { songs }] = table.app.actions.as_slice() else {
            panic!("expected one queue action: {:?}", table.app.actions);
        };
        assert_eq!(
            songs.iter().map(|song| song.0.as_str()).collect::<Vec<_>>(),
            ["sonic:track:t_1", "sonic:track:t_2"]
        );
        table.app.actions.clear();

        // egui reports a held key's repeats, and they queue nothing.
        table.frame(vec![shift_q(true), shift_q(true)]);
        assert!(table.app.actions.is_empty());
        table.frame(vec![shift_q(false)]);

        table
            .ctx
            .memory_mut(|memory| memory.request_focus(egui::Id::new("keyboard-filter")));
        table.frame(Vec::new());
        table.frame(vec![shift_q(true), shift_q(false)]);
        assert!(table.app.actions.is_empty(), "a text field keeps the key");
    }

    /// Shift+N plays the picked songs next, as the selection's menu does
    /// (#1110).
    #[test]
    fn shift_n_plays_the_picked_songs_next() {
        let mut table = KeyboardTable::new();
        table.modified_key(egui::Key::N, egui::Modifiers::SHIFT);
        assert!(table.app.actions.is_empty(), "nothing is picked");
        // Released, or egui takes the next press for a repeat.
        table.frame(vec![egui::Event::Key {
            key: egui::Key::N,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: egui::Modifiers::SHIFT,
        }]);

        table.focus_song("Bohemian Rhapsody");
        table.key(egui::Key::ArrowDown);
        table.modified_key(egui::Key::N, egui::Modifiers::SHIFT);
        let [Action::PlayNext { items }] = table.app.actions.as_slice() else {
            panic!("expected play next: {:?}", table.app.actions);
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].uri(), "sonic:track:t_1");
    }

    /// Select all, copy and paste on a song list, and the guards that keep
    /// them out of a text field and a playlist the account cannot edit.
    #[test]
    fn select_all_copy_and_paste_work_on_a_song_list() {
        let mut table = KeyboardTable::new();
        let page = Page::Playlist("test".into());
        table.focus_song("Bohemian Rhapsody");
        table.frame(vec![egui::Event::Key {
            key: egui::Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        }]);
        assert_eq!(
            table.app.picked_rows(&page),
            Some(&(0..4).collect()),
            "select all picks every row shown"
        );
        table.frame(vec![]);
        table.app.actions.clear();
        table.frame(vec![egui::Event::Copy]);
        assert!(matches!(table.app.actions.as_slice(),
            [Action::CopySongs(uris)] if uris.len() == 4 && uris[0] == "sonic:track:t_0"));

        // Cut and paste need a playlist that takes songs.
        table.app.actions.clear();
        table.frame(vec![egui::Event::Cut]);
        assert!(table.app.actions.is_empty(), "nothing to cut from here");
        table.frame(vec![egui::Event::Paste("sonic:track:t_9".into())]);
        assert!(table.app.actions.is_empty());
        table.editable = true;
        table.frame(vec![egui::Event::Paste("sonic:track:t_9".into())]);
        assert!(matches!(table.app.actions.as_slice(),
            [Action::PasteSongs { playlist_id, text }]
                if playlist_id == "test" && text == "sonic:track:t_9"));
        table.app.actions.clear();
        table.frame(vec![egui::Event::Cut]);
        assert!(matches!(table.app.actions.as_slice(),
            [Action::CopySongs(copied), Action::RemoveFromPlaylist { playlist_id, uris, .. }]
                if copied.len() == 4 && playlist_id == "test" && uris == copied));

        // A focused text field keeps the keys for its own text.
        table.app.actions.clear();
        table
            .ctx
            .memory_mut(|memory| memory.request_focus(egui::Id::new("keyboard-filter")));
        table.frame(vec![]);
        table.frame(vec![egui::Event::Copy, egui::Event::Paste("x".into())]);
        assert!(table.app.actions.is_empty());
    }

    #[test]
    fn shift_arrows_extend_and_shrink_selection_in_display_order() {
        let mut table = KeyboardTable::new();
        let page = Page::Playlist("test".into());
        table.app.table_sorts.insert(
            page.clone(),
            TableSort {
                column: SortColumn::Title,
                ascending: false,
            },
        );
        table.focus_song("Ubermensch");
        for (key, expected) in [
            (egui::Key::ArrowDown, vec![0, 1]),
            (egui::Key::ArrowDown, vec![0, 1, 2]),
            (egui::Key::ArrowUp, vec![0, 1]),
            (egui::Key::ArrowUp, vec![0]),
            (egui::Key::ArrowUp, vec![0]),
        ] {
            table.modified_key(key, egui::Modifiers::SHIFT);
            assert_eq!(
                table.app.picked_rows(&page),
                Some(&expected.into_iter().collect())
            );
        }
        table.key(egui::Key::ArrowDown);
        table.modified_key(egui::Key::ArrowDown, egui::Modifiers::SHIFT);
        assert_eq!(
            table.app.picked_rows(&page),
            Some(&[1, 2].into_iter().collect())
        );
    }

    #[test]
    fn delete_removes_selected_playlist_songs_and_respects_editing_guards() {
        let mut table = KeyboardTable::new();
        table.editable = true;
        table.focus_song("Bohemian Rhapsody");
        table.key(egui::Key::ArrowDown);
        table.key(egui::Key::Delete);
        assert!(matches!(table.app.actions.as_slice(),
            [Action::RemoveFromPlaylist { playlist_id, uris, .. }]
                if playlist_id == "test" && uris == &["sonic:track:t_1"]));
        table.app.actions.clear();
        table.modified_key(egui::Key::ArrowDown, egui::Modifiers::SHIFT);
        table.key(egui::Key::Delete);
        assert!(matches!(table.app.actions.as_slice(),
            [Action::RemoveFromPlaylist { playlist_id, uris, positions }]
                if playlist_id == "test" && uris == &["sonic:track:t_1", "sonic:track:t_2"]
                    && positions == &[1, 2]));
        table.app.actions.clear();
        table.editable = false;
        table.key(egui::Key::Delete);
        assert!(table.app.actions.is_empty());
        table.editable = true;
        table.app.dialog = Some(Dialog::Shortcuts);
        table.key(egui::Key::Delete);
        assert!(table.app.actions.is_empty());
        table.app.dialog = None;
        table
            .ctx
            .memory_mut(|memory| memory.request_focus(egui::Id::new("keyboard-filter")));
        table.frame(vec![]);
        table.key(egui::Key::Delete);
        assert!(table.app.actions.is_empty());
    }

    /// A filtered view numbers its rows afresh, but removal names each
    /// picked song's place in the playlist, so a copy of a repeated song is
    /// told from the others.
    #[test]
    fn a_filtered_view_removes_by_the_playlist_position() {
        let mut table = KeyboardTable::new();
        table.editable = true;
        table.filter = "despacito".into();
        table.focus_song("Despacito");
        table.key(egui::Key::ArrowDown);
        table.key(egui::Key::Delete);
        assert!(matches!(table.app.actions.as_slice(),
            [Action::RemoveFromPlaylist { uris, positions, .. }]
                if uris == &["sonic:track:t_2"] && positions == &[2]));
    }

    #[test]
    fn backspace_removes_playlist_songs_only_on_macos_and_respects_editing_guards() {
        let mut table = KeyboardTable::new();
        table.editable = true;
        table.focus_song("Bohemian Rhapsody");
        table.key(egui::Key::ArrowDown);
        table.modified_key(egui::Key::ArrowDown, egui::Modifiers::SHIFT);
        table.key(egui::Key::Backspace);
        if cfg!(target_os = "macos") {
            assert!(matches!(table.app.actions.as_slice(),
                [Action::RemoveFromPlaylist { playlist_id, uris, .. }]
                    if playlist_id == "test" && uris == &["sonic:track:t_1", "sonic:track:t_2"]));
        } else {
            assert!(table.app.actions.is_empty());
        }
        table.app.actions.clear();
        table.editable = false;
        table.key(egui::Key::Backspace);
        assert!(table.app.actions.is_empty());
        table.editable = true;
        table.app.dialog = Some(Dialog::Shortcuts);
        table.key(egui::Key::Backspace);
        assert!(table.app.actions.is_empty());
        table.app.dialog = None;
        table
            .ctx
            .memory_mut(|memory| memory.request_focus(egui::Id::new("keyboard-filter")));
        table.frame(vec![]);
        table.key(egui::Key::Backspace);
        assert!(table.app.actions.is_empty());
    }

    #[test]
    fn delete_does_not_remove_replacement_rows_after_a_refresh() {
        let mut table = KeyboardTable::new();
        table.editable = true;
        table.focus_song("Bohemian Rhapsody");
        table.key(egui::Key::ArrowDown);
        assert!(
            table
                .app
                .picked_rows(&Page::Playlist("test".into()))
                .is_some()
        );
        table.items.swap(1, 2);
        table.items_revision += 1;
        table.key(egui::Key::Delete);
        assert!(
            table
                .app
                .picked_rows(&Page::Playlist("test".into()))
                .is_none()
        );
        assert!(table.app.actions.is_empty());
    }

    #[test]
    fn delete_leaves_the_playlist_alone_while_a_row_menu_is_open() {
        let mut table = KeyboardTable::new();
        table.editable = true;
        table.focus_song("Bohemian Rhapsody");
        table.key(egui::Key::ArrowDown);
        let tree = table.frame(vec![]);
        let bounds = tree
            .nodes
            .iter()
            .find(|(id, _)| *id == tree.focus)
            .unwrap()
            .1
            .bounds()
            .unwrap();
        let pos = pos2(bounds.x0 as f32 + 180.0, bounds.y0 as f32 + 8.0);
        for pressed in [true, false] {
            table.frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
        }
        assert!(egui::Popup::is_any_open(&table.ctx));
        table.key(egui::Key::Backspace);
        assert!(table.app.actions.is_empty());
        table.key(egui::Key::Delete);
        assert!(table.app.actions.is_empty());
    }

    #[test]
    fn keyboard_tab_reaches_row_controls_and_arrows_leave_the_filter_alone() {
        let mut table = KeyboardTable::new();
        let row = table.focus_song("Bohemian Rhapsody");
        table.key(egui::Key::Tab);
        let tree = table.frame(vec![]);
        assert_ne!(tree.focus, row);
        assert_eq!(table.focused_label(), "Queen");
        table
            .ctx
            .memory_mut(|memory| memory.request_focus(egui::Id::new("keyboard-filter")));
        table.frame(vec![]);
        table.key(egui::Key::ArrowDown);
        assert!(
            table
                .ctx
                .memory(|memory| memory.has_focus(egui::Id::new("keyboard-filter")))
        );
        assert!(table.app.actions.is_empty());
    }

    #[test]
    fn keyboard_arrows_scroll_through_virtual_rows_including_duplicate_songs() {
        let mut table = KeyboardTable::new();
        table.height = 240.0;
        table.items = vec![table.items[0].clone(); 40];
        let first = table.focus_song("Bohemian Rhapsody");
        for _ in 0..25 {
            table.key(egui::Key::ArrowDown);
        }
        let tree = table.frame(vec![]);
        assert_ne!(
            tree.focus, first,
            "duplicate songs must have distinct row focus"
        );
        let node = &tree
            .nodes
            .iter()
            .find(|(id, _)| *id == tree.focus)
            .unwrap()
            .1;
        let bounds = node.bounds().unwrap();
        assert!(
            bounds.y0 >= 0.0 && bounds.y1 <= f64::from(table.height),
            "focused row must scroll into view: {bounds:?}"
        );
        table.app.actions.clear();
        table.key(egui::Key::Enter);
        assert!(
            matches!(
                table.app.actions.as_slice(),
                [Action::PlayFromRow { index: 25, .. }]
            ),
            "{:?}",
            table.app.actions
        );
    }

    /// Songs as `(disc, track number)`, in that order; 0 is a disc nobody
    /// tagged.
    fn disc_tracks(songs: &[(u32, u32)]) -> Vec<TableItem> {
        songs
            .iter()
            .map(|&(disc, number)| {
                let track = Track {
                    id: Some(format!("d{disc}t{number}")),
                    name: format!("Song {disc}.{number}"),
                    uri: format!("sonic:track:d{disc}t{number}"),
                    disc_number: (disc > 0).then_some(disc),
                    track_number: Some(number),
                    ..Track::default()
                };
                (PlayableItem::Track(track), None, None)
            })
            .collect()
    }

    #[test]
    fn each_disc_of_an_album_starts_where_its_first_song_is() {
        let starts = |songs: &[(u32, u32)]| disc_starts(&disc_tracks(songs));
        assert_eq!(
            starts(&[(1, 1), (1, 2), (1, 3), (2, 1), (2, 2), (3, 1)]),
            Some(vec![(0, 1), (3, 2), (5, 3)])
        );
        assert_eq!(
            starts(&[(1, 1), (1, 2), (1, 3), (2, 4), (2, 5)]),
            Some(vec![(0, 1), (3, 2)]),
            "numbering that runs on across the discs"
        );
        assert_eq!(
            starts(&[(1, 1), (1, 2)]),
            Some(Vec::new()),
            "one disc needs no heading"
        );
        assert_eq!(
            starts(&[(2, 1), (2, 2)]),
            Some(vec![(0, 2)]),
            "a second disc without the first says so"
        );
        assert_eq!(starts(&[]), Some(Vec::new()));
    }

    /// A server that sorts by disc lists the songs without a disc number
    /// first. They stay above the first heading, and hide no other.
    #[test]
    fn a_song_without_a_disc_number_heads_nothing() {
        let starts = |songs: &[(u32, u32)]| disc_starts(&disc_tracks(songs));
        assert_eq!(
            starts(&[(0, 7), (1, 1), (1, 2), (2, 1)]),
            Some(vec![(1, 1), (3, 2)])
        );
        assert_eq!(
            starts(&[(1, 1), (0, 2), (1, 3), (2, 1)]),
            Some(vec![(0, 1), (3, 2)])
        );
        assert_eq!(starts(&[(0, 1), (0, 2), (1, 3)]), Some(Vec::new()));
        assert_eq!(starts(&[(0, 1), (0, 2)]), Some(Vec::new()));
    }

    #[test]
    fn an_album_on_two_discs_heads_each_and_numbers_songs_within_their_disc() {
        let mut table = KeyboardTable::album(&[(1, 1), (1, 2), (2, 1), (2, 2)]);
        table.disc_titles = vec![DiscTitle {
            disc: 2,
            title: "Live".into(),
        }];
        let songs_and_discs = |table: &mut KeyboardTable| -> Vec<String> {
            table
                .texts()
                .into_iter()
                .map(|(text, _)| text)
                .filter(|text| text.starts_with("Song ") || text.starts_with("Disc "))
                .collect()
        };
        assert_eq!(
            songs_and_discs(&mut table),
            [
                "Disc 1",
                "Song 1.1",
                "Song 1.2",
                "Disc 2: Live",
                "Song 2.1",
                "Song 2.2"
            ]
        );
        assert_eq!(table.numbers(), [1, 2, 1, 2]);
        let tree = table.frame(vec![]);
        let mut headings: Vec<_> = tree
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == egui::accesskit::Role::Heading)
            .filter_map(|(_, node)| node.value().or(node.label()))
            .collect();
        headings.sort_unstable();
        assert_eq!(headings, ["Disc 1", "Disc 2: Live"]);

        // Sorted, the discs' songs are mixed, so they go by their place.
        table.app.table_sorts.insert(
            table.page.clone(),
            TableSort {
                column: SortColumn::Title,
                ascending: false,
            },
        );
        assert_eq!(
            songs_and_discs(&mut table),
            ["Song 2.2", "Song 2.1", "Song 1.2", "Song 1.1"]
        );
        assert_eq!(table.numbers(), [1, 2, 3, 4]);
    }

    /// A song keeps the number it is tagged with, so a gap shows, and one
    /// without a number takes its place in the list.
    #[test]
    fn an_album_on_one_disc_has_no_headings_and_keeps_its_songs_numbers() {
        let mut table = KeyboardTable::album(&[(1, 2), (1, 3), (1, 7), (1, 0)]);
        assert_eq!(table.numbers(), [2, 3, 7, 4]);
        assert!(!table.texts().iter().any(|(text, _)| text.contains("Disc")));
    }

    #[test]
    fn a_playlist_of_songs_from_several_discs_has_no_disc_headings() {
        let mut table = KeyboardTable::album(&[(1, 1), (2, 1), (2, 2)]);
        table.page = Page::Playlist("test".into());
        assert_eq!(table.numbers(), [1, 2, 3]);
        assert!(!table.texts().iter().any(|(text, _)| text.contains("Disc")));
    }

    /// Nothing makes a server list an album disc by disc. One that goes by
    /// the track numbers alone would get a heading above every song.
    #[test]
    fn discs_listed_in_turns_get_no_headings() {
        let mut table = KeyboardTable::album(&[(1, 1), (2, 1), (1, 2), (2, 2)]);
        assert_eq!(disc_starts(&table.items), None);
        assert_eq!(table.numbers(), [1, 2, 3, 4]);
        assert!(!table.texts().iter().any(|(text, _)| text.contains("Disc")));
    }

    /// The arrow keys go from the last song of a disc to the first of the
    /// next and back, wherever the window ends: also right between the last
    /// song and the heading, where the heading is the next thing in the list
    /// and takes no focus.
    #[test]
    fn the_arrow_keys_cross_a_disc_heading_at_the_edge_of_the_window() {
        let songs: Vec<(u32, u32)> = (1..=3)
            .map(|number| (1, number))
            .chain((1..=6).map(|number| (2, number)))
            .collect();
        let mut table = KeyboardTable::album(&songs);
        table.height = 2000.0;
        let shown = table.texts();
        let at = |label: &str| {
            shown
                .iter()
                .find_map(|(text, y)| (text == label).then_some(*y))
                .unwrap_or_else(|| panic!("{label} is not drawn: {shown:?}"))
        };
        // Headings sit centred in their slot, four slots apart.
        let slot = (at("Disc 2") - at("Disc 1")) / 4.0;
        let between = at("Disc 1") + 3.5 * slot;
        for past in -6..=6 {
            let mut table = KeyboardTable::album(&songs);
            table.height = between + past as f32;
            table.focus_song("Song 1.3");
            let down = (3..=6).map(|row| (egui::Key::ArrowDown, row));
            let up = (2..=5).rev().map(|row| (egui::Key::ArrowUp, row));
            for (key, row) in down.chain(up) {
                table.key(key);
                let (disc, number) = songs[row];
                let song = format!("Play Song {disc}.{number},");
                let focused = table.focused_label();
                assert!(focused.starts_with(&song), "{past}: {song} {focused}");
                assert_eq!(
                    table.app.picked_rows(&table.page),
                    Some(&[row].into_iter().collect())
                );
            }
            table.key(egui::Key::ArrowDown);
            table.app.actions.clear();
            table.key(egui::Key::Enter);
            assert!(
                matches!(table.app.actions.as_slice(),
                    [Action::PlayFromRow { uri, index: 3, .. }] if uri == "sonic:track:d2t1"),
                "{:?}",
                table.app.actions
            );
        }
    }

    #[test]
    fn sorted_view_context_keeps_playlist_remove_rights() {
        let uris: Arc<[String]> = Arc::from(["sonic:track:a".to_string()]);
        let editable = Some(("pl1".to_string(), None));

        let base = RowContext::Context {
            uri: "sonic:playlist:pl1".into(),
            editable_playlist: editable.clone(),
        };
        assert_eq!(
            view_context(&base, Some(&uris)),
            RowContext::View {
                uris: Arc::clone(&uris),
                context_uri: "sonic:playlist:pl1".into(),
                editable_playlist: editable.clone(),
            }
        );

        let readonly = RowContext::Context {
            uri: "sonic:playlist:pl1".into(),
            editable_playlist: None,
        };
        assert_eq!(
            view_context(&readonly, Some(&uris)),
            RowContext::View {
                uris: Arc::clone(&uris),
                context_uri: "sonic:playlist:pl1".into(),
                editable_playlist: None,
            }
        );

        let loose = RowContext::Uris(Arc::from(["sonic:track:b".to_string()]));
        assert_eq!(
            view_context(&loose, Some(&uris)),
            RowContext::Uris(Arc::clone(&uris))
        );

        assert_eq!(view_context(&base, None), base);
    }

    /// A radio's table is already a view of its songs; sorted, it plays
    /// the sorted songs and is still the radio.
    #[test]
    fn a_sorted_radio_is_still_the_radio() {
        let shown: Arc<[String]> = Arc::from(["sonic:track:a".to_string(), "sonic:track:b".into()]);
        let sorted: Arc<[String]> =
            Arc::from(["sonic:track:b".to_string(), "sonic:track:a".into()]);
        let radio = RowContext::View {
            uris: shown,
            context_uri: "sonic:radio:track:seed".into(),
            editable_playlist: None,
        };
        assert_eq!(
            view_context(&radio, Some(&sorted)),
            RowContext::View {
                uris: Arc::clone(&sorted),
                context_uri: "sonic:radio:track:seed".into(),
                editable_playlist: None,
            }
        );
    }

    /// Refresh lives in a playlist's More menu, and is disabled while the
    /// playlist is loading.
    #[test]
    fn playlist_refresh_lives_in_the_more_menu() {
        use egui::accesskit::{Action as AccessibleAction, ActionRequest, Role, TreeId};
        for loading in [false, true] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            theme::install(&ctx);
            let mut app = test_app();
            let mut frame = |events| {
                app.actions.clear();
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(800.0, 520.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        actions_row(
                            &mut app,
                            ui,
                            Actions {
                                play_uri: Some("sonic:playlist:test".into()),
                                view: None,
                                saved: None,
                                saved_icons: (Icon::CirclePlus, Icon::CircleCheck),
                                saved_tooltips: ("", ""),
                                owned_playlist: None,
                                reload: Some((Page::Playlist("test".into()), loading)),
                                name: "Test",
                            },
                            None,
                        )
                    },
                );
                output.textures_delta.clear();
                (
                    output.platform_output.accesskit_update.unwrap(),
                    std::mem::take(&mut app.actions),
                )
            };
            let click = |node| {
                egui::Event::AccessKitActionRequest(ActionRequest {
                    target_tree: TreeId::ROOT,
                    target_node: node,
                    action: AccessibleAction::Click,
                    data: None,
                })
            };
            let find = |tree: &egui::accesskit::TreeUpdate, label: &str| {
                tree.nodes
                    .iter()
                    .find(|(_, node)| node.label() == Some(label) && node.role() == Role::Button)
                    .map(|(id, node)| (*id, node.is_disabled()))
            };
            frame(vec![]);
            let (tree, _) = frame(vec![]);
            let (more, _) = find(&tree, "More").expect("the More button");
            frame(vec![click(more)]);
            let (tree, _) = frame(vec![]);
            let label = if loading { "Refreshing…" } else { "Refresh" };
            let (refresh, disabled) = find(&tree, label).expect("Refresh in the More menu");
            assert_eq!(disabled, loading);
            let (_, actions) = frame(vec![click(refresh)]);
            assert_eq!(
                matches!(actions.as_slice(), [Action::Reload(Page::Playlist(id))] if id == "test"),
                !loading,
                "{actions:?}"
            );
            app.backend.shutdown();
        }
    }

    #[test]
    fn collection_shuffle_button_changes_mode_without_starting_playback() {
        let ctx = egui::Context::default();
        let mut app = test_app();
        let input = |events| egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            events,
            ..Default::default()
        };
        let mut draw = |events| {
            let mut output = ctx.run_ui(input(events), |ui| {
                actions_row(
                    &mut app,
                    ui,
                    Actions {
                        play_uri: Some("sonic:playlist:test".into()),
                        view: None,
                        saved: None,
                        saved_icons: (Icon::CirclePlus, Icon::CircleCheck),
                        saved_tooltips: ("", ""),
                        owned_playlist: None,
                        reload: None,
                        name: "Test",
                    },
                    None,
                );
            });
            output.textures_delta.clear();
        };

        draw(vec![]);
        // The Shuffle button, right of the 56-point Play button.
        let pos = egui::pos2(87.0, 28.0);
        draw(vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]);

        assert!(
            matches!(app.actions.as_slice(), [Action::SetShuffle(true)]),
            "shuffle must not start playback: {:?}",
            app.actions
        );
        app.backend.shutdown();
    }

    #[test]
    fn shuffle_uses_a_filtered_view_but_not_a_merely_sorted_one() {
        assert!(should_play_view(false, false));
        assert!(should_play_view(false, true));
        assert!(!should_play_view(true, false));
        assert!(should_play_view(true, true));
    }
    use crate::api::models::{Album, ArtistRef, Image, Track};
    use crate::model::PlaylistPage;

    fn make_large_tracks(count: usize) -> Vec<TableItem> {
        (0..count)
            .map(|i| {
                let track = Track {
                    id: Some(format!("t_{i}")),
                    name: format!("Nested metadata song {i} with a longer title"),
                    uri: format!("spotify:track:large-{i}"),
                    duration_ms: 180_000,
                    artists: vec![ArtistRef {
                        id: Some(format!("artist-{i}")),
                        name: format!("Nested Artist Name {i}"),
                        uri: Some(format!("spotify:artist:artist-{i}")),
                    }],
                    album: Some(Album {
                        id: format!("alb-{i}"),
                        name: format!("Nested Album Title {i}"),
                        uri: format!("spotify:album:alb-{i}"),
                        images: vec![
                            Image {
                                url: format!("https://i.scdn.co/image/large-{i}-640"),
                                width: Some(640),
                                height: Some(640),
                            },
                            Image {
                                url: format!("https://i.scdn.co/image/large-{i}-300"),
                                width: Some(300),
                                height: Some(300),
                            },
                        ],
                        ..Album::default()
                    }),
                    ..Track::default()
                };
                (PlayableItem::Track(track), None, None)
            })
            .collect()
    }

    fn names_only_bytes(items: &[TableItem]) -> usize {
        items
            .iter()
            .map(|(item, ..)| item.uri().len() + item.name().len())
            .sum()
    }

    fn make_test_tracks() -> Vec<TableItem> {
        let titles = [
            "Bohemian Rhapsody",
            "Cancion Animal",
            "Despacito",
            "Ubermensch",
        ];
        let artists = ["Queen", "Soda Stereo", "Luis Fonsi", "Rammstein"];
        let albums = [
            "A Night at the Opera",
            "Cancion Animal Remastered",
            "Vida",
            "Mutter",
        ];

        (0..4)
            .map(|i| {
                let track = Track {
                    id: Some(format!("t_{i}")),
                    name: titles[i].to_string(),
                    uri: format!("sonic:track:t_{i}"),
                    duration_ms: (i as u32 + 1) * 60_000,
                    track_number: Some(i as u32 + 1),
                    disc_number: Some(1),
                    explicit: false,
                    is_local: false,
                    is_playable: Some(true),
                    artists: vec![
                        ArtistRef {
                            id: Some(format!("a_{i}")),
                            name: artists[i].to_string(),
                            uri: Some(format!("sonic:artist:a_{i}")),
                        },
                        ArtistRef {
                            id: Some(format!("feat_{i}")),
                            name: format!("Feat Artist {i}"),
                            uri: Some(format!("sonic:artist:feat_{i}")),
                        },
                    ],
                    album: Some(Album {
                        id: format!("alb_{i}"),
                        name: albums[i].to_string(),
                        uri: format!("sonic:album:alb_{i}"),
                        images: vec![],
                        release_date: Some("2020-01-01".to_string()),
                        album_type: Some("album".to_string()),
                        artists: vec![],
                        album_group: None,
                        total_tracks: Some(10),
                        label: None,
                        genres: vec![],
                        popularity: None,
                        tracks: None,
                        copyrights: vec![],
                        disc_titles: Vec::new(),
                        starred: None,
                    }),
                    popularity: None,
                    starred: None,
                };
                (
                    PlayableItem::Track(track),
                    Some(format!("2024-01-0{i}")),
                    Some(format!("User {i}")),
                )
            })
            .collect()
    }

    #[test]
    fn test_view_indices_filtering_and_sorting() {
        let items = make_test_tracks();

        // 1. Unfiltered and unsorted: natural order
        let visible = view_indices(&items, "", None);
        assert_eq!(visible, vec![0, 1, 2, 3]);

        // 2. Filter by track name
        let visible = view_indices(&items, "bohemian", None);
        assert_eq!(visible, vec![0]);

        // 3. Filter by artist name
        let visible = view_indices(&items, "soda", None);
        assert_eq!(visible, vec![1]);

        // 4. Filter by album name
        let visible = view_indices(&items, "mutter", None);
        assert_eq!(visible, vec![3]);

        // 5. Sort descending by title
        let sort = Some(TableSort {
            column: SortColumn::Title,
            ascending: false,
        });
        let visible = view_indices(&items, "", sort);
        assert_eq!(visible, vec![3, 2, 1, 0]);
    }

    #[test]
    fn text_sort_keeps_case_insensitive_ties_in_source_order() {
        let mut items = make_test_tracks();
        for (item, label) in items.iter_mut().zip(["Beta", "alpha", "ALPHA", "zeta"]) {
            let PlayableItem::Track(track) = &mut item.0;
            track.name = label.into();
            track.album.as_mut().unwrap().name = label.into();
            item.2 = Some(label.into());
        }
        for column in [SortColumn::Title, SortColumn::Album, SortColumn::AddedBy] {
            assert_eq!(
                view_indices(
                    &items,
                    "",
                    Some(TableSort {
                        column,
                        ascending: true
                    })
                ),
                vec![1, 2, 0, 3]
            );
            assert_eq!(
                view_indices(
                    &items,
                    "",
                    Some(TableSort {
                        column,
                        ascending: false
                    })
                ),
                vec![3, 0, 1, 2]
            );
        }
    }

    #[test]
    fn a_heading_steps_through_its_sorts_and_back_to_the_lists_order() {
        let cycle = |column| {
            let mut sort = None;
            [(); 6].map(|()| {
                sort = next_sort(sort, column);
                sort.map(|sort| (sort.column, sort.ascending))
            })
        };
        assert_eq!(
            cycle(SortColumn::Title),
            [
                Some((SortColumn::Title, true)),
                Some((SortColumn::Title, false)),
                Some((SortColumn::Artist, true)),
                Some((SortColumn::Artist, false)),
                None,
                Some((SortColumn::Title, true)),
            ]
        );
        assert_eq!(
            cycle(SortColumn::Album)[..3],
            [
                Some((SortColumn::Album, true)),
                Some((SortColumn::Album, false)),
                None,
            ]
        );
        assert_eq!(
            cycle(SortColumn::Index)[..3],
            [
                Some((SortColumn::Index, false)),
                None,
                Some((SortColumn::Index, false)),
            ]
        );
        for ascending in [true, false] {
            let by_artist = Some(TableSort {
                column: SortColumn::Artist,
                ascending,
            });
            assert_eq!(
                next_sort(by_artist, SortColumn::Index),
                None,
                "# returns to the list's own order"
            );
            assert_eq!(
                next_sort(by_artist, SortColumn::Album).map(|sort| (sort.column, sort.ascending)),
                Some((SortColumn::Album, true))
            );
        }
    }

    #[test]
    fn artist_sort_orders_by_artist_then_album_then_title() {
        let base = make_test_tracks();
        let mut items: Vec<TableItem> = (0..5).map(|i| base[i % 4].clone()).collect();
        for (item, (artist, album, title)) in items.iter_mut().zip([
            ("Queen", "Opera", "Love"),
            ("abba", "Gold", "Waterloo"),
            ("Queen", "Jazz", "Mustapha"),
            ("Queen", "Opera", "Bohemian"),
            ("ABBA", "Arrival", "Dancing Queen"),
        ]) {
            let PlayableItem::Track(track) = &mut item.0;
            track.artists.truncate(1);
            track.artists[0].name = artist.into();
            track.album.as_mut().unwrap().name = album.into();
            track.name = title.into();
        }
        let sorted = |ascending| {
            view_indices(
                &items,
                "",
                Some(TableSort {
                    column: SortColumn::Artist,
                    ascending,
                }),
            )
        };
        assert_eq!(sorted(true), vec![4, 1, 2, 3, 0]);
        // Descending reverses the artists only; each artist's songs stay A–Z.
        assert_eq!(sorted(false), vec![2, 3, 0, 4, 1]);
    }

    #[test]
    fn album_sort_keeps_each_album_in_track_order() {
        // Added in this order: Vida 3, Mutter 2, Vida 1, Mutter 1 (disc 2),
        // Mutter 1, Vida 2. Sorting by album must not leave the songs of an
        // album in the order they were added.
        let base = make_test_tracks();
        let mut items: Vec<TableItem> = (0..6).map(|i| base[i % 4].clone()).collect();
        for (item, (album, disc, number)) in items.iter_mut().zip([
            ("Vida", 1, 3),
            ("Mutter", 1, 2),
            ("Vida", 1, 1),
            ("Mutter", 2, 1),
            ("Mutter", 1, 1),
            ("Vida", 1, 2),
        ]) {
            let PlayableItem::Track(track) = &mut item.0;
            let entry = track.album.as_mut().unwrap();
            entry.id = format!("alb_{album}");
            entry.name = album.into();
            track.disc_number = Some(disc);
            track.track_number = Some(number);
        }
        let sorted = |ascending| {
            view_indices(
                &items,
                "",
                Some(TableSort {
                    column: SortColumn::Album,
                    ascending,
                }),
            )
        };

        assert_eq!(sorted(true), vec![4, 1, 3, 2, 5, 0]);
        assert_eq!(
            sorted(false),
            vec![2, 5, 0, 4, 1, 3],
            "descending reverses the albums, not the songs inside them"
        );
    }

    #[test]
    fn album_sort_keeps_same_named_albums_apart() {
        // Two different albums called "Greatest Hits", interleaved. Rows
        // that carry no album ID are told apart by the album's URI.
        for without_ids in [false, true] {
            let mut items = make_test_tracks();
            for (item, (id, number)) in
                items
                    .iter_mut()
                    .zip([("alb_b", 2), ("alb_a", 2), ("alb_b", 1), ("alb_a", 1)])
            {
                let PlayableItem::Track(track) = &mut item.0;
                let entry = track.album.as_mut().unwrap();
                entry.id = if without_ids {
                    String::new()
                } else {
                    id.into()
                };
                entry.uri = format!("sonic:album:{id}");
                entry.name = "Greatest Hits".into();
                track.track_number = Some(number);
            }

            for ascending in [true, false] {
                assert_eq!(
                    view_indices(
                        &items,
                        "",
                        Some(TableSort {
                            column: SortColumn::Album,
                            ascending,
                        }),
                    ),
                    vec![2, 0, 3, 1],
                    "the album added first comes first, ascending {ascending}, \
                     without IDs {without_ids}"
                );
            }
        }
    }

    #[test]
    fn text_sort_normalizes_each_visible_row_once() {
        let labels = ["Beta", "alpha", "ALPHA", "zeta"];
        let mut visible = [0, 1, 2, 3];
        let calls = std::cell::Cell::new(0);
        sort_by_text_key(&mut visible, false, |index| {
            calls.set(calls.get() + 1);
            labels[index].to_lowercase()
        });
        assert_eq!(calls.get(), visible.len());
        assert_eq!(visible, [3, 0, 1, 2]);
    }

    #[test]
    fn test_table_cache_validation() {
        let sort = Some(TableSort {
            column: SortColumn::Title,
            ascending: true,
        });
        let cache = TableCache {
            sort,
            needle: "desp".to_string(),
            items_revision: 5,
            user_names_revision: 2,
            visible: Arc::new([2]),
            view_uris: Some(Arc::new(["sonic:track:t_2".to_string()])),
        };

        // Cache hit
        assert!(
            cache.sort == sort
                && cache.needle == "desp"
                && cache.items_revision == 5
                && cache.user_names_revision == 2
        );

        // Cache miss on sort change
        let diff_sort = Some(TableSort {
            column: SortColumn::Title,
            ascending: false,
        });
        assert_ne!(cache.sort, diff_sort);

        // Cache miss on filter change
        assert_ne!(cache.needle, "bohemian");

        // Cache miss on items_revision change
        assert_ne!(cache.items_revision, 6);

        // Cache miss on user_names_revision change
        assert_ne!(cache.user_names_revision, 3);
    }

    fn test_app() -> App {
        let root = std::env::temp_dir().join(format!(
            "fastsonic-table-cache-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        App::new(
            &crate::backend::Waker::default(),
            crate::paths::AppDirs {
                config: root.join("config"),
                state: root.join("state"),
                cache: root.join("cache"),
            },
            crate::settings::Settings::default(),
            crate::app::AppOptions {
                media_controls: false,
                tray: false,
            },
        )
    }

    /// Hovering an album's year shows the whole date it was released, or
    /// the year when the server knows no day.
    #[test]
    fn an_albums_year_shows_its_release_date_on_hover() {
        fn texts(shape: &egui::epaint::Shape, found: &mut Vec<(String, egui::Pos2)>) {
            match shape {
                egui::epaint::Shape::Text(text) => found.push((
                    text.galley.job.text.clone(),
                    text.pos + text.galley.rect.center().to_vec2(),
                )),
                egui::epaint::Shape::Vec(shapes) => {
                    shapes.iter().for_each(|shape| texts(shape, found));
                }
                _ => {}
            }
        }
        /// The text on screen while the pointer rests on the year.
        fn hovering_the_year(release_date: &str) -> Vec<String> {
            let mut app = test_app();
            let single = Album {
                name: "Lead Single".into(),
                uri: "sonic:album:single".into(),
                album_type: Some("single".into()),
                release_date: Some(release_date.into()),
                artists: vec![ArtistRef {
                    name: "Artist".into(),
                    ..Default::default()
                }],
                ..Album::default()
            };
            let tracks = PagedList::default();
            let ctx = egui::Context::default();
            theme::install(&ctx);
            ctx.global_style_mut(|style| style.interaction.tooltip_delay = 0.0);
            let mut time = 0.0;
            let mut draw = |app: &mut App, events: Vec<egui::Event>| {
                time += 1.0;
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(1000.0, 600.0),
                        )),
                        time: Some(time),
                        events,
                        ..Default::default()
                    },
                    |ui| album_hero(app, ui, &single, &tracks, None),
                );
                output.textures_delta.clear();
                let mut found = Vec::new();
                output
                    .shapes
                    .iter()
                    .for_each(|clipped| texts(&clipped.shape, &mut found));
                found
            };
            let year = draw(&mut app, Vec::new())
                .into_iter()
                .find_map(|(text, pos)| (text == "2026").then_some(pos))
                .expect("the byline shows the year");
            for _ in 0..3 {
                draw(&mut app, vec![egui::Event::PointerMoved(year)]);
            }
            let shown = draw(&mut app, vec![egui::Event::PointerMoved(year)]);
            app.backend.shutdown();
            shown.into_iter().map(|(text, _)| text).collect()
        }

        let shown = hovering_the_year("2026-10-05");
        assert!(shown.iter().any(|text| text == "Oct 5, 2026"), "{shown:?}");
        // Known only to the month or the year: the tooltip gives the year.
        for date in ["2026-10", "2026"] {
            let shown = hovering_the_year(date);
            assert_eq!(
                shown.iter().filter(|text| *text == "2026").count(),
                2,
                "{date}: {shown:?}"
            );
        }
    }

    /// A link in a playlist's description opens where it points, and the
    /// text around it does nothing.
    #[test]
    fn a_link_in_the_description_opens_where_it_points() {
        const SHOWN: &str = "Mood: Chill vibes, see https://example.org";
        fn find(shape: &egui::epaint::Shape) -> Option<egui::epaint::TextShape> {
            match shape {
                egui::epaint::Shape::Text(shape) if shape.galley.text() == SHOWN => {
                    Some(shape.clone())
                }
                egui::epaint::Shape::Vec(shapes) => shapes.iter().find_map(find),
                _ => None,
            }
        }
        /// The addresses opened by clicking the description's character
        /// at `index`.
        fn clicking(index: usize) -> Vec<String> {
            let mut app = test_app();
            let ctx = egui::Context::default();
            theme::install(&ctx);
            let mut time = 0.0;
            let mut draw = |app: &mut App, events: Vec<egui::Event>| {
                time += 1.0 / 60.0;
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(1000.0, 600.0),
                        )),
                        time: Some(time),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        let description = "Mood: <a href=https://example.com/chill>Chill</a> \
                                           vibes, see https://example.org";
                        hero(
                            app,
                            ui,
                            Hero {
                                images: HeroImages::default(),
                                album: None,
                                liked: false,
                                kind: "Playlist",
                                title: "Mix",
                                description: Some(description.into()),
                                byline: Vec::new(),
                                byline_tooltip: None,
                                round: false,
                            },
                        );
                    },
                );
                output.textures_delta.clear();
                output.shapes
            };
            let shape = draw(&mut app, Vec::new())
                .iter()
                .find_map(|clipped| find(&clipped.shape))
                .expect("the hero shows the description");
            let edge = |index: usize| {
                let cursor = egui::text::CCursor::new(index);
                shape.pos.x + shape.galley.pos_from_cursor(cursor).min.x
            };
            let pos = pos2(
                (edge(index) + edge(index + 1)) / 2.0,
                shape.pos.y + shape.galley.rect.center().y,
            );
            let press = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            };
            draw(&mut app, vec![egui::Event::PointerMoved(pos)]);
            draw(&mut app, vec![press(true)]);
            draw(&mut app, vec![press(false)]);
            app.backend.shutdown();
            app.actions
                .iter()
                .filter_map(|action| match action {
                    Action::OpenUrl(url) => Some(url.clone()),
                    _ => None,
                })
                .collect()
        }

        // The "i" of Chill, the "o" of Mood, the "i" of vibes and the "e"
        // of example.org.
        assert_eq!(clicking(8), ["https://example.com/chill"]);
        assert!(clicking(1).is_empty());
        assert!(clicking(13).is_empty());
        assert_eq!(clicking(SHOWN.len() - 5), ["https://example.org"]);
    }

    #[test]
    fn table_row_cache_hits_until_revision_or_generation_changes() {
        let mut app = test_app();
        let mut builds = 0;
        let page = Page::LikedSongs;
        cached_table_items(&mut app, page.clone(), 1, 0, 0, || {
            builds += 1;
            make_test_tracks()
        });
        cached_table_items(&mut app, page.clone(), 1, 0, 0, || {
            builds += 1;
            panic!("cache hit rebuilt the table");
        });
        assert_eq!(builds, 1);
        cached_table_items(&mut app, page.clone(), 1, 1, 0, || {
            builds += 1;
            make_test_tracks()
        });
        assert_eq!(builds, 2, "revision change must rebuild");
        cached_table_items(&mut app, page, 2, 1, 0, || {
            builds += 1;
            make_test_tracks()
        });
        assert_eq!(builds, 3, "generation change must rebuild");
    }

    #[test]
    fn table_row_cache_memory_counts_nested_metadata_on_a_large_collection() {
        let mut app = test_app();
        let items = make_large_tracks(500);
        let names_only = names_only_bytes(&items);
        assert_eq!(app.table_rows_retained_bytes(), 0);
        cached_table_items(&mut app, Page::LikedSongs, 0, 0, 0, || items);
        let after = app.table_rows_retained_bytes();
        assert!(
            after > names_only,
            "retained bytes must include nested album, artist, and image strings, not just titles: names_only={names_only} after={after}"
        );
        assert!(
            after > 80_000,
            "500 tracks with nested metadata should retain a substantial copy: {after}"
        );
    }

    #[test]
    fn table_row_cache_drops_when_the_backing_page_is_evicted() {
        let mut app = test_app();
        let page = Page::Playlist("pl-gone".into());
        app.playlist_pages
            .insert("pl-gone".into(), PlaylistPage::default());
        cached_table_items(&mut app, page.clone(), 1, 0, 0, make_test_tracks);
        assert!(app.table_rows.contains_key(&page));
        app.playlist_pages.remove("pl-gone");
        app.open(Page::LikedSongs);
        assert!(
            !app.table_rows.contains_key(&page),
            "evicting the page map must drop the table-row copy"
        );
    }

    #[test]
    fn table_row_cache_keeps_at_most_two_pages() {
        let mut app = test_app();
        for i in 0..5 {
            let page = Page::Playlist(format!("pl{i}"));
            app.playlist_pages
                .insert(format!("pl{i}"), PlaylistPage::default());
            app.history.push(page.clone());
            app.history_index = app.history.len() - 1;
            cached_table_items(&mut app, page, 1, 0, 0, make_test_tracks);
        }
        assert_eq!(app.table_rows.len(), 2);
        assert!(
            app.table_rows.contains_key(&Page::Playlist("pl4".into())),
            "the open page stays"
        );
    }
}
