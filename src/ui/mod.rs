//! Window layout: panels, overlays, keyboard shortcuts.

pub mod artist;
pub mod collection;
mod dialogs;
pub mod home;
mod keys;
pub mod library;
pub(crate) mod listeners;
pub mod login;
pub mod lyrics;
pub mod palette;
pub mod player_bar;
pub mod queue;
pub mod radio;
pub mod search;
pub mod settings;
pub mod sidebar;
pub mod skin_cards;
pub mod topbar;
pub mod widgets;
pub mod winamp;

use std::sync::Arc;

use egui::{Align2, Color32, Context, CornerRadius, Frame, Id, Margin, Rect, Stroke, Vec2, vec2};

use crate::api::models::pick_image;
use crate::app::App;
use crate::backend::AuthStatus;
use crate::model::{Action, Loadable, Page, ToastKind};
use crate::theme::{self, Icon};

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let ctx = &ctx;
    keys::handle(app, ctx);
    for path in winamp::dropped_skins(ctx) {
        app.actions.push(Action::InstallSkin(path));
    }
    let signed_in = app.is_connected() && app.user.is_some();
    let connecting = matches!(app.auth, AuthStatus::Connecting | AuthStatus::Starting)
        || (app.is_connected() && app.user.is_none());
    if !signed_in {
        player_bar::end_tint_session(ctx);
        login::show(app, ui, connecting);
        keep_room_for_panels(app, ctx);
        toasts(app, ctx, 20.0);
        window_controls(ui, &app.palette);
        window_resize(ui);
        return;
    }
    #[cfg(feature = "milkdrop")]
    if app.immersive() {
        if lyrics::immersive(app, ui) {
            player_bar::show(app, ui);
        }
        lyrics::immersive_click(app, ui);
        dialogs::show(app, ctx);
        toasts(app, ctx, theme::PLAYER_BAR_HEIGHT + 16.0);
        return;
    }
    if titlebar_spans_window(cfg!(target_os = "macos"), crate::window::custom_titlebar()) {
        titlebar_drag(
            ui,
            Rect::from_min_size(
                ui.max_rect().min,
                vec2(
                    ui.max_rect().width(),
                    theme::top_bar_height() + theme::titlebar_inset(ui.ctx()),
                ),
            ),
        );
    }
    player_bar::show(app, ui);
    if app.lyrics_fullscreen.is_some() {
        lyrics::fullscreen(app, ui);
    } else {
        if app.settings.sidebar_visible {
            sidebar::show(app, ui);
        }
        if app.show_queue_panel {
            queue::side_panel(app, ui);
        }
        if app.show_lyrics_panel {
            lyrics::side_panel(app, ui);
        }
        if app.show_listeners_panel {
            listeners::side_panel(app, ui);
        }
        central(app, ui);
    }
    keep_room_for_panels(app, ctx);
    dialogs::show(app, ctx);
    widgets::drag_ghost(ctx, &app.palette);
    toasts(app, ctx, theme::PLAYER_BAR_HEIGHT + 16.0);
    window_controls(ui, &app.palette);
    window_resize(ui);
}

/// The room, in points, the largest window a monitor holds leaves for its own
/// frame, and for a title bar, menu bar or taskbar above and below it.
const AROUND_A_WINDOW: Vec2 = vec2(16.0, 80.0);

/// The main window's smallest size with these panels open, in points at
/// egui's `zoom`: their least widths and the page's, but no more than the
/// monitor holds. A very small monitor still gets `window::least_size`.
fn main_min_size(
    page: f32,
    sidebar: bool,
    right_panel: bool,
    monitor: Option<Vec2>,
    zoom: f32,
) -> Vec2 {
    let sidebar = if sidebar { SIDEBAR_MIN_WIDTH } else { 0.0 };
    let right = if right_panel {
        theme::SIDE_PANEL_MIN_WIDTH
    } else {
        0.0
    };
    let wanted = vec2(sidebar + right + page, 0.0).max(crate::window::MAIN_MIN_SIZE.into());
    let held = monitor
        .filter(|size| size.is_finite() && size.x > 0.0 && size.y > 0.0)
        .map_or(Vec2::INFINITY, |size| (size - AROUND_A_WINDOW).floor());
    wanted.min(held).max(crate::window::least_size(zoom))
}

/// The sidebar's narrowest width.
pub(crate) const SIDEBAR_MIN_WIDTH: f32 = 210.0;

/// Raise the window's minimum width while the Queue or Lyrics panel is open,
/// so even at its narrowest the page beside the panels keeps the room its
/// top bar needs, and lower it again once they close. Window managers that
/// tile ignore the minimum; the panels still give way there. The monitor caps
/// it, so a portrait one can hold the window.
///
/// Full-screen lyrics draw no sidebar or side panel, so they ask for no room
/// for them. A screen narrower than the panels' minimum, such as a portrait
/// monitor, then holds the full-screen window without a minimum wider than
/// itself.
fn keep_room_for_panels(app: &App, ctx: &Context) {
    if crate::window::fixed_size() {
        return;
    }
    let panels = app.lyrics_fullscreen.is_none() && app.is_connected() && app.user.is_some();
    let size = main_min_size(
        topbar::least_width(ctx),
        panels && app.settings.sidebar_visible,
        panels && (app.show_queue_panel || app.show_lyrics_panel || app.show_listeners_panel),
        ctx.input(|input| input.viewport().monitor_size),
        ctx.zoom_factor(),
    )
    .round();
    let id = Id::new("main-min-size");
    // The window is held to it in pixels, so it is sent on the first frame
    // and again whenever the display's scale or the zoom changes, even while
    // the size in points stays the same.
    let target = (size, ctx.pixels_per_point());
    if ctx.data(|data| data.get_temp::<(Vec2, f32)>(id)) != Some(target) {
        ctx.data_mut(|data| data.insert_temp(id, target));
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(size));
    }
}

/// How a resizable side panel fits beside the page.
pub(crate) struct PanelFit {
    /// The widths the panel may take this frame.
    pub range: std::ops::RangeInclusive<f32>,
    /// Whether the room the page needs holds the panel under the width the
    /// listener chose for it.
    pub yielding: bool,
}

/// Fit a side panel between `range` and the page beside it. The panel gives
/// up width, down to its minimum, so the page keeps `room`, less the least
/// its top bar needs. The width chosen for the panel stays in the settings
/// and comes back once the window widens again.
///
/// `room` is what the panel and everything after it share.
pub(crate) fn yielding_panel(
    ctx: &Context,
    id: &str,
    range: std::ops::RangeInclusive<f32>,
    chosen: f32,
    room: f32,
) -> PanelFit {
    let (min, max) = range.into_inner();
    let max = max.min(room).max(min);
    let width = chosen.clamp(min, max);
    // egui remembers the width the panel last drew at. While nobody drags
    // its handle, hand it back the chosen width, either way: a resize made
    // elsewhere (the fullscreen queue column shares the queue width) shows
    // here too, and the panel never writes a stale width back over it.
    let id = Id::new(id);
    if !ctx.is_being_dragged(id.with("__resize"))
        && let Some(mut state) = egui::containers::panel::PanelState::load(ctx, id)
        && (state.outer_rect.width() - width).abs() > 0.5
    {
        state.outer_rect.set_width(width);
        ctx.data_mut(|data| data.insert_persisted(id, state));
    }
    PanelFit {
        range: min..=max,
        yielding: max < chosen - 0.5,
    }
}

/// Whether the listener is dragging this panel's resize handle right now.
pub(crate) fn panel_dragged(ctx: &Context, id: &str) -> bool {
    ctx.is_being_dragged(Id::new(id).with("__resize"))
}

/// Whether a panel's new width is one the listener chose: it moved while
/// not held back by the page, or by their own drag.
pub(crate) fn panel_width_chosen(ctx: &Context, id: &str, fit: &PanelFit) -> bool {
    !fit.yielding || panel_dragged(ctx, id)
}

/// The image a library grid card is drawn from, when an item offers several
/// URLs, as an artist image can: the card size, so a page opened from the
/// grid has its card's cover to show while the header's larger one arrives.
/// A cover-art request is asked of the server at the size the card covers,
/// whatever size this names.
const GRID_ART_TARGET_WIDTH: u32 = 300;

/// Keeps the most recent loading preview of each metadata type available to
/// the loaded hero as an artwork fallback. The fixed typed slot bounds this to
/// one playlist, album, and artist instead of scanning known metadata on
/// every loaded frame.
fn loading_preview<T>(
    ctx: &Context,
    key: &str,
    details: &Loadable<T>,
    known: impl FnOnce() -> Option<T>,
) -> Option<Arc<T>>
where
    T: Send + Sync + 'static,
{
    let memory_id = Id::new("collection-loading-preview");
    let key = Id::new(key);
    if details.get().is_some() {
        ctx.data(|data| data.get_temp::<(Id, Arc<T>)>(memory_id))
            .filter(|(stored_key, _)| *stored_key == key)
            .map(|(_, preview)| preview)
    } else {
        let preview = known().map(Arc::new);
        ctx.data_mut(|data| match &preview {
            Some(preview) => {
                data.insert_temp(memory_id, (key, Arc::clone(preview)));
            }
            None => data.remove::<(Id, Arc<T>)>(memory_id),
        });
        preview
    }
}

/// Readies what the page a library row opens starts with: its softened cover
/// now, and its tint while the row is hovered.
fn prepare_page_art(app: &mut App, ui: &egui::Ui, row: &egui::Response, image: Option<&str>) {
    let Some(image) = image else {
        return;
    };
    let art = app.backend.art().clone();
    app.softened_covers.texture(ui.ctx(), &art, image);
    if row.hovered() {
        app.actions.push(Action::PrepareTint(image.to_string()));
    }
}

/// The page's tint comes from its 64-pixel thumbnail, which the sidebar row
/// that opened it has usually fetched already, for its softened cover.
pub(crate) fn page_tint(app: &mut App) -> Option<Color32> {
    let page = app.page().clone();
    let image = match &page {
        Page::Playlist(id) => app
            .playlist_pages
            .get(id)
            .and_then(|page| page.playlist.get())
            .or_else(|| app.known_playlist(id))
            .and_then(|playlist| pick_image(&playlist.images, 64))
            .map(str::to_string),
        Page::Album(id) => app
            .album_pages
            .get(id)
            .and_then(|page| page.album.get())
            .or_else(|| app.known_album(id))
            .and_then(|album| pick_image(&album.images, 64))
            .map(str::to_string),
        Page::Artist(id) | Page::ArtistLikedSongs(id) => app
            .artist_pages
            .get(id)
            .and_then(|page| page.artist.get())
            .or_else(|| app.known_artist(id))
            .and_then(|artist| pick_image(&artist.images, 64))
            .map(str::to_string),
        Page::Radio(seed) => pick_image(&app.radio_images(seed), 64).map(str::to_string),
        // Liked Songs has no art of its own, but its colour is still one
        // the setting turns off.
        Page::LikedSongs => {
            return app
                .settings
                .accent_from_art
                .then_some(Color32::from_rgb(0x50, 0x38, 0xc8));
        }
        _ => None,
    };
    if !app.settings.accent_from_art && image.is_some() {
        return None;
    }
    match image {
        Some(url) => app
            .tint_for(Some(&url))
            .or_else(|| app.replaced_tint(&url))
            .or_else(|| app.now_playing_tint()),
        None => app.now_playing_tint(),
    }
}

fn central(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let tint = page_tint(app);
    egui::CentralPanel::default()
        .frame(Frame::new().fill(palette.window))
        .show(ui, |ui| {
            let rect = ui.max_rect();
            let page = app.page().clone();
            let overview = matches!(
                page,
                Page::Home | Page::Search | Page::Settings | Page::Queue
            );
            // The wash belongs to the page's header, so it scrolls away with
            // it. The offset is known once the page is laid out, so the
            // previous frame's serves.
            let scrolled_id = Id::new(("page-scrolled", page.encode()));
            let scrolled = ui
                .ctx()
                .data(|data| data.get_temp::<f32>(scrolled_id))
                .unwrap_or(0.0);
            if let Some((top, bottom)) = header_wash(&palette, overview, tint) {
                widgets::paint_vertical_gradient(ui, header_rect(rect, scrolled), top, bottom);
            }
            ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
            // The default edge fade blends into the panel's plain colour,
            // leaving a pale strip over a tinted page.
            ui.spacing_mut().scroll.fade.strength = 0.0;
            topbar::show(app, ui);
            let page_key = page.encode();
            let mut area = egui::ScrollArea::vertical()
                .id_salt(("page", &page_key))
                .auto_shrink([false, false]);
            if let Some((_, offset)) = app.restore_scroll.take().filter(|(at, _)| *at == page_key) {
                area = area.vertical_scroll_offset(offset);
            }
            let scroll = crate::autoscroll::show(ui, area, egui::Vec2b::new(false, true), |ui| {
                Frame::new()
                    .inner_margin(Margin {
                        left: widgets::PAGE_PADDING as i8,
                        right: widgets::PAGE_PADDING as i8,
                        top: 4,
                        bottom: 48,
                    })
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        match page {
                            Page::Home => home::show(app, ui),
                            Page::TopSongs => collection::top_songs(app, ui),
                            Page::Search => search::show(app, ui),
                            Page::LikedSongs => collection::liked(app, ui),
                            Page::Albums | Page::Artists => library::show(app, ui, page),
                            Page::Playlist(id) => collection::playlist(app, ui, &id),
                            Page::Album(id) => collection::album(app, ui, &id),
                            Page::Artist(id) => artist::show(app, ui, &id),
                            Page::ArtistLikedSongs(id) => artist::liked_songs(app, ui, &id),
                            Page::Radio(seed) => radio::radio(app, ui, &seed),
                            Page::Queue => queue::page(app, ui),
                            Page::Settings => settings::show(app, ui),
                        }
                    });
                if app.dialog.is_none() {
                    keys::scroll_page(ui);
                }
            });
            app.page_scroll = Some((page_key, scroll.state.offset.y));
            ui.ctx()
                .data_mut(|data| data.insert_temp(scrolled_id, scroll.state.offset.y));
            header_shadow(ui, scroll.inner_rect, scroll.state.offset.y, palette.dark);
        });
}

/// The gradient behind a page's header, top to bottom: the art's colour
/// blended into the window, stronger on a cover's own page than on an
/// overview, or else the palette's `tint` fading out, its alpha the
/// strength. `None` leaves the plain window.
fn header_wash(
    palette: &theme::Palette,
    overview: bool,
    art: Option<Color32>,
) -> Option<(Color32, Color32)> {
    if let Some(art) = art {
        let strength = if overview { 0.45 } else { 0.85 };
        return Some((blend(palette.window, art, strength), palette.window));
    }
    (palette.tint.a() > 0).then_some((palette.tint, Color32::TRANSPARENT))
}

/// Where the header's wash is painted: the top of the panel, moved up by
/// how far the page has scrolled, so it leaves with the header.
fn header_rect(panel: Rect, scrolled: f32) -> Rect {
    Rect::from_min_size(
        panel.min - vec2(0.0, scrolled.max(0.0)),
        vec2(panel.width(), 340.0),
    )
}

fn header_shadow(ui: &egui::Ui, page: Rect, scrolled: f32, dark: bool) {
    let depth = (scrolled / 24.0).clamp(0.0, 1.0);
    if depth <= 0.0 {
        return;
    }
    let strength = if dark { 110.0 } else { 36.0 };
    let rect = Rect::from_min_size(page.min, vec2(page.width(), 14.0));
    widgets::paint_vertical_gradient(
        ui,
        rect,
        Color32::from_black_alpha((strength * depth) as u8),
        Color32::TRANSPARENT,
    );
}

#[cfg(test)]
mod header_shadow_tests {
    use super::*;

    #[test]
    fn scrolled_page_has_a_shadow_only_below_the_header() {
        let ctx = egui::Context::default();
        let page = Rect::from_min_size(egui::pos2(0.0, 80.0), vec2(800.0, 600.0));
        let draw = |scrolled, dark| {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                header_shadow(ui, page, scrolled, dark);
            });
            output.textures_delta.clear();
            output
                .shapes
                .into_iter()
                .filter_map(|shape| match shape.shape {
                    egui::Shape::Mesh(mesh) => Some(mesh.vertices.clone()),
                    _ => None,
                })
                .flatten()
                .collect::<Vec<_>>()
        };
        assert!(draw(0.0, true).is_empty());
        for dark in [true, false] {
            let vertices = draw(40.0, dark);
            assert!(vertices.iter().any(|vertex| {
                vertex.pos.y == page.top()
                    && vertex.color.a() > 0
                    && vertex.color.r() == 0
                    && vertex.color.g() == 0
                    && vertex.color.b() == 0
            }));
        }
    }
}

#[cfg(test)]
mod header_wash_tests {
    use super::*;

    /// A page fades from its cover's colour while art tints the interface,
    /// otherwise from the palette's own wash, and from nothing when the
    /// palette has none.
    #[test]
    fn the_header_fades_from_the_art_or_the_palettes_wash() {
        let mut palette = theme::Palette::dark();
        assert_eq!(header_wash(&palette, false, None), None);

        let art = Color32::from_rgb(0x50, 0x38, 0xc8);
        let (page, _) = header_wash(&palette, false, Some(art)).unwrap();
        let (overview, _) = header_wash(&palette, true, Some(art)).unwrap();
        assert_eq!(page, blend(palette.window, art, 0.85));
        assert_eq!(overview, blend(palette.window, art, 0.45));

        palette.tint = Color32::from_black_alpha(24);
        assert_eq!(
            header_wash(&palette, false, None),
            Some((palette.tint, Color32::TRANSPARENT))
        );
        assert_eq!(
            header_wash(&palette, false, Some(art)).unwrap().0,
            page,
            "art wins over the wash"
        );
    }

    /// The wash sits at the top of an unscrolled page and leaves with the
    /// header as the page scrolls, instead of staying behind the page.
    #[test]
    fn the_header_wash_scrolls_away_with_the_page() {
        let panel = Rect::from_min_size(egui::pos2(0.0, 80.0), vec2(800.0, 600.0));
        assert_eq!(header_rect(panel, 0.0).min, panel.min);
        assert_eq!(header_rect(panel, 0.0).width(), 800.0);
        assert_eq!(header_rect(panel, 120.0).min.y, panel.min.y - 120.0);
        assert_eq!(header_rect(panel, 120.0).max.y, panel.min.y + 220.0);
        assert!(
            header_rect(panel, 400.0).max.y < panel.min.y,
            "gone once scrolled past"
        );
        assert_eq!(
            header_rect(panel, -5.0).min,
            panel.min,
            "no overscroll bounce"
        );
    }
}

/// Makes `rect` drag the borderless window. Register it before child widgets so
/// they keep their clicks. Only the pointer can use it: it is no stop for the
/// Tab key.
pub fn titlebar_drag(ui: &mut egui::Ui, rect: egui::Rect) {
    let fullscreen = ui
        .ctx()
        .input(|input| input.viewport().fullscreen.unwrap_or(false));
    if !titlebar_drags(
        cfg!(target_os = "macos"),
        crate::window::custom_titlebar(),
        fullscreen,
    ) {
        return;
    }
    let response = titlebar_area(ui, rect);
    if crate::window::custom_titlebar() && response.double_clicked() {
        let maximized = ui
            .ctx()
            .input(|input| input.viewport().maximized.unwrap_or(false));
        ui.ctx()
            .send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
    } else if (crate::window::custom_titlebar() && response.drag_started())
        // macOS needs the live mouse-down event rather than egui's drag
        // threshold, and a second click is the Desktop & Dock action instead.
        || (cfg!(target_os = "macos")
            && response.is_pointer_button_down_on()
            && ui.input(|input| input.pointer.primary_pressed())
            && crate::window::macos_titlebar_should_drag())
    {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
}

/// The area [`titlebar_drag`] senses: clicks and drags, but not focus, as a
/// native title bar is no Tab stop and no nameless node for a screen reader.
fn titlebar_area(ui: &mut egui::Ui, rect: egui::Rect) -> egui::Response {
    ui.interact(
        rect,
        ui.id().with("titlebar-drag"),
        egui::Sense::CLICK | egui::Sense::DRAG,
    )
}

/// Whether the interface stands in for a title bar to drag the window by:
/// macOS hides its title bar, and the custom title bar on Windows and Linux
/// replaces the desktop's frame. Elsewhere the desktop's title bar does,
/// and full screen has none.
const fn titlebar_drags(on_macos: bool, custom_titlebar: bool, fullscreen: bool) -> bool {
    (on_macos || custom_titlebar) && !fullscreen
}

/// Without a native title bar, the top of every panel drags the window, not
/// only the page's top bar.
const fn titlebar_spans_window(on_macos: bool, custom_titlebar: bool) -> bool {
    on_macos || custom_titlebar
}

const WINDOW_RESIZE_BORDER: f32 = 5.0;
const WINDOW_RESIZE_CORNER: f32 = 10.0;
const WINDOWS_WINDOW_CONTROLS_WIDTH: f32 = 3.0 * 36.0 + WINDOW_RESIZE_BORDER;
/// The caption row: the custom Windows header's height, or Linux's buttons
/// with their margin.
#[cfg(not(target_os = "linux"))]
const WINDOWS_WINDOW_CONTROLS_HEIGHT: f32 = theme::CUSTOM_TOP_BAR_HEIGHT;
#[cfg(target_os = "linux")]
const WINDOWS_WINDOW_CONTROLS_HEIGHT: f32 = 36.0 + WINDOW_RESIZE_BORDER;
// The 760-point minimum with the default 250-point sidebar leaves 510 points.
const WINDOWS_MIN_INLINE_TOPBAR_WIDTH: f32 = 510.0 + WINDOWS_WINDOW_CONTROLS_WIDTH;
/// Linux's round buttons: their size, the gap between them and their
/// distance from the window's edges.
#[cfg(target_os = "linux")]
const LINUX_CONTROL_SIZE: f32 = 28.0;
#[cfg(target_os = "linux")]
const LINUX_CONTROLS_SPACING: f32 = 8.0;
#[cfg(target_os = "linux")]
const LINUX_CONTROLS_MARGIN: f32 = 14.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct WindowControlsReservation {
    pub topbar_width: f32,
    pub topbar_top: f32,
    pub queue_top: f32,
    pub lyrics_top: f32,
}

const fn windows_chrome_visible(custom_titlebar: bool, fullscreen: bool) -> bool {
    custom_titlebar && !fullscreen
}

fn windows_chrome_visible_here(ctx: &egui::Context) -> bool {
    let fullscreen = ctx.input(|input| input.viewport().fullscreen.unwrap_or(false));
    windows_chrome_visible(crate::window::custom_titlebar(), fullscreen)
}

/// Room for the title bar's right-hand buttons in the outermost header, or
/// above the top bar when it is too narrow to share. `controls_width` is
/// what those buttons take; with none on the right nothing is kept.
const fn controls_reservation(
    custom_titlebar: bool,
    fullscreen: bool,
    queue: bool,
    lyrics: bool,
    topbar_width: f32,
    controls_width: f32,
) -> WindowControlsReservation {
    let mut space = WindowControlsReservation {
        topbar_width: 0.0,
        topbar_top: 0.0,
        queue_top: 0.0,
        lyrics_top: 0.0,
    };
    if windows_chrome_visible(custom_titlebar, fullscreen) && controls_width > 0.0 {
        if queue {
            space.queue_top = WINDOWS_WINDOW_CONTROLS_HEIGHT;
        } else if lyrics {
            space.lyrics_top = WINDOWS_WINDOW_CONTROLS_HEIGHT;
        } else if topbar_width
            < WINDOWS_MIN_INLINE_TOPBAR_WIDTH - WINDOWS_WINDOW_CONTROLS_WIDTH + controls_width
        {
            space.topbar_top = WINDOWS_WINDOW_CONTROLS_HEIGHT;
        } else {
            space.topbar_width = controls_width;
        }
    }
    space
}

/// Room above the sidebar's first row for buttons the desktop puts on the
/// left, as GNOME can.
pub(super) fn left_controls_inset(ctx: &egui::Context) -> f32 {
    #[cfg(target_os = "linux")]
    if windows_chrome_visible_here(ctx) && !crate::window::linux_desktop().controls.left.is_empty()
    {
        return WINDOWS_WINDOW_CONTROLS_HEIGHT;
    }
    let _ = ctx;
    0.0
}

/// The width the right-hand buttons take, with a gap before them.
fn right_controls_width() -> f32 {
    #[cfg(target_os = "linux")]
    {
        let count = crate::window::linux_desktop().controls.right.len() as f32;
        if count == 0.0 {
            0.0
        } else {
            count * (LINUX_CONTROL_SIZE + LINUX_CONTROLS_SPACING) + LINUX_CONTROLS_MARGIN
        }
    }
    #[cfg(not(target_os = "linux"))]
    WINDOWS_WINDOW_CONTROLS_WIDTH
}

pub(super) fn window_controls_reservation(
    ctx: &egui::Context,
    queue: bool,
    lyrics: bool,
    topbar_width: f32,
) -> WindowControlsReservation {
    let fullscreen = ctx.input(|input| input.viewport().fullscreen.unwrap_or(false));
    let custom_titlebar = crate::window::custom_titlebar();
    // Only a window with the custom title bar asks how wide its buttons are.
    let controls_width = if windows_chrome_visible(custom_titlebar, fullscreen) {
        right_controls_width()
    } else {
        0.0
    };
    controls_reservation(
        custom_titlebar,
        fullscreen,
        queue,
        lyrics,
        topbar_width,
        controls_width,
    )
}

/// Draws the custom title bar's window buttons over the outermost header:
/// Windows' square caption buttons at the top right, or on Linux round ones
/// where the desktop's button layout puts them.
pub fn window_controls(ui: &mut egui::Ui, palette: &theme::Palette) {
    if windows_chrome_visible_here(ui.ctx()) {
        caption_buttons(ui, palette);
    }
}

/// Draws the window buttons, whether or not the title bar is chosen.
fn caption_buttons(ui: &mut egui::Ui, palette: &theme::Palette) {
    let maximized = ui
        .ctx()
        .input(|input| input.viewport().maximized.unwrap_or(false));
    #[cfg(target_os = "linux")]
    let groups = {
        let controls = &crate::window::linux_desktop().controls;
        [
            (false, controls.left.as_slice()),
            (true, controls.right.as_slice()),
        ]
    };
    #[cfg(not(target_os = "linux"))]
    let groups = [(
        true,
        [
            crate::window::WindowButton::Minimize,
            crate::window::WindowButton::Maximize,
            crate::window::WindowButton::Close,
        ]
        .as_slice(),
    )];
    #[cfg(target_os = "linux")]
    let (margin, top, spacing, height) = (
        LINUX_CONTROLS_MARGIN,
        LINUX_CONTROLS_MARGIN,
        LINUX_CONTROLS_SPACING,
        LINUX_CONTROL_SIZE,
    );
    #[cfg(not(target_os = "linux"))]
    let (margin, top, spacing, height) = {
        let (inset, height) = windows_buttons(maximized, WINDOWS_WINDOW_CONTROLS_HEIGHT);
        (inset, inset, 0.0, height)
    };
    for (right, buttons) in groups {
        if buttons.is_empty() {
            continue;
        }
        let (id, anchor, x) = if right {
            ("windows-window-controls", Align2::RIGHT_TOP, -margin)
        } else {
            ("window-controls-left", Align2::LEFT_TOP, margin)
        };
        egui::Area::new(egui::Id::new(id))
            .anchor(anchor, vec2(x, top))
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                ui.spacing_mut().item_spacing.x = spacing;
                ui.horizontal(|ui| {
                    for &button in buttons {
                        window_button(ui, palette, button, maximized, height);
                    }
                });
            });
    }
}

/// How far in from the window's top and right edges Windows' buttons
/// start, and how tall they are: from the edges themselves down to the
/// header's foot while the window is maximized, so a pointer pushed along
/// the top edge or into the corner lands on them, as on Windows' own title
/// bar. Otherwise they start where the resize border ends.
#[cfg(any(not(target_os = "linux"), test))]
fn windows_buttons(maximized: bool, header_height: f32) -> (f32, f32) {
    let inset = if maximized { 0.0 } else { WINDOW_RESIZE_BORDER };
    (inset, header_height - inset)
}

fn window_button(
    ui: &mut egui::Ui,
    palette: &theme::Palette,
    button: crate::window::WindowButton,
    maximized: bool,
    height: f32,
) {
    use crate::window::WindowButton;
    let (icon, tooltip, command) = match button {
        WindowButton::Minimize => (
            Icon::Minus,
            "Minimize",
            egui::ViewportCommand::Minimized(true),
        ),
        WindowButton::Maximize => (
            if maximized { Icon::Copy } else { Icon::Square },
            if maximized { "Restore" } else { "Maximize" },
            egui::ViewportCommand::Maximized(!maximized),
        ),
        WindowButton::Close => (Icon::X, "Close", egui::ViewportCommand::Close),
    };
    #[cfg(target_os = "linux")]
    let response = {
        // The icon theme's own pictures, in the order `LinuxDesktop::icons`
        // keeps them.
        let (index, uri) = match button {
            WindowButton::Minimize => (0, "bytes://linux-window-minimize.svg"),
            WindowButton::Maximize if maximized => (3, "bytes://linux-window-restore.svg"),
            WindowButton::Maximize => (1, "bytes://linux-window-maximize.svg"),
            WindowButton::Close => (2, "bytes://linux-window-close.svg"),
        };
        let image = match crate::window::linux_desktop().icons[index].as_deref() {
            Some(svg) => egui::Image::from_bytes(uri, svg)
                .fit_to_exact_size(vec2(16.0, 16.0))
                .tint(palette.text),
            None => icon.image(palette.text, 16.0),
        }
        .alt_text(tooltip);
        // The app's ordinary buttons have wide text padding; an icon needs
        // even padding for the button to stay round.
        ui.spacing_mut().button_padding = vec2(6.0, 6.0);
        ui.add_sized(
            egui::Vec2::splat(height),
            egui::Button::image(image)
                .fill(palette.surface_hover)
                .corner_radius(CornerRadius::same((LINUX_CONTROL_SIZE / 2.0) as u8)),
        )
    };
    #[cfg(not(target_os = "linux"))]
    let response = {
        let image = icon.image(palette.secondary, 14.0).alt_text(tooltip);
        ui.scope(|ui| {
            caption_feedback(ui, button == WindowButton::Close);
            ui.add_sized(
                vec2(36.0, height),
                egui::Button::image(image).frame_when_inactive(false),
            )
        })
        .inner
    };
    if response.on_hover_text(tooltip).clicked() {
        ui.ctx().send_viewport_cmd(command);
    }
}

/// Windows' caption feedback: a light wash over Minimize and Maximize while
/// hovered and red under Close, each dimmer while pressed, so they show on
/// dark backgrounds too, square to meet the window's edges.
#[cfg(not(target_os = "linux"))]
fn caption_feedback(ui: &mut egui::Ui, close: bool) {
    let (hover, pressed) = if close {
        (
            Color32::from_rgb(232, 17, 35),
            Color32::from_rgb(174, 13, 26),
        )
    } else {
        (Color32::from_white_alpha(55), Color32::from_white_alpha(32))
    };
    let widgets = &mut ui.style_mut().visuals.widgets;
    for (state, fill) in [
        (&mut widgets.hovered, hover),
        (&mut widgets.active, pressed),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::NONE;
        state.corner_radius = CornerRadius::ZERO;
    }
}

fn window_resize(ui: &mut egui::Ui) {
    let (fullscreen, maximized) = ui.ctx().input(|input| {
        (
            input.viewport().fullscreen.unwrap_or(false),
            input.viewport().maximized.unwrap_or(false),
        )
    });
    if !window_resize_enabled(crate::window::custom_titlebar(), fullscreen, maximized) {
        return;
    }

    let Some(position) = ui.input(|input| input.pointer.hover_pos()) else {
        return;
    };
    let Some(direction) = resize_direction(ui.ctx().content_rect(), position) else {
        return;
    };
    ui.ctx().set_cursor_icon(direction.1);
    if ui.input(|input| input.pointer.primary_pressed()) {
        ui.ctx()
            .send_viewport_cmd(egui::ViewportCommand::BeginResize(direction.0));
    }
}

const fn window_resize_enabled(on_windows: bool, fullscreen: bool, maximized: bool) -> bool {
    on_windows && !fullscreen && !maximized
}

fn resize_direction(
    window: Rect,
    position: egui::Pos2,
) -> Option<(egui::ResizeDirection, egui::CursorIcon)> {
    if !window.contains(position) {
        return None;
    }
    let [left, right, top, bottom] = [
        position.x - window.left(),
        window.right() - position.x,
        position.y - window.top(),
        window.bottom() - position.y,
    ];
    // The border is the first WINDOW_RESIZE_BORDER points in from each
    // edge, so on a restored window the caption buttons, which start where
    // it ends, share no row with it.
    let mut x = i8::from(right < WINDOW_RESIZE_BORDER) - i8::from(left < WINDOW_RESIZE_BORDER);
    let mut y = i8::from(bottom < WINDOW_RESIZE_BORDER) - i8::from(top < WINDOW_RESIZE_BORDER);
    if y != 0 {
        x = i8::from(right <= WINDOW_RESIZE_CORNER) - i8::from(left <= WINDOW_RESIZE_CORNER);
    }
    if x != 0 {
        y = i8::from(bottom <= WINDOW_RESIZE_CORNER) - i8::from(top <= WINDOW_RESIZE_CORNER);
    }
    use egui::{CursorIcon as C, ResizeDirection as D};
    match (x, y) {
        (-1, -1) => Some((D::NorthWest, C::ResizeNwSe)),
        (1, -1) => Some((D::NorthEast, C::ResizeNeSw)),
        (-1, 1) => Some((D::SouthWest, C::ResizeNeSw)),
        (1, 1) => Some((D::SouthEast, C::ResizeNwSe)),
        (-1, 0) => Some((D::West, C::ResizeHorizontal)),
        (1, 0) => Some((D::East, C::ResizeHorizontal)),
        (0, -1) => Some((D::North, C::ResizeVertical)),
        (0, 1) => Some((D::South, C::ResizeVertical)),
        _ => None,
    }
}

pub fn blend(base: Color32, tint: Color32, amount: f32) -> Color32 {
    let a = egui::Rgba::from(base);
    let b = egui::Rgba::from(tint);
    let mixed = a * (1.0 - amount) + b * amount;
    let mut color = Color32::from(mixed);
    color[3] = 255;
    color
}

/// How long a toast takes to fade in, and to fade out at the end of its
/// life.
const TOAST_FADE_IN: f32 = 0.15;
const TOAST_FADE_OUT: f32 = 0.4;

/// How much of a toast `age` seconds old shows: it fades in and, at the end
/// of its life, out.
fn toast_opacity(age: f32) -> f32 {
    let life = crate::app::TOAST_LIFETIME.as_secs_f32();
    if age < TOAST_FADE_IN {
        age / TOAST_FADE_IN
    } else {
        ((life - age) / TOAST_FADE_OUT).clamp(0.0, 1.0)
    }
}

/// When the toasts of these `ages` next need a frame: at once while one
/// fades, otherwise when the next starts to fade out or, `unfaded`, leaves.
/// `None` with no toasts.
pub(crate) fn toast_wake(
    ages: impl Iterator<Item = f32>,
    unfaded: bool,
) -> Option<std::time::Duration> {
    let life = crate::app::TOAST_LIFETIME.as_secs_f32();
    ages.map(|age| {
        let fades_out = life - TOAST_FADE_OUT;
        let wait = if unfaded {
            life - age
        } else if age < TOAST_FADE_IN || age >= fades_out {
            0.0
        } else {
            fades_out - age
        };
        std::time::Duration::from_secs_f32(wait.max(0.0))
    })
    .min()
}

fn toasts(app: &mut App, ctx: &egui::Context, bottom_offset: f32) {
    if app.toasts.is_empty() {
        return;
    }
    let palette = app.palette;
    egui::Area::new(egui::Id::new("toasts"))
        .anchor(Align2::RIGHT_BOTTOM, vec2(-20.0, -bottom_offset))
        .order(egui::Order::Tooltip)
        .interactable(false)
        // Each toast fades itself in; the area's own fade would ask for
        // frames at the display's rate on top.
        .fade_in(false)
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            for toast in &app.toasts {
                let age = toast.created.elapsed().as_secs_f32();
                ui.set_opacity(toast_opacity(age));
                Frame::new()
                    .fill(palette.overlay)
                    .stroke(Stroke::new(1.0, palette.outline))
                    .corner_radius(CornerRadius::same(theme::RADIUS))
                    .inner_margin(Margin::symmetric(14, 10))
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 4],
                        blur: 16,
                        spread: 0,
                        color: palette.shadow,
                    })
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (icon, color) = match toast.kind {
                                ToastKind::Info => (Icon::CircleCheck, palette.accent),
                                ToastKind::Error => (Icon::CircleAlert, palette.danger),
                            };
                            theme::icon(ui, icon, 16.0, color);
                            // Laid out at its own width. The area
                            // remembers its size, so after a short toast a
                            // label left to wrap at the area's width broke
                            // long messages on every word.
                            let galley = ui.painter().layout(
                                toast.message.clone(),
                                theme::medium(13.5),
                                palette.text,
                                280.0,
                            );
                            ui.add(egui::Label::new(galley));
                        });
                    });
            }
        });
}

#[cfg(test)]
mod main_min_size_tests {
    use super::*;

    /// The panels ask for more than a portrait monitor holds, and get what
    /// it does hold; a small one keeps the base minimum.
    #[test]
    fn the_minimum_fits_a_portrait_monitor() {
        let size = |monitor: Option<Vec2>| main_min_size(600.0, true, true, monitor, 1.0);
        let wanted = size(None);
        assert!(wanted.x > 1080.0 && wanted.y == 520.0, "{wanted:?}");
        for monitor in [1080.0, 864.0] {
            let held = size(Some(vec2(monitor, 1920.0)));
            assert_eq!(held, vec2(monitor - 16.0, 520.0));
        }
        assert_eq!(size(Some(vec2(2560.0, 1440.0))), wanted);
        assert_eq!(size(Some(vec2(720.0, 1280.0))), vec2(760.0, 520.0));
        for unknown in [0.0, f32::NAN, f32::INFINITY] {
            assert_eq!(size(Some(vec2(unknown, unknown))), wanted, "{unknown}");
        }
        assert_eq!(
            main_min_size(0.0, false, false, None, 1.0),
            vec2(760.0, 520.0)
        );
    }

    /// A zoom makes the interface, and so its minimum, larger on the screen,
    /// but a laptop's screen at twice the size still holds the window, and
    /// never at less than the minimum without a zoom.
    #[test]
    fn the_minimum_at_a_large_zoom_still_fits_the_monitor() {
        let laptop = vec2(1440.0, 900.0);
        for zoom in [0.5, 1.0, 1.25, 1.5, 1.75, 2.0, 2.5] {
            for panel in [false, true] {
                let points = main_min_size(440.0, true, panel, Some(laptop / zoom), zoom);
                let on_screen = points * zoom;
                assert!(
                    on_screen.x < laptop.x && on_screen.y < laptop.y,
                    "{on_screen:?} at {zoom}"
                );
                let least = Vec2::from(crate::window::MAIN_MIN_SIZE) * zoom.min(1.0);
                assert!(
                    on_screen.x >= least.x - 0.1 && on_screen.y >= least.y - 0.1,
                    "{on_screen:?} at {zoom}"
                );
            }
        }
        // Where the monitor has the room, the minimum is the interface's own.
        assert_eq!(
            main_min_size(440.0, true, false, Some(laptop / 1.5), 1.5),
            vec2(760.0, 520.0)
        );
    }
}

#[cfg(test)]
mod toast_tests {
    use super::*;
    use std::time::Duration;

    /// Toasts ask for frames only while one fades in or out, and wait for
    /// the next fade otherwise. Unfaded, they wait until one leaves.
    #[test]
    fn toasts_wake_the_window_only_to_fade() {
        let wake = |ages: &[f32], unfaded| toast_wake(ages.iter().copied(), unfaded);
        assert_eq!(wake(&[], false), None);
        assert_eq!(wake(&[0.05], false), Some(Duration::ZERO));
        let held = wake(&[1.0], false).unwrap().as_secs_f32();
        assert!((held - 1.8).abs() < 1e-3, "{held}");
        assert_eq!(wake(&[1.0, 2.9], false), Some(Duration::ZERO));
        let leaves = wake(&[1.0], true).unwrap().as_secs_f32();
        assert!((leaves - 2.2).abs() < 1e-3, "{leaves}");
        assert!(toast_opacity(0.05) < 0.5);
        assert_eq!(toast_opacity(1.0), 1.0);
        assert!(toast_opacity(3.1) < 0.5);
    }
}

#[cfg(test)]
mod window_chrome_tests {
    use super::*;

    /// A window with the custom title bar has no frame, so its top bar is the
    /// only thing to drag it by. Keying this on the macOS title-bar inset,
    /// which is zero on Windows, once left it immovable.
    #[test]
    fn the_borderless_windows_window_drags_by_its_top_bar() {
        assert!(titlebar_drags(false, true, false));
        assert!(titlebar_drags(true, false, false));
        assert!(!titlebar_drags(false, true, true));
        assert!(!titlebar_drags(true, false, true));
        assert!(!titlebar_drags(false, false, false));
    }

    /// A title bar is no stop for the Tab key: the top bar's own controls
    /// take it.
    #[test]
    fn the_title_bar_drag_area_takes_no_keyboard_focus() {
        let ctx = egui::Context::default();
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 40.0));
        let tab = egui::Event::Key {
            key: egui::Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let mut id = None;
        for events in [vec![], vec![tab], vec![]] {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| id = Some(titlebar_area(ui, rect).id));
            output.textures_delta.clear();
        }
        assert!(id.is_some());
        assert_ne!(ctx.memory(|memory| memory.focused()), id);
    }

    #[test]
    fn the_side_panels_drag_a_window_without_a_native_title_bar() {
        assert!(titlebar_spans_window(true, false));
        assert!(titlebar_spans_window(false, true));
        assert!(!titlebar_spans_window(false, false));
    }

    #[test]
    fn chrome_visibility_matches_window_state() {
        assert!(windows_chrome_visible(true, false));
        assert!(!windows_chrome_visible(true, true));
        assert!(!windows_chrome_visible(false, false));
        assert!(window_resize_enabled(true, false, false));
        assert!(!window_resize_enabled(true, false, true));
        assert!(!window_resize_enabled(true, true, false));
        assert!(!window_resize_enabled(false, false, false));
    }

    #[test]
    fn caption_space_belongs_to_the_outermost_header() {
        let values = |queue, lyrics| {
            let space = controls_reservation(
                true,
                false,
                queue,
                lyrics,
                f32::INFINITY,
                WINDOWS_WINDOW_CONTROLS_WIDTH,
            );
            [
                space.topbar_width,
                space.topbar_top,
                space.queue_top,
                space.lyrics_top,
            ]
        };
        assert_eq!(
            values(false, false),
            [WINDOWS_WINDOW_CONTROLS_WIDTH, 0.0, 0.0, 0.0]
        );
        assert_eq!(
            values(true, false),
            [0.0, 0.0, WINDOWS_WINDOW_CONTROLS_HEIGHT, 0.0]
        );
        assert_eq!(
            values(false, true),
            [0.0, 0.0, 0.0, WINDOWS_WINDOW_CONTROLS_HEIGHT]
        );
        assert_eq!(
            values(true, true),
            [0.0, 0.0, WINDOWS_WINDOW_CONTROLS_HEIGHT, 0.0]
        );
        assert_eq!(
            controls_reservation(
                true,
                true,
                true,
                true,
                f32::INFINITY,
                WINDOWS_WINDOW_CONTROLS_WIDTH,
            ),
            WindowControlsReservation {
                topbar_width: 0.0,
                topbar_top: 0.0,
                queue_top: 0.0,
                lyrics_top: 0.0,
            }
        );
    }

    #[test]
    fn minimum_windows_window_stacks_caption_space_above_the_topbar() {
        let available = 760.0 - 250.0;
        let space = controls_reservation(
            true,
            false,
            false,
            false,
            available,
            WINDOWS_WINDOW_CONTROLS_WIDTH,
        );
        assert_eq!(space.topbar_width, 0.0);
        assert_eq!(space.topbar_top, WINDOWS_WINDOW_CONTROLS_HEIGHT);

        let inline = controls_reservation(
            true,
            false,
            false,
            false,
            WINDOWS_MIN_INLINE_TOPBAR_WIDTH,
            WINDOWS_WINDOW_CONTROLS_WIDTH,
        );
        assert_eq!(inline.topbar_width, WINDOWS_WINDOW_CONTROLS_WIDTH);
        assert_eq!(inline.topbar_top, 0.0);
    }

    /// GNOME's default layout keeps only Close on the right, so the top bar
    /// gives up less width, and a layout with every button on the left
    /// takes none from the right-hand header.
    #[test]
    fn the_right_hand_reservation_follows_the_buttons_there() {
        let close_only = 28.0 + 8.0 + 14.0;
        let narrow = WINDOWS_MIN_INLINE_TOPBAR_WIDTH - WINDOWS_WINDOW_CONTROLS_WIDTH + close_only;
        let space = controls_reservation(true, false, false, false, narrow, close_only);
        assert_eq!(space.topbar_width, close_only);
        assert_eq!(space.topbar_top, 0.0);

        for (queue, lyrics) in [(false, false), (true, false), (false, true)] {
            assert_eq!(
                controls_reservation(true, false, queue, lyrics, narrow, 0.0),
                WindowControlsReservation {
                    topbar_width: 0.0,
                    topbar_top: 0.0,
                    queue_top: 0.0,
                    lyrics_top: 0.0,
                }
            );
        }
    }

    #[test]
    fn resize_hit_test_covers_edges_and_corners() {
        use egui::ResizeDirection as D;

        let window = Rect::from_min_max(egui::pos2(20.0, 30.0), egui::pos2(120.0, 110.0));
        for (position, expected) in [
            (egui::pos2(21.0, 31.0), Some(D::NorthWest)),
            (egui::pos2(70.0, 31.0), Some(D::North)),
            (egui::pos2(119.0, 31.0), Some(D::NorthEast)),
            (egui::pos2(21.0, 70.0), Some(D::West)),
            (egui::pos2(70.0, 70.0), None),
            (egui::pos2(119.0, 70.0), Some(D::East)),
            (egui::pos2(21.0, 109.0), Some(D::SouthWest)),
            (egui::pos2(70.0, 109.0), Some(D::South)),
            (egui::pos2(119.0, 109.0), Some(D::SouthEast)),
        ] {
            assert_eq!(
                resize_direction(window, position).map(|hit| hit.0),
                expected
            );
        }
    }

    /// Windows' buttons reach the top right corner of a maximized window,
    /// so a pointer pushed along the top edge or into the corner lands on
    /// them. Otherwise they start where the resize border ends, with no gap
    /// between.
    #[test]
    fn windows_buttons_reach_the_edges_the_resize_border_leaves() {
        use egui::ResizeDirection as D;
        assert_eq!(windows_buttons(true, 48.0), (0.0, 48.0));
        let (inset, height) = windows_buttons(false, 48.0);
        assert_eq!(inset + height, 48.0, "down to the header's foot");
        let window = Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(800.0, 600.0));
        let at = |x, y| resize_direction(window, egui::pos2(x, y)).map(|hit| hit.0);
        assert_eq!(at(800.0 - inset - 0.5, inset + 0.5), None, "the buttons");
        assert_eq!(
            at(800.0 - inset - 0.5, inset),
            None,
            "the buttons' top row is not also the resize border"
        );
        assert_eq!(at(700.0, inset - 0.5), Some(D::North));
        assert_eq!(at(800.0 - inset + 0.5, 20.0), Some(D::East));
    }

    /// The buttons Windows' controls draw fill the top right corner of a
    /// maximized window and stop at the resize border of a restored one.
    #[cfg(not(target_os = "linux"))]
    #[test]
    fn windows_buttons_are_drawn_from_the_edges_they_reach() {
        let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(800.0, 600.0));
        let palette = theme::Palette::dark();
        for maximized in [true, false] {
            let ctx = egui::Context::default();
            for _ in 0..3 {
                let mut input = egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                };
                let viewport = input.viewports.entry(egui::ViewportId::ROOT).or_default();
                viewport.maximized = Some(maximized);
                let mut output = ctx.run_ui(input, |ui| caption_buttons(ui, &palette));
                output.textures_delta.clear();
            }
            let id = egui::Id::new("windows-window-controls");
            let buttons = ctx.memory(|memory| memory.area_rect(id));
            let (inset, height) = windows_buttons(maximized, WINDOWS_WINDOW_CONTROLS_HEIGHT);
            let expected = Rect::from_min_max(
                egui::pos2(800.0 - inset - 3.0 * 36.0, inset),
                egui::pos2(800.0 - inset, WINDOWS_WINDOW_CONTROLS_HEIGHT),
            );
            assert_eq!(buttons, Some(expected), "maximized: {maximized}");
            assert_eq!(expected.height(), height);
        }
    }
}
