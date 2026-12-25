//! Widgets shared by every view: covers, cards, track rows, menus, sliders.

use std::time::{Duration, Instant};

use egui::{
    Align, Color32, CornerRadius, Layout, Rect, Sense, Stroke, Ui, UiBuilder, Vec2, pos2, vec2,
};

use crate::api::models::*;
use crate::app::App;
use crate::engine::SleepTimer;
use crate::model::{Action, Dialog, DragAlbum, DragEntry, DragTrack, Page, RowContext, RowPick};
use crate::theme::{self, Icon, Palette};
use crate::util;

pub const CARD_WIDTH: f32 = 172.0;
pub const CARD_GAP: f32 = 14.0;
/// The side of a card's cover, 12 points in from the card's edges.
const CARD_ART: f32 = CARD_WIDTH - 24.0;
pub const PAGE_PADDING: f32 = 24.0;

/// Draws an image (or a placeholder) in a square.
pub fn cover(
    ui: &mut Ui,
    palette: &Palette,
    url: Option<&str>,
    size: f32,
    radius: f32,
    fallback: Icon,
) -> Rect {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint_cover(ui, palette, url, rect, radius, fallback, None);
    rect
}

/// Where a cover can come from, best first. A page header names the cover
/// it wants, and what to show while that is on its way.
#[derive(Default)]
pub(super) struct CoverSources<'a> {
    pub requested: Option<&'a str>,
    /// A cover already on screen for the same item, drawn only while ready.
    pub previous: Option<&'a str>,
    pub softened: Option<&'a egui::TextureHandle>,
    /// A small rendition, drawn as it is until the softened one is ready.
    pub thumbnail: Option<&'a str>,
}

pub fn paint_cover(
    ui: &Ui,
    palette: &Palette,
    url: Option<&str>,
    rect: Rect,
    radius: f32,
    fallback: Icon,
    art: Option<&crate::images::ArtLoader>,
) {
    paint_cover_with_thumbnail(
        ui,
        palette,
        CoverSources {
            requested: url,
            ..Default::default()
        },
        rect,
        radius,
        fallback,
        art,
    );
}

/// Paints the requested cover, keeping whatever stands in for it visible
/// until it is ready.
pub(super) fn paint_cover_with_thumbnail(
    ui: &Ui,
    palette: &Palette,
    sources: CoverSources<'_>,
    rect: Rect,
    radius: f32,
    fallback: Icon,
    art: Option<&crate::images::ArtLoader>,
) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let corner = CornerRadius::same(radius.min(127.0) as u8);
    let at = |url| CoverAt { url, rect, corner };
    // A copy at this size, or while it is made, the nearest copy of the
    // same artwork already on the GPU.
    let loaded = sources.requested.is_some_and(|url| {
        paint_cover_url(ui, at(url), art, Asked::ForThePixels)
            || paint_nearest_copy(ui, at(url), art)
            || art
                .and_then(|art| art.upload_preview(url))
                .is_some_and(|texture| {
                    paint_cover_texture(
                        ui,
                        egui::load::SizedTexture::from_handle(&texture),
                        rect,
                        corner,
                    );
                    true
                })
    }) || sources
        .previous
        .is_some_and(|url| paint_ready_cover_url(ui, at(url), art))
        || sources.softened.is_some_and(|texture| {
            paint_cover_texture(
                ui,
                egui::load::SizedTexture::from_handle(texture),
                rect,
                corner,
            );
            true
        })
        || sources
            .thumbnail
            .is_some_and(|url| paint_cover_url(ui, at(url), art, Asked::AsGiven));
    if !loaded {
        let painter = ui.painter();
        let fill = if palette.dark {
            palette.surface_hover
        } else {
            palette.surface_active
        };
        if radius >= rect.width() / 2.0 - 0.5 {
            painter.circle_filled(rect.center(), rect.width() / 2.0, fill);
        } else {
            painter.rect_filled(rect, corner, fill);
        }
        let icon_size = (rect.width() * 0.42).clamp(12.0, 64.0);
        theme::paint_icon(ui, fallback, rect, icon_size, palette.dim);
    }
}

/// A cover to paint: its artwork, where it goes, and its corners.
#[derive(Clone, Copy)]
struct CoverAt<'a> {
    url: &'a str,
    rect: Rect,
    corner: CornerRadius,
}

/// What a cover-art request asks the server for.
#[derive(Clone, Copy)]
enum Asked {
    /// The size that suits the pixels the cover covers.
    ForThePixels,
    /// The size it names: a thumbnail standing in, drawn from what it is.
    AsGiven,
}

/// Paints `cover`'s artwork only if it needs no wait on the network: a
/// copy already on the GPU, or one made from bytes already loaded.
fn paint_ready_cover_url(
    ui: &Ui,
    cover: CoverAt<'_>,
    art: Option<&crate::images::ArtLoader>,
) -> bool {
    art.is_some_and(|art| art.is_ready(cover.url))
        && paint_cover_url(ui, cover, art, Asked::AsGiven)
        || paint_nearest_copy(ui, cover, art)
}

/// The pixels a cover of `size` covers on the display, along its longer side.
fn drawn_pixels(ui: &Ui, size: Vec2) -> f32 {
    size.max_elem() * ui.ctx().pixels_per_point()
}

/// Paints the copy of `cover`'s artwork already on the GPU that is nearest
/// the size it is drawn at, without asking for one to be made. The artwork
/// loader's bytes may be on their way back from the disk, or from the
/// server at another size, meanwhile; the copy is the texture egui already
/// holds.
fn paint_nearest_copy(ui: &Ui, cover: CoverAt<'_>, art: Option<&crate::images::ArtLoader>) -> bool {
    let Some(art) = art else {
        return false;
    };
    let pixels = crate::images::cover_pixels(drawn_pixels(ui, cover.rect.size()));
    let Some(uri) = art.nearest_copy(cover.url, pixels) else {
        return false;
    };
    let image = egui::Image::new(uri.as_str())
        .texture_options(crate::images::COVER_TEXTURE)
        .show_loading_spinner(false);
    let Ok(egui::load::TexturePoll::Ready { texture }) =
        image.load_for_size(ui.ctx(), cover.rect.size())
    else {
        return false;
    };
    let [width, height] = [texture.size.x, texture.size.y].map(|side| side.round() as usize);
    // Counted under the artwork it is a copy of, which is another's while a
    // replaced cover stands in.
    art.note_texture(crate::images::copied_artwork(&uri), &uri, width, height);
    paint_cover_texture(ui, texture, cover.rect, cover.corner);
    true
}

/// How long after it was last the playing song's the last song's cover may
/// stand in for the next one's: long enough for a cover to load, short enough
/// that one which cannot be had, or a song after a gap, shows the placeholder.
const PLAYING_COVER_HOLD: f64 = 2.0;

/// The playing song's cover last shown whole in one place, and the input
/// time it was last the one asked for there.
#[derive(Clone)]
struct ShownCover {
    url: std::sync::Arc<str>,
    seen: f64,
}

/// The cover that stands in for `url`'s while it loads: the last one shown,
/// if it was another song's and it was the one asked for a moment ago.
fn stand_in(
    shown: Option<&ShownCover>,
    url: Option<&str>,
    now: f64,
) -> Option<std::sync::Arc<str>> {
    let shown = shown?;
    (url.is_some_and(|url| *shown.url != *url) && now - shown.seen < PLAYING_COVER_HOLD)
        .then(|| std::sync::Arc::clone(&shown.url))
}

/// The playing song's artwork for a cover drawn `points` wide: the small
/// rendition while it is sharp enough, the large one once the display needs
/// more pixels than the small one has. A cover-art request is asked of the
/// server at the size the cover needs either way; this matters for artwork
/// that is a URL.
pub fn playing_art<'a>(
    ui: &Ui,
    small: Option<&'a str>,
    large: Option<&'a str>,
    points: f32,
) -> Option<&'a str> {
    let pixels = points * ui.ctx().pixels_per_point();
    if crate::api::subsonic::convert::art_request_size(pixels)
        > crate::api::subsonic::convert::ART_REQUEST_SIZES[0]
    {
        large.or(small)
    } else {
        small.or(large)
    }
}

/// Paints the playing song's cover. A new song's cover still being made
/// keeps the last song's in its place for a moment, so a change of song
/// does not pass through the placeholder. `key` tells apart the places that
/// show it.
pub fn playing_cover(
    ui: &Ui,
    palette: &Palette,
    art: &crate::images::ArtLoader,
    key: &str,
    url: Option<&str>,
    rect: Rect,
    radius: f32,
) {
    let id = egui::Id::new(("playing-cover", key));
    let now = ui.input(|input| input.time);
    let shown = ui.ctx().data(|data| data.get_temp::<ShownCover>(id));
    let previous = stand_in(shown.as_ref(), url, now);
    paint_cover_with_thumbnail(
        ui,
        palette,
        CoverSources {
            requested: url,
            previous: previous.as_deref(),
            ..Default::default()
        },
        rect,
        radius,
        Icon::Music,
        Some(art),
    );
    // Remembered while its own cover has a copy, from the frame it shows.
    if let Some(url) = url
        && art.has_copy(url)
    {
        let url = match shown {
            Some(shown) if *shown.url == *url => shown.url,
            _ => std::sync::Arc::from(url),
        };
        ui.ctx()
            .data_mut(|data| data.insert_temp(id, ShownCover { url, seen: now }));
    }
}

/// Paints `cover`'s artwork from its [`cover_copy`], if there is one yet.
fn paint_cover_url(
    ui: &Ui,
    cover: CoverAt<'_>,
    art: Option<&crate::images::ArtLoader>,
    asked: Asked,
) -> bool {
    let CoverAt { url, rect, corner } = cover;
    let Some(texture) = cover_copy(ui, url, rect.size(), art, asked) else {
        return false;
    };
    paint_cover_texture(ui, texture, rect, corner);
    true
}

/// A copy of `url`'s artwork scaled on the CPU to the pixels a cover of
/// `size` covers, so the GPU holds no more than the screen shows and fine
/// detail survives. Asks for the copy, and the artwork, while there is none.
/// A cover-art request is first asked of the server at the size those pixels
/// want, unless `asked` says otherwise. Artwork the loader does not fetch is
/// used as it is.
fn cover_copy(
    ui: &Ui,
    url: &str,
    size: Vec2,
    art: Option<&crate::images::ArtLoader>,
    asked: Asked,
) -> Option<egui::load::SizedTexture> {
    let pixels = drawn_pixels(ui, size);
    let source = match asked {
        Asked::ForThePixels => crate::images::request_for(url, pixels),
        Asked::AsGiven => std::borrow::Cow::Borrowed(url),
    };
    if let Some(art) = art {
        art.touch(&source);
    }
    let scaled = crate::images::handled(&source)
        .then(|| crate::images::scaled_uri(&source, crate::images::cover_pixels(pixels)));
    let uri = scaled.as_deref().unwrap_or(&source);
    let image = egui::Image::new(uri)
        .texture_options(crate::images::COVER_TEXTURE)
        .show_loading_spinner(false);
    let Ok(egui::load::TexturePoll::Ready { texture }) = image.load_for_size(ui.ctx(), size) else {
        return None;
    };
    match art {
        Some(art) => {
            let [width, height] =
                [texture.size.x, texture.size.y].map(|side| side.round() as usize);
            // Only on the frame this copy's texture first appears: the same
            // artwork can be wanted at another size, a row's and a page
            // header's, and releasing the bytes on every frame of the one
            // already made would snatch them from the other each time they
            // came back from the disk, so it never got made.
            if art.note_texture(&source, uri, width, height) {
                art.release_bytes(&source);
                crate::images::forget_decoded(ui.ctx(), uri);
            }
        }
        // Nothing tracks this cover's copies, so let go of the decoded one
        // as soon as egui holds the texture.
        None => crate::images::forget_decoded(ui.ctx(), uri),
    }
    Some(texture)
}

/// Fills `rect` with `texture`, cropped to its centre.
pub(super) fn paint_cover_texture(
    ui: &Ui,
    texture: egui::load::SizedTexture,
    rect: Rect,
    corner: CornerRadius,
) {
    let image_aspect = texture.size.x / texture.size.y;
    let rect_aspect = rect.width() / rect.height();
    let uv = if image_aspect > rect_aspect {
        let visible_width = rect_aspect / image_aspect;
        let inset = (1.0 - visible_width) / 2.0;
        Rect::from_min_max(pos2(inset, 0.0), pos2(1.0 - inset, 1.0))
    } else {
        let visible_height = image_aspect / rect_aspect;
        let inset = (1.0 - visible_height) / 2.0;
        Rect::from_min_max(pos2(0.0, inset), pos2(1.0, 1.0 - inset))
    };
    egui::Image::new(texture)
        .uv(uv)
        .corner_radius(corner)
        .paint_at(ui, rect);
}

/// A soft drop shadow under a cover or card.
pub fn paint_shadow(ui: &Ui, palette: &Palette, rect: Rect, radius: f32) {
    if !palette.dark {
        return;
    }
    let shadow = egui::epaint::Shadow {
        offset: [0, 10],
        blur: 28,
        spread: 0,
        color: Color32::from_black_alpha(120),
    };
    ui.painter()
        .add(shadow.as_shape(rect, CornerRadius::same(radius as u8)));
}

/// Fills `rect` with a vertical gradient from `top` to `bottom`.
pub fn paint_vertical_gradient(ui: &Ui, rect: Rect, top: Color32, bottom: Color32) {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    ui.painter().add(egui::Shape::mesh(mesh));
}

/// Lays out only the rows that intersect the visible area of the enclosing
/// scroll view. Every row must occupy exactly `row_height`.
pub fn virtual_rows(ui: &mut Ui, count: usize, row_height: f32, row: impl FnMut(&mut Ui, usize)) {
    virtual_rows_past(ui, count, row_height, 0, row);
}

/// [`virtual_rows`] with `past` more rows laid out beyond each edge, for a
/// list where the neighbour the keyboard would go to can be a row that takes
/// no focus.
pub fn virtual_rows_past(
    ui: &mut Ui,
    count: usize,
    row_height: f32,
    past: usize,
    mut row: impl FnMut(&mut Ui, usize),
) {
    if count == 0 {
        return;
    }
    let previous_spacing = ui.spacing().item_spacing;
    ui.spacing_mut().item_spacing.y = 0.0;
    let clip = ui.clip_rect();
    let start_y = ui.cursor().top();
    let width = ui.available_width();
    let (first, last) = laid_out_rows(clip, start_y, count, row_height);
    let (first, last) = (first.saturating_sub(past), (last + past).min(count));
    if first > 0 {
        ui.allocate_space(vec2(width, first as f32 * row_height));
    }
    for index in first..last {
        row(ui, index);
    }
    if last < count {
        ui.allocate_space(vec2(width, (count - last) as f32 * row_height));
    }
    ui.spacing_mut().item_spacing = previous_spacing;
}

/// The rows [`virtual_rows`] lays out, as a range's start and end: those
/// that meet `clip`, with a neighbour on either side so Tab can focus it
/// and scroll it in.
fn laid_out_rows(clip: Rect, start_y: f32, count: usize, row_height: f32) -> (usize, usize) {
    let first = (((clip.top() - start_y) / row_height).floor().max(0.0) as usize)
        .min(count)
        .saturating_sub(1);
    let last = (((clip.bottom() - start_y) / row_height).ceil().max(0.0) as usize + 1).min(count);
    (first, last)
}

/// The rows wholly inside `clip`, as a range's start and end. A row's cover
/// lies within the row, so the list paints, and so asks for, the cover of
/// every one of them. A row only partly on screen, or one [`laid_out_rows`]
/// adds for Tab, may have its cover outside the clip, where nothing asks
/// for it.
fn whole_rows(clip: Rect, start_y: f32, count: usize, row_height: f32) -> (usize, usize) {
    let row = |y: f32| ((y - start_y) / row_height).max(0.0);
    let first = (row(clip.top()).ceil() as usize).min(count);
    let last = (row(clip.bottom()).floor() as usize).clamp(first, count);
    (first, last)
}

/// How far past the rows on screen song covers are fetched and made, in
/// heights of the visible list each way.
const COVERS_AHEAD: f32 = 2.0;

/// The same reach for card grids, whose covers are larger and many to a row.
const CARDS_AHEAD: f32 = 1.0;

/// How many covers ahead of a list may be on their way at once. The server
/// is the listener's own and may be a small one that scales each cover as it
/// is asked for: with a long line there, the covers of a row scrolled to
/// next would wait behind it.
const AHEAD_AT_ONCE: usize = 8;

/// Fetches and makes the covers of the songs within two screens above and
/// below those [`virtual_rows`] lays out, so a song scrolled into view shows
/// its cover at once instead of a placeholder. Call it just before
/// `virtual_rows`, with the same row count and height; `item` gives the song
/// in a row.
pub fn warm_row_covers<'a>(
    ui: &Ui,
    app: &App,
    count: usize,
    row_height: f32,
    compact: bool,
    item: impl Fn(usize) -> Option<&'a PlayableItem>,
) {
    let size = row_cover_size(compact);
    let url = |row: usize| item(row)?.image(64);
    warm_covers(ui, app, (count, 1), row_height, COVERS_AHEAD, size, url);
}

/// Fetches and makes the covers of the cards within a screen above and below
/// those [`virtual_wrapped_cards`] lays out, by the same rules as
/// [`warm_row_covers`]. Call it just before `virtual_wrapped_cards`, with the
/// same card count and height; `url` gives the cover of a card.
pub fn warm_card_covers<'a>(
    ui: &Ui,
    app: &App,
    count: usize,
    card_height: f32,
    url: impl Fn(usize) -> Option<&'a str>,
) {
    let columns = grid_columns(ui.available_width());
    let url = |index: usize| if index < count { url(index) } else { None };
    warm_covers(
        ui,
        app,
        (count.div_ceil(columns), columns),
        card_height + CARD_GAP,
        CARDS_AHEAD,
        CARD_ART,
        url,
    );
}

/// Fetches and makes the covers `screens` heights of the visible list above
/// and below the rows on screen, `size` points wide. `rows` is the count of
/// rows and how many covers each holds; `url` gives a cover by its index.
///
/// The rows wholly on screen come first: nothing further is asked for until
/// their own covers have arrived. Nothing is fetched ahead on a metered
/// connection.
fn warm_covers<'a>(
    ui: &Ui,
    app: &App,
    rows: (usize, usize),
    row_height: f32,
    screens: f32,
    size: f32,
    url: impl Fn(usize) -> Option<&'a str>,
) {
    let (count, per_row) = rows;
    if count == 0 || per_row == 0 || row_height <= 0.0 || app.metered() {
        return;
    }
    let clip = ui.clip_rect();
    let start_y = ui.cursor().top();
    let size = Vec2::splat(size);
    let art = app.backend.art();
    // The request the list makes for the cover, at the size it draws it.
    let pixels = drawn_pixels(ui, size);
    let settled = |url: &str| art.is_settled(&crate::images::request_for(url, pixels));
    let (first, last) = whole_rows(clip, start_y, count, row_height);
    if !(first * per_row..last * per_row)
        .filter_map(&url)
        .all(settled)
    {
        return;
    }
    let reach = clip.height() * screens;
    let rows_at = |shift: f32| {
        let clip = clip.translate(vec2(0.0, shift));
        laid_out_rows(clip, start_y, count, row_height)
    };
    let (above, below) = (rows_at(-reach).0, rows_at(reach).1);
    let ahead = rows_ahead(first, last, above, below)
        .flat_map(|row| row * per_row..(row + 1) * per_row)
        .filter_map(&url);
    // The cover scaler makes the copies asked for last first, so the nearest
    // are asked for last here, and those on screen after them by the list.
    for url in covers_to_ask_for(ahead, settled).into_iter().rev() {
        cover_copy(ui, url, size, Some(art), Asked::ForThePixels);
    }
}

/// The rows within `above..below` but outside `first..last` whose covers are
/// fetched ahead, the nearest first.
fn rows_ahead(
    first: usize,
    last: usize,
    above: usize,
    below: usize,
) -> impl Iterator<Item = usize> {
    let farthest = first.saturating_sub(above).max(below.saturating_sub(last));
    (1..=farthest).flat_map(move |distance| {
        let up = first.checked_sub(distance).filter(|row| *row >= above);
        let down = Some(last + distance - 1).filter(|row| *row < below);
        up.into_iter().chain(down)
    })
}

/// The covers of `ahead`, each once, up to where [`AHEAD_AT_ONCE`] of them
/// are on their way.
fn covers_to_ask_for<'a>(
    ahead: impl Iterator<Item = &'a str>,
    settled: impl Fn(&str) -> bool,
) -> Vec<&'a str> {
    let mut covers = Vec::new();
    let mut on_their_way = 0;
    for url in ahead {
        if covers.contains(&url) {
            continue;
        }
        if !settled(url) {
            if on_their_way == AHEAD_AT_ONCE {
                break;
            }
            on_their_way += 1;
        }
        covers.push(url);
    }
    covers
}

/// The side of a song row's cover.
fn row_cover_size(compact: bool) -> f32 {
    if compact { 36.0 } else { 40.0 }
}

/// A wrapping grid of cards, laid out row by row so only visible cards are
/// measured and painted.
pub fn virtual_wrapped_cards(
    ui: &mut Ui,
    count: usize,
    card_height: f32,
    mut card: impl FnMut(&mut Ui, usize),
) {
    if count == 0 {
        return;
    }
    let spacing = CARD_GAP / 2.0;
    let row_width = ui.available_width().max(CARD_WIDTH);
    let cards_per_row = grid_columns(row_width);
    let row_count = count.div_ceil(cards_per_row);
    // CARD_GAP is already in the row height. Do not also inherit item_spacing.y.
    let previous_spacing = ui.spacing().item_spacing;
    ui.spacing_mut().item_spacing.y = 0.0;
    let grid_id = ui.unique_id().with("virtual-card");
    virtual_rows(ui, row_count, card_height + CARD_GAP, |ui, row| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(spacing, CARD_GAP);
            let start = row * cards_per_row;
            let end = (start + cards_per_row).min(count);
            for index in start..end {
                ui.scope_builder(UiBuilder::new().id(grid_id.with(index)), |ui| {
                    card(ui, index);
                });
            }
        });
        ui.allocate_space(vec2(row_width, CARD_GAP));
    });
    ui.spacing_mut().item_spacing = previous_spacing;
}

/// How many cards a row of [`virtual_wrapped_cards`] `width` points wide
/// holds.
fn grid_columns(width: f32) -> usize {
    let spacing = CARD_GAP / 2.0;
    let width = width.max(CARD_WIDTH);
    ((width + spacing) / (CARD_WIDTH + spacing))
        .floor()
        .max(1.0) as usize
}

/// Asks for the next page when the user scrolls near the end of a list.
pub fn load_more_when_near_end(ui: &Ui, app: &mut App, page: Page, can_load: bool) {
    if !can_load {
        return;
    }
    let clip = ui.clip_rect();
    let cursor = ui.cursor().top();
    if cursor - clip.bottom() < 900.0 {
        app.actions.push(Action::LoadMore(page));
    }
}

/// One entry in a popup menu. Closes the menu when chosen.
pub fn menu_item(ui: &mut Ui, palette: &Palette, icon: Option<Icon>, label: &str) -> bool {
    menu_item_enabled(ui, palette, icon, label, true)
}

pub fn menu_item_enabled(
    ui: &mut Ui,
    palette: &Palette,
    icon: Option<Icon>,
    label: &str,
    enabled: bool,
) -> bool {
    menu_item_response(ui, palette, icon, label, enabled, false).1
}

fn menu_item_response(
    ui: &mut Ui,
    palette: &Palette,
    icon: Option<Icon>,
    label: &str,
    enabled: bool,
    highlighted: bool,
) -> (egui::Response, bool) {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(
        vec2(width, 28.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if ui.is_rect_visible(rect) {
        if (response.hovered() || highlighted) && enabled {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), palette.surface_hover);
        }
        let color = if enabled { palette.text } else { palette.dim };
        let mut x = rect.left() + 10.0;
        if let Some(icon) = icon {
            let icon_rect =
                Rect::from_center_size(pos2(x + 8.0, rect.center().y), Vec2::splat(16.0));
            icon.image(
                if enabled {
                    palette.secondary
                } else {
                    palette.dim
                },
                16.0,
            )
            .paint_at(ui, icon_rect);
            x += 26.0;
        }
        // A playlist can be named a paragraph; the label ends at the menu's
        // edge instead of running past it.
        let galley = crate::bidi::layout(
            ui.painter(),
            label,
            theme::regular(13.5),
            color,
            (rect.right() - 10.0 - x).max(0.0),
            1,
            Some(crate::bidi::ELLIPSIS),
        );
        let text_rect = Rect::from_min_max(
            pos2(x, rect.center().y - galley.size().y / 2.0),
            pos2(rect.right() - 10.0, rect.center().y + galley.size().y / 2.0),
        );
        ui.painter()
            .galley(crate::bidi::galley_pos(text_rect, &galley), galley, color);
    }
    response.widget_info(|| {
        let mut info =
            egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled && ui.is_enabled(), label);
        if highlighted {
            info.selected = Some(true);
        }
        info
    });
    theme::focus_ring(ui, &response);
    if enabled {
        crate::autoscroll::row(ui, &response);
    }
    let clicked = enabled && response.clicked();
    if clicked {
        ui.close();
    }
    (response, clicked)
}

/// One entry in a popup menu that opens a child submenu, drawn like the
/// menu's other rows: icon, label, and the arrow at the far edge.
pub fn menu_submenu<R>(
    ui: &mut Ui,
    palette: &Palette,
    icon: Option<Icon>,
    label: &str,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> Option<egui::InnerResponse<R>> {
    submenu(ui, palette, icon, label, None, add_contents)
}

/// A submenu that holds a field to type in. A click inside it focuses the
/// field or scrolls its list instead of closing the menu; its entries still
/// close the menu when chosen.
fn menu_submenu_with_field<R>(
    ui: &mut Ui,
    palette: &Palette,
    icon: Option<Icon>,
    label: &str,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> Option<egui::InnerResponse<R>> {
    submenu(
        ui,
        palette,
        icon,
        label,
        Some(egui::PopupCloseBehavior::CloseOnClickOutside),
        add_contents,
    )
}

fn submenu<R>(
    ui: &mut Ui,
    palette: &Palette,
    icon: Option<Icon>,
    label: &str,
    close_behavior: Option<egui::PopupCloseBehavior>,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> Option<egui::InnerResponse<R>> {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, 28.0), Sense::click());
    let is_in_menu = egui::containers::menu::is_in_menu(ui);
    let submenu_id = egui::containers::menu::SubMenu::id_from_widget_id(response.id);
    let is_open = if is_in_menu {
        egui::containers::menu::MenuState::from_ui(ui, |state, _| {
            state.open_item == Some(submenu_id)
        })
    } else {
        egui::Popup::menu(&response).is_open()
    };

    if ui.is_rect_visible(rect) {
        if response.hovered() || is_open {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), palette.surface_hover);
        }
        let color = palette.text;
        let mut x = rect.left() + 10.0;
        if let Some(icon) = icon {
            let icon_rect =
                Rect::from_center_size(pos2(x + 8.0, rect.center().y), Vec2::splat(16.0));
            icon.image(palette.secondary, 16.0).paint_at(ui, icon_rect);
            x += 26.0;
        }

        let arrow_galley = crate::bidi::layout(
            ui.painter(),
            egui::containers::menu::SubMenuButton::RIGHT_ARROW,
            theme::regular(11.0),
            palette.secondary,
            16.0,
            1,
            None,
        );
        let arrow_width = arrow_galley.size().x;
        let arrow_rect = Rect::from_min_max(
            pos2(
                rect.right() - 10.0 - arrow_width,
                rect.center().y - arrow_galley.size().y / 2.0,
            ),
            pos2(
                rect.right() - 10.0,
                rect.center().y + arrow_galley.size().y / 2.0,
            ),
        );
        ui.painter().galley(
            crate::bidi::galley_pos(arrow_rect, &arrow_galley),
            arrow_galley,
            palette.secondary,
        );

        let max_text_width = (rect.right() - 10.0 - arrow_width - 6.0 - x).max(0.0);
        let galley = crate::bidi::layout(
            ui.painter(),
            label,
            theme::regular(13.5),
            color,
            max_text_width,
            1,
            Some(crate::bidi::ELLIPSIS),
        );
        let text_rect = Rect::from_min_max(
            pos2(x, rect.center().y - galley.size().y / 2.0),
            pos2(
                rect.right() - 10.0 - arrow_width - 6.0,
                rect.center().y + galley.size().y / 2.0,
            ),
        );
        ui.painter()
            .galley(crate::bidi::galley_pos(text_rect, &galley), galley, color);
    }
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    theme::focus_ring(ui, &response);
    let mut config = egui::containers::menu::MenuConfig::find(ui);
    if let Some(close_behavior) = close_behavior {
        config = config.close_behavior(close_behavior);
    }
    if is_in_menu {
        egui::containers::menu::SubMenu::new()
            .config(config)
            .show(ui, &response, add_contents)
    } else {
        egui::Popup::menu(&response)
            .close_behavior(config.close_behavior)
            .style(config.style.clone())
            .info(
                egui::UiStackInfo::new(egui::UiKind::Menu)
                    .with_tag_value(egui::containers::menu::MenuConfig::MENU_CONFIG_TAG, config),
            )
            .show(add_contents)
    }
}

pub fn menu_separator(ui: &mut Ui, palette: &Palette) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 9.0), Sense::hover());
    ui.painter().hline(
        rect.x_range().shrink(6.0),
        rect.center().y,
        Stroke::new(1.0, palette.outline),
    );
}

/// The frame every popup menu uses.
pub fn menu_frame(palette: &Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(palette.overlay)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(theme::RADIUS))
        .inner_margin(egui::Margin::same(6))
        .shadow(egui::epaint::Shadow {
            offset: [0, 6],
            blur: 20,
            spread: 0,
            color: palette.shadow,
        })
}

/// Context menu for actions on selected tracks.
///
/// Tracks stay in table order rather than selection order.
pub fn picked_menu(
    ui: &mut Ui,
    app: &mut App,
    songs: &[PlayableItem],
    positions: &[u32],
    editable_playlist: Option<&(String, Option<String>)>,
) {
    let palette = app.palette;
    ui.set_min_width(220.0);
    ui.set_max_width(300.0);
    let count = songs.len();
    let uris: Vec<String> = songs.iter().map(|item| item.uri().to_string()).collect();
    // Names with URIs, for immediate optimistic queue rows.
    let named: Vec<(String, String)> = songs
        .iter()
        .map(|item| (item.uri().to_string(), item.name().to_string()))
        .collect();
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.add_space(10.0);
        ui.label(
            egui::RichText::new(format!("{count} songs"))
                .font(theme::medium(12.0))
                .color(palette.secondary),
        );
    });
    ui.add_space(4.0);
    menu_separator(ui, &palette);
    if menu_item(ui, &palette, Some(Icon::SkipForward), "Play next") {
        app.actions.push(Action::PlayNext {
            items: songs.to_vec(),
        });
    }
    if menu_item(ui, &palette, Some(Icon::ListEnd), "Add to queue") {
        app.actions.push(Action::QueueMany {
            songs: named.clone(),
        });
    }
    // Set one explicit saved state for the full selection.
    let all_saved = uris.iter().all(|uri| app.is_saved(uri).unwrap_or(false));
    let (icon, text) = if all_saved {
        (Icon::HeartFilled, "Remove from Liked Songs")
    } else {
        (Icon::Heart, "Save to Liked Songs")
    };
    if menu_item(ui, &palette, Some(icon), text) {
        app.actions.push(Action::SetSavedMany {
            uris: uris.clone(),
            saved: !all_saved,
        });
    }
    // One entry covers the whole selection on both the unsorted context
    // and a sorted or filtered view. The caller only passes a playlist when
    // every picked row shares it.
    if let Some((playlist_id, _)) = editable_playlist
        && menu_item(ui, &palette, Some(Icon::Minus), "Remove from this playlist")
    {
        app.actions.push(Action::RemoveFromPlaylist {
            playlist_id: playlist_id.clone(),
            uris: uris.clone(),
            positions: positions.to_vec(),
        });
    }
    add_to_playlist_menu(ui, app, &named);
}

fn add_to_playlist_menu(ui: &mut Ui, app: &mut App, songs: &[(String, String)]) {
    let query_id = ui.make_persistent_id("add-to-playlist-query");
    let palette = app.palette;
    let opened = menu_submenu_with_field(
        ui,
        &palette,
        Some(Icon::ListPlus),
        "Add to playlist",
        |ui| {
            let frame = ui.ctx().cumulative_frame_nr();
            let previous = ui
                .data(|data| data.get_temp::<(u64, String)>(query_id))
                .filter(|(last_frame, _)| frame.saturating_sub(*last_frame) <= 1);
            let fresh = previous.is_none();
            let mut query = previous.map(|(_, query)| query).unwrap_or_default();
            let field = playlist_picker(ui, app, songs, &mut query, None);
            if fresh {
                field.request_focus();
            }
            ui.data_mut(|data| data.insert_temp(query_id, (frame, query)));
        },
    );
    if opened.is_none() {
        ui.data_mut(|data| data.remove::<(u64, String)>(query_id));
    }
}

/// The heart's choices while its menu is open: whether the playing song
/// stays in Liked Songs and which playlists should hold it. Nothing changes
/// until Done.
#[derive(Clone)]
pub(crate) struct PlaylistChecks {
    /// The song the menu opened for.
    pub uri: String,
    pub liked: bool,
    /// The playlists known to hold the song when the menu opened.
    holding: std::collections::BTreeSet<String>,
    /// The playlists whose rows are not all held, so whether the song is
    /// there is not known. Done never takes it out of one.
    unknown: std::collections::BTreeSet<String>,
    chosen: std::collections::BTreeSet<String>,
}

/// The mark at the end of a checklist row.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Mark {
    Checked,
    Unchecked,
    /// Unchecked, though the playlist may already hold the song.
    Unknown,
}

impl PlaylistChecks {
    /// A liked song, with a check on each playlist known to hold it.
    pub(crate) fn new(app: &App, uri: &str) -> Self {
        let mut holding = std::collections::BTreeSet::new();
        let mut unknown = std::collections::BTreeSet::new();
        for (id, _) in app.editable_playlists() {
            match app.playlist_holds(&id, uri) {
                Some(true) => {
                    holding.insert(id);
                }
                Some(false) => {}
                None => {
                    unknown.insert(id);
                }
            }
        }
        Self {
            uri: uri.to_string(),
            liked: true,
            chosen: holding.clone(),
            holding,
            unknown,
        }
    }

    /// Whether some playlist may hold the song for all that is known.
    pub(crate) fn has_unknown(&self) -> bool {
        !self.unknown.is_empty()
    }

    /// Takes in what was found out about the unknown playlists since. One
    /// that holds the song is checked, also when the listener had just
    /// checked it themselves: it is not added again.
    pub(crate) fn learn(&mut self, app: &App) {
        let found: Vec<(String, bool)> = self
            .unknown
            .iter()
            .filter_map(|id| Some((id.clone(), app.playlist_holds(id, &self.uri)?)))
            .collect();
        for (id, holds) in found {
            self.unknown.remove(&id);
            if holds {
                self.chosen.insert(id.clone());
                self.holding.insert(id);
            }
        }
    }

    pub(crate) fn mark(&self, id: &str) -> Mark {
        if self.chosen.contains(id) {
            Mark::Checked
        } else if self.unknown.contains(id) {
            Mark::Unknown
        } else {
            Mark::Unchecked
        }
    }

    fn toggle(&mut self, id: &str) {
        if !self.chosen.remove(id) {
            self.chosen.insert(id.to_string());
        }
    }

    /// What Done asks of the playlists, as one action: the song added to
    /// each newly checked one and taken out of each unchecked one that held
    /// it. `None` when no playlist changes.
    pub(crate) fn changes(&self, app: &App) -> Option<Action> {
        let mut add = Vec::new();
        let mut remove = Vec::new();
        for (id, name) in app.editable_playlists() {
            match (self.holding.contains(&id), self.chosen.contains(&id)) {
                (false, true) => add.push((id, name)),
                (true, false) => remove.push(id),
                _ => {}
            }
        }
        if add.is_empty() && remove.is_empty() {
            return None;
        }
        Some(Action::UpdatePlaylists {
            uri: self.uri.clone(),
            add,
            remove,
        })
    }
}

/// Shared by single-song and selection menus. Filtering is local and keeps
/// the server's playlist permissions and library order. With `checks`, as
/// the heart's menu, Liked Songs leads the list and a click or Enter checks
/// a playlist instead of adding to it.
pub(crate) fn playlist_picker(
    ui: &mut Ui,
    app: &mut App,
    songs: &[(String, String)],
    query: &mut String,
    mut checks: Option<&mut PlaylistChecks>,
) -> egui::Response {
    let palette = app.palette;
    ui.set_min_width(220.0);
    ui.set_max_width(300.0);
    let width = ui.available_width();
    let field_id = ui.make_persistent_id("playlist-filter");
    let highlight_id = ui.make_persistent_id("playlist-highlight");
    let playlists = app.editable_playlists();
    let matching = |query: &str| {
        let needle = query.trim().to_lowercase();
        playlists
            .iter()
            .filter(|(_, name)| name.to_lowercase().contains(&needle))
            .count()
    };
    let frame = ui.ctx().cumulative_frame_nr();
    let (mut highlighted, chosen_for) = ui
        .data(|data| data.get_temp::<(u64, Option<usize>, String)>(highlight_id))
        .filter(|(last_frame, _, _)| frame.saturating_sub(*last_frame) <= 1)
        .map(|(_, highlighted, query)| (highlighted, query))
        .unwrap_or_default();
    let mut moved = false;
    let mut enter = false;
    if ui.memory(|memory| memory.has_focus(field_id)) {
        let count = matching(query);
        let (down, up, pressed) = ui.input_mut(|input| {
            (
                input.count_and_consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                input.count_and_consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                highlighted.is_some_and(|index| index < count)
                    && input.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
            )
        });
        enter = pressed;
        if count > 0 && down + up > 0 {
            moved = true;
            let last = count - 1;
            let mut index = highlighted.map(|index| index.min(last));
            for _ in 0..down {
                index = Some(index.map_or(0, |index| (index + 1).min(last)));
            }
            for _ in 0..up {
                index = Some(index.map_or(last, |index| index.saturating_sub(1)));
            }
            highlighted = index;
        }
    }
    let field = search_field(ui, &palette, field_id, query, "Filter playlists", width);
    if *query != chosen_for {
        highlighted = (!query.trim().is_empty()).then_some(0);
    }
    ui.add_space(4.0);
    if menu_item(ui, &palette, Some(Icon::Plus), "New playlist") {
        app.actions.push(Action::ShowDialog(Dialog::CreatePlaylist {
            name: String::new(),
            public: false,
            add_uris: songs.iter().map(|(uri, _)| uri.clone()).collect(),
        }));
    }
    menu_separator(ui, &palette);
    let needle = query.trim().to_lowercase();
    let matches: Vec<_> = playlists
        .iter()
        .filter(|(_, name)| name.to_lowercase().contains(&needle))
        .collect();
    highlighted = highlighted.filter(|index| *index < matches.len());
    ui.data_mut(|data| data.insert_temp(highlight_id, (frame, highlighted, query.clone())));
    if enter && let Some((id, name)) = highlighted.and_then(|index| matches.get(index)) {
        if let Some(checks) = checks.as_deref_mut() {
            checks.toggle(id);
        } else {
            app.actions.push(Action::AddToPlaylist {
                playlist_id: id.clone(),
                playlist_name: name.clone(),
                uris: songs.iter().map(|(uri, _)| uri.clone()).collect(),
            });
            ui.close();
        }
    }
    if let Some(checks) = checks.as_deref_mut() {
        let mark = if checks.liked {
            Mark::Checked
        } else {
            Mark::Unchecked
        };
        let (_, clicked) = picker_row(
            ui,
            &palette,
            |ui, rect| super::sidebar::liked_cover(ui, rect, 4.0),
            "Liked Songs",
            false,
            Some(mark),
        );
        if clicked {
            checks.liked = !checks.liked;
        }
    }
    if matches.is_empty() {
        theme::subtle(
            ui,
            &palette,
            if needle.is_empty() {
                "No editable playlists"
            } else {
                "No matching playlists"
            },
        );
    }
    // The popup lays out within last frame's size, so a list a filter has
    // shrunk would stay that short once the filter is cleared. Asking for
    // the full height lets it grow back; it still shrinks to fit its rows.
    let list_height = 320.0;
    let art = app.backend.art().clone();
    // Every row's cover, read in one pass over the library.
    let covers: std::collections::HashMap<String, String> = app
        .library
        .playlists
        .get()
        .into_iter()
        .flatten()
        .filter_map(|playlist| {
            let image = pick_image(&playlist.images, 64)?;
            Some((playlist.id.clone(), image.to_string()))
        })
        .collect();
    crate::autoscroll::show(
        ui,
        egui::ScrollArea::vertical()
            .id_salt("filtered-playlists")
            .max_height(list_height)
            .min_scrolled_height(list_height),
        egui::Vec2b::new(false, true),
        |ui| {
            for (index, (id, name)) in matches.into_iter().enumerate() {
                ui.push_id(id, |ui| {
                    let chosen = highlighted == Some(index);
                    let image = covers.get(id).map(String::as_str);
                    let (row, clicked) = picker_row(
                        ui,
                        &palette,
                        |ui, rect| {
                            paint_cover(ui, &palette, image, rect, 4.0, Icon::Music, Some(&art))
                        },
                        name,
                        chosen,
                        checks.as_deref().map(|checks| checks.mark(id)),
                    );
                    if chosen && moved {
                        row.scroll_to_me(None);
                    }
                    if clicked {
                        if let Some(checks) = checks.as_deref_mut() {
                            checks.toggle(id);
                        } else {
                            app.actions.push(Action::AddToPlaylist {
                                playlist_id: id.clone(),
                                playlist_name: name.clone(),
                                uris: songs.iter().map(|(uri, _)| uri.clone()).collect(),
                            });
                        }
                    }
                });
            }
        },
    );
    field
}

/// A playlist in the picker, with its cover. A row with a `mark` shows a
/// check that a click turns on or off, leaving the menu open; otherwise a
/// click closes the menu.
fn picker_row(
    ui: &mut Ui,
    palette: &Palette,
    cover: impl FnOnce(&Ui, Rect),
    label: &str,
    highlighted: bool,
    mark: Option<Mark>,
) -> (egui::Response, bool) {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, 36.0), Sense::click());
    if ui.is_rect_visible(rect) {
        if response.hovered() || highlighted {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), palette.surface_hover);
        }
        let cover_rect =
            Rect::from_center_size(pos2(rect.left() + 20.0, rect.center().y), Vec2::splat(28.0));
        cover(ui, cover_rect);
        let x = cover_rect.right() + 10.0;
        let right = rect.right() - if mark.is_some() { 36.0 } else { 10.0 };
        // A playlist can be named a paragraph; the label ends before the
        // mark instead of running past it.
        let galley = crate::bidi::layout(
            ui.painter(),
            label,
            theme::regular(13.5),
            palette.text,
            (right - x).max(0.0),
            1,
            Some(crate::bidi::ELLIPSIS),
        );
        let text_rect = Rect::from_min_max(
            pos2(x, rect.center().y - galley.size().y / 2.0),
            pos2(right, rect.center().y + galley.size().y / 2.0),
        );
        ui.painter().galley(
            crate::bidi::galley_pos(text_rect, &galley),
            galley,
            palette.text,
        );
        if let Some(mark) = mark {
            let center = pos2(rect.right() - 20.0, rect.center().y);
            match mark {
                Mark::Checked => {
                    ui.painter().circle_filled(center, 9.0, palette.accent);
                    Icon::Check
                        .image(palette.on_accent, 12.0)
                        .paint_at(ui, Rect::from_center_size(center, Vec2::splat(12.0)));
                }
                Mark::Unchecked => {
                    ui.painter()
                        .circle_stroke(center, 8.5, Stroke::new(1.5, palette.secondary));
                }
                Mark::Unknown => {
                    let faint = palette.secondary.gamma_multiply(0.4);
                    ui.painter()
                        .circle_stroke(center, 8.5, Stroke::new(1.5, faint));
                }
            }
        }
    }
    response.widget_info(|| match mark {
        Some(mark) => {
            let checked = mark == Mark::Checked;
            egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), checked, label)
        }
        None => {
            let mut info =
                egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label);
            if highlighted {
                info.selected = Some(true);
            }
            info
        }
    });
    theme::focus_ring(ui, &response);
    crate::autoscroll::row(ui, &response);
    let clicked = response.clicked();
    if clicked && mark.is_none() {
        ui.close();
    }
    (response, clicked)
}

pub fn item_menu(
    ui: &mut Ui,
    app: &mut App,
    item: &PlayableItem,
    context: Option<&RowContext>,
    index: Option<usize>,
) {
    item_menu_at(ui, app, item, context, index, None);
}

/// [`item_menu`] for a playlist row at `position`, so removing it removes
/// that copy of a song the list holds more than once.
fn item_menu_at(
    ui: &mut Ui,
    app: &mut App,
    item: &PlayableItem,
    context: Option<&RowContext>,
    index: Option<usize>,
    position: Option<u32>,
) {
    let palette = app.palette;
    ui.set_min_width(220.0);
    ui.set_max_width(300.0);
    let uri = item.uri().to_string();
    let label = item.name().to_string();
    if menu_item(ui, &palette, Some(Icon::SkipForward), "Play next") {
        app.actions.push(Action::PlayNext {
            items: vec![item.clone()],
        });
    }
    if menu_item(ui, &palette, Some(Icon::ListEnd), "Add to queue") {
        app.actions.push(Action::AddToQueue {
            uri: uri.clone(),
            label: label.clone(),
        });
    }
    // Only a song you queued: Next up plays from the album.
    if let (Some(RowContext::Queue), Some(index)) = (context, index)
        && app.can_remove_from_queue(index)
        && menu_item(ui, &palette, Some(Icon::Minus), "Remove from queue")
    {
        app.actions.push(Action::RemoveFromQueue {
            rows: vec![(index, uri.clone())],
        });
    }
    // It pauses what plays now, so no other song's menu has it.
    if app.current_track_uri().as_deref() == Some(uri.as_str()) {
        sleep_timer_menu(ui, app);
    }
    {
        let saved = app.is_saved(&uri).unwrap_or(false);
        let (icon, text) = if saved {
            (Icon::HeartFilled, "Remove from Liked Songs")
        } else {
            (Icon::Heart, "Save to Liked Songs")
        };
        if menu_item(ui, &palette, Some(icon), text) {
            app.actions.push(Action::ToggleSaved(uri.clone()));
        }
        add_to_playlist_menu(ui, app, &[(uri.clone(), label)]);
    }
    // Removal names the row's song and position, so it stays available on
    // a sorted or filtered view. Moves are positional, so they stay on the
    // unsorted context only, where screen positions match server positions.
    let editable = match context {
        Some(RowContext::Context {
            editable_playlist: Some((playlist_id, _)),
            ..
        }) => Some((playlist_id, true)),
        Some(RowContext::View {
            editable_playlist: Some((playlist_id, _)),
            ..
        }) => Some((playlist_id, false)),
        _ => None,
    };
    if let Some((playlist_id, can_move)) = editable {
        if can_move && let Some(index) = index {
            if index > 0 && menu_item(ui, &palette, Some(Icon::ChevronUp), "Move up") {
                app.actions.push(Action::MoveInPlaylist {
                    playlist_id: playlist_id.clone(),
                    rows: vec![index as u32],
                    to: index as u32 - 1,
                });
            }
            if menu_item(ui, &palette, Some(Icon::ChevronDown), "Move down") {
                app.actions.push(Action::MoveInPlaylist {
                    playlist_id: playlist_id.clone(),
                    rows: vec![index as u32],
                    to: index as u32 + 2,
                });
            }
        }
        if menu_item(ui, &palette, Some(Icon::Minus), "Remove from this playlist") {
            app.actions.push(Action::RemoveFromPlaylist {
                playlist_id: playlist_id.clone(),
                uris: vec![uri.clone()],
                positions: position.into_iter().collect(),
            });
        }
    }
    menu_separator(ui, &palette);
    match item {
        PlayableItem::Track(track) => {
            if crate::api::subsonic::convert::is_radio_seed(&uri)
                && menu_item(ui, &palette, Some(Icon::Radio), "Go to song radio")
            {
                app.actions.push(Action::OpenSongRadio {
                    uri: uri.clone(),
                    track: Box::new(track.clone()),
                });
            }
            let artists: Vec<&ArtistRef> = track
                .artists
                .iter()
                .filter(|artist| artist.id.is_some())
                .collect();
            if artists.len() == 1 {
                if menu_item(ui, &palette, Some(Icon::User), "Go to artist") {
                    app.actions.push(Action::Open(Page::Artist(
                        artists[0].id.clone().unwrap_or_default(),
                    )));
                }
            } else if artists.len() > 1 {
                menu_submenu(ui, &palette, Some(Icon::User), "Go to artist", |ui| {
                    ui.set_min_width(200.0);
                    for artist in &artists {
                        if menu_item(ui, &palette, Some(Icon::User), &artist.name) {
                            app.actions.push(Action::Open(Page::Artist(
                                artist.id.clone().unwrap_or_default(),
                            )));
                        }
                    }
                });
            }
            if let Some(album) = &track.album
                && !album.id.is_empty()
                && menu_item(ui, &palette, Some(Icon::Disc), "Go to album")
            {
                app.actions
                    .push(Action::Open(Page::Album(album.id.clone())));
            }
        }
    }
    menu_separator(ui, &palette);
    if menu_item(ui, &palette, Some(Icon::Copy), "Copy link") {
        app.actions.push(Action::CopyLink(uri.clone()));
    }
    let PlayableItem::Track(track) = item;
    copy_details_menu(ui, app, track);
}

/// Sets, shows and cancels the engine's sleep timer.
fn sleep_timer_menu(ui: &mut Ui, app: &mut App) {
    let palette = app.palette;
    let timer = app.local.sleep;
    let label = match timer {
        None => "Sleep timer".to_owned(),
        Some(SleepTimer::SongEnd) => "Sleep timer: End of song".to_owned(),
        Some(SleepTimer::At(end)) => {
            let (left, wait) = countdown(end.saturating_duration_since(Instant::now()));
            // Only an open menu gets here, so only that redraws an idle
            // window, and at the end the engine does. egui wakes it a frame
            // early, which the extra time makes up for.
            if !wait.is_zero() {
                ui.ctx()
                    .request_repaint_after(wait + Duration::from_millis(20));
            }
            format!("Sleep timer: {left}")
        }
    };
    menu_submenu(ui, &palette, Some(Icon::Clock), &label, |ui| {
        ui.set_width(200.0);
        let engine = app.local.connected;
        for minutes in [5, 10, 15, 30, 45, 60] {
            if menu_item_enabled(ui, &palette, None, &format!("{minutes} min"), engine) {
                let end = Instant::now() + Duration::from_secs(minutes * 60);
                let timer = Some(SleepTimer::At(end));
                app.actions.push(Action::SetSleepTimer(timer));
            }
        }
        // The last session's song has not begun, so it has no end to come.
        let song = app.now_playing().is_some_and(|now| !now.resuming);
        if menu_item_enabled(ui, &palette, None, "End of song", song) {
            let timer = Some(SleepTimer::SongEnd);
            app.actions.push(Action::SetSleepTimer(timer));
        }
        if timer.is_some() && menu_item(ui, &palette, None, "Cancel timer") {
            app.actions.push(Action::SetSleepTimer(None));
        }
    });
}

/// The time left, to the second that has begun, and how long until that
/// reads differently.
fn countdown(left: Duration) -> (String, Duration) {
    let seconds = left.as_millis().div_ceil(1_000) as u32;
    let next = Duration::from_secs(u64::from(seconds.saturating_sub(1)));
    (
        util::format_duration_ms(seconds * 1_000),
        left.saturating_sub(next),
    )
}

/// The song's title, its artists, or both as "Artist - Title", each
/// offered only when the song has what it copies.
fn copy_details_menu(ui: &mut Ui, app: &mut App, track: &Track) {
    let palette = app.palette;
    let artists = track.artist_names();
    let has_title = !track.name.is_empty();
    let has_artists = !artists.is_empty();
    if !has_title && !has_artists {
        return;
    }
    menu_submenu(ui, &palette, Some(Icon::Copy), "Copy details", |ui| {
        ui.set_min_width(200.0);
        ui.set_max_width(300.0);
        if has_title && menu_item(ui, &palette, None, "Song title") {
            app.actions.push(Action::CopyText(track.name.clone()));
        }
        if has_artists && menu_item(ui, &palette, None, "Artist") {
            app.actions.push(Action::CopyText(artists.clone()));
        }
        if has_title && has_artists && menu_item(ui, &palette, None, "Artist and song title") {
            app.actions
                .push(Action::CopyText(format!("{artists} - {}", track.name)));
        }
    });
}

/// Menu for a context (playlist, album, artist, show).
pub fn context_menu_items(
    ui: &mut Ui,
    app: &mut App,
    uri: &str,
    name: &str,
    owned_playlist: Option<&Playlist>,
) {
    let palette = app.palette;
    ui.set_min_width(200.0);
    ui.set_max_width(300.0);
    let kind = util::uri_kind(uri).unwrap_or("");
    if menu_item(ui, &palette, Some(Icon::Play), "Play") {
        app.actions.push(Action::PlayContext {
            uri: uri.to_string(),
            offset_uri: None,
            offset_index: None,
        });
    }
    if kind != "artist" && menu_item(ui, &palette, Some(Icon::Shuffle), "Shuffle play") {
        app.actions.push(Action::ShufflePlay(uri.to_string()));
    }
    if kind == "album" && menu_item(ui, &palette, Some(Icon::ListEnd), "Add to queue") {
        app.actions.push(Action::AddToQueue {
            uri: uri.to_string(),
            label: name.to_string(),
        });
    }
    let saved = app.is_saved(uri).unwrap_or(false);
    let (icon, text) = match (kind, saved) {
        ("artist", true) => (Icon::CircleX, "Remove from Your Library"),
        ("artist", false) => (Icon::CirclePlus, "Add to Your Library"),
        (_, true) => (Icon::CircleX, "Remove from Your Library"),
        (_, false) => (Icon::CirclePlus, "Add to Your Library"),
    };
    if owned_playlist.is_none() && menu_item(ui, &palette, Some(icon), text) {
        app.actions.push(Action::ToggleSaved(uri.to_string()));
    }
    if let Some(playlist) = owned_playlist {
        if menu_item(ui, &palette, Some(Icon::Pencil), "Edit details") {
            app.actions
                .push(Action::ShowDialog(Dialog::EditPlaylist(Box::new(
                    crate::model::PlaylistEditor::new(playlist),
                ))));
        }
        if menu_item(ui, &palette, Some(Icon::Trash), "Delete") {
            app.actions
                .push(Action::ShowDialog(Dialog::ConfirmDeletePlaylist {
                    id: playlist.id.clone(),
                    name: playlist.name.clone(),
                    owned: true,
                }));
        }
    }
    menu_separator(ui, &palette);
    let radio = match kind {
        "playlist" => Some("Go to playlist radio"),
        "album" => Some("Go to album radio"),
        "artist" => Some("Go to artist radio"),
        _ => None,
    };
    if let Some(label) = radio
        && crate::api::subsonic::convert::is_radio_seed(uri)
        && menu_item(ui, &palette, Some(Icon::Radio), label)
    {
        app.actions.push(Action::Open(Page::Radio(uri.to_string())));
    }
    if menu_item(ui, &palette, Some(Icon::Copy), "Copy link") {
        app.actions.push(Action::CopyLink(uri.to_string()));
    }
}

/// Describes one row of a track table.
pub struct TrackRow<'a> {
    pub index: usize,
    pub number: Option<usize>,
    pub item: &'a PlayableItem,
    pub context: &'a RowContext,
    pub show_cover: bool,
    pub show_album: bool,
    pub added_at: Option<&'a str>,
    /// Who put the song here, on playlists made together.
    pub added_by: Option<&'a str>,
    pub show_added_by: bool,
    pub compact: bool,
    /// One line for the name and the artists in a shorter row without the
    /// cover: the compact track list. `compact` stays the queue's narrow row.
    pub thin: bool,
    /// Vertical offset while rows part around the slot a dragged row
    /// would land in; 0.0 everywhere else.
    pub shift: f32,
    /// Whether this row is one of the picked-out ones.
    pub picked: bool,
    /// Every picked-out song in this table, as uri and name, in the order
    /// they sit in it, so the menu on a picked row can act on all of them
    /// and the queue can show their names before the backend answers. Empty
    /// where a list does not offer picking.
    /// Every picked row of the table, in the order shown.
    pub picked_songs: &'a [PlayableItem],
    /// The playlist position of each of `picked_songs`, when the list is a
    /// playlist that knows them; empty otherwise.
    pub picked_positions: &'a [u32],
    /// This row's position in its playlist, whatever the view's order.
    pub position: Option<u32>,
}

/// Draw each credited artist separately so its id remains clickable.
pub(crate) fn artist_links(
    ui: &mut Ui,
    app: &mut App,
    artists: &[ArtistRef],
    font: egui::FontId,
    color: Color32,
) -> bool {
    let spacing = ui.spacing().item_spacing;
    let mut clicked = false;
    ui.spacing_mut().item_spacing.x = 0.0;
    for (index, artist) in artists.iter().enumerate() {
        if index > 0 {
            theme::text(ui, ", ", font.clone(), color);
        }
        // egui advances the cursor with the spacing of the widget just
        // drawn. The final artist needs the surrounding gap before the
        // next metadata separator, while commas between artists stay snug.
        if index + 1 == artists.len() {
            ui.spacing_mut().item_spacing = spacing;
        }
        if let Some(id) = &artist.id {
            if theme::link(ui, &artist.name, font.clone(), color).clicked() {
                app.actions.push(Action::Open(Page::Artist(id.clone())));
                clicked = true;
            }
        } else {
            theme::text(ui, &artist.name, font.clone(), color);
        }
    }
    ui.spacing_mut().item_spacing = spacing;
    clicked
}

/// Column widths of the track table, computed from the available width.
struct Columns {
    number: f32,
    cover: f32,
    album: f32,
    added_by: f32,
    added: f32,
    heart: f32,
    duration: f32,
    more: f32,
}

fn columns(width: f32, row: &TrackRow<'_>) -> Columns {
    let extra_wide = width > 920.0;
    let wide = width > 760.0;
    let medium = width > 560.0;
    Columns {
        number: if row.compact { 0.0 } else { 44.0 },
        cover: if row.show_cover {
            if row.compact { 44.0 } else { 52.0 }
        } else {
            0.0
        },
        album: if row.show_album && medium {
            (width * 0.28).clamp(140.0, 360.0)
        } else {
            0.0
        },
        added_by: if row.show_added_by && extra_wide {
            130.0
        } else {
            0.0
        },
        added: if row.added_at.is_some() && wide {
            120.0
        } else {
            0.0
        },
        heart: if row.compact { 0.0 } else { 36.0 },
        duration: if row.compact { 44.0 } else { 56.0 },
        more: if row.compact { 0.0 } else { 36.0 },
    }
}

/// Draws one song in a list.
///
/// Returns the selection behavior for a row-body click. The caller supplies
/// the display index because sorting and filtering change row positions.
pub fn track_row(ui: &mut Ui, app: &mut App, row: TrackRow<'_>) -> Option<RowPick> {
    track_row_response(ui, app, row).1
}

/// Also exposes the row body so a collection can navigate between whole songs.
pub(crate) fn track_row_response(
    ui: &mut Ui,
    app: &mut App,
    row: TrackRow<'_>,
) -> (egui::Response, Option<RowPick>) {
    // Virtual lists reuse the visible slots as they scroll. Keep focus and
    // accessibility actions attached to the song and its occurrence instead.
    // Now playing and Next up can both contain the same song at index zero.
    // Their actions have different meanings, so they must not share an ID.
    let id = ui.unique_id().with((
        "track-row",
        std::mem::discriminant(row.context),
        row.item.uri(),
        row.index,
    ));
    ui.scope_builder(UiBuilder::new().id(id), |ui| {
        track_row_contents(ui, app, row)
    })
    .inner
}

fn track_row_contents(
    ui: &mut Ui,
    app: &mut App,
    row: TrackRow<'_>,
) -> (egui::Response, Option<RowPick>) {
    let palette = app.palette;
    let row_height = if row.thin {
        theme::THIN_ROW_HEIGHT
    } else if row.compact {
        theme::COMPACT_ROW_HEIGHT
    } else {
        theme::ROW_HEIGHT
    };
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, row_height), Sense::click_and_drag());
    let rect = rect.translate(vec2(0.0, row.shift));
    let unavailable = match row.item {
        PlayableItem::Track(track) => track.is_playable == Some(false) || track.is_local,
    };
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Button,
            ui.is_enabled() && !unavailable,
            row.picked,
            format!("Play {}, {}", row.item.name(), row.item.subtitle()),
        )
    });
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    if !ui.is_rect_visible(rect) && !response.has_focus() && !response.clicked() {
        return (response, None);
    }
    // Start a sidebar drag only after egui's drag threshold.
    if response.drag_started_by(egui::PointerButton::Primary) {
        let items = dragged_items(row.item, row.picked, row.picked_songs);
        // The rows' positions travel with them, so that dropped back between
        // their own playlist's rows they move instead of adding copies.
        let source_playlist = match row.context {
            RowContext::Context {
                editable_playlist: Some((id, _)),
                ..
            } => Some((
                id.clone(),
                if row.picked && !row.picked_songs.is_empty() {
                    row.picked_positions.to_vec()
                } else {
                    row.position.into_iter().collect()
                },
            )),
            _ => None,
        };
        let mut track = DragTrack::song(items.first().unwrap_or(row.item), None);
        track.from_queue = matches!(row.context, RowContext::Queue);
        // A lone "Playing next" row can move within that section too.
        track.queued = (track.from_queue && items.len() == 1 && row.index < app.queued_rows_len())
            .then_some(row.index);
        track.items = items;
        track.source_playlist = source_playlist;
        egui::DragAndDrop::set_payload(ui.ctx(), track);
    }
    // A queue row is a position, not the song itself: the same song can
    // sit in the queue while it plays (a repeat wrapping around, a song
    // queued twice), and only the Now playing row is the playing one.
    // A song started from one of its copies in this list marks that copy
    // alone: the others are other places in the list.
    let played_copy = app.row_is_played_copy(row.context, row.index, row.item.uri());
    let is_current = !matches!(row.context, RowContext::Queue)
        && played_copy
        && app
            .current_track_uri()
            .is_some_and(|uri| uri == row.item.uri());
    let pending = played_copy && app.play_pending(row.item.uri());
    let playing = is_current && app.believed_playing();
    let hovered = ui.rect_contains_pointer(rect) || response.has_focus();
    if let Some(fill) = track_row_fill(&palette, row.picked, hovered) {
        ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
    }
    // The row highlight also shows keyboard focus. Do not add an outline
    // when a mouse click gives the row focus for arrow-key navigation.
    let cols = columns(width, &row);
    let painter = ui.painter().clone();
    let mut x = rect.left() + 8.0;

    // Number / play.
    if cols.number > 0.0 {
        let cell = Rect::from_min_size(pos2(x, rect.top()), vec2(cols.number, row_height));
        if pending {
            let mut child = ui.new_child(
                UiBuilder::new()
                    .max_rect(cell)
                    .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
            );
            theme::spinner(&mut child, 16.0, palette.accent);
        } else if hovered && !unavailable {
            let icon = if playing {
                Icon::PauseFilled
            } else {
                Icon::PlayFilled
            };
            theme::paint_icon(ui, icon, cell, 14.0, palette.text);
        } else if playing {
            theme::paint_icon(ui, Icon::AudioLines, cell, 16.0, palette.accent);
        } else {
            let color = if is_current {
                palette.accent
            } else {
                palette.secondary
            };
            let label = row.number.unwrap_or(row.index + 1).to_string();
            painter.text(
                cell.center(),
                egui::Align2::CENTER_CENTER,
                label,
                theme::regular(14.0),
                color,
            );
        }
        x += cols.number;
    }
    // Cover.
    if cols.cover > 0.0 {
        let size = row_cover_size(row.compact);
        let cover_rect = Rect::from_center_size(
            pos2(x + size / 2.0 + 2.0, rect.center().y),
            Vec2::splat(size),
        );
        paint_cover(
            ui,
            &palette,
            row.item.image(64),
            cover_rect,
            4.0,
            Icon::Music,
            Some(app.backend.art()),
        );
        // Without a number column the cover carries the play control:
        // hover shows it, a click uses it, and what plays shows there.
        if cols.number == 0.0 {
            let scrim = |alpha: u8| {
                painter.rect_filled(
                    cover_rect,
                    CornerRadius::same(4),
                    Color32::from_black_alpha(alpha),
                );
            };
            if pending {
                scrim(140);
                let mut child = ui.new_child(
                    UiBuilder::new()
                        .max_rect(cover_rect)
                        .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
                );
                theme::spinner(&mut child, 16.0, Color32::WHITE);
            } else if hovered && !unavailable {
                scrim(140);
                let icon = if playing {
                    Icon::PauseFilled
                } else {
                    Icon::PlayFilled
                };
                theme::paint_icon(ui, icon, cover_rect, 16.0, Color32::WHITE);
            } else if playing {
                scrim(110);
                theme::paint_icon(ui, Icon::AudioLines, cover_rect, 16.0, palette.accent);
            }
        }
        x += cols.cover;
    }
    let right_fixed = cols.heart + cols.duration + cols.more + 8.0;
    let text_right = rect.right() - right_fixed - cols.added - cols.added_by - cols.album;
    let title_rect = Rect::from_min_max(
        pos2(x, rect.top()),
        pos2((text_right - 12.0).max(x), rect.bottom()),
    );

    // Title and artists.
    let title_color = if unavailable {
        palette.dim
    } else if is_current {
        palette.accent
    } else {
        palette.text
    };
    let subtitle_color = if hovered {
        palette.text
    } else {
        palette.secondary
    };
    if row.thin {
        let mut child = ui.new_child(
            UiBuilder::new()
                .max_rect(title_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        child.set_clip_rect(title_rect.intersect(ui.clip_rect()));
        child.spacing_mut().item_spacing = vec2(6.0, 0.0);
        theme::text(
            &mut child,
            row.item.name(),
            theme::medium(14.0),
            title_color,
        );
        match row.item {
            PlayableItem::Track(track) => {
                if track.explicit {
                    explicit_badge(&mut child, &palette);
                }
                theme::text(
                    &mut child,
                    "•",
                    theme::regular(12.0),
                    palette.secondary.gamma_multiply(0.6),
                );
                artist_links(
                    &mut child,
                    app,
                    &track.artists,
                    theme::regular(13.0),
                    subtitle_color,
                );
                if let Some(added) = row.added_at.filter(|a| !a.starts_with("1970-01-01"))
                    && cols.added == 0.0
                {
                    let now = jiff::Timestamp::now();
                    let label = util::format_relative_date(added, now);
                    theme::text(
                        &mut child,
                        "•",
                        theme::regular(12.0),
                        palette.secondary.gamma_multiply(0.6),
                    );
                    theme::text(&mut child, &label, theme::regular(12.0), palette.secondary);
                    if let Some(wait) = util::relative_date_refresh_after(added, now) {
                        ui.ctx().request_repaint_after(wait);
                    }
                }
            }
        }
    } else {
        let mut child = ui.new_child(
            UiBuilder::new()
                .max_rect(title_rect)
                .layout(Layout::top_down(Align::LEFT)),
        );
        child.set_clip_rect(title_rect.intersect(ui.clip_rect()));
        child.spacing_mut().item_spacing = vec2(6.0, 1.0);
        child.spacing_mut().interact_size.y = 16.0;
        let vertical_pad = ((row_height - 37.0) / 2.0).max(4.0);
        child.add_space(vertical_pad);
        child.horizontal(|ui| {
            ui.set_max_width(title_rect.width());
            theme::text(ui, row.item.name(), theme::medium(14.5), title_color);
        });
        child.horizontal(|ui| {
            ui.set_max_width(title_rect.width());
            match row.item {
                PlayableItem::Track(track) => {
                    if track.explicit {
                        explicit_badge(ui, &palette);
                    }
                    artist_links(
                        ui,
                        app,
                        &track.artists,
                        theme::regular(12.5),
                        subtitle_color,
                    );
                    if let Some(added) = row.added_at.filter(|a| !a.starts_with("1970-01-01"))
                        && cols.added == 0.0
                    {
                        theme::text(
                            ui,
                            "•",
                            theme::regular(12.0),
                            palette.secondary.gamma_multiply(0.6),
                        );
                        let now = jiff::Timestamp::now();
                        let label = util::format_relative_date(added, now);
                        theme::text(ui, &label, theme::regular(12.0), palette.secondary);
                        if let Some(wait) = util::relative_date_refresh_after(added, now) {
                            ui.ctx().request_repaint_after(wait);
                        }
                    }
                }
            }
        });
    }
    x = text_right;

    // Album.
    if cols.album > 0.0 {
        let PlayableItem::Track(track) = row.item;
        if let Some(album) = &track.album {
            let album_rect = Rect::from_min_max(
                pos2(x, rect.top()),
                pos2(x + cols.album - 12.0, rect.bottom()),
            );
            let mut child = ui.new_child(
                UiBuilder::new()
                    .max_rect(album_rect)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            child.set_clip_rect(album_rect.intersect(ui.clip_rect()));
            let response = theme::link(
                &mut child,
                album.name.clone(),
                theme::regular(13.0),
                subtitle_color,
            );
            if !album.id.is_empty() {
                let response = response.interact(Sense::DRAG);
                if response.clicked() {
                    app.actions
                        .push(Action::Open(Page::Album(album.id.clone())));
                }
                carry_album(ui, &response, || DragAlbum::of(album));
            }
        }
        x += cols.album;
    }
    // Added by.
    if cols.added_by > 0.0 {
        if let Some(adder) = row.added_by {
            let cell = Rect::from_min_max(
                pos2(x, rect.top()),
                pos2(x + cols.added_by - 12.0, rect.bottom()),
            );
            let clipped = painter.with_clip_rect(cell.intersect(ui.clip_rect()));
            crate::bidi::paint_line(
                &clipped,
                cell.left(),
                cell.right(),
                cell.center().y,
                adder,
                theme::regular(13.0),
                palette.secondary,
            );
        }
        x += cols.added_by;
    }
    // Date added.
    if cols.added > 0.0 {
        // Some servers stamp the epoch on dates they never recorded; an empty
        // cell is truer than January 1970.
        if let Some(added) = row
            .added_at
            .filter(|added| !added.starts_with("1970-01-01"))
        {
            let cell = Rect::from_min_size(pos2(x, rect.top()), vec2(cols.added, row_height));
            let now = jiff::Timestamp::now();
            let label = util::format_relative_date(added, now);
            painter.text(
                pos2(cell.left(), cell.center().y),
                egui::Align2::LEFT_CENTER,
                &label,
                theme::regular(13.0),
                palette.secondary,
            );
            // Relative labels cross a boundary while the table is idle, so
            // wake at the next one rather than every second.
            if let Some(wait) = util::relative_date_refresh_after(added, now) {
                ui.ctx().request_repaint_after(wait);
            }
        }
        x += cols.added;
    }

    // Heart.
    if cols.heart > 0.0 {
        let saved = app.is_saved(row.item.uri());
        let heart_rect = Rect::from_min_size(pos2(x, rect.top()), vec2(cols.heart, row_height));
        let mut child = ui.new_child(
            UiBuilder::new()
                .max_rect(heart_rect)
                .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
        );
        if !hovered
            && saved != Some(true)
            && !child.memory(|memory| memory.has_focus(child.next_auto_id()))
        {
            child.set_opacity(0.0);
        }
        // A liked heart stays green under the pointer.
        let (icon, color, hover) = if saved == Some(true) {
            (Icon::HeartFilled, palette.accent, palette.accent_hover)
        } else {
            (Icon::Heart, palette.secondary, palette.text)
        };
        let tooltip = if saved == Some(true) {
            "Remove from Liked Songs"
        } else {
            "Save to Liked Songs"
        };
        if theme::icon_button(&mut child, icon, 16.0, color, hover, tooltip).clicked() {
            app.actions
                .push(Action::ToggleSaved(row.item.uri().to_string()));
        }
        x += cols.heart;
    }

    // Duration.
    let duration_rect = Rect::from_min_size(pos2(x, rect.top()), vec2(cols.duration, row_height));
    painter.text(
        pos2(duration_rect.right() - 6.0, duration_rect.center().y),
        egui::Align2::RIGHT_CENTER,
        util::format_duration_ms(row.item.duration_ms()),
        theme::regular(13.0),
        palette.secondary,
    );
    x += cols.duration;

    // More.
    // The row's menu stays alive while it is open: when the button existed
    // only on a hovered row, the pointer's trip to the menu could leave
    // the row and close it before anything was clicked.
    let menu_id = ui.id().with(("row-menu", row.index));
    if cols.more > 0.0 {
        let more_rect = Rect::from_min_size(pos2(x, rect.top()), vec2(cols.more, row_height));
        let mut child = ui.new_child(
            UiBuilder::new()
                .max_rect(more_rect)
                .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
        );
        if !hovered
            && !egui::Popup::is_id_open(ui.ctx(), menu_id)
            && !child.memory(|memory| memory.has_focus(child.next_auto_id()))
        {
            child.set_opacity(0.0);
        }
        let more = theme::icon_button(
            &mut child,
            Icon::Ellipsis,
            18.0,
            palette.secondary,
            palette.text,
            "More",
        );
        egui::Popup::menu(&more)
            .id(menu_id)
            .frame(menu_frame(&palette))
            .show(|ui| {
                item_menu_at(
                    ui,
                    app,
                    row.item,
                    Some(row.context),
                    Some(row.index),
                    row.position,
                )
            });
    }

    // Row interactions.
    let mut pick = None;
    let accessible_click = response.clicked() && response.interact_pointer_pos().is_none();
    if (response.double_clicked() || accessible_click) && !unavailable {
        app.actions.push(Action::PlayFromRow {
            context: row.context.clone(),
            uri: row.item.uri().to_string(),
            index: row.index as u32,
        });
    } else if response.clicked() {
        // The cell that holds the play control: the number column when
        // there is one, the cover when there is not.
        let control = if cols.number > 0.0 {
            Some(vec2(cols.number, row_height))
        } else if cols.cover > 0.0 {
            Some(vec2(cols.cover, row_height))
        } else {
            None
        };
        let on_control = control.is_some_and(|size| {
            let control_rect = Rect::from_min_size(pos2(rect.left() + 8.0, rect.top()), size);
            response
                .interact_pointer_pos()
                .is_some_and(|pos| control_rect.contains(pos))
        });
        if on_control && !unavailable {
            if is_current {
                app.actions.push(Action::TogglePlay);
            } else {
                app.actions.push(Action::PlayFromRow {
                    context: row.context.clone(),
                    uri: row.item.uri().to_string(),
                    index: row.index as u32,
                });
            }
        } else if !on_control {
            // The body of the row, which plays nothing on a single click.
            response.request_focus();
            let modifiers = ui.input(|input| input.modifiers);
            pick = Some(if modifiers.shift {
                RowPick::Range
            } else if modifiers.command {
                RowPick::Toggle
            } else {
                RowPick::Only
            });
        }
    }
    egui::Popup::context_menu(&response)
        .frame(menu_frame(&palette))
        .show(|ui| {
            // Right-clicking one of several picked rows acts on all of
            // them; on anything else it is the ordinary single-song menu,
            // including a picked row that is the only one picked.
            if row.picked && row.picked_songs.len() > 1 {
                // Every picked row shares this table's context, so one
                // editable playlist covers the whole selection, including
                // a sorted or filtered view, whose rows still know their
                // playlist positions.
                let editable = match row.context {
                    RowContext::Context {
                        editable_playlist: Some(playlist),
                        ..
                    }
                    | RowContext::View {
                        editable_playlist: Some(playlist),
                        ..
                    } => Some(playlist),
                    _ => None,
                };
                picked_menu(ui, app, row.picked_songs, row.picked_positions, editable);
            } else {
                item_menu_at(
                    ui,
                    app,
                    row.item,
                    Some(row.context),
                    Some(row.index),
                    row.position,
                );
            }
        });
    crate::autoscroll::row(ui, &response);
    (response, pick)
}

fn track_row_fill(palette: &Palette, picked: bool, hovered: bool) -> Option<Color32> {
    if picked {
        // Selection is neutral: the accent remains reserved for the playing song.
        Some(
            palette
                .secondary
                .gamma_multiply(if hovered { 0.30 } else { 0.20 }),
        )
    } else if hovered {
        Some(
            palette
                .surface_hover
                .gamma_multiply(if palette.dark { 0.7 } else { 1.0 }),
        )
    } else {
        None
    }
}

/// Scroll the enclosing list while a held drag approaches its visible edges.
/// Call only from a list that accepts the current payload.
pub(crate) fn scroll_during_drag(ui: &Ui) {
    let viewport = ui.clip_rect();
    let Some(pos) = ui.ctx().pointer_hover_pos() else {
        return;
    };
    if !ui.is_enabled()
        || !ui.rect_contains_pointer(viewport)
        || !ui.input(|input| input.focused && input.pointer.primary_down())
    {
        return;
    }
    let edge = 48.0_f32.min(viewport.height() / 2.0);
    if edge <= 0.0 {
        return;
    }
    let strength = if pos.y < viewport.top() + edge {
        (viewport.top() + edge - pos.y) / edge
    } else if pos.y > viewport.bottom() - edge {
        -(pos.y - viewport.bottom() + edge) / edge
    } else {
        return;
    };
    // Logical pixels per second, independent of display scale and frame rate.
    // No animation tail: moving away from the edge or dropping stops at once.
    let delta = strength * 900.0 * ui.input(|input| input.stable_dt.min(0.05));
    ui.scroll_with_delta_animation(vec2(0.0, delta), egui::style::ScrollAnimation::none());
    ui.ctx().request_repaint();
}

/// What a drag carries: the whole selection when a picked row is dragged,
/// otherwise the row alone.
fn dragged_items(
    item: &PlayableItem,
    picked: bool,
    picked_songs: &[PlayableItem],
) -> Vec<PlayableItem> {
    if picked && !picked_songs.is_empty() {
        picked_songs.to_vec()
    } else {
        vec![item.clone()]
    }
}

/// Whether songs are being dragged, whole albums of them included.
pub(crate) fn dragging_songs(ctx: &egui::Context) -> bool {
    egui::DragAndDrop::has_payload_of_type::<DragTrack>(ctx)
        || egui::DragAndDrop::has_payload_of_type::<DragAlbum>(ctx)
}

/// Picks an album up when `response`, a cover or name of it that senses
/// drags, is dragged: a drop where songs can go adds the album's.
pub(crate) fn carry_album(ui: &Ui, response: &egui::Response, album: impl FnOnce() -> DragAlbum) {
    crate::autoscroll::row(ui, response);
    if response.drag_started_by(egui::PointerButton::Primary) {
        egui::DragAndDrop::set_payload(ui.ctx(), album());
    }
}

fn drag_label(track: &DragTrack) -> String {
    match track.items.as_slice() {
        [] => track.title.clone(),
        [item] => item.name().to_string(),
        [first, rest @ ..] => format!("{} + {} more", first.name(), rest.len()),
    }
}

/// The chip that rides the pointer while a song is being dragged.
pub fn drag_ghost(ctx: &egui::Context, palette: &Palette) {
    // A song, an album and a sidebar row ride the pointer the same way.
    let chip = egui::DragAndDrop::payload::<DragTrack>(ctx)
        .map(|track| (drag_label(&track), track.image.clone()))
        .or_else(|| {
            egui::DragAndDrop::payload::<DragAlbum>(ctx)
                .map(|album| (album.title.clone(), album.image.clone()))
        })
        .or_else(|| {
            egui::DragAndDrop::payload::<DragEntry>(ctx)
                .map(|entry| (entry.title.clone(), entry.image.clone()))
        });
    let Some((title, image)) = chip else {
        return;
    };
    // The payload lives through the release frame; the chip should not.
    if !ctx.input(|input| input.pointer.any_down()) {
        return;
    }
    let Some(pos) = ctx.pointer_latest_pos() else {
        return;
    };
    egui::Area::new(egui::Id::new("drag-ghost"))
        .order(egui::Order::Tooltip)
        .interactable(false)
        .fixed_pos(pos + vec2(16.0, 6.0))
        .show(ctx, |ui| {
            ui.set_opacity(0.9);
            egui::Frame::new()
                .fill(palette.overlay)
                .stroke(Stroke::new(1.0, palette.outline))
                .corner_radius(CornerRadius::same(theme::RADIUS))
                .inner_margin(egui::Margin::symmetric(10, 6))
                .shadow(egui::epaint::Shadow {
                    offset: [0, 4],
                    blur: 16,
                    spread: 0,
                    color: palette.shadow,
                })
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.set_max_width(280.0);
                        ui.spacing_mut().item_spacing.x = 8.0;
                        cover(ui, palette, image.as_deref(), 24.0, 4.0, Icon::Music);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&title)
                                    .font(theme::medium(13.0))
                                    .color(palette.text),
                            )
                            .truncate()
                            .selectable(false),
                        );
                    });
                });
        });
}

pub fn explicit_badge(ui: &mut Ui, palette: &Palette) {
    let (rect, _) = ui.allocate_exact_size(vec2(15.0, 15.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(2), palette.secondary);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "E",
        theme::bold(9.5),
        palette.window,
    );
}

/// The header row above a track table.
/// The column headings above a track table. Answers with the heading that
/// was clicked, so the table can sort by it.
#[expect(clippy::fn_params_excessive_bools)]
pub fn table_header(
    ui: &mut Ui,
    palette: &Palette,
    show_album: bool,
    show_added: bool,
    show_added_by: bool,
    show_cover: bool,
    sort: Option<crate::model::TableSort>,
) -> Option<crate::model::SortColumn> {
    use crate::model::SortColumn;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 34.0), Sense::hover());
    let font = theme::regular(12.0);
    let color = palette.secondary;
    let mut clicked = None;
    let mut heading = |ui: &mut Ui, x: f32, text: &str, column: SortColumn| {
        let active = sort.filter(|sort| sort.column.heading() == column);
        let galley =
            ui.painter()
                .layout_no_wrap(text.to_string(), font.clone(), egui::Color32::PLACEHOLDER);
        let size = galley.size();
        let arrow_room = if active.is_some() { 13.0 } else { 0.0 };
        let top_left = pos2(x, rect.center().y - size.y / 2.0);
        let head =
            Rect::from_min_size(top_left, size + vec2(arrow_room, 0.0)).expand2(vec2(4.0, 8.0));
        // By its column rather than its text, which changes between Title and
        // Artist, so a heading worked from the keyboard keeps the focus.
        let response = ui.interact(head, ui.id().with(("table-header", column)), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                ui.is_enabled(),
                format!("Sort by {text}"),
            )
        });
        theme::focus_ring(ui, &response);
        let color = if active.is_some() {
            palette.accent
        } else if response.hovered() {
            palette.text
        } else {
            color
        };
        ui.painter().galley(top_left, galley, color);
        if let Some(sort) = active {
            // Drawn, not typed: an arrow glyph relies on the loaded fonts
            // and rendered as a hollow box on some machines.
            let center = pos2(top_left.x + size.x + 8.0, rect.center().y);
            let (wing, tip) = if sort.ascending {
                (2.8, -3.2)
            } else {
                (-2.8, 3.2)
            };
            ui.painter().add(egui::Shape::convex_polygon(
                vec![
                    center + vec2(-4.0, wing),
                    center + vec2(4.0, wing),
                    center + vec2(0.0, tip),
                ],
                color,
                egui::Stroke::NONE,
            ));
        }
        if response.clicked() {
            clicked = Some(column);
        }
    };
    let mut number_clicked = false;
    let mut x = rect.left() + 8.0;
    {
        let number = Rect::from_center_size(pos2(x + 22.0, rect.center().y), vec2(30.0, 22.0));
        // With no sort chosen the list already plays its own order, and
        // the # says so: lit, arrow pointing down the list.
        let natural = sort.is_none();
        let active = sort.filter(|sort| sort.column == SortColumn::Index);
        let response = ui.interact(number, ui.id().with("table-header-number"), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                ui.is_enabled(),
                "Sort by playlist order",
            )
        });
        theme::focus_ring(ui, &response);
        let number_color = if natural || active.is_some() {
            palette.accent
        } else if response.hovered() {
            palette.text
        } else {
            color
        };
        ui.painter().text(
            number.center(),
            egui::Align2::CENTER_CENTER,
            "#",
            font.clone(),
            number_color,
        );
        if let Some(ascending) = active
            .map(|sort| sort.ascending)
            .or(natural.then_some(true))
        {
            let center = pos2(number.center().x + 12.0, rect.center().y);
            let (wing, tip) = if ascending { (2.8, -3.2) } else { (-2.8, 3.2) };
            ui.painter().add(egui::Shape::convex_polygon(
                vec![
                    center + vec2(-4.0, wing),
                    center + vec2(4.0, wing),
                    center + vec2(0.0, tip),
                ],
                number_color,
                egui::Stroke::NONE,
            ));
        }
        if response.on_hover_text("Original order, reversed").clicked() {
            number_clicked = true;
        }
    }
    x += 44.0;
    if show_cover {
        x += 52.0;
    }
    // The Title heading also stands for the artist sort it leads to.
    let title = if sort.is_some_and(|sort| sort.column == SortColumn::Artist) {
        "ARTIST"
    } else {
        "TITLE"
    };
    heading(ui, x, title, SortColumn::Title);
    let medium = width > 560.0;
    let wide = width > 760.0;
    let album_width = if show_album && medium {
        (width * 0.28).clamp(140.0, 360.0)
    } else {
        0.0
    };
    let added_width = if show_added && wide { 120.0 } else { 0.0 };
    let extra_wide = width > 920.0;
    let added_by_width = if show_added_by && extra_wide {
        130.0
    } else {
        0.0
    };
    let right_fixed = 36.0 + 56.0 + 36.0 + 8.0;
    let mut cx = rect.right() - right_fixed - added_width - added_by_width - album_width;
    if album_width > 0.0 {
        heading(ui, cx, "ALBUM", SortColumn::Album);
        cx += album_width;
    }
    if added_by_width > 0.0 {
        heading(ui, cx, "ADDED BY", SortColumn::AddedBy);
        cx += added_by_width;
    }
    if added_width > 0.0 {
        heading(ui, cx, "DATE ADDED", SortColumn::Added);
    }
    if number_clicked {
        clicked = Some(SortColumn::Index);
    }
    let clock = Rect::from_center_size(
        pos2(rect.right() - 36.0 - 56.0 / 2.0 - 6.0, rect.center().y),
        Vec2::splat(15.0),
    );
    let duration_active = sort.is_some_and(|sort| sort.column == SortColumn::Duration);
    let response = ui.interact(
        clock.expand(8.0),
        ui.id().with("table-header-duration"),
        Sense::click(),
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            ui.is_enabled(),
            "Sort by duration",
        )
    });
    theme::focus_ring(ui, &response);
    let clock_color = if duration_active {
        palette.accent
    } else if response.hovered() {
        palette.text
    } else {
        color
    };
    Icon::Clock.image(clock_color, 15.0).paint_at(ui, clock);
    if let Some(sort) = sort.filter(|sort| sort.column == SortColumn::Duration) {
        let center = pos2(clock.right() + 9.0, rect.center().y);
        let (wing, tip) = if sort.ascending {
            (2.8, -3.2)
        } else {
            (-2.8, 3.2)
        };
        ui.painter().add(egui::Shape::convex_polygon(
            vec![
                center + vec2(-4.0, wing),
                center + vec2(4.0, wing),
                center + vec2(0.0, tip),
            ],
            clock_color,
            egui::Stroke::NONE,
        ));
    }
    if response.on_hover_text("Sort by duration").clicked() {
        clicked = Some(SortColumn::Duration);
    }
    ui.painter().hline(
        rect.x_range().shrink(8.0),
        rect.bottom() - 0.5,
        Stroke::new(1.0, palette.outline),
    );
    ui.add_space(6.0);
    clicked
}

/// The heading of one disc of an album, as tall as the song rows it stands
/// between: a disc where their numbers are, and `label` where their titles
/// start.
pub fn disc_heading(ui: &mut Ui, palette: &Palette, height: f32, label: &str) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let number = Rect::from_min_size(rect.min + vec2(8.0, 0.0), vec2(44.0, height));
    theme::paint_icon(ui, Icon::Disc, number, 16.0, palette.secondary);
    let mut child = ui.new_child(
        UiBuilder::new()
            .id_salt(("disc-heading", label))
            .max_rect(Rect::from_min_max(
                number.right_top(),
                rect.max - vec2(12.0, 0.0),
            ))
            .layout(Layout::left_to_right(Align::Center)),
    );
    let response = theme::text(&mut child, label, theme::semibold(14.0), palette.text);
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_role(egui::accesskit::Role::Heading);
    });
}

/// Lays out text limited to `max_rows` lines, ending with an ellipsis.
pub fn ellipsized(
    ui: &Ui,
    text: &str,
    font: egui::FontId,
    color: Color32,
    width: f32,
    max_rows: usize,
) -> std::sync::Arc<egui::Galley> {
    crate::bidi::layout(
        ui.painter(),
        text,
        font,
        color,
        width,
        max_rows,
        Some(crate::bidi::ELLIPSIS),
    )
}

pub struct CardResponse {
    /// Give attached menus an item-based ID: hovering a Play button can shift
    /// later cards' automatic response IDs.
    pub response: egui::Response,
    pub clicked: bool,
    pub play: bool,
}

/// Where a context's play control stands: `current` while the context is
/// the one loaded, playing or paused, and `playing` while it plays.
#[derive(Clone, Copy, Default)]
pub struct ContextControl {
    pub current: bool,
    pub playing: bool,
}

impl ContextControl {
    pub fn of(app: &App, uri: &str) -> Self {
        let current = app.playing_context_uri().as_deref() == Some(uri);
        Self {
            current,
            playing: current && app.believed_playing(),
        }
    }

    /// The current context pauses or resumes where it was; any other one
    /// starts from the top.
    pub fn press(self, app: &mut App, uri: &str) {
        if self.current {
            app.actions.push(Action::TogglePlay);
        } else {
            app.actions.push(Action::PlayContext {
                uri: uri.to_string(),
                offset_uri: None,
                offset_index: None,
            });
        }
    }
}

/// The cover a [`card`] shows: its shape and what its play control does.
#[derive(Clone, Copy, Default)]
pub struct CardCover {
    /// A circular cover, as an artist's portrait.
    pub circular: bool,
    /// Hover offers a play control; cards that only navigate leave it off.
    pub playable: bool,
    /// The card's context is the one playing, so the control pauses.
    pub playing: bool,
    /// Dragging picks the card up (see `carry_album`). A card that carries
    /// nothing leaves the drag to the shelf it is on, which scrolls.
    pub draggable: bool,
}

impl CardCover {
    /// A square cover that plays on hover.
    pub fn square(playing: bool) -> Self {
        Self {
            playable: true,
            playing,
            ..Self::default()
        }
    }

    /// An album's square cover, which can be dragged as well.
    pub fn album(playing: bool) -> Self {
        Self {
            draggable: true,
            ..Self::square(playing)
        }
    }

    /// A circular artist portrait that plays on hover.
    pub fn portrait(playing: bool) -> Self {
        Self {
            circular: true,
            ..Self::square(playing)
        }
    }
}

/// Fixed height of a [`card`] row for virtualised grids.
pub fn card_row_height(ui: &mut Ui) -> f32 {
    const PAD: f32 = 12.0;
    const TITLE_GAP: f32 = 10.0;
    const SUBTITLE_GAP: f32 = 2.0;
    const BOTTOM_PAD: f32 = 8.0;
    let image_size = CARD_ART;
    let title_font = theme::semibold(14.0);
    let subtitle_font = theme::regular(12.5);
    let (title_row, subtitle_row) = ui.fonts_mut(|fonts| {
        (
            fonts.row_height(&title_font),
            fonts.row_height(&subtitle_font),
        )
    });
    PAD + image_size + TITLE_GAP + title_row + SUBTITLE_GAP + 2.0 * subtitle_row + BOTTOM_PAD
}

/// A cover-and-title card for grids and shelves.
pub fn card(
    ui: &mut Ui,
    app: &mut App,
    image: Option<&str>,
    title: &str,
    subtitle: &str,
    cover: CardCover,
) -> CardResponse {
    let CardCover {
        circular,
        playable,
        playing,
        draggable,
    } = cover;
    let palette = app.palette;
    const PAD: f32 = 12.0;
    const TITLE_GAP: f32 = 10.0;
    const SUBTITLE_GAP: f32 = 2.0;
    const BOTTOM_PAD: f32 = 8.0;
    let image_size = CARD_ART;
    let text_width = image_size;
    let title_font = theme::semibold(14.0);
    let subtitle_font = theme::regular(12.5);
    // Every card reserves the title row and two subtitle rows, whatever its
    // own subtitle needs: a two-line subtitle then sits inside the hover
    // background, and a shelf that mixes one- and two-line subtitles keeps
    // its covers on one line instead of centring cards of different heights.
    let (title_row, subtitle_row) = ui.fonts_mut(|fonts| {
        (
            fonts.row_height(&title_font),
            fonts.row_height(&subtitle_font),
        )
    });
    let height =
        PAD + image_size + TITLE_GAP + title_row + SUBTITLE_GAP + 2.0 * subtitle_row + BOTTOM_PAD;
    let sense = if draggable {
        Sense::click_and_drag()
    } else {
        Sense::click()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(CARD_WIDTH, height), sense);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            ui.is_enabled(),
            format!("{title}, {subtitle}"),
        )
    });
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    let mut play = false;
    if ui.is_rect_visible(rect) {
        let hovered = ui.rect_contains_pointer(rect);
        if hovered {
            ui.painter().rect_filled(
                rect,
                CornerRadius::same(theme::RADIUS),
                palette
                    .surface_hover
                    .gamma_multiply(if palette.dark { 0.8 } else { 1.0 }),
            );
        }
        let image_rect = Rect::from_min_size(rect.min + vec2(PAD, PAD), Vec2::splat(image_size));
        let radius = if circular { image_size / 2.0 } else { 6.0 };
        paint_shadow(ui, &palette, image_rect, radius);
        paint_cover(
            ui,
            &palette,
            image,
            image_rect,
            radius,
            if circular { Icon::User } else { Icon::Music },
            Some(app.backend.art()),
        );
        let text_left = rect.left() + PAD;
        let title_galley = ellipsized(ui, title, title_font, palette.text, text_width, 1);
        let title_rect = Rect::from_min_size(
            pos2(text_left, image_rect.bottom() + TITLE_GAP),
            vec2(text_width, title_row),
        );
        let title_pos = match title_galley.job.halign {
            Align::RIGHT => pos2(title_rect.right(), title_rect.top()),
            Align::Center => pos2(title_rect.center().x, title_rect.top()),
            _ => title_rect.min,
        };
        ui.painter().galley(title_pos, title_galley, palette.text);
        let subtitle_galley = ellipsized(
            ui,
            subtitle,
            subtitle_font,
            palette.secondary,
            text_width,
            2,
        );
        let subtitle_rect = Rect::from_min_size(
            pos2(text_left, title_rect.bottom() + SUBTITLE_GAP),
            vec2(text_width, 2.0 * subtitle_row),
        );
        let subtitle_pos = match subtitle_galley.job.halign {
            Align::RIGHT => pos2(subtitle_rect.right(), subtitle_rect.top()),
            Align::Center => pos2(subtitle_rect.center().x, subtitle_rect.top()),
            _ => subtitle_rect.min,
        };
        ui.painter()
            .galley(subtitle_pos, subtitle_galley, palette.secondary);

        if playable && hovered {
            let button_rect = Rect::from_center_size(
                pos2(image_rect.right() - 26.0, image_rect.bottom() - 26.0),
                Vec2::splat(44.0),
            );
            let mut child = ui.new_child(
                UiBuilder::new()
                    .max_rect(button_rect)
                    .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
            );
            play = theme::circle_button(
                &mut child,
                if playing {
                    Icon::PauseFilled
                } else {
                    Icon::PlayFilled
                },
                44.0,
                palette.accent,
                palette.accent_hover,
                palette.on_accent,
                if playing { "Pause" } else { "Play" },
            )
            .clicked();
        }
    }
    crate::autoscroll::row(ui, &response);
    theme::focus_ring(ui, &response);
    CardResponse {
        clicked: response.clicked() && !play,
        response,
        play,
    }
}

/// The size of the round arrows over a shelf's edges.
const SHELF_ARROW: f32 = 32.0;
/// How far inside the shelf's edge an arrow sits.
const SHELF_ARROW_INSET: f32 = 8.0;

/// Whether the widget with the keyboard's focus shows inside `area` of `ui`.
fn keyboard_within(ui: &Ui, area: Rect) -> bool {
    // Reading a widget's response while the pointer presses elsewhere takes
    // the focus from it, even when it was given in this same frame.
    if ui.input(|input| input.pointer.any_pressed() || input.pointer.any_click()) {
        return false;
    }
    ui.memory(|memory| memory.focused())
        .and_then(|id| ui.ctx().read_response(id))
        .is_some_and(|focused| {
            let shown = focused.interact_rect.intersect(area);
            focused.layer_id == ui.layer_id() && shown.is_positive()
        })
}

/// A horizontal shelf of cards with a title.
///
/// It draws no scroll bar: while the pointer is over the cards, or the
/// keyboard is in them, a round arrow over each edge with more beyond it
/// glides the shelf a page that way. The cards also scroll when dragged, as
/// on a touch screen, and with a sideways wheel, a trackpad, or Shift and
/// the wheel.
pub fn shelf(
    ui: &mut Ui,
    palette: &Palette,
    id: &str,
    title: &str,
    add_contents: impl FnOnce(&mut Ui),
) {
    ui.add_space(8.0);
    theme::section_title(ui, palette, title);
    ui.add_space(4.0);
    let shelf_id = ui.make_persistent_id(("shelf", id));
    let page_key = shelf_id.with("page");
    let paged = ui.data_mut(|data| data.remove_temp::<f32>(page_key));
    // egui drags with any button, but the middle one is autoscroll's on
    // Windows and Linux, and the secondary one opens a card's menu. The frame
    // a button comes up in counts too: egui takes a flick from it.
    let other_button = ui.input(|input| {
        let pointer = &input.pointer;
        (pointer.any_down() || pointer.any_released())
            && !(pointer.primary_down() || pointer.primary_released())
    });
    let shelf = crate::autoscroll::show(
        ui,
        egui::ScrollArea::horizontal()
            .id_salt(id)
            .auto_shrink([false, true])
            .scroll_source(egui::scroll_area::ScrollSource {
                drag: if other_button {
                    egui::scroll_area::DragScroll::Never
                } else {
                    egui::scroll_area::DragScroll::Always
                },
                ..Default::default()
            })
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden),
        egui::Vec2b::new(true, false),
        |ui| {
            // An arrow's page glides like a jump within a list, in this
            // shelf alone.
            if let Some(delta) = paged {
                ui.scroll_with_delta(vec2(-delta, 0.0));
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = CARD_GAP / 2.0;
                add_contents(ui);
            });
        },
    );
    // The room left on the page may be more than a card needs, or next to
    // nothing at its foot; the arrows go by the cards themselves.
    let mut view = shelf.inner_rect;
    view.max.y = view.top() + shelf.content_size.y;
    let end = shelf.content_size.x - view.width();
    if end > 1.0 && (ui.rect_contains_pointer(view) || keyboard_within(ui, view)) {
        let offset = shelf.state.offset.x;
        let reach = SHELF_ARROW_INSET + SHELF_ARROW / 2.0;
        let arrows = [
            (
                Icon::ChevronLeft,
                "Scroll left",
                offset > 1.0,
                view.left() + reach,
                -view.width(),
            ),
            (
                Icon::ChevronRight,
                "Scroll right",
                offset < end - 1.0,
                view.right() - reach,
                view.width(),
            ),
        ];
        for (icon, label, more, x, delta) in arrows {
            if !more {
                continue;
            }
            let rect = Rect::from_center_size(pos2(x, view.center().y), Vec2::splat(SHELF_ARROW));
            let shadow = egui::epaint::Shadow {
                offset: [0, 2],
                blur: 8,
                spread: 0,
                color: palette.shadow,
            };
            let round = CornerRadius::same((SHELF_ARROW / 2.0) as u8);
            ui.painter().add(shadow.as_shape(rect, round));
            // Its own id keeps a press on one arrow when the other goes.
            let mut child = ui.new_child(
                UiBuilder::new()
                    .id(shelf_id.with(label))
                    .max_rect(rect)
                    .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
            );
            if theme::circle_button(
                &mut child,
                icon,
                SHELF_ARROW,
                palette.overlay,
                palette.surface_active,
                palette.text,
                label,
            )
            .clicked()
            {
                ui.data_mut(|data| data.insert_temp(page_key, delta));
                ui.request_repaint();
            }
        }
    }
    ui.add_space(12.0);
}

/// A wrapping grid of cards.
pub fn grid(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui)) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(CARD_GAP / 2.0, CARD_GAP);
        add_contents(ui);
    });
}

/// The colour of a skeleton's shapes: the surface a loaded row or card
/// draws on, so the page keeps its look while it loads.
fn skeleton_fill(palette: &Palette) -> egui::Color32 {
    palette
        .surface_hover
        .gamma_multiply(if palette.dark { 0.9 } else { 1.0 })
}

/// How wide a skeleton's text bar is, as a share of its room: varied by
/// row so the placeholder reads as a list rather than a grid.
fn skeleton_share(index: usize, line: usize) -> f32 {
    const SHARES: [f32; 5] = [0.62, 0.48, 0.71, 0.55, 0.4];
    SHARES[(index * 2 + line) % SHARES.len()] * if line == 0 { 1.0 } else { 0.7 }
}

/// Placeholder rows shaped like the songs a page is loading, in place of a
/// spinner: a cover and two lines each. They are drawn once and do not
/// move, so loading asks for no frames. Screen readers hear Loading….
pub fn skeleton_rows(ui: &mut Ui, palette: &Palette, count: usize) {
    let fill = skeleton_fill(palette);
    let (rect, response) = ui.allocate_exact_size(
        vec2(ui.available_width(), theme::ROW_HEIGHT * count as f32),
        Sense::hover(),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, "Loading…"));
    if !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter_at(rect);
    for index in 0..count {
        let top = rect.top() + theme::ROW_HEIGHT * index as f32;
        let cover = Rect::from_min_size(
            pos2(rect.left() + 12.0, top + (theme::ROW_HEIGHT - 40.0) / 2.0),
            Vec2::splat(40.0),
        );
        painter.rect_filled(cover, CornerRadius::same(4), fill);
        let room = (rect.right() - cover.right() - 32.0).clamp(0.0, 420.0);
        for (line, (y, height)) in [(top + 18.0, 10.0), (top + 34.0, 8.0)]
            .into_iter()
            .enumerate()
        {
            let bar = Rect::from_min_size(
                pos2(cover.right() + 14.0, y),
                vec2(room * skeleton_share(index, line), height),
            );
            painter.rect_filled(bar, CornerRadius::same(4), fill);
        }
    }
}

/// Placeholder cards for a shelf or grid that is loading, the size of the
/// cards it will show, round for artists. Like [`skeleton_rows`], they do
/// not move, and screen readers hear Loading… once.
pub fn skeleton_cards(ui: &mut Ui, palette: &Palette, count: usize, round: bool) {
    let height = card_row_height(ui);
    skeleton_cards_sized(ui, palette, count, round, height);
}

/// Fills a previous card grid's height with placeholders. Each row is at
/// least as tall as a loaded card row and shares any extra room, such as
/// the old Load more button's, across the rows.
pub fn skeleton_cards_filling(
    ui: &mut Ui,
    palette: &Palette,
    count: usize,
    round: bool,
    min_height: f32,
) {
    let spacing = CARD_GAP / 2.0;
    let columns = ((ui.available_width() + spacing) / (CARD_WIDTH + spacing))
        .floor()
        .max(1.0) as usize;
    let rows = count.max(1).div_ceil(columns);
    let height = ((min_height - CARD_GAP * rows.saturating_sub(1) as f32) / rows as f32)
        .max(card_row_height(ui));
    skeleton_cards_sized(ui, palette, count, round, height);
}

/// Placeholder cards at a chosen row height.
fn skeleton_cards_sized(ui: &mut Ui, palette: &Palette, count: usize, round: bool, height: f32) {
    const PAD: f32 = 12.0;
    let fill = skeleton_fill(palette);
    let art_size = CARD_WIDTH - 2.0 * PAD;
    for index in 0..count {
        let (rect, response) = ui.allocate_exact_size(vec2(CARD_WIDTH, height), Sense::hover());
        if index == 0 {
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Label, true, "Loading…")
            });
        }
        if !ui.is_rect_visible(rect) {
            continue;
        }
        let painter = ui.painter();
        let art = Rect::from_min_size(rect.min + vec2(PAD, PAD), Vec2::splat(art_size));
        let radius = if round { art_size / 2.0 } else { 6.0 };
        painter.rect_filled(art, CornerRadius::same(radius as u8), fill);
        let title = Rect::from_min_size(
            pos2(art.left(), art.bottom() + 12.0),
            vec2(art_size * skeleton_share(index, 0), 12.0),
        );
        painter.rect_filled(title, CornerRadius::same(4), fill);
        let subtitle = Rect::from_min_size(
            pos2(art.left(), title.bottom() + 8.0),
            vec2(art_size * skeleton_share(index, 1), 9.0),
        );
        painter.rect_filled(subtitle, CornerRadius::same(4), fill);
    }
}

pub fn loading_row(ui: &mut Ui, palette: &Palette) {
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        theme::spinner(ui, 18.0, palette.accent);
        theme::subtle(ui, palette, "Loading…");
    });
}

pub fn error_row(ui: &mut Ui, app: &mut App, message: &str, retry: Option<Page>) {
    let palette = app.palette;
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        theme::icon(ui, Icon::CircleAlert, 16.0, palette.danger);
        theme::text(ui, message, theme::regular(13.0), palette.secondary);
        if let Some(page) = retry
            && theme::soft_button(ui, &palette, Some(Icon::Refresh), "Retry", false).clicked()
        {
            app.actions.push(Action::Reload(page));
        }
    });
}

pub fn empty_state(ui: &mut Ui, palette: &Palette, icon: Icon, title: &str, body: &str) {
    ui.add_space(48.0);
    ui.vertical_centered(|ui| {
        theme::icon(ui, icon, 40.0, palette.dim);
        ui.add_space(8.0);
        theme::text(ui, title, theme::semibold(16.0), palette.text);
        ui.add_space(2.0);
        theme::text(ui, body, theme::regular(13.5), palette.secondary);
    });
}

pub enum SliderEvent {
    None,
    Dragging(f32),
    Committed(f32),
}

/// Whole notches the wheel turned over `response` since last asked, up
/// being positive. A mouse's detent is one event, however many lines the
/// system multiplies it into (Windows says three by default, #103); a
/// free-spinning wheel's fractional lines and a trackpad's points add up
/// to the same steps, fifty points to a notch.
pub fn wheel_notches(ui: &Ui, response: &egui::Response) -> i32 {
    const NOTCH: f32 = 50.0;
    if !response.hovered() {
        return 0;
    }
    let (lines, points) = ui.input(|input| {
        let mut lines = 0.0f32;
        let mut points = 0.0f32;
        for event in &input.events {
            if let egui::Event::MouseWheel { unit, delta, .. } = event {
                match unit {
                    egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => {
                        lines += if delta.y.abs() >= 1.0 {
                            delta.y.signum()
                        } else {
                            delta.y
                        };
                    }
                    egui::MouseWheelUnit::Point => points += delta.y,
                }
            }
        }
        (lines, points)
    });
    let id = response.id.with("wheel");
    let total = ui.data(|data| data.get_temp::<f32>(id)).unwrap_or(0.0) + points + lines * NOTCH;
    let notches = (total / NOTCH).trunc();
    ui.data_mut(|data| data.insert_temp(id, total - notches * NOTCH));
    notches as i32
}

/// A thin horizontal slider whose handle appears on hover, for seeking and
/// volume. `value` is 0..=1.
pub fn thin_slider(
    ui: &mut Ui,
    palette: &Palette,
    id: egui::Id,
    label: &str,
    value: f32,
    width: f32,
    wheel_step: Option<f32>,
) -> SliderEvent {
    let (_, rect) = ui.allocate_space(vec2(width, 16.0));
    let response = ui.interact(rect, id, Sense::click_and_drag());
    let dragging_value = ui.data(|data| data.get_temp::<f32>(id));
    let pointer_value = response
        .interact_pointer_pos()
        .map(|pos| ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0));
    let mut event = SliderEvent::None;
    // Preview on press, before egui's click-or-drag movement threshold.
    if (response.is_pointer_button_down_on() || response.drag_started() || response.dragged())
        && let Some(v) = pointer_value
    {
        ui.data_mut(|data| data.insert_temp(id, v));
        event = SliderEvent::Dragging(v);
    }
    if response.drag_stopped() {
        let v = dragging_value.or(pointer_value).unwrap_or(value);
        ui.data_mut(|data| data.remove::<f32>(id));
        event = SliderEvent::Committed(v);
    } else if response.clicked()
        && let Some(v) = pointer_value
    {
        ui.data_mut(|data| data.remove::<f32>(id));
        event = SliderEvent::Committed(v);
    }
    if let Some(step) = wheel_step {
        let notches = wheel_notches(ui, &response);
        if notches != 0 {
            event = SliderEvent::Committed((value + step * notches as f32).clamp(0.0, 1.0));
        }
    }
    let step = wheel_step.unwrap_or(0.01);
    let focused = response.has_focus();
    if focused {
        ui.memory_mut(|memory| {
            memory.set_focus_lock_filter(
                response.id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    ..Default::default()
                },
            )
        });
    }
    if response.enabled() {
        ui.input(|input| {
            use egui::accesskit::{Action, ActionData};
            let mut change = input.num_accesskit_action_requests(response.id, Action::Increment)
                as i32
                - input.num_accesskit_action_requests(response.id, Action::Decrement) as i32;
            if focused {
                change += input.num_presses(egui::Key::ArrowRight) as i32
                    - input.num_presses(egui::Key::ArrowLeft) as i32;
            }
            if change != 0 {
                event = SliderEvent::Committed((value + change as f32 * step).clamp(0.0, 1.0));
            }
            for request in input.accesskit_action_requests(response.id, Action::SetValue) {
                if let Some(ActionData::NumericValue(value)) = request.data
                    && value.is_finite()
                {
                    event = SliderEvent::Committed((value / 100.0).clamp(0.0, 1.0) as f32);
                }
            }
        });
    }
    let shown = match &event {
        SliderEvent::Dragging(v) => *v,
        SliderEvent::Committed(v) => *v,
        SliderEvent::None => dragging_value.unwrap_or(value),
    };
    response
        .widget_info(|| egui::WidgetInfo::slider(ui.is_enabled(), f64::from(shown) * 100.0, label));
    ui.ctx().accesskit_node_builder(response.id, |node| {
        use egui::accesskit::Action;
        node.set_min_numeric_value(0.0);
        node.set_max_numeric_value(100.0);
        node.set_numeric_value_step(f64::from(step) * 100.0);
        node.add_action(Action::SetValue);
        if shown > 0.0 {
            node.add_action(Action::Decrement);
        }
        if shown < 1.0 {
            node.add_action(Action::Increment);
        }
    });
    if ui.is_rect_visible(rect) {
        let active = response.hovered()
            || response.has_focus()
            || response.dragged()
            || dragging_value.is_some();
        let bar = Rect::from_center_size(rect.center(), vec2(rect.width(), 4.0));
        let track_color = if palette.dark {
            Color32::from_white_alpha(50)
        } else {
            Color32::from_black_alpha(40)
        };
        ui.painter().rect_filled(bar, 2.0, track_color);
        let filled = Rect::from_min_max(
            bar.min,
            pos2(bar.left() + bar.width() * shown.clamp(0.0, 1.0), bar.max.y),
        );
        let fill = if active { palette.accent } else { palette.text };
        ui.painter().rect_filled(filled, 2.0, fill);
        if active {
            ui.painter()
                .circle_filled(pos2(filled.right(), bar.center().y), 6.0, palette.text);
        }
    }
    event
}

/// A tab-like chip row: returns the newly selected index, if any.
pub fn chips<T: PartialEq + Copy>(
    ui: &mut Ui,
    palette: &Palette,
    options: &[(T, &str)],
    current: T,
) -> Option<T> {
    let mut selected = None;
    let id = ui.next_auto_id();
    chip_row(ui, id, palette.window, |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for (value, label) in options {
            let chip = theme::soft_button(ui, palette, None, label, *value == current);
            if chip.clicked() {
                chip.scroll_to_me(None);
                selected = Some(*value);
            }
        }
    });
    selected
}

/// How wide the fade over a chip row's clipped edge is.
const CHIP_FADE: f32 = 24.0;

/// One row of chips that scrolls when it overflows. It draws no scroll bar,
/// which has no room of its own and would lie over the chips: the clipped
/// chip and a fade into `fill` say there is more. A plain mouse wheel scrolls
/// the row, since most mice have no sideways wheel.
pub fn chip_row(
    ui: &mut Ui,
    id: egui::Id,
    fill: egui::Color32,
    add_contents: impl FnOnce(&mut Ui),
) {
    let row = ui
        .scope(|ui| {
            ui.style_mut().always_scroll_the_only_direction = true;
            egui::ScrollArea::horizontal()
                .id_salt(id)
                .animated(false)
                .auto_shrink([false, true])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    ui.horizontal(add_contents);
                })
        })
        .inner;
    let rect = row.inner_rect;
    let hidden = row.content_size.x - row.state.offset.x - rect.width();
    if hidden > 0.5 {
        let fade = Rect::from_min_max(pos2(rect.right() - CHIP_FADE, rect.top()), rect.max);
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(fade.left_top(), egui::Color32::TRANSPARENT);
        mesh.colored_vertex(fade.right_top(), fill);
        mesh.colored_vertex(fade.right_bottom(), fill);
        mesh.colored_vertex(fade.left_bottom(), egui::Color32::TRANSPARENT);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        ui.painter().add(egui::Shape::mesh(mesh));
    }
}

/// A text input with the native clipboard actions and a selection-aware menu.
pub fn text_edit(ui: &mut Ui, edit: egui::TextEdit<'_>) -> egui::Response {
    text_edit_with_menu(ui, edit, true)
}

/// A password input: its menu pastes and selects, but never cuts or copies,
/// since egui keeps a password off the clipboard and Cut would only delete.
pub fn secret_text_edit(ui: &mut Ui, edit: egui::TextEdit<'_>) -> egui::Response {
    text_edit_with_menu(ui, edit.password(true), false)
}

fn text_edit_with_menu(ui: &mut Ui, edit: egui::TextEdit<'_>, copies: bool) -> egui::Response {
    let mut output = edit.show(ui);
    let response = &output.response;
    let selection_id = response.id.with("edit-menu-selection");
    // egui moves the caret on any mouse-button press and clears a selection
    // when a popup takes focus. Keep the field's previous selection while its
    // edit menu is opening or open.
    let keep_selection = response.context_menu_opened()
        || response.secondary_clicked()
        || (response.contains_pointer()
            && ui.input(|input| input.pointer.button_pressed(egui::PointerButton::Secondary)));
    if keep_selection {
        if let Some(range) = ui.data(|data| data.get_temp::<egui::text::CCursorRange>(selection_id))
        {
            output.state.cursor.set_char_range(Some(range));
            output.state.clone().store(ui.ctx(), response.id);
        }
    } else if let Some(range) = output.state.cursor.char_range() {
        ui.data_mut(|data| data.insert_temp(selection_id, range));
    }
    let selected = output
        .state
        .cursor
        .char_range()
        .is_some_and(|range| !range.is_empty());
    response.context_menu(|ui| {
        let commands = [
            ("Cut", selected, egui::ViewportCommand::RequestCut),
            ("Copy", selected, egui::ViewportCommand::RequestCopy),
            ("Paste", true, egui::ViewportCommand::RequestPaste),
        ];
        for (label, enabled, command) in commands {
            if !copies && label != "Paste" {
                continue;
            }
            if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                // Menu clicks take focus. Restore this field before the native
                // integration delivers the clipboard event on the next frame.
                response.request_focus();
                ui.ctx().send_viewport_cmd(command);
                ui.close();
            }
        }
        ui.separator();
        if ui.button("Select all").clicked() {
            let end = output.galley.job.text.chars().count();
            output
                .state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(0),
                    egui::text::CCursor::new(end),
                )));
            output.state.clone().store(ui.ctx(), response.id);
            response.request_focus();
            ui.close();
        }
    });
    output.response.response
}

/// A text field with a leading search icon.
pub fn search_field(
    ui: &mut Ui,
    palette: &Palette,
    id: egui::Id,
    text: &mut String,
    hint: &str,
    width: f32,
) -> egui::Response {
    let height = 34.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let has_focus = ui.memory(|memory| memory.has_focus(id));
    let fill = if has_focus {
        palette.surface_hover
    } else {
        palette.surface
    };
    ui.painter().rect_filled(rect, height / 2.0, fill);
    if has_focus {
        ui.painter().rect_stroke(
            rect,
            height / 2.0,
            Stroke::new(1.5, palette.text.gamma_multiply(0.6)),
            egui::StrokeKind::Inside,
        );
    }
    let icon_rect =
        Rect::from_center_size(pos2(rect.left() + 18.0, rect.center().y), Vec2::splat(16.0));
    Icon::Search
        .image(palette.secondary, 16.0)
        .paint_at(ui, icon_rect);
    let field_rect = Rect::from_min_max(
        pos2(rect.left() + 34.0, rect.top() + 1.0),
        pos2(rect.right() - 30.0, rect.bottom() - 1.0),
    );
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(field_rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    // A right-to-left query is shown in reading order. The caret keeps
    // egui's own idea of where it is: at the end of what was typed.
    let text_color = palette.text;
    let mut layouter = |ui: &egui::Ui, buffer: &dyn egui::TextBuffer, _wrap_width: f32| {
        let shown = crate::bidi::display_text(buffer.as_str()).into_owned();
        ui.painter()
            .layout_job(egui::text::LayoutJob::simple_singleline(
                shown,
                theme::regular(14.0),
                text_color,
            ))
    };
    let response = text_edit(
        &mut child,
        egui::TextEdit::singleline(text)
            .id(id)
            .hint_text(egui::RichText::new(hint).color(palette.dim))
            .font(theme::regular(14.0))
            .text_color(palette.text)
            .frame(egui::Frame::NONE)
            .desired_width(field_rect.width())
            .vertical_align(Align::Center)
            .layouter(&mut layouter),
    );
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(hint));
    if !text.is_empty() {
        // The box must fit what `theme::icon_button` allocates around the
        // glyph; a smaller child makes egui clamp its centered layout to
        // the child's top edge, dropping the glyph below the midline.
        let clear_size = 15.0;
        let clear_rect = Rect::from_center_size(
            pos2(rect.right() - 17.0, rect.center().y),
            Vec2::splat(clear_size + theme::ICON_BUTTON_PAD),
        );
        let mut clear = ui.new_child(
            UiBuilder::new()
                .max_rect(clear_rect)
                .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
        );
        if theme::icon_button(
            &mut clear,
            Icon::X,
            clear_size,
            palette.secondary,
            palette.text,
            "Clear",
        )
        .clicked()
        {
            text.clear();
            ui.memory_mut(|memory| memory.request_focus(id));
        }
    }
    response
}

/// A toggle drawn as a switch.
pub fn switch(ui: &mut Ui, palette: &Palette, label: &str, on: &mut bool) -> egui::Response {
    let size = vec2(40.0, 22.0);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let t = ui.ctx().animate_bool(response.id, *on);
        let fill = egui::lerp(
            egui::Rgba::from(palette.surface_active)..=egui::Rgba::from(palette.accent),
            t,
        );
        ui.painter()
            .rect_filled(rect, rect.height() / 2.0, Color32::from(fill));
        let knob_x = egui::lerp(rect.left() + 11.0..=rect.right() - 11.0, t);
        ui.painter()
            .circle_filled(pos2(knob_x, rect.center().y), 8.0, Color32::WHITE);
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), *on, label)
    });
    theme::focus_ring(ui, &response);
    response
}

/// The width a settings row keeps for its control: switches, fields and
/// buttons fit in it.
const SETTING_CONTROL_WIDTH: f32 = 260.0;

/// The narrowest a settings row's text may get beside its control before
/// the control moves below it.
const SETTING_TEXT_MIN_WIDTH: f32 = 140.0;

/// A labelled row in a settings section.
pub fn setting_row(
    ui: &mut Ui,
    palette: &Palette,
    label: &str,
    description: &str,
    control: impl FnOnce(&mut Ui),
) {
    setting_row_sized(ui, palette, label, description, 0.0, control);
}

/// A settings row whose control needs `control_width` points, such as a
/// row of choices. Its text wraps before a control wider than usual, and
/// in a window too narrow for both, any control goes on its own line below
/// the text. The width comes from the caller, not from the last frame, so
/// the layout never has to settle.
pub fn setting_row_sized(
    ui: &mut Ui,
    palette: &Palette,
    label: &str,
    description: &str,
    control_width: f32,
    control: impl FnOnce(&mut Ui),
) {
    let reserved = (control_width + 16.0).max(SETTING_CONTROL_WIDTH);
    let text = |ui: &mut Ui| {
        theme::text(ui, label, theme::medium(14.0), palette.text);
        if !description.is_empty() {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(description)
                        .font(theme::regular(12.5))
                        .color(palette.secondary),
                )
                .wrap(),
            );
        }
    };
    if ui.available_width() - reserved < SETTING_TEXT_MIN_WIDTH {
        ui.vertical(|ui| {
            text(ui);
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), control);
            });
        });
    } else {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                // A frame can arrive before the window has its size (a
                // fullscreen request on Wayland answers a frame late), so
                // never go negative.
                ui.set_width((ui.available_width() - reserved).max(0.0));
                text(ui);
            });
            ui.with_layout(Layout::right_to_left(Align::Center), control);
        });
    }
    ui.add_space(10.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The last song's cover stands in for the next one's only right after
    /// the change: not for a song without art, not after a gap, and not for
    /// good when the new cover cannot be had.
    #[test]
    fn the_last_songs_cover_stands_in_only_for_a_moment() {
        let shown = ShownCover {
            url: std::sync::Arc::from("sonic:art:64:a"),
            seen: 10.0,
        };
        let next = Some("sonic:art:64:c");
        assert_eq!(
            stand_in(Some(&shown), next, 10.5).as_deref(),
            Some("sonic:art:64:a")
        );
        assert_eq!(
            stand_in(Some(&shown), None, 10.5),
            None,
            "a song without art"
        );
        assert_eq!(stand_in(Some(&shown), Some("sonic:art:64:a"), 10.5), None);
        assert_eq!(
            stand_in(Some(&shown), next, 10.0 + PLAYING_COVER_HOLD),
            None,
            "too late"
        );
        assert_eq!(stand_in(None, next, 10.5), None);
    }

    /// Covers are fetched two screens past the rows on screen each way,
    /// nearest first, and never for a row wholly on screen or past the list.
    #[test]
    fn covers_ahead_reach_two_screens_each_way_nearest_first() {
        let clip = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 100.0));
        // Scrolled 50 rows of 10 points down a list of 100.
        let rows_at = |shift: f32| {
            let clip = clip.translate(vec2(0.0, shift));
            laid_out_rows(clip, -500.0, 100, 10.0)
        };
        assert_eq!(rows_at(0.0), (49, 61));
        let (first, last) = whole_rows(clip, -500.0, 100, 10.0);
        assert_eq!((first, last), (50, 60));
        let reach = clip.height() * COVERS_AHEAD;
        let (above, below) = (rows_at(-reach).0, rows_at(reach).1);
        assert_eq!((above, below), (29, 81));
        let ahead: Vec<usize> = rows_ahead(first, last, above, below).collect();
        assert_eq!(ahead.len(), 42);
        assert_eq!(&ahead[..2], &[49, 60], "the nearest first");
        assert_eq!(&ahead[40..], &[29, 80], "the farthest last");
        assert!(ahead.iter().all(|row| !(first..last).contains(row)));
        // At the top of the list only the rows below are fetched.
        let ahead: Vec<usize> = rows_ahead(0, 10, 0, 31).collect();
        assert_eq!(ahead, (10..31).collect::<Vec<_>>());
        // A list shorter than the screen fetches nothing more.
        assert_eq!(rows_ahead(0, 5, 0, 5).count(), 0);
    }

    /// Covers are fetched ahead once those of the rows wholly on screen have
    /// arrived. The list paints, and so asks for, the cover of each of those
    /// rows, but not of a row whose cover is off screen: the one
    /// `virtual_rows` lays out on either side for Tab, or one only partly on
    /// screen. Waiting on those would wait forever.
    #[test]
    fn covers_ahead_wait_only_for_covers_the_list_asks_for() {
        let clip = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 100.0));
        // Scrolled 50.5 rows of 10 points down a list of 100, so rows 50
        // and 60 are half on screen and 49 and 61 wholly off it.
        let start_y = -505.0;
        assert_eq!(laid_out_rows(clip, start_y, 100, 10.0), (49, 62));
        let (first, last) = whole_rows(clip, start_y, 100, 10.0);
        assert_eq!((first, last), (51, 60));
        for row in first..last {
            let top = start_y + row as f32 * 10.0;
            assert!(
                clip.top() <= top && top + 10.0 <= clip.bottom(),
                "row {row}"
            );
        }
        let ahead: Vec<usize> = rows_ahead(first, last, 29, 82).collect();
        assert_eq!(&ahead[..4], &[50, 60, 49, 61], "the nearest first");
        // A list shorter than a row waits for nothing, and fetches every
        // row within reach.
        let sliver = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 5.0));
        let (first, last) = whole_rows(sliver, -502.0, 100, 10.0);
        assert_eq!(first, last);
        let mut ahead: Vec<usize> = rows_ahead(first, last, 48, 53).collect();
        ahead.sort_unstable();
        assert_eq!(ahead, (48..53).collect::<Vec<_>>());
    }

    /// A small server is never asked for a long line of covers nobody sees
    /// yet: only the nearest few are on their way at once, an album's cover
    /// counting once however many of its songs are ahead, and those that
    /// have arrived make room for the next.
    #[test]
    fn only_a_few_covers_ahead_are_on_their_way_at_once() {
        let urls: Vec<String> = (0..40).map(|n| format!("cover{n}")).collect();
        // Two songs to an album.
        let ahead = || urls.iter().flat_map(|url| [url.as_str(), url.as_str()]);
        assert_eq!(
            covers_to_ask_for(ahead(), |_| false),
            &urls[..AHEAD_AT_ONCE]
        );
        let arrived = |url: &str| urls[..5].iter().any(|arrived| arrived == url);
        assert_eq!(
            covers_to_ask_for(ahead(), arrived),
            &urls[..5 + AHEAD_AT_ONCE]
        );
        assert_eq!(covers_to_ask_for(ahead(), |_| true), urls);
    }

    /// The covers fetched ahead of a card grid are counted in its own
    /// columns.
    #[test]
    fn card_grids_fetch_covers_by_their_own_columns() {
        assert_eq!(grid_columns(100.0), 1);
        assert_eq!(grid_columns(CARD_WIDTH * 2.0 + CARD_GAP / 2.0), 2);
        assert_eq!(grid_columns(CARD_WIDTH * 2.0 + CARD_GAP / 2.0 - 1.0), 1);
        let (mut tops, mut width) = (Vec::new(), 0.0);
        let size = vec2(800.0, 400.0);
        run(
            size,
            Rect::from_min_size(pos2(0.0, 0.0), size),
            Vec::new(),
            |ui| {
                width = ui.available_width();
                virtual_wrapped_cards(ui, 40, 180.0, |ui, _| tops.push(ui.min_rect().top()));
            },
        );
        let first_row = tops.iter().take_while(|top| (**top - tops[0]).abs() < 0.5);
        assert_eq!(first_row.count(), grid_columns(width));
        assert!(grid_columns(width) > 1);
    }

    /// Covers are painted below their pixel size while a larger copy
    /// stands in, so they are sampled through mipmaps: without them the
    /// edges stair-step and fine detail turns to grain.
    #[test]
    fn covers_are_uploaded_with_mipmaps() {
        let ctx = egui::Context::default();
        egui_extras::install_image_loaders(&ctx);
        let mut encoded = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(64, 64, image::Rgb([20, 30, 40]))
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        let uri = "bytes://mipmapped-cover.png";
        ctx.include_bytes(uri, encoded.into_inner());
        let palette = theme::Palette::dark();
        let started = std::time::Instant::now();
        while !ctx
            .tex_manager()
            .read()
            .allocated()
            .any(|(_, meta)| meta.name == uri)
        {
            assert!(
                started.elapsed() < std::time::Duration::from_secs(10),
                "the cover never loaded"
            );
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(148.0, 148.0));
                paint_cover(ui, &palette, Some(uri), rect, 6.0, Icon::Music, None);
            });
            output.textures_delta.clear();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let manager = ctx.tex_manager();
        let manager = manager.read();
        let (_, meta) = manager
            .allocated()
            .find(|(_, meta)| meta.name == uri)
            .unwrap();
        assert_eq!(meta.options, crate::images::COVER_TEXTURE);
        assert_eq!(meta.options.mipmap_mode, Some(egui::TextureFilter::Linear));
    }

    /// The playing song's artwork follows the display: the small rendition
    /// while the cover is small enough to hide its compression, the large
    /// one once it is not, and whichever there is when there is one.
    #[test]
    fn the_playing_art_is_the_large_rendition_once_the_small_one_is_short() {
        let ctx = egui::Context::default();
        let frame = |pixels_per_point: f32, pick: &mut dyn FnMut(&Ui)| {
            ctx.set_pixels_per_point(pixels_per_point);
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| pick(ui));
            output.textures_delta.clear();
        };
        let mut chosen = Vec::new();
        for (pixels_per_point, points) in [(1.0, 24.0), (1.0, 56.0), (2.0, 24.0)] {
            frame(pixels_per_point, &mut |ui| {
                chosen.push(playing_art(ui, Some("small"), Some("large"), points));
            });
        }
        assert_eq!(chosen, [Some("small"), Some("large"), Some("large")]);
        frame(1.0, &mut |ui| {
            assert_eq!(playing_art(ui, None, Some("large"), 24.0), Some("large"));
            assert_eq!(playing_art(ui, Some("small"), None, 400.0), Some("small"));
        });
    }

    fn named(uri: &str, name: &str) -> PlayableItem {
        PlayableItem::Track(crate::api::models::Track {
            uri: uri.into(),
            name: name.into(),
            ..Default::default()
        })
    }

    /// The clear button sits on the search pill's midline. The button
    /// allocates its glyph plus [`theme::ICON_BUTTON_PAD`] on every side,
    /// so the box handed to it must be that wide: in a tighter one egui
    /// clamps the centered layout to the box's top edge and the glyph
    /// lands below the midline.
    #[test]
    fn the_clear_button_sits_on_the_search_pill_midline() {
        use egui::accesskit::Role;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        theme::install(&ctx);
        let mut text = "michael".to_string();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(600.0, 400.0))),
                ..Default::default()
            },
            |ui| {
                search_field(
                    ui,
                    &Palette::dark(),
                    egui::Id::new("clear-midline"),
                    &mut text,
                    "Search",
                    300.0,
                );
            },
        );
        output.textures_delta.clear();
        let tree = output
            .platform_output
            .accesskit_update
            .expect("screen-reader tree");
        let midline = |label: &str, role: Role| {
            let bounds = tree
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some(label) && node.role() == role)
                .unwrap_or_else(|| panic!("missing {label:?} {role:?}"))
                .1
                .bounds()
                .expect("bounds");
            (bounds.y0 + bounds.y1) / 2.0
        };
        let field = midline("Search", Role::TextInput);
        let clear = midline("Clear", Role::Button);
        assert!(
            (field - clear).abs() < 0.6,
            "the clear button must sit on the search pill's midline: got {clear}, expected {field}"
        );
    }

    #[test]
    fn dragging_a_picked_row_carries_the_whole_selection() {
        let first = named("sonic:track:first", "First");
        let second = named("sonic:track:second", "Second");
        let picked = [first.clone(), second.clone()];
        let uris = |items: Vec<PlayableItem>| -> Vec<String> {
            items.iter().map(|item| item.uri().to_string()).collect()
        };
        assert_eq!(
            uris(dragged_items(&second, true, &picked)),
            ["sonic:track:first", "sonic:track:second"],
            "every selected row, in table order"
        );
        assert_eq!(
            uris(dragged_items(&second, false, &picked)),
            ["sonic:track:second"],
            "an unpicked row goes alone"
        );
    }

    #[test]
    fn dragging_several_songs_names_the_first_and_counts_the_rest() {
        let mut track = DragTrack::song(&named("sonic:track:a", "Kora Panna"), None);
        assert_eq!(drag_label(&track), "Kora Panna");
        track.items.push(named("sonic:track:b", "Fitraten"));
        track.items.push(named("sonic:track:c", "Third"));
        assert_eq!(drag_label(&track), "Kora Panna + 2 more");
    }

    /// The time left counts the second that has begun, as a kitchen timer
    /// does, and is drawn again when it reads differently.
    #[test]
    fn a_countdown_shows_the_second_that_has_begun() {
        for (left, shown, wait) in [
            (3_600_000, "1:00:00", 1_000),
            (300_000, "5:00", 1_000),
            (299_999, "5:00", 999),
            (299_000, "4:59", 1_000),
            (250, "0:01", 250),
            (0, "0:00", 0),
        ] {
            let expected = (shown.to_owned(), Duration::from_millis(wait));
            assert_eq!(countdown(Duration::from_millis(left)), expected);
        }
    }

    #[test]
    fn menu_submenu_registers_focus_and_opens_from_keyboard() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let palette = Palette::dark();
        let mut child_rendered = false;
        let mut target_id = None;

        // Frame 1: secondary click to open context menu
        let input1 = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 400.0))),
            events: vec![egui::Event::PointerButton {
                pos: pos2(50.0, 50.0),
                button: egui::PointerButton::Secondary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let mut output1 = ctx.run_ui(input1, |ui| {
            let res = ui.allocate_response(vec2(100.0, 100.0), Sense::click());
            egui::Popup::menu(&res).open(true).show(|ui| {
                let prev_id = ui.next_auto_id();
                target_id = Some(prev_id);
                menu_submenu(ui, &palette, None, "Submenu", |ui| {
                    child_rendered = true;
                    ui.label("Child content");
                });
            });
        });
        output1.textures_delta.clear();

        let target_id = target_id.expect("context menu must be opened and render submenu button");
        assert!(!child_rendered, "submenu child must be closed initially");

        // Request keyboard focus onto the submenu button
        ctx.memory_mut(|mem| mem.request_focus(target_id));

        // Frame 2: trigger activation via Space key
        let input2 = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 400.0))),
            events: vec![egui::Event::Key {
                key: egui::Key::Space,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let mut output2 = ctx.run_ui(input2, |ui| {
            let res = ui.allocate_response(vec2(100.0, 100.0), Sense::click());
            egui::Popup::menu(&res).open(true).show(|ui| {
                menu_submenu(ui, &palette, None, "Submenu", |ui| {
                    child_rendered = true;
                    ui.label("Child content");
                });
            });
        });
        output2.textures_delta.clear();

        assert!(
            child_rendered,
            "menu_submenu must open child contents when Space is pressed while focused"
        );

        // Frame 3: toggle closed with Space, then reopen with Enter
        let input3 = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 400.0))),
            events: vec![egui::Event::Key {
                key: egui::Key::Space,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        child_rendered = false;
        let mut output3 = ctx.run_ui(input3, |ui| {
            let res = ui.allocate_response(vec2(100.0, 100.0), Sense::click());
            egui::Popup::menu(&res).open(true).show(|ui| {
                menu_submenu(ui, &palette, None, "Submenu", |ui| {
                    child_rendered = true;
                    ui.label("Child content");
                });
            });
        });
        output3.textures_delta.clear();
        assert!(
            !child_rendered,
            "menu_submenu must close child contents when Space is pressed again"
        );

        // Frame 4: reopen with Enter
        let input4 = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 400.0))),
            events: vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        child_rendered = false;
        let mut output4 = ctx.run_ui(input4, |ui| {
            let res = ui.allocate_response(vec2(100.0, 100.0), Sense::click());
            egui::Popup::menu(&res).open(true).show(|ui| {
                menu_submenu(ui, &palette, None, "Submenu", |ui| {
                    child_rendered = true;
                    ui.label("Child content");
                });
            });
        });
        output4.textures_delta.clear();
        assert!(
            child_rendered,
            "menu_submenu must open child contents when Enter is pressed while focused"
        );
    }

    struct TextMenu {
        ctx: egui::Context,
        text: String,
        multiline: bool,
        response: Option<egui::Response>,
    }

    impl TextMenu {
        fn new(multiline: bool) -> Self {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            theme::install(&ctx);
            let mut menu = Self {
                ctx,
                text: "Björk 音楽".into(),
                multiline,
                response: None,
            };
            menu.frame(vec![]);
            menu
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
            let mut output = self.ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(600.0, 400.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    self.response = Some(if self.multiline {
                        text_edit(
                            ui,
                            egui::TextEdit::multiline(&mut self.text).id_source("edit"),
                        )
                    } else {
                        search_field(
                            ui,
                            &Palette::dark(),
                            egui::Id::new("edit"),
                            &mut self.text,
                            "Search",
                            300.0,
                        )
                    });
                },
            );
            output.textures_delta.clear();
            output
        }

        fn select(&mut self, start: usize, end: usize) {
            self.response.as_ref().unwrap().request_focus();
            self.frame(vec![]);
            let response = self.response.as_ref().unwrap();
            let mut state = egui::TextEdit::load_state(&self.ctx, response.id).unwrap();
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(start),
                    egui::text::CCursor::new(end),
                )));
            state.store(&self.ctx, response.id);
            response.request_focus();
            self.frame(vec![]);
        }

        fn open(&mut self) -> egui::accesskit::TreeUpdate {
            let pos = self.response.as_ref().unwrap().rect.center();
            self.frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Secondary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
            self.frame(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Secondary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }]);
            self.frame(vec![]).platform_output.accesskit_update.unwrap()
        }

        fn choose(&mut self, label: &str) -> egui::FullOutput {
            let tree = self.open();
            let (target, node) = tree
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some(label))
                .expect(label);
            assert!(!node.is_disabled(), "{label} is disabled");
            self.frame(vec![egui::Event::AccessKitActionRequest(
                egui::accesskit::ActionRequest {
                    target_tree: egui::accesskit::TreeId::ROOT,
                    target_node: *target,
                    action: egui::accesskit::Action::Click,
                    data: None,
                },
            )])
        }
    }

    #[test]
    fn text_menu_preserves_selection_and_uses_native_clipboard_events() {
        for multiline in [false, true] {
            let mut menu = TextMenu::new(multiline);
            menu.select(6, 8);
            let output = menu.choose("Copy");
            assert!(
                output.viewport_output[&egui::ViewportId::ROOT]
                    .commands
                    .contains(&egui::ViewportCommand::RequestCopy)
            );
            // The native integration delivers these events after reading the
            // clipboard. Keep tests independent of the user's real clipboard.
            let output = menu.frame(vec![egui::Event::Copy]);
            assert!(
                output
                    .platform_output
                    .commands
                    .contains(&egui::OutputCommand::CopyText("音楽".into()))
            );
            assert_eq!(menu.text, "Björk 音楽");

            let output = menu.choose("Cut");
            assert!(
                output.viewport_output[&egui::ViewportId::ROOT]
                    .commands
                    .contains(&egui::ViewportCommand::RequestCut)
            );
            menu.frame(vec![egui::Event::Cut]);
            assert_eq!(menu.text, "Björk ");
            assert!(menu.response.as_ref().unwrap().changed());

            menu.frame(vec![egui::Event::Key {
                key: egui::Key::Z,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            }]);
            assert_eq!(menu.text, "Björk 音楽", "menu edits keep keyboard undo");

            menu.select(0, 5);
            let output = menu.choose("Paste");
            assert!(
                output.viewport_output[&egui::ViewportId::ROOT]
                    .commands
                    .contains(&egui::ViewportCommand::RequestPaste)
            );
            menu.frame(vec![egui::Event::Paste("新しい".into())]);
            assert_eq!(menu.text, "新しい 音楽");
            assert!(menu.response.as_ref().unwrap().changed());

            menu.choose("Select all");
            menu.frame(vec![egui::Event::Text("replacement".into())]);
            assert_eq!(menu.text, "replacement");
            assert!(menu.response.as_ref().unwrap().has_focus());
        }
    }

    #[test]
    fn text_menu_disables_cut_and_copy_without_a_selection() {
        let mut menu = TextMenu::new(false);
        menu.select(2, 2);
        let tree = menu.open();
        for label in ["Cut", "Copy"] {
            let (_, node) = tree
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some(label))
                .unwrap();
            assert!(node.is_disabled(), "{label} needs a selection");
        }
    }

    #[test]
    fn a_password_field_menu_pastes_but_never_cuts_or_copies() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        theme::install(&ctx);
        let mut text = "secret".to_string();
        let mut frame = |events: Vec<egui::Event>| {
            let mut rect = Rect::NOTHING;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(600.0, 400.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    rect = secret_text_edit(
                        ui,
                        egui::TextEdit::singleline(&mut text).id_source("password"),
                    )
                    .rect;
                },
            );
            output.textures_delta.clear();
            (output, rect)
        };
        let (_, rect) = frame(vec![]);
        let pos = rect.center();
        frame(vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Secondary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        frame(vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        let tree = frame(vec![]).0.platform_output.accesskit_update.unwrap();
        let has = |label: &str| {
            tree.nodes
                .iter()
                .any(|(_, node)| node.label() == Some(label))
        };
        assert!(has("Paste") && has("Select all"));
        assert!(!has("Cut") && !has("Copy"));
    }
    use crate::app::{App, AppOptions};
    use crate::model::{Action, Page};
    use crate::paths::AppDirs;
    use crate::settings::Settings;

    fn test_app() -> App {
        let root = std::env::temp_dir().join(format!(
            "fastsonic-virtual-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        App::new(
            &crate::backend::Waker::default(),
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
        )
    }

    fn run_on(
        ctx: &egui::Context,
        size: Vec2,
        clip: Rect,
        events: Vec<egui::Event>,
        mut f: impl FnMut(&mut Ui),
    ) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), size)),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            ui.set_clip_rect(clip);
            f(ui);
        });
        output.textures_delta.clear();
    }

    #[test]
    fn thin_slider_responds_on_press_and_commits_without_movement() {
        for enabled in [true, false] {
            let ctx = egui::Context::default();
            let id = egui::Id::new("press-slider");
            let size = vec2(300.0, 100.0);
            let clip = Rect::from_min_size(pos2(0.0, 0.0), size);
            let frame = |events| {
                let mut event = SliderEvent::None;
                run_on(&ctx, size, clip, events, |ui| {
                    ui.add_enabled_ui(enabled, |ui| {
                        event =
                            thin_slider(ui, &Palette::dark(), id, "Volume", 0.2, 100.0, Some(0.05));
                    });
                });
                event
            };
            frame(Vec::new());
            let rect = ctx.read_response(id).unwrap().rect;
            let pos = pos2(rect.left() + rect.width() * 0.75, rect.center().y);
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let pressed = frame(vec![egui::Event::PointerMoved(pos), button(true)]);
            if enabled {
                assert!(
                    matches!(pressed, SliderEvent::Dragging(v) if (v - 0.75).abs() < 0.001),
                    "the initial press must preview volume without any mouse movement"
                );
            } else {
                assert!(matches!(pressed, SliderEvent::None));
            }
            let released = frame(vec![button(false)]);
            if enabled {
                assert!(matches!(released, SliderEvent::Committed(v) if (v - 0.75).abs() < 0.001));
                assert!(ctx.data(|data| data.get_temp::<f32>(id)).is_none());
                // A quick click can arrive entirely within one frame.
                let clicked = frame(vec![button(true), button(false)]);
                assert!(matches!(clicked, SliderEvent::Committed(v) if (v - 0.75).abs() < 0.001));
            } else {
                assert!(matches!(released, SliderEvent::None));
            }
        }
    }

    fn run(size: Vec2, clip: Rect, events: Vec<egui::Event>, f: impl FnMut(&mut Ui)) {
        run_on(&egui::Context::default(), size, clip, events, f);
    }

    #[test]
    fn virtual_rows_only_build_visible_indices() {
        let mut painted = Vec::new();
        let size = vec2(400.0, 240.0);
        let clip = Rect::from_min_size(pos2(0.0, 0.0), size);
        run(size, clip, Vec::new(), |ui| {
            virtual_rows(ui, 10_000, 40.0, |_, index| painted.push(index));
        });
        assert!(
            painted.len() < 20,
            "a long list must not build every row: {} painted",
            painted.len()
        );
        assert!(!painted.is_empty());
        assert_eq!(painted[0], 0);
        assert!(
            painted.windows(2).all(|pair| pair[1] == pair[0] + 1),
            "visible indices must be consecutive"
        );
    }

    /// A row that takes no focus can be the neighbour at either edge, so the
    /// one past it has to be there too.
    #[test]
    fn virtual_rows_past_lay_out_that_many_more_at_each_edge() {
        let rows = |clip: Rect, past| {
            let mut painted = Vec::new();
            run(vec2(400.0, 800.0), clip, Vec::new(), |ui| {
                virtual_rows_past(ui, 12, 40.0, past, |ui, index| {
                    painted.push(index);
                    ui.allocate_space(vec2(400.0, 40.0));
                });
            });
            painted
        };
        // Rows 5 and 6 fill the window from edge to edge.
        let clip = Rect::from_min_max(pos2(0.0, 200.0), pos2(400.0, 280.0));
        assert_eq!(rows(clip, 0), [4, 5, 6, 7]);
        assert_eq!(rows(clip, 1), [3, 4, 5, 6, 7, 8]);
        // There is nothing past the ends of the list.
        let clip = Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 480.0));
        assert_eq!(rows(clip, 1), (0..12).collect::<Vec<_>>());
    }

    #[test]
    fn virtual_rows_keep_full_height_when_scrolled() {
        let mut painted = Vec::new();
        let mut span = 0.0;
        let size = vec2(400.0, 800.0);
        let clip = Rect::from_min_max(pos2(0.0, 400.0), pos2(400.0, 600.0));
        run(size, clip, Vec::new(), |ui| {
            let start = ui.cursor().top();
            virtual_rows(ui, 10_000, 40.0, |ui, index| {
                painted.push(index);
                ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
            });
            span = ui.cursor().top() - start;
        });
        assert!(
            (span - 10_000.0 * 40.0).abs() < 1.0,
            "scroll height must match the full list, got {span}"
        );
        assert!(
            painted.first().copied().unwrap_or(0) >= 8,
            "rows above the clip must be skipped: {painted:?}"
        );
        assert!(
            painted.last().copied().unwrap_or(0) < 20,
            "rows below the clip must be skipped: {painted:?}"
        );
        assert!(painted.len() < 20);
    }

    #[test]
    fn a_click_on_a_visible_virtual_row_still_fires() {
        let ctx = egui::Context::default();
        let size = vec2(400.0, 240.0);
        let clip = Rect::from_min_size(pos2(0.0, 0.0), size);
        let mut row0 = Rect::NOTHING;
        run_on(&ctx, size, clip, Vec::new(), |ui| {
            virtual_rows(ui, 500, 40.0, |ui, index| {
                let (rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
                if index == 0 {
                    row0 = rect;
                }
            });
        });
        let pos = row0.center();
        let mut clicked = None;
        let events = vec![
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
        ];
        run_on(&ctx, size, clip, events, |ui| {
            virtual_rows(ui, 500, 40.0, |ui, index| {
                let (_, response) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
                if response.clicked() {
                    clicked = Some(index);
                }
            });
        });
        assert_eq!(clicked, Some(0));
    }

    #[test]
    fn load_more_asks_when_the_list_end_is_near() {
        let mut app = test_app();
        let size = vec2(400.0, 800.0);
        let clip = Rect::from_min_size(pos2(0.0, 0.0), size);
        run(size, clip, Vec::new(), |ui| {
            virtual_rows(ui, 5, 40.0, |ui, _| {
                ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
            });
            load_more_when_near_end(ui, &mut app, Page::Albums, true);
        });
        assert!(
            app.actions
                .iter()
                .any(|action| matches!(action, Action::LoadMore(Page::Albums))),
            "a short list must request the next page: {:?}",
            app.actions
        );
    }

    #[test]
    fn load_more_waits_until_a_long_list_is_near_the_end() {
        let mut app = test_app();
        let size = vec2(400.0, 200.0);
        let clip = Rect::from_min_size(pos2(0.0, 0.0), size);
        run(size, clip, Vec::new(), |ui| {
            virtual_rows(ui, 10_000, 40.0, |_, _| {});
            load_more_when_near_end(ui, &mut app, Page::Albums, true);
        });
        assert!(
            app.actions.is_empty(),
            "the top of a long list must not page: {:?}",
            app.actions
        );

        run(
            size,
            Rect::from_min_max(pos2(0.0, 399_200.0), pos2(400.0, 400_000.0)),
            Vec::new(),
            |ui| {
                virtual_rows(ui, 10_000, 40.0, |_, _| {});
                load_more_when_near_end(ui, &mut app, Page::Albums, true);
            },
        );
        assert!(
            app.actions
                .iter()
                .any(|action| matches!(action, Action::LoadMore(Page::Albums))),
            "scrolling near the end must page: {:?}",
            app.actions
        );
    }

    #[test]
    fn virtual_rows_keep_the_gap_a_for_loop_would() {
        let size = vec2(400.0, 800.0);
        let clip = Rect::from_min_size(pos2(0.0, 0.0), size);
        let mut loop_span = 0.0;
        let mut virt_span = 0.0;
        run(size, clip, Vec::new(), |ui| {
            let start = ui.cursor().top();
            for _ in 0..8 {
                ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
            }
            loop_span = ui.cursor().top() - start;
        });
        run(size, clip, Vec::new(), |ui| {
            let start = ui.cursor().top();
            let gap = ui.spacing().item_spacing.y;
            virtual_rows(ui, 8, 40.0 + gap, |ui, _| {
                let width = ui.available_width();
                ui.allocate_exact_size(vec2(width, 40.0), Sense::hover());
                ui.allocate_space(vec2(width, gap));
            });
            virt_span = ui.cursor().top() - start;
        });
        assert!(
            loop_span > 8.0 * 40.0,
            "a for-loop keeps item spacing: {loop_span}"
        );
        assert!(
            (loop_span - virt_span).abs() < 1.0,
            "playing-next style virtual rows must keep that spacing: loop={loop_span} virtual={virt_span}"
        );
    }

    #[test]
    fn virtual_wrapped_cards_keep_widget_ids_when_the_first_row_changes() {
        use std::collections::HashMap;
        let ctx = egui::Context::default();
        let size = vec2(400.0, 800.0);
        let mut top_ids = HashMap::new();
        run_on(
            &ctx,
            size,
            Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 220.0)),
            Vec::new(),
            |ui| {
                virtual_wrapped_cards(ui, 40, 180.0, |ui, index| {
                    let response = ui.button(format!("Card {index}"));
                    top_ids.insert(index, response.id);
                });
            },
        );
        let mut scrolled_ids = HashMap::new();
        run_on(
            &ctx,
            size,
            Rect::from_min_max(pos2(0.0, 400.0), pos2(400.0, 620.0)),
            Vec::new(),
            |ui| {
                virtual_wrapped_cards(ui, 40, 180.0, |ui, index| {
                    let response = ui.button(format!("Card {index}"));
                    scrolled_ids.insert(index, response.id);
                });
            },
        );
        let shared = top_ids
            .keys()
            .find(|index| scrolled_ids.contains_key(index))
            .copied()
            .expect("a card must remain built after the first visible row changes");
        assert_eq!(
            top_ids[&shared], scrolled_ids[&shared],
            "card {shared} must keep its widget id when earlier rows leave the clip"
        );
    }

    #[test]
    fn virtual_wrapped_cards_only_build_visible_rows() {
        let mut painted = Vec::new();
        let size = vec2(400.0, 220.0);
        let clip = Rect::from_min_size(pos2(0.0, 0.0), size);
        run(size, clip, Vec::new(), |ui| {
            virtual_wrapped_cards(ui, 200, 180.0, |_, index| painted.push(index));
        });
        assert!(
            painted.len() < 40,
            "a long grid must not build every card: {} painted",
            painted.len()
        );
        assert!(!painted.is_empty());
        assert_eq!(painted[0], 0);
    }

    #[test]
    fn selected_track_rows_use_a_neutral_fill_without_changing_hover_behavior() {
        for mut palette in [Palette::dark(), Palette::light()] {
            palette.accent = Color32::from_rgb(255, 0, 90);
            assert_eq!(
                track_row_fill(&palette, true, false),
                Some(palette.secondary.gamma_multiply(0.20))
            );
            assert_eq!(
                track_row_fill(&palette, true, true),
                Some(palette.secondary.gamma_multiply(0.30))
            );
            assert_eq!(track_row_fill(&palette, false, false), None);
            assert_eq!(
                track_row_fill(&palette, false, true),
                Some(
                    palette
                        .surface_hover
                        .gamma_multiply(if palette.dark { 0.7 } else { 1.0 })
                )
            );
        }
    }

    /// Draws a settings row in a window `width` points wide with a control
    /// `control_width` points wide; returns the description's and the
    /// control's bounds.
    fn setting_row_bounds(
        width: f32,
        control_width: f32,
    ) -> (egui::accesskit::Rect, egui::accesskit::Rect) {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::theme::install(&ctx);
        let palette = Palette::dark();
        let description = "A long description should wrap within the space left by the control, even when the control uses much more than the usual width.";
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 600.0),
                )),
                ..Default::default()
            },
            |ui| {
                setting_row_sized(ui, &palette, "Control", description, control_width, |ui| {
                    let _ = ui.add_sized(
                        [control_width.max(40.0), 28.0],
                        egui::Button::new("The control"),
                    );
                });
            },
        );
        output.textures_delta.clear();
        let tree = output.platform_output.accesskit_update.unwrap();
        let bounds = |label: &str| {
            tree.nodes
                .iter()
                .find(|(_, node)| {
                    [node.label(), node.value()]
                        .into_iter()
                        .flatten()
                        .any(|text| text.starts_with(label))
                })
                .and_then(|(_, node)| node.bounds())
                .unwrap_or_else(|| panic!("{label} is drawn"))
        };
        (bounds("A long description"), bounds("The control"))
    }

    #[test]
    fn setting_description_stays_before_a_wide_control() {
        let (text, control) = setting_row_bounds(1000.0, 600.0);
        assert!(
            text.x1 <= control.x0,
            "the description ends at {} but the control starts at {}",
            text.x1,
            control.x0
        );
    }

    /// In a narrow window a wide control leaves no room beside it, so it
    /// goes below the text rather than squeezing the text into a column
    /// one letter wide.
    #[test]
    fn setting_control_that_leaves_no_room_goes_below_its_text() {
        let (text, control) = setting_row_bounds(560.0, 600.0);
        assert!(
            text.width() >= SETTING_TEXT_MIN_WIDTH as f64,
            "the description is only {} points wide",
            text.width()
        );
        assert!(
            control.y0 >= text.y1,
            "the control starts at {} but the description ends at {}",
            control.y0,
            text.y1
        );
    }

    /// Ordinary controls stay beside the text while it has room; only a
    /// window too narrow for both moves them below.
    #[test]
    fn ordinary_setting_control_stays_beside_the_text() {
        let (below, beside) = setting_row_bounds(380.0, 0.0);
        assert!(
            beside.y0 >= below.y1,
            "a window too narrow for both puts the control below: {below:?} {beside:?}"
        );
        let (text, control) = setting_row_bounds(460.0, 0.0);
        assert!(
            text.x1 <= control.x0,
            "the control moved: description {text:?}, control {control:?}"
        );
    }
}
