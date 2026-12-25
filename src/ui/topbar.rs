//! Navigation arrows, search, and the account menu above every page.

use std::sync::Arc;

use egui::{Align, CornerRadius, Galley, Layout, Sense, Vec2, pos2, vec2};

use crate::api::models::pick_image;
use crate::app::App;
use crate::model::{Action, Page};
use crate::theme::{self, Icon, Palette};

/// The gap the bar keeps between everything it lays out.
const ITEM_SPACING: f32 = 8.0;
/// The account avatar, and the icon in each of the three buttons beside it.
const AVATAR_SIZE: f32 = 36.0;
const ICON_BUTTON_ICON: f32 = 19.0;
/// `theme::icon_button` pads its icon by 12 px.
const ICON_BUTTON_SIZE: f32 = ICON_BUTTON_ICON + 12.0;
const SPINNER_SIZE: f32 = 15.0;
/// A badge is as tall as its text plus this. The text starts 24 px in;
/// 8 px after it match the space before the icon.
const BADGE_PADDING_Y: f32 = 12.0;
const BADGE_PADDING_X: f32 = 32.0;
/// The width the search field aims for, the most it ever takes, and the
/// least it shrinks to before the badge gives up its label instead.
const SEARCH_IDEAL: f32 = 200.0;
const SEARCH_MAX: f32 = 440.0;
const SEARCH_FLOOR: f32 = 130.0;
/// Once the badge has collapsed, a right panel can still leave less than
/// the floor; the field keeps at least this much.
const SEARCH_MIN: f32 = 80.0;
/// Everything at the right end whose width never changes: the page padding,
/// the avatar, the gap the account menu leaves, the three icon buttons, and
/// the spacing between them. The cursor stops at the left edge of the last
/// button, so this counts three gaps, not four. The spinner and the badge
/// come and go, so they are measured on top.
const RIGHT_CONTROLS_WIDTH: f32 =
    super::widgets::PAGE_PADDING + AVATAR_SIZE + 4.0 + 3.0 * ICON_BUTTON_SIZE + 3.0 * ITEM_SPACING;

/// What precedes the field until the bar has drawn once: the page padding,
/// the back and forward buttons and the gaps after them.
const LEAD_GUESS: f32 = super::widgets::PAGE_PADDING + 2.0 * 32.0 + 3.0 * ITEM_SPACING + 8.0;
/// The badge collapsed to its icon: a square as tall as its 12.5 pt label.
const BADGE_CHIP: f32 = 15.0 + BADGE_PADDING_Y;

fn lead_id() -> egui::Id {
    egui::Id::new("topbar-lead")
}

/// The narrowest the bar, and so the page under it, can be before its
/// controls run into each other: the narrowest field, with the spinner and
/// the badge as an icon. Counting them even while they are away keeps the
/// panels and the window from changing width as they come and go.
pub fn least_width(ctx: &egui::Context) -> f32 {
    let lead = ctx
        .data(|data| data.get_temp(lead_id()))
        .unwrap_or(LEAD_GUESS);
    least_width_after(lead)
}

fn least_width_after(lead: f32) -> f32 {
    lead + SEARCH_MIN
        + RIGHT_CONTROLS_WIDTH
        + SPINNER_SIZE
        + ITEM_SPACING
        + ITEM_SPACING
        + BADGE_CHIP
}

/// How the top bar divides itself for one window width.
#[derive(Clone, Copy, Debug, PartialEq)]
struct TopbarFit {
    /// How wide the search field may be.
    search: f32,
    /// Whether the badge has the room to spell itself out.
    labels: bool,
}

/// Divides the bar. The search field keeps the half it has always had, but
/// never so much that the right end has to reach over it, and the badge
/// falls back to its icon before the field shrinks past reading size.
///
/// `labelled` and `icons` are what the badge asks for with and without its
/// text, each already including the spacing before it.
fn topbar_fit(room: f32, controls: f32, labelled: f32, icons: f32) -> TopbarFit {
    let ideal = (room * 0.5).clamp(SEARCH_IDEAL, SEARCH_MAX);
    let labels = room - controls - labelled >= SEARCH_FLOOR;
    let badges = if labels { labelled } else { icons };
    TopbarFit {
        search: (room - controls - badges).clamp(SEARCH_MIN, ideal),
        labels,
    }
}

/// What a badge asks of the bar, including the spacing before it.
fn badge_width(galley: Option<&Arc<Galley>>, labels: bool) -> f32 {
    galley.map_or(0.0, |galley| {
        ITEM_SPACING
            + if labels {
                galley.size().x + BADGE_PADDING_X
            } else {
                galley.size().y + BADGE_PADDING_Y
            }
    })
}

/// A pill at the right end of the bar: an icon with its label, or the icon
/// alone once the bar is too narrow to spare the room for words.
fn badge(
    ui: &mut egui::Ui,
    palette: &Palette,
    icon: Icon,
    galley: Arc<Galley>,
    labels: bool,
) -> egui::Response {
    let height = galley.size().y + BADGE_PADDING_Y;
    let size = if labels {
        vec2(galley.size().x + BADGE_PADDING_X, height)
    } else {
        Vec2::splat(height)
    };
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    // Collapsed to its icon the badge shows no text, so its label reaches a
    // screen reader as the widget's name.
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), galley.text())
    });
    ui.painter().rect_filled(
        rect,
        CornerRadius::same(14),
        palette.accent.gamma_multiply(0.16),
    );
    let icon_center = if labels {
        pos2(rect.left() + 14.0, rect.center().y)
    } else {
        rect.center()
    };
    icon.image(palette.accent, 13.0).paint_at(
        ui,
        egui::Rect::from_center_size(icon_center, Vec2::splat(13.0)),
    );
    if labels {
        ui.painter().galley(
            pos2(rect.left() + 24.0, rect.center().y - galley.size().y / 2.0),
            galley,
            palette.accent,
        );
    }
    response
}

fn nav_button(
    ui: &mut egui::Ui,
    palette: &Palette,
    icon: Icon,
    enabled: bool,
    tooltip: &str,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        Vec2::splat(32.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, tooltip));
    if ui.is_rect_visible(rect) {
        let fill = if palette.dark {
            egui::Color32::from_black_alpha(90)
        } else {
            egui::Color32::from_black_alpha(20)
        };
        ui.painter().circle_filled(rect.center(), 16.0, fill);
        let color = if !enabled {
            palette.dim
        } else if response.hovered() || response.has_focus() {
            palette.text
        } else {
            palette.secondary
        };
        theme::paint_icon(ui, icon, rect, 20.0, color);
    }
    theme::focus_ring(ui, &response);
    if enabled {
        response.on_hover_text(tooltip)
    } else {
        response
    }
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let width = ui.available_width();
    let mut window_controls = super::window_controls_reservation(
        ui.ctx(),
        app.show_queue_panel || app.show_listeners_panel,
        app.show_lyrics_panel,
        width,
    );
    // Left-hand window buttons sit above the sidebar, or above the top bar
    // when the sidebar is hidden.
    if !app.settings.sidebar_visible {
        window_controls.topbar_top = window_controls
            .topbar_top
            .max(super::left_controls_inset(ui.ctx()));
    }
    // Where the titlebar used to be: the bar grows upwards into that space and
    // its empty parts drag the window.
    let inset = theme::titlebar_inset(ui.ctx());
    let content_height = theme::top_bar_height() + inset;
    // macOS drags from a strip across the whole window (`ui::show`).
    if crate::window::custom_titlebar() {
        super::titlebar_drag(
            ui,
            egui::Rect::from_min_size(
                ui.cursor().min,
                vec2(width, content_height + window_controls.topbar_top),
            ),
        );
    }
    // Balance the custom Windows header, including the gap below its caption
    // buttons.
    let top_padding = if cfg!(windows) && crate::window::custom_titlebar() {
        4.0
    } else {
        0.0
    };
    ui.add_space(window_controls.topbar_top + top_padding);
    ui.allocate_ui_with_layout(
        vec2(width, content_height - top_padding),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.add_space(super::widgets::PAGE_PADDING);
            ui.spacing_mut().item_spacing.x = ITEM_SPACING;
            if !app.settings.sidebar_visible {
                if nav_button(
                    ui,
                    &palette,
                    Icon::PanelLeft,
                    true,
                    super::keys::platform_shortcut("Show sidebar (Ctrl+B)", "Show sidebar (Cmd+B)"),
                )
                .clicked()
                {
                    app.actions.push(Action::ToggleSidebar);
                }
                ui.add_space(2.0);
            }
            if !app.settings.sidebar_visible
                && nav_button(ui, &palette, Icon::House, true, "Home").clicked()
            {
                app.actions.push(Action::Open(Page::Home));
            }
            if nav_button(ui, &palette, Icon::ChevronLeft, app.can_go_back(), "Back").clicked() {
                app.actions.push(Action::Back);
            }
            if nav_button(
                ui,
                &palette,
                Icon::ChevronRight,
                app.can_go_forward(),
                "Forward",
            )
            .clicked()
            {
                app.actions.push(Action::Forward);
            }
            ui.add_space(8.0);

            // The badge sits at the right end but grows with its text, so
            // measure it here, before the search field takes its share.
            let update = app.update.clone();
            let update_galley = update.as_ref().map(|update| {
                ui.painter().layout_no_wrap(
                    format!("Update to {}", update.version),
                    theme::medium(12.5),
                    palette.accent,
                )
            });
            // Asked once, so the bar reserves room for exactly the spinner
            // it then draws.
            let busy = app
                .backend
                .activity()
                .busy(std::time::Duration::from_millis(1000));
            let controls = RIGHT_CONTROLS_WIDTH
                + if busy {
                    SPINNER_SIZE + ITEM_SPACING
                } else {
                    0.0
                };
            let search_room = (ui.available_width() - window_controls.topbar_width).max(0.0);
            // What sits before the field: the page padding, the navigation
            // buttons, and any window buttons. The panels beside the page
            // keep room for it (`least_width`).
            let lead = width - ui.available_width() + window_controls.topbar_width;
            ui.ctx().data_mut(|data| data.insert_temp(lead_id(), lead));
            let fit = topbar_fit(
                search_room,
                controls,
                badge_width(update_galley.as_ref(), true),
                badge_width(update_galley.as_ref(), false),
            );
            let search_width = fit.search;
            let id = egui::Id::new("global-search");
            let before = app.search.query.clone();
            if app.search.focus_requested {
                app.search.focus_requested = false;
                // As in browsers, select the query on focus so typing replaces
                // it. Apply the selection before the field draws: egui handles
                // typed text inside `TextEdit::show`, so a character arriving
                // this frame must already see the selection.
                let end = app.search.query.chars().count();
                if end > 0 {
                    let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::two(
                            egui::text::CCursor::new(0),
                            egui::text::CCursor::new(end),
                        )));
                    state.store(ui.ctx(), id);
                }
                ui.memory_mut(|memory| memory.request_focus(id));
            }
            let selected = egui::TextEdit::load_state(ui.ctx(), id)
                .and_then(|state| state.cursor.char_range())
                .is_some_and(|range| !range.is_empty());
            let response = super::widgets::search_field(
                ui,
                &palette,
                id,
                &mut app.search.query,
                "What do you want to play?",
                search_width,
            );
            // Clear empties the field and hands it focus in the same frame.
            // Neither should leave the page: only typing a query does.
            let cleared = app.search.query.is_empty() && !before.is_empty();
            if response.gained_focus() && !cleared && !matches!(app.page(), Page::Search) {
                app.actions.push(Action::Open(Page::Search));
            }
            if app.search.query != before {
                // Typing over a selection, or emptying the field, starts a
                // new query rather than editing the last one.
                if selected || app.search.query.is_empty() {
                    app.actions.push(Action::EndSearchRun);
                }
                app.search.typed_at = Some(std::time::Instant::now());
                if !cleared && !matches!(app.page(), Page::Search) {
                    app.actions.push(Action::Open(Page::Search));
                }
            }
            if response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                let query = app.search.query.clone();
                app.actions.push(Action::Search(query));
            }
            if response.has_focus() && ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                response.surrender_focus();
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(window_controls.topbar_width);
                ui.add_space(super::widgets::PAGE_PADDING);
                // Account.
                let (name, avatar) = app
                    .user
                    .as_ref()
                    .map(|user| {
                        (
                            user.name().to_string(),
                            pick_image(&user.images, 64).map(str::to_string),
                        )
                    })
                    .unwrap_or_default();
                let (rect, response) =
                    ui.allocate_exact_size(Vec2::splat(AVATAR_SIZE), Sense::click());
                let account_label = if name.is_empty() { "Account" } else { &name };
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        ui.is_enabled(),
                        account_label,
                    )
                });
                if ui.is_rect_visible(rect) {
                    let fill = if response.hovered() || response.has_focus() {
                        palette.surface_hover
                    } else {
                        palette.surface
                    };
                    ui.painter().circle_filled(rect.center(), 18.0, fill);
                    let inner = egui::Rect::from_center_size(rect.center(), Vec2::splat(28.0));
                    match avatar.as_deref() {
                        Some(url) => super::widgets::paint_cover(
                            ui,
                            &palette,
                            Some(url),
                            inner,
                            14.0,
                            Icon::User,
                            Some(app.backend.art()),
                        ),
                        None => {
                            let initial = name
                                .chars()
                                .next()
                                .unwrap_or('?')
                                .to_uppercase()
                                .to_string();
                            ui.painter()
                                .circle_filled(inner.center(), 14.0, palette.accent);
                            ui.painter().text(
                                inner.center(),
                                egui::Align2::CENTER_CENTER,
                                initial,
                                theme::bold(13.0),
                                palette.on_accent,
                            );
                        }
                    }
                }
                theme::focus_ring(ui, &response);
                let response = response.on_hover_text(&name);
                egui::Popup::menu(&response)
                    .frame(super::widgets::menu_frame(&palette))
                    .align(egui::RectAlign::BOTTOM_END)
                    .show(|ui| {
                        ui.set_width(200.0);
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.add_space(10.0);
                            theme::text(ui, &name, theme::semibold(14.0), palette.text);
                        });
                        super::widgets::menu_separator(ui, &palette);
                        if super::widgets::menu_item(ui, &palette, Some(Icon::Settings), "Settings")
                        {
                            app.actions.push(Action::Open(Page::Settings));
                        }
                        if super::widgets::menu_item(
                            ui,
                            &palette,
                            Some(Icon::Info),
                            "Keyboard shortcuts",
                        ) {
                            app.actions
                                .push(Action::ShowDialog(crate::model::Dialog::Shortcuts));
                        }
                        super::widgets::menu_separator(ui, &palette);
                        if super::widgets::menu_item(ui, &palette, Some(Icon::LogOut), "Sign out") {
                            app.actions.push(Action::SignOut);
                        }
                    });
                ui.add_space(4.0);
                if theme::icon_button(
                    ui,
                    Icon::Settings,
                    ICON_BUTTON_ICON,
                    palette.secondary,
                    palette.text,
                    "Settings",
                )
                .clicked()
                {
                    app.actions.push(Action::Open(Page::Settings));
                }
                if theme::icon_button(
                    ui,
                    Icon::AudioLines,
                    ICON_BUTTON_ICON,
                    if app.settings.milkdrop_open {
                        palette.accent
                    } else {
                        palette.secondary
                    },
                    palette.text,
                    super::keys::platform_shortcut(
                        "MilkDrop visualiser (Ctrl+Shift+K)",
                        "MilkDrop visualiser (Cmd+Shift+K)",
                    ),
                )
                .clicked()
                {
                    app.actions.push(Action::ToggleWinampMilkdrop);
                }
                if theme::icon_button(
                    ui,
                    Icon::Users,
                    ICON_BUTTON_ICON,
                    if app.show_listeners_panel {
                        palette.accent
                    } else {
                        palette.secondary
                    },
                    palette.text,
                    super::listeners::TITLE,
                )
                .clicked()
                {
                    app.actions.push(Action::ToggleListenersPanel);
                }
                // A quiet spinner once the app has been talking to the server for a
                // while, long enough that fast requests never flash it.
                if busy {
                    theme::spinner(ui, SPINNER_SIZE, palette.secondary)
                        .on_hover_text("Waiting for the server…");
                }
                // A newer release. Most people never visit a releases page,
                // so the app says so, quietly, until they do.
                if let (Some(galley), Some(update)) = (update_galley, update)
                    && badge(ui, &palette, Icon::Info, galley, fit.labels)
                        .on_hover_text(format!(
                            "Version {} is available. Open its GitHub release.",
                            update.version
                        ))
                        .clicked()
                {
                    app.actions.push(Action::OpenUrl(update.url));
                }
            });
        },
    );
}

#[cfg(test)]
mod topbar_fit_tests {
    use super::*;

    // What the badge measures for "Update to 0.11.2", including the spacing
    // before it, and collapsed to a square chip as tall as its text.
    const UPDATE: f32 = ITEM_SPACING + 152.0;
    const CHIP: f32 = ITEM_SPACING + 15.0 + BADGE_PADDING_Y;

    /// The narrowest bar the app can produce: a 760 px window, its sidebar,
    /// and the navigation buttons all taken out.
    const NARROWEST_BAR: f32 = 398.0;

    fn right_end(room: f32, labelled: f32, icons: f32) -> f32 {
        let fit = topbar_fit(room, RIGHT_CONTROLS_WIDTH, labelled, icons);
        let badges = if fit.labels { labelled } else { icons };
        RIGHT_CONTROLS_WIDTH + badges - (room - fit.search)
    }

    #[test]
    fn a_wide_bar_keeps_the_field_it_always_had() {
        let fit = topbar_fit(2000.0, RIGHT_CONTROLS_WIDTH, UPDATE, CHIP);
        assert_eq!(fit.search, SEARCH_MAX);
        assert!(fit.labels);
        // Half the room, as before, while half still fits.
        assert_eq!(
            topbar_fit(700.0, RIGHT_CONTROLS_WIDTH, 0.0, 0.0).search,
            350.0
        );
    }

    #[test]
    fn the_right_end_never_reaches_over_the_search_field() {
        let mut room = NARROWEST_BAR;
        while room <= 2400.0 {
            for (labelled, icons) in [(0.0, 0.0), (UPDATE, CHIP)] {
                let over = right_end(room, labelled, icons);
                assert!(
                    over <= 0.0,
                    "the badge overlaps the field by {over} px on a {room} px bar"
                );
            }
            room += 1.0;
        }
    }

    #[test]
    fn a_narrow_bar_trades_the_badge_label_for_its_icon() {
        assert!(topbar_fit(952.0, RIGHT_CONTROLS_WIDTH, UPDATE, CHIP).labels);
        assert!(!topbar_fit(NARROWEST_BAR, RIGHT_CONTROLS_WIDTH, UPDATE, CHIP).labels);
    }

    #[test]
    fn a_right_panel_can_narrow_search_after_the_badge_collapses() {
        let room = RIGHT_CONTROLS_WIDTH + CHIP + 100.0;
        let fit = topbar_fit(room, RIGHT_CONTROLS_WIDTH, UPDATE, CHIP);
        assert!(!fit.labels);
        assert_eq!(fit.search, 100.0);
        assert_eq!(right_end(room, UPDATE, CHIP), 0.0);
    }

    /// At the least width the panels leave it, the bar still holds the
    /// spinner and the badge beside the narrowest field.
    #[test]
    fn the_least_width_holds_every_control_beside_the_field() {
        let lead = LEAD_GUESS;
        let room = least_width_after(lead) - lead;
        let controls = RIGHT_CONTROLS_WIDTH + SPINNER_SIZE + ITEM_SPACING;
        let fit = topbar_fit(room, controls, UPDATE, CHIP);
        assert!(!fit.labels);
        assert_eq!(fit.search, SEARCH_MIN);
        assert!(controls + CHIP + fit.search <= room);
    }

    #[test]
    fn the_field_stays_readable_however_tight_the_bar_gets() {
        let mut room = NARROWEST_BAR;
        while room <= 2400.0 {
            let fit = topbar_fit(room, RIGHT_CONTROLS_WIDTH, UPDATE, CHIP);
            assert!(fit.search >= SEARCH_FLOOR, "field is {} px", fit.search);
            assert!(fit.search <= SEARCH_MAX);
            room += 1.0;
        }
    }
}
