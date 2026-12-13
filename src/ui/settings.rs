//! The Settings page.

use egui::{Align, CornerRadius, Frame, Layout, Margin, Stroke, Vec2, vec2};

use crate::api::models::pick_image;
use crate::app::App;
use crate::model::{Action, Dialog};
use crate::settings::ThemeChoice;
use crate::storage::Size;
use crate::theme::{self, Icon, Palette, custom::display_name};
use crate::winamp::SkinKind;

use super::skin_cards::{self, Card};
use super::widgets;
use crate::skin_previews::BUILT_IN;

const PLAYBACK_DIRTY_ID: &str = "playback-settings-dirty";

/// The space between choices in a settings row.
const CHOICE_GAP: f32 = 6.0;

/// The audio cache switch and the space before its sizes.
const AUDIO_CACHE_SWITCH_WIDTH: f32 = 40.0 + 6.0 + 2.0 * CHOICE_GAP;

/// The width a row of `soft_button` choices needs, measured before drawing
/// it so a settings row can make room.
fn choices_width<'a>(ui: &egui::Ui, labels: impl IntoIterator<Item = &'a str>) -> f32 {
    let widths: Vec<f32> = labels
        .into_iter()
        .map(|label| theme::soft_button_width(ui, label))
        .collect();
    widths.iter().sum::<f32>() + CHOICE_GAP * widths.len().saturating_sub(1) as f32
}

/// Lays out `count` choices side by side when `width` fits, or in a column
/// when even a line of their own is too narrow. Side by side the row runs
/// right to left, so the column is drawn in reverse to read in the same
/// order from top to bottom.
fn choices(
    ui: &mut egui::Ui,
    width: f32,
    count: usize,
    mut choice: impl FnMut(&mut egui::Ui, usize),
) {
    if ui.available_width() >= width {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = CHOICE_GAP;
            for index in 0..count {
                choice(ui, index);
            }
        });
    } else {
        ui.with_layout(Layout::top_down(Align::Max), |ui| {
            ui.spacing_mut().item_spacing.y = CHOICE_GAP;
            for index in (0..count).rev() {
                choice(ui, index);
            }
        });
    }
}

/// A settings slider's rail: egui's own, with the filled part of it in the
/// accent colour.
fn slider_rail_style(style: &mut egui::Style, palette: &Palette) {
    style.visuals.selection.bg_fill = palette.accent;
    style.visuals.slider_trailing_fill = true;
}

/// Shapes a settings slider's value box like the pill-shaped buttons in the
/// other settings rows.
fn slider_value_style(style: &mut egui::Style, palette: &Palette) {
    style.visuals.widgets.inactive.bg_fill = palette.surface;
    style.visuals.widgets.hovered.bg_fill = palette.surface_hover;
    style.visuals.widgets.active.bg_fill = palette.surface_active;
    let pill = CornerRadius::same(14);
    for widget in [
        &mut style.visuals.widgets.inactive,
        &mut style.visuals.widgets.hovered,
        &mut style.visuals.widgets.active,
        &mut style.visuals.widgets.open,
    ] {
        widget.corner_radius = pill;
    }
    style
        .text_styles
        .insert(egui::TextStyle::Button, theme::medium(13.0));
    style.spacing.button_padding = Vec2::new(12.0, 6.0);
}

/// A settings slider with its value box beside it, where egui's own slider
/// would put it. The two are drawn apart so each keeps its own rounding: a
/// pill-shaped rail would carry its accent fill past the handle. `slider`
/// and `value` set up each part for `number` over `range`.
fn setting_slider<N: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    palette: &Palette,
    number: &mut N,
    range: std::ops::RangeInclusive<N>,
    slider: impl FnOnce(egui::Slider<'_>) -> egui::Slider<'_>,
    value: impl FnOnce(egui::DragValue<'_>) -> egui::DragValue<'_>,
) -> egui::Response {
    // A settings row lays its control out from the right, so the value box
    // goes in first there to end up right of the rail.
    let right_to_left = ui.layout().prefer_right_to_left();
    ui.horizontal(|ui| {
        let rail = |ui: &mut egui::Ui, number: &mut N| {
            ui.scope(|ui| {
                slider_rail_style(ui.style_mut(), palette);
                ui.add(slider(egui::Slider::new(number, range.clone())).show_value(false))
            })
            .inner
        };
        let field = |ui: &mut egui::Ui, number: &mut N| {
            ui.scope(|ui| {
                slider_value_style(ui.style_mut(), palette);
                ui.add(value(egui::DragValue::new(number).range(range.clone())))
            })
            .inner
        };
        if right_to_left {
            let typed = field(ui, number);
            rail(ui, number) | typed
        } else {
            let moved = rail(ui, number);
            moved | field(ui, number)
        }
    })
    .inner
}

/// A frame-rate dial: 30, 60, the screen's rate once known, the current rate
/// and Uncapped. Returns the rate a move lands on.
fn frame_rate_dial(ui: &mut egui::Ui, palette: &Palette, screen_hz: u32, fps: u32) -> Option<u32> {
    // The dial stops at the rates worth having and passes
    // through nothing in between, the way a gear lever does.
    let stops = crate::milkdrop::fps_stops(screen_hz, fps);
    let last = stops.len().saturating_sub(1);
    let mut at = stops.iter().position(|rate| *rate == fps).unwrap_or(1);
    let labels: Vec<String> = stops
        .iter()
        .map(|rate| crate::milkdrop::fps_label(*rate, screen_hz))
        .collect();
    let typed = stops.clone();
    let changed = setting_slider(
        ui,
        palette,
        &mut at,
        0..=last,
        |slider| slider.step_by(1.0),
        // A drag moves one stop every twenty points.
        |value| {
            value
                .speed(0.05)
                .custom_formatter(move |value, _| {
                    labels
                        .get((value.round().max(0.0) as usize).min(labels.len() - 1))
                        .cloned()
                        .unwrap_or_default()
                })
                .custom_parser(move |text| {
                    // A rate typed in lands on the nearest stop, since
                    // the stops are all this dial can hold.
                    let text = text.trim().to_lowercase();
                    if text.starts_with("un") {
                        return Some(typed.len().saturating_sub(1) as f64);
                    }
                    let wanted: u32 = text
                        .trim_end_matches("fps")
                        .trim()
                        .split(',')
                        .next()?
                        .trim()
                        .parse()
                        .ok()?;
                    typed
                        .iter()
                        .enumerate()
                        .filter(|(_, rate)| **rate > 0)
                        .min_by_key(|(_, rate)| rate.abs_diff(wanted))
                        .map(|(index, _)| index as f64)
                })
        },
    )
    .changed();
    if changed {
        stops.get(at).copied()
    } else {
        None
    }
}

/// A line of explanation under a skin part's title, wrapped to the width
/// like a setting row's description.
fn skin_note(ui: &mut egui::Ui, palette: &Palette, text: &str) {
    ui.add(
        egui::Label::new(
            egui::RichText::new(text)
                .font(theme::regular(12.5))
                .color(palette.secondary),
        )
        .wrap(),
    );
}

/// One kind of skin inside the mini player's section: a title that stands
/// out, and what belongs to it underneath.
fn skin_part(
    ui: &mut egui::Ui,
    palette: &Palette,
    title: &str,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    ui.horizontal(|ui| {
        let (bar, _) = ui.allocate_exact_size(vec2(4.0, 22.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(bar, CornerRadius::same(2), palette.accent);
        theme::text(ui, title, theme::bold(18.0), palette.text);
    });
    ui.add_space(6.0);
    // The skin list can arrive between a screen reader finding a switch
    // and activating it. Keep the grid's widget count out of later rows' IDs.
    ui.scope(add_contents);
    ui.add_space(14.0);
}

fn section(
    ui: &mut egui::Ui,
    palette: &Palette,
    title: &str,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    ui.add_space(10.0);
    theme::text(ui, title, theme::bold(18.0), palette.text);
    ui.add_space(8.0);
    Frame::new()
        .fill(
            palette
                .surface
                .gamma_multiply(if palette.dark { 0.7 } else { 1.0 }),
        )
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(theme::RADIUS + 2))
        // Every row leaves 10 points below itself for the next one, so the
        // bottom margin is that much less than the top one.
        .inner_margin(Margin {
            left: 20,
            right: 20,
            top: 16,
            bottom: 6,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width().min(760.0));
            add_contents(ui);
        });
    ui.add_space(8.0);
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    ui.add_space(8.0);
    theme::text(ui, "Settings", theme::bold(28.0), palette.text);
    ui.add_space(4.0);
    let dirty_id = egui::Id::new(PLAYBACK_DIRTY_ID);
    let mut playback_dirty = ui
        .data(|data| data.get_temp::<bool>(dirty_id))
        .unwrap_or(false);
    let mut changed = false;

    section(ui, &palette, "Account", |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            let avatar = app
                .user
                .as_ref()
                .and_then(|user| pick_image(&user.images, 64).map(str::to_string));
            widgets::cover(ui, &palette, avatar.as_deref(), 56.0, 28.0, Icon::User);
            ui.vertical(|ui| {
                let name = app
                    .user
                    .as_ref()
                    .map(|user| user.name().to_string())
                    .unwrap_or_default();
                theme::text(ui, name, theme::semibold(16.0), palette.text);
                if let Some(username) = app.local.connected.then(|| app.local.username.clone())
                    && !username.is_empty()
                {
                    theme::text(
                        ui,
                        format!("Connected as {username}"),
                        theme::regular(12.0),
                        palette.dim,
                    );
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::pill_button(ui, &palette, "Sign out", false).clicked() {
                    app.actions.push(Action::SignOut);
                }
            });
        });
        ui.add_space(10.0);
    });

    section(ui, &palette, "Playback on this computer", |ui| {
        let (status, detail) = match &app.local_playback {
            crate::backend::LocalPlayback::Ready => (
                "Ready",
                "Music is streamed from your server and decoded here.".to_string(),
            ),
            crate::backend::LocalPlayback::Connecting => {
                ("Starting", "Opening the audio device…".to_string())
            }
            crate::backend::LocalPlayback::Failed(message) => ("Unavailable", message.clone()),
            crate::backend::LocalPlayback::Unavailable => (
                "Not set up",
                "Sign in to your music server first.".to_string(),
            ),
        };
        widgets::setting_row(ui, &palette, &format!("Status: {status}"), &detail, |ui| {
            if app.local_ready
                && theme::soft_button(ui, &palette, Some(Icon::Refresh), "Reconnect", false)
                    .clicked()
            {
                app.actions.push(Action::RestartEngine);
            }
        });
        widgets::setting_row(
            ui,
            &palette,
            "Normalize volume",
            "Keep loud and quiet tracks at a similar level.",
            |ui| {
                if widgets::switch(
                    ui,
                    &palette,
                    "Normalize volume",
                    &mut app.settings.normalisation,
                )
                .changed()
                {
                    changed = true;
                    playback_dirty = true;
                }
            },
        );
        widgets::setting_row(
            ui,
            &palette,
            "Keep music playing when the window closes",
            // macOS has a menu bar where the others have a tray.
            super::keys::platform_shortcut(
                "Fastsonic hides to the system tray. Quit from the tray menu or with Ctrl+Q.",
                "Fastsonic hides to the menu bar. Quit from its menu-bar icon or with Cmd+Q.",
            ),
            |ui| {
                if widgets::switch(
                    ui,
                    &palette,
                    "Keep music playing when the window closes",
                    &mut app.settings.keep_playing_in_background,
                )
                .changed()
                {
                    changed = true;
                }
            },
        );
        // The macOS menu bar already draws its icon black or white to match.
        if !cfg!(target_os = "macos") {
            use crate::settings::TrayIcon;
            let icons = [
                (TrayIcon::Colour, "Colour"),
                (TrayIcon::White, "White"),
                (TrayIcon::Black, "Black"),
            ];
            let width = choices_width(ui, icons.map(|(_, label)| label));
            widgets::setting_row_sized(
                ui,
                &palette,
                "Tray icon",
                "White or black can match your panel or taskbar.",
                width,
                |ui| {
                    // Laid right to left, so the last choice goes first.
                    choices(ui, width, icons.len(), |ui, index| {
                        let (icon, label) = icons[icons.len() - 1 - index];
                        if theme::soft_button(
                            ui,
                            &palette,
                            None,
                            label,
                            app.settings.tray_icon == icon,
                        )
                        .clicked()
                            && app.settings.tray_icon != icon
                        {
                            app.settings.tray_icon = icon;
                            changed = true;
                        }
                    });
                },
            );
        }
        // Offered once the system has said what it has registered, and only
        // where something can be.
        if app.autostart.available() {
            start_with_computer_row(app, ui, &palette);
        }
        // Applied by the app's next pass (App::sync_dock_icon).
        #[cfg(target_os = "macos")]
        widgets::setting_row(
            ui,
            &palette,
            "Show in Dock",
            "When off, Fastsonic lives in the menu bar and leaves Cmd+Tab. Open it from its menu-bar icon.",
            |ui| {
                if widgets::switch(
                    ui,
                    &palette,
                    "Show in Dock",
                    &mut app.settings.mac_show_in_dock,
                )
                .changed()
                {
                    changed = true;
                }
            },
        );
        #[cfg(target_os = "macos")]
        widgets::setting_row(
            ui,
            &palette,
            "MacBook notch widget",
            "While Fastsonic is in the background, hover over the notch to see what is playing and control it.",
            |ui| {
                if widgets::switch(
                    ui,
                    &palette,
                    "MacBook notch widget",
                    &mut app.settings.mac_notch_widget,
                )
                .changed()
                {
                    changed = true;
                }
            },
        );
        widgets::setting_row(
            ui,
            &palette,
            "Automatic update checks",
            "Checks GitHub once a day. No personal data is sent.",
            |ui| {
                if widgets::switch(
                    ui,
                    &palette,
                    "Automatic update checks",
                    &mut app.settings.check_for_updates,
                )
                .changed()
                {
                    changed = true;
                }
            },
        );
        if cfg!(target_os = "linux") {
            let backends = [
                ("rodio", "ALSA (rodio)"),
                ("pulseaudio", "PulseAudio / PipeWire"),
            ];
            let width = choices_width(ui, backends.map(|(_, label)| label));
            widgets::setting_row_sized(
                ui,
                &palette,
                "Audio output",
                "PulseAudio also covers PipeWire. Rodio talks to ALSA directly.",
                width,
                |ui| {
                    let current = app
                        .settings
                        .platform_backend()
                        .unwrap_or_else(|| "rodio".into());
                    choices(ui, width, backends.len(), |ui, index| {
                        let (backend, label) = backends[index];
                        if theme::soft_button(ui, &palette, None, label, current == backend)
                            .clicked()
                            && current != backend
                        {
                            app.settings.audio_backend = Some(backend.to_string());
                            changed = true;
                            playback_dirty = true;
                        }
                    });
                },
            );
        }
        #[cfg(windows)]
        widgets::setting_row(
            ui,
            &palette,
            "Output buffer",
            "More buffering can prevent clicks on busy computers. Less buffering makes controls respond sooner.",
            |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let current = app.settings.audio_buffer_ms;
                    for ms in [50u32, 100, 200] {
                        let label = format!("{ms} ms");
                        if theme::soft_button(ui, &palette, None, &label, current == ms).clicked()
                            && current != ms
                        {
                            app.settings.audio_buffer_ms = ms;
                            changed = true;
                            playback_dirty = true;
                        }
                    }
                });
            },
        );
        let cache_sizes = [(4096u64, "4 GB"), (1024, "1 GB"), (512, "512 MB")];
        let cache_width = if app.settings.audio_cache {
            AUDIO_CACHE_SWITCH_WIDTH + choices_width(ui, cache_sizes.map(|(_, label)| label))
        } else {
            0.0
        };
        widgets::setting_row_sized(
            ui,
            &palette,
            "Audio cache",
            "Save downloaded audio for later playback.",
            cache_width,
            |ui| {
                // The control area lays out right-to-left: add the rightmost item first.
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if widgets::switch(ui, &palette, "Audio cache", &mut app.settings.audio_cache)
                        .changed()
                    {
                        changed = true;
                        playback_dirty = true;
                    }
                    if app.settings.audio_cache {
                        ui.add_space(6.0);
                        for (mb, label) in cache_sizes {
                            if theme::soft_button(
                                ui,
                                &palette,
                                None,
                                label,
                                app.settings.audio_cache_mb == mb,
                            )
                            .clicked()
                                && app.settings.audio_cache_mb != mb
                            {
                                app.settings.audio_cache_mb = mb;
                                changed = true;
                                playback_dirty = true;
                            }
                        }
                    }
                });
            },
        );
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if playback_dirty {
                if theme::pill_button(ui, &palette, "Apply and restart playback", true).clicked() {
                    app.actions.push(Action::RestartEngine);
                    playback_dirty = false;
                }
                theme::subtle(
                    ui,
                    &palette,
                    "Restart local playback to apply these settings.",
                );
            } else {
                theme::subtle(ui, &palette, "Playback settings applied.");
            }
        });
        ui.add_space(10.0);
    });

    section(ui, &palette, "Appearance", |ui| {
        let problem = app
            .custom_themes
            .detail(app.settings.custom_theme.as_deref());
        let detail = if problem.is_empty() {
            format!(
                "Palette files in {} are listed after the built-in themes.",
                app.dirs.themes_dir().display()
            )
        } else {
            problem
        };
        let buttons_width = theme_buttons_width(ui);
        widgets::setting_row_sized(
            ui,
            &palette,
            "Theme",
            &detail,
            THEME_PICKER_WIDTH.max(buttons_width),
            |ui| {
                ui.with_layout(Layout::top_down(Align::Max), |ui| {
                    theme_picker(app, ui);
                    theme_buttons(app, ui, buttons_width);
                });
            },
        );
        if app.settings.custom_theme.is_none() && app.settings.theme == ThemeChoice::System {
            for dark in [false, true] {
                pair_row(app, ui, dark);
            }
        }
        widgets::setting_row(
            ui,
            &palette,
            "Colour from album art",
            "Use the current cover's colour on pages and the player bar.",
            |ui| {
                if widgets::switch(
                    ui,
                    &palette,
                    "Colour from album art",
                    &mut app.settings.accent_from_art,
                )
                .changed()
                {
                    changed = true;
                }
            },
        );
        {
            use crate::settings::PlayerBarVis;
            let modes = [
                (PlayerBarVis::Off, "Off"),
                (PlayerBarVis::Spectrum, "Spectrum"),
                (PlayerBarVis::Waveform, "Waveform"),
            ];
            let width = choices_width(ui, modes.map(|(_, label)| label));
            widgets::setting_row_sized(
                ui,
                &palette,
                "Player bar visualizer",
                "Show the song moving behind the player bar while it plays here.",
                width,
                |ui| {
                    choices(ui, width, modes.len(), |ui, index| {
                        let (mode, label) = modes[index];
                        if theme::soft_button(
                            ui,
                            &palette,
                            None,
                            label,
                            app.settings.player_bar_vis == mode,
                        )
                        .clicked()
                        {
                            app.settings.player_bar_vis = mode;
                            changed = true;
                        }
                    });
                },
            );
        }
        widgets::setting_row(
            ui,
            &palette,
            "Click player bar to change visualizer",
            "Let a click on the player bar's empty space switch the visualizer.",
            |ui| {
                if widgets::switch(
                    ui,
                    &palette,
                    "Click player bar to change visualizer",
                    &mut app.settings.player_bar_vis_click,
                )
                .changed()
                {
                    changed = true;
                }
            },
        );
        widgets::setting_row(
            ui,
            &palette,
            "Frame rate",
            "How often the player bar and mini player visualizers draw. Lower rates use fewer resources. MilkDrop has its own.",
            |ui| {
                if let Some(rate) = frame_rate_dial(
                    ui,
                    &palette,
                    app.visualiser_screen_hz(),
                    app.settings.visualizer_fps,
                ) {
                    app.settings.visualizer_fps = rate;
                    changed = true;
                }
            },
        );
        widgets::setting_row(
            ui,
            &palette,
            "Compact library sidebar",
            "Show names without covers in the sidebar.",
            |ui| {
                if widgets::switch(
                    ui,
                    &palette,
                    "Compact library sidebar",
                    &mut app.settings.sidebar_compact,
                )
                .changed()
                {
                    changed = true;
                }
            },
        );
        widgets::setting_row(
            ui,
            &palette,
            "Compact track list",
            "Show each track on one line without a cover.",
            |ui| {
                if widgets::switch(
                    ui,
                    &palette,
                    "Compact track list",
                    &mut app.settings.tracklist_compact,
                )
                .changed()
                {
                    changed = true;
                }
            },
        );
        widgets::setting_row(
            ui,
            &palette,
            "Interface zoom",
            super::keys::platform_shortcut(
                "Ctrl+Plus and Ctrl+Minus work anywhere; Ctrl+0 resets.",
                "Cmd+Plus and Cmd+Minus work anywhere; Cmd+0 resets.",
            ),
            |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let mut zoom = app.settings.zoom;
                    if theme::soft_button(ui, &palette, None, "+", false).clicked() {
                        zoom = (zoom + 0.1).min(2.5);
                    }
                    theme::text(
                        ui,
                        format!("{:.0}%", zoom * 100.0),
                        theme::medium(13.5),
                        palette.text,
                    );
                    if theme::soft_button(ui, &palette, None, "-", false).clicked() {
                        zoom = (zoom - 0.1).max(0.5);
                    }
                    if (zoom - app.settings.zoom).abs() > 0.001 {
                        app.settings.zoom = zoom;
                        ui.ctx().set_zoom_factor(zoom);
                        app.mark_settings_dirty();
                    }
                });
            },
        );
        if cfg!(target_os = "linux") {
            widgets::setting_row(
                ui,
                &palette,
                "Middle-click autoscroll",
                "Middle-click a list, then move the pointer to scroll it. Off by default, because a middle click usually pastes on Linux.",
                |ui| {
                    if widgets::switch(
                        ui,
                        &palette,
                        "Middle-click autoscroll",
                        &mut app.settings.middle_click_autoscroll,
                    )
                    .changed()
                    {
                        changed = true;
                    }
                },
            );
        }
        if cfg!(any(windows, target_os = "linux")) {
            widgets::setting_row(
                ui,
                &palette,
                "Custom title bar",
                "Draw Fastsonic's own title bar and window buttons instead of the desktop's.",
                |ui| {
                    let mut custom = app.settings.custom_titlebar;
                    if widgets::switch(ui, &palette, "Custom title bar", &mut custom).changed() {
                        app.actions.push(Action::SetCustomTitlebar(custom));
                    }
                },
            );
        }
    });

    section(ui, &palette, "Mini player", |ui| {
        widgets::setting_row(
            ui,
            &palette,
            "Show the mini player",
            super::keys::platform_shortcut(
                "Use a Winamp or Windows Media Player skin. Press Ctrl+M to return. Drop a skin on either window to add it.",
                "Use a Winamp or Windows Media Player skin. Press Cmd+Shift+M to return. Drop a skin on either window to add it.",
            ),
            |ui| {
                if theme::pill_button(ui, &palette, "Switch to it", true).clicked() {
                    app.actions.push(Action::ToggleWinampWindow);
                }
            },
        );
        let folder = app.dirs.skins_dir();
        widgets::setting_row(
            ui,
            &palette,
            "Skins folder",
            &format!(
                "Winamp and Windows Media Player skins are both kept in {}.",
                folder.display()
            ),
            |ui| {
                if theme::soft_button(ui, &palette, Some(Icon::ExternalLink), "Open folder", false)
                    .clicked()
                {
                    app.actions.push(Action::OpenSkinsFolder);
                }
            },
        );
        app.winamp.poll_choices();
        app.winamp.refresh_choices(&folder, ui.ctx());
        let choices = app.winamp.choices.clone();
        let generation = app.winamp.choices_generation();
        let listed = app.winamp.choices_known();
        app.winamp.previews.begin(
            ui.ctx(),
            &app.dirs.skin_preview_dir(),
            &choices,
            generation,
            listed,
        );
        let showing = app
            .settings
            .skin
            .as_deref()
            .and_then(|name| choices.iter().position(|choice| choice.name == name));
        skin_part(ui, &palette, "Winamp", |ui| {
            skin_note(
                ui,
                &palette,
                "Classic .wsz skins. Find more at the Winamp Skin Museum.",
            );
            ui.add_space(6.0);
            if theme::soft_button(ui, &palette, Some(Icon::Globe), "Skin Museum", false).clicked() {
                app.actions
                    .push(Action::OpenUrl("https://skins.webamp.org/".into()));
            }
            ui.add_space(6.0);
            let kept: Vec<usize> = (0..choices.len())
                .filter(|index| choices[*index].kind == SkinKind::Winamp)
                .collect();
            let mut cards = vec![Card {
                key: BUILT_IN,
                label: "Fastsonic",
            }];
            cards.extend(kept.iter().map(|index| Card {
                key: &choices[*index].name,
                label: choices[*index].label(),
            }));
            // With a Windows Media Player skin on, nothing here is.
            let current = match showing {
                None => Some(0),
                Some(index) => kept.iter().position(|kept| *kept == index).map(|at| at + 1),
            };
            let picked = skin_cards::grid(ui, &palette, &mut app.winamp.previews, &cards, current);
            if let Some(picked) = picked
                && Some(picked) != current
            {
                app.actions.push(Action::SetSkin(
                    picked
                        .checked_sub(1)
                        .map(|at| choices[kept[at]].name.clone()),
                ));
            }
        });
        skin_part(ui, &palette, "Windows Media Player", |ui| {
            skin_note(
                ui,
                &palette,
                "Windows Media Player .wmz skins. Find more in the Internet Archive's collection.",
            );
            ui.add_space(6.0);
            if theme::soft_button(
                ui,
                &palette,
                Some(Icon::Globe),
                "Windows Media Player Skins Collection",
                false,
            )
            .clicked()
            {
                app.actions.push(Action::OpenUrl(
                    "https://archive.org/details/windowsmediaplayerskinscollection".into(),
                ));
            }
            let kept: Vec<usize> = (0..choices.len())
                .filter(|index| choices[*index].kind == SkinKind::WindowsMediaPlayer)
                .collect();
            ui.add_space(6.0);
            // What comes with the app is not an installed skin.
            if kept
                .iter()
                .all(|index| crate::skin::SHIPPED.contains(&choices[*index].name.as_str()))
            {
                skin_note(ui, &palette, "None installed yet.");
            }
            if !kept.is_empty() {
                let cards: Vec<Card> = kept
                    .iter()
                    .map(|index| Card {
                        key: &choices[*index].name,
                        label: choices[*index].label(),
                    })
                    .collect();
                let current = showing.and_then(|index| kept.iter().position(|kept| *kept == index));
                let picked =
                    skin_cards::grid(ui, &palette, &mut app.winamp.previews, &cards, current);
                if let Some(picked) = picked
                    && Some(picked) != current
                {
                    app.actions
                        .push(Action::SetSkin(Some(choices[kept[picked]].name.clone())));
                }
            }
        });
        app.winamp.previews.finish();
        widgets::setting_row(
            ui,
            &palette,
            "Random skin",
            "Pick another skin each time the mini player opens.",
            |ui| {
                let mut random = app.settings.random_skin;
                if widgets::switch(ui, &palette, "Random skin", &mut random).changed() {
                    app.actions.push(Action::SetRandomSkin(random));
                }
            },
        );
        widgets::setting_row(
            ui,
            &palette,
            "Size",
            "Whole-number scaling keeps skin pixels sharp.",
            |ui| {
                let scale = crate::winamp::WinampState::scale(
                    &app.settings,
                    ui.ctx().pixels_per_point(),
                    &app.winamp.skin,
                );
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for candidate in 1..=crate::winamp::MAX_SCALE {
                        let label = format!("{candidate}x");
                        if theme::soft_button(ui, &palette, None, &label, candidate == scale)
                            .clicked()
                            && candidate != scale
                        {
                            app.actions.push(Action::SetSkinScale(candidate as u8));
                        }
                    }
                });
            },
        );
        widgets::setting_row(
            ui,
            &palette,
            "Always on top",
            if app.window_level_supported {
                "Keep the mini player above everything else."
            } else {
                crate::window::ON_TOP_UNAVAILABLE
            },
            |ui| {
                ui.add_enabled_ui(app.window_level_supported, |ui| {
                    let mut on_top = app.settings.winamp_on_top && app.window_level_supported;
                    if widgets::switch(ui, &palette, "Always on top", &mut on_top).changed() {
                        app.actions.push(Action::ToggleWinampOnTop);
                    }
                });
            },
        );
        if app.taskbar_hiding_supported {
            widgets::setting_row(
                ui,
                &palette,
                "Show in taskbar",
                "Keep a taskbar button for the mini player. The tray icon stays available when hidden.",
                |ui| {
                    let mut visible = app.settings.winamp_show_taskbar;
                    if widgets::switch(
                        ui,
                        &palette,
                        "Show the mini player in taskbar",
                        &mut visible,
                    )
                    .changed()
                    {
                        app.actions.push(Action::SetWinampTaskbar(visible));
                    }
                },
            );
        }
    });

    section(ui, &palette, "MilkDrop", |ui| {
        widgets::setting_row(
            ui,
            &palette,
            "MilkDrop window",
            super::keys::platform_shortcut(
                "A projectM visualiser for local playback. Open it here, from the top bar, with Ctrl+Shift+K, or from the mini player's V menu. Press ? or F1 for its shortcuts.",
                "A projectM visualiser for local playback. Open it here, from the top bar, with Cmd+Shift+K, or from the mini player's V menu. Press ? or F1 for its shortcuts.",
            ),
            |ui| {
                let mut open = app.settings.milkdrop_open;
                if widgets::switch(ui, &palette, "MilkDrop window", &mut open).changed() {
                    app.actions.push(Action::ToggleWinampMilkdrop);
                }
            },
        );
        let folder = app.dirs.milkdrop_dir();
        app.winamp.presets.refresh(&folder, Some(ui.ctx().clone()));
        let count = app.winamp.presets.count();
        let downloading = app.winamp.presets.downloading();
        widgets::setting_row(
            ui,
            &palette,
            "Presets",
            &format!(
                "{} in {}. Add .milk files here. Fastsonic downloads presets when MilkDrop first opens with an empty folder.",
                match count {
                    0 => "None yet".to_string(),
                    1 => "One preset".to_string(),
                    n => format!("{n} presets"),
                },
                folder.display(),
            ),
            |_ui| {},
        );
        // Three buttons are wider than a row's control slot; they get a
        // line of their own under the words.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for (index, pack) in crate::milkdrop::PACKS.iter().enumerate() {
                let label = match downloading {
                    Some(name) if name == pack.name => "Fetching...".to_string(),
                    _ => format!("Get {}", pack.name),
                };
                if theme::soft_button(ui, &palette, Some(Icon::Globe), &label, false)
                    .on_hover_text(pack.note)
                    .clicked()
                    && downloading.is_none()
                {
                    app.actions.push(Action::DownloadMilkdropPack(index));
                }
            }
            if theme::soft_button(ui, &palette, Some(Icon::ExternalLink), "Open folder", false)
                .clicked()
            {
                app.actions.push(Action::OpenMilkdropFolder);
            }
        });
        ui.add_space(10.0);
        widgets::setting_row(
            ui,
            &palette,
            "Time per preset",
            "How long each preset plays before the next fades in.",
            |ui| {
                let mut seconds = app.settings.milkdrop_seconds.clamp(2, 300);
                let changed = setting_slider(
                    ui,
                    &palette,
                    &mut seconds,
                    2..=300,
                    |slider| slider.logarithmic(true),
                    |value| value.suffix(" s"),
                )
                .changed();
                if changed {
                    app.actions.push(Action::SetMilkdropSeconds(seconds));
                }
            },
        );
        let screen_hz = app.settings.milkdrop_screen_hz;
        widgets::setting_row(
            ui,
            &palette,
            "Frame rate",
            &match screen_hz {
                hz if !crate::milkdrop::is_screen_rate(hz) => {
                    "Lower rates use fewer resources. Uncapped draws as fast as possible."
                        .to_string()
                }
                hz => format!(
                    "Your screen refreshes at {hz} Hz. Higher rates do not add visible frames. Uncapped draws as fast as possible."
                ),
            },
            |ui| {
                if let Some(rate) =
                    frame_rate_dial(ui, &palette, screen_hz, app.settings.milkdrop_fps)
                {
                    app.actions.push(Action::SetMilkdropFps(rate));
                }
            },
        );
        widgets::setting_row(
            ui,
            &palette,
            "Resolution",
            "Half and Quarter use fewer resources and scale the image back up.",
            |ui| {
                let current = app.settings.milkdrop_scale.max(1);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for (scale, label) in [(1u32, "Full"), (2, "Half"), (4, "Quarter")] {
                        if theme::soft_button(ui, &palette, None, label, scale == current).clicked()
                            && scale != current
                        {
                            app.actions.push(Action::SetMilkdropScale(scale));
                        }
                    }
                });
            },
        );
    });

    section(ui, &palette, "Equalizer", |ui| {
        widgets::setting_row(
            ui,
            &palette,
            "Equalizer",
            "A ten-band equalizer for playback on this computer. It does not affect other devices.",
            |ui| {
                let mut on = app.settings.eq_on;
                if widgets::switch(ui, &palette, "Equalizer", &mut on).changed() {
                    app.actions.push(Action::ToggleEq);
                }
            },
        );
        // The built-in presets, then the ones saved here, which carry their
        // preamp too and are the current one when both match.
        let built_in = crate::eq::PRESETS.len();
        let user_presets = app.settings.eq_user_presets.clone();
        let names: Vec<(usize, &str)> = crate::eq::PRESETS
            .iter()
            .map(|preset| preset.name)
            .chain(user_presets.iter().map(|preset| preset.name.as_str()))
            .enumerate()
            .collect();
        let current_user = user_presets.iter().position(|preset| {
            preset.bands_db == app.settings.eq_bands_db
                && preset.preamp_db == app.settings.eq_preamp_db
        });
        let current = current_user
            .map(|index| built_in + index)
            .or_else(|| {
                crate::eq::PRESETS
                    .iter()
                    .position(|preset| preset.bands_db == app.settings.eq_bands_db)
            })
            .unwrap_or(usize::MAX);
        if let Some(picked) = widgets::chips(ui, &palette, &names, current) {
            app.actions.push(match picked.checked_sub(built_in) {
                Some(user) => Action::ApplyUserEqPreset(user_presets[user].name.clone()),
                None => Action::ApplyEqPreset(picked),
            });
        }
        ui.add_space(8.0);
        eq_preset_controls(
            app,
            ui,
            current_user.map(|index| user_presets[index].name.as_str()),
        );
        ui.add_space(10.0);
        eq_curve(ui, &palette, &crate::app::eq_settings(&app.settings));
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            let on = app.settings.eq_on;
            let mut preamp = app.settings.eq_preamp_db;
            if eq_slider(ui, &palette, "Pre", &mut preamp, on) {
                app.actions.push(Action::SetEqPreamp(preamp));
            }
            for (band, hz) in crate::eq::BANDS.iter().enumerate() {
                let mut gain = app.settings.eq_bands_db[band];
                if eq_slider(ui, &palette, &hertz(*hz), &mut gain, on) {
                    app.actions.push(Action::SetEqBand(band, gain));
                }
            }
        });
        ui.add_space(10.0);
    });

    section(ui, &palette, "Storage", |ui| {
        let [art_size, audio_size, history_size] = app.storage_usage.sizes.map(Size::label);
        widgets::setting_row(
            ui,
            &palette,
            &format!("Artwork cache · {art_size}"),
            &format!("Stored in {}", app.dirs.art_cache_dir().display()),
            |ui| {
                if theme::soft_button(ui, &palette, Some(Icon::Trash), "Clear artwork", false)
                    .clicked()
                {
                    app.actions.push(Action::ClearArtCache);
                }
            },
        );
        widgets::setting_row(
            ui,
            &palette,
            &format!("Audio cache · {audio_size}"),
            &format!("Stored in {}", app.dirs.audio_cache_dir().display()),
            |ui| {
                let clearing = app.clearing_audio_cache;
                let label = if clearing {
                    "Clearing…"
                } else {
                    "Clear audio"
                };
                if ui
                    .add_enabled_ui(!clearing, |ui| {
                        theme::soft_button(ui, &palette, Some(Icon::Trash), label, false)
                    })
                    .inner
                    .clicked()
                {
                    app.actions.push(Action::ClearAudioCache);
                }
            },
        );
        widgets::setting_row(
            ui,
            &palette,
            &format!("Play history · {history_size}"),
            &format!(
                "Tracks played here are stored in {}. This file is never uploaded.",
                app.dirs.history_file().display()
            ),
            |ui| {
                if theme::soft_button(ui, &palette, Some(Icon::Trash), "Clear history", false)
                    .clicked()
                {
                    app.actions.push(Action::ClearPlayHistory);
                }
            },
        );
        widgets::setting_row(
            ui,
            &palette,
            "Sign-in",
            &format!(
                "The server's credential is kept in {}",
                app.dirs.credentials_file().display()
            ),
            |_| {},
        );
        // Sizes are measured only while they can be seen.
        if ui.is_rect_visible(ui.min_rect()) {
            app.actions.push(Action::MeasureStorage);
        }
    });

    section(ui, &palette, "About", |ui| {
        ui.horizontal(|ui| {
            let (logo, _) = ui.allocate_exact_size(Vec2::splat(40.0), egui::Sense::hover());
            theme::logo(ui, logo.center(), 40.0);
            ui.vertical(|ui| {
                theme::text(
                    ui,
                    format!("Fastsonic {}", env!("CARGO_PKG_VERSION")),
                    theme::semibold(15.0),
                    palette.text,
                );
                theme::text(
                    ui,
                    "Built with Rust and egui for self-hosted music servers.",
                    theme::regular(13.0),
                    palette.secondary,
                );
            });
        });
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(8.0);
            let check_label = if app.update_checking {
                "Checking…"
            } else {
                "Check for updates"
            };
            if theme::soft_button(ui, &palette, Some(Icon::Refresh), check_label, false).clicked()
                && !app.update_checking
            {
                app.actions.push(Action::CheckForUpdates);
            }
            if theme::soft_button(
                ui,
                &palette,
                Some(Icon::ExternalLink),
                "Release notes",
                false,
            )
            .clicked()
            {
                app.actions
                    .push(Action::OpenUrl(RELEASE_NOTES_URL.to_owned()));
            }
            if theme::soft_button(ui, &palette, Some(Icon::Info), "Keyboard shortcuts", false)
                .clicked()
            {
                app.actions.push(Action::ShowDialog(Dialog::Shortcuts));
            }
            if theme::soft_button(ui, &palette, Some(Icon::ExternalLink), "Source code", false)
                .clicked()
            {
                ui.ctx()
                    .open_url(egui::OpenUrl::new_tab(env!("CARGO_PKG_REPOSITORY")));
            }
        });
        ui.add_space(10.0);
    });

    ui.data_mut(|data| data.insert_temp(dirty_id, playback_dirty));
    if changed {
        app.actions.push(Action::SettingsChanged);
    }
}

/// The GitHub release page of the running version, opened by About's
/// Release notes button. Every release is tagged `v` and its version.
const RELEASE_NOTES_URL: &str = concat!(
    env!("CARGO_PKG_REPOSITORY"),
    "/releases/tag/v",
    env!("CARGO_PKG_VERSION")
);

/// The Theme picker, wide enough for most palette names.
const THEME_PICKER_WIDTH: f32 = 200.0;

/// The choices for starting with the computer, in reading order.
fn start_with_computer_choices() -> [(Option<crate::autostart::Start>, &'static str); 3] {
    use crate::autostart::Start;
    [
        (None, "Off"),
        (Some(Start::Window), "With the window"),
        (
            Some(Start::Hidden),
            if cfg!(target_os = "macos") {
                "In the menu bar"
            } else {
                "In the tray"
            },
        ),
    ]
}

/// What the row says under its title: how to finish a registration the
/// system holds for approval, why a start in the tray opens the window
/// while nothing keeps Fastsonic there, or what the choices do.
fn start_with_computer_detail(
    state: Option<crate::autostart::State>,
    choice: Option<crate::autostart::Start>,
    keeps_running: bool,
) -> &'static str {
    use crate::autostart::{Start, State};
    if matches!(state, Some(State::NeedsApproval(_))) && choice.is_some() {
        "Allow Fastsonic in System Settings, General, Login Items."
    } else if choice == Some(Start::Hidden) && !keeps_running {
        if cfg!(target_os = "macos") {
            "Starting in the menu bar needs Keep music playing when the window closes. Until then, the window opens."
        } else {
            "Starting in the tray needs Keep music playing when the window closes. Until then, the window opens."
        }
    } else if cfg!(target_os = "macos") {
        "Open Fastsonic when you log in, with its window or in the menu bar."
    } else {
        "Open Fastsonic when you log in, with its window or in the tray."
    }
}

/// Start with your computer: a pick shows at once and goes to the system,
/// whose own record is what the row shows after (App::refresh_autostart).
fn start_with_computer_row(app: &mut App, ui: &mut egui::Ui, palette: &Palette) {
    let current = app.autostart.shown();
    let detail = start_with_computer_detail(
        app.autostart.state,
        current,
        app.settings.keep_playing_in_background,
    );
    let options = start_with_computer_choices();
    let width = choices_width(ui, options.map(|(_, label)| label));
    widgets::setting_row_sized(
        ui,
        palette,
        "Start with your computer",
        detail,
        width,
        |ui| {
            // Laid right to left, so the last choice goes first.
            choices(ui, width, options.len(), |ui, index| {
                let (start, label) = options[options.len() - 1 - index];
                if theme::soft_button(ui, palette, None, label, current == start).clicked()
                    && current != start
                {
                    app.actions.push(Action::SetStartWithComputer(start));
                }
            });
        },
    );
}

/// What an icon adds to a `soft_button`'s width.
const SOFT_BUTTON_ICON: f32 = 15.0 + 6.0;

const THEMES_FOLDER: &str = "Open themes folder";

const THEMES_GUIDE: &str = "How to make a theme";

/// The guide to writing a palette file for the themes folder.
const THEMES_GUIDE_URL: &str = "https://github.com/rwojsznis/fastsonic/blob/main/docs/_reference/settings-and-files.md#custom-themes";

/// The Theme row's two buttons side by side.
fn theme_buttons_width(ui: &egui::Ui) -> f32 {
    [THEMES_GUIDE, THEMES_FOLDER]
        .map(|label| theme::soft_button_width(ui, label) + SOFT_BUTTON_ICON)
        .iter()
        .sum::<f32>()
        + CHOICE_GAP
}

/// The guide to writing a theme sits beside the folder it goes in, and
/// above it when the row is narrower than `width`.
fn theme_buttons(app: &mut App, ui: &mut egui::Ui, width: f32) {
    let palette = app.palette;
    let mut buttons = |ui: &mut egui::Ui| {
        if theme::soft_button(ui, &palette, Some(Icon::Globe), THEMES_GUIDE, false).clicked() {
            app.actions.push(Action::OpenUrl(THEMES_GUIDE_URL.into()));
        }
        if theme::soft_button(ui, &palette, Some(Icon::ExternalLink), THEMES_FOLDER, false)
            .clicked()
        {
            app.actions.push(Action::OpenThemesFolder);
        }
    };
    if ui.available_width() >= width {
        // In a right-aligned column a row runs right to left, so the guide
        // ends up at the edge, as the Skin Museum does beside Open folder.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = CHOICE_GAP;
            buttons(ui);
        });
    } else {
        ui.spacing_mut().item_spacing.y = CHOICE_GAP;
        buttons(ui);
    }
}

/// The Theme row's picker: the built-in choices, then the palette files in
/// the themes folder, by name.
fn theme_picker(app: &mut App, ui: &mut egui::Ui) {
    let selected = app
        .settings
        .custom_theme
        .as_deref()
        .map_or(app.settings.theme.label(), display_name)
        .to_owned();
    let response = egui::ComboBox::from_id_salt("appearance-theme")
        .selected_text(selected.as_str())
        .width(THEME_PICKER_WIDTH.min(ui.available_width()))
        .show_ui(ui, |ui| {
            for choice in ThemeChoice::ALL {
                let shown = app.settings.custom_theme.is_none() && app.settings.theme == choice;
                if ui.selectable_label(shown, choice.label()).clicked() {
                    app.actions.push(Action::SetTheme(choice));
                }
            }
            if !app.custom_themes.themes().is_empty() {
                ui.separator();
            }
            for theme in app.custom_themes.themes() {
                let shown = app.settings.custom_theme.as_deref() == Some(theme.filename.as_str());
                if ui
                    .selectable_label(shown, display_name(&theme.filename))
                    .clicked()
                {
                    app.actions
                        .push(Action::SetCustomTheme(theme.filename.clone()));
                }
            }
        });
    // Opening the picker lists the folder again, so a file added or edited
    // while Settings is open shows up.
    if response.response.clicked() {
        app.actions.push(Action::ReloadThemes);
    }
    response.response.widget_info(|| {
        let mut info =
            egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, ui.is_enabled(), "Theme");
        info.current_text_value = Some(selected.clone());
        info
    });
}

/// Follow system's theme for light or dark mode: Fastsonic's own, or a
/// palette file of that base.
fn pair_row(app: &mut App, ui: &mut egui::Ui, dark: bool) {
    let palette = app.palette;
    let (title, usage) = if dark {
        (
            "Dark mode theme",
            "Used while your computer is in dark mode. Only dark themes are listed.",
        )
    } else {
        (
            "Light mode theme",
            "Used while your computer is in light mode. Only light themes are listed.",
        )
    };
    let problem = app
        .custom_themes
        .pair_detail(&app.settings.theme_pair, dark);
    let detail = if problem.is_empty() {
        usage.to_owned()
    } else {
        problem
    };
    widgets::setting_row_sized(ui, &palette, title, &detail, THEME_PICKER_WIDTH, |ui| {
        pair_picker(app, ui, dark, title);
    });
}

fn pair_picker(app: &mut App, ui: &mut egui::Ui, dark: bool, name: &str) {
    let own = if dark {
        ThemeChoice::Dark
    } else {
        ThemeChoice::Light
    }
    .label();
    let current = app.settings.theme_pair.filename(dark).map(str::to_owned);
    let selected = current.as_deref().map_or(own, display_name).to_owned();
    let salt = if dark {
        "appearance-dark-theme"
    } else {
        "appearance-light-theme"
    };
    let response = egui::ComboBox::from_id_salt(salt)
        .selected_text(selected.as_str())
        .width(THEME_PICKER_WIDTH.min(ui.available_width()))
        .show_ui(ui, |ui| {
            if ui.selectable_label(current.is_none(), own).clicked() && current.is_some() {
                app.actions.push(Action::SetPairTheme {
                    dark,
                    filename: None,
                });
            }
            let mut themes = app.custom_themes.pair_themes(dark).peekable();
            if themes.peek().is_some() {
                ui.separator();
            }
            for theme in themes {
                let chosen = current.as_deref() == Some(theme.filename.as_str());
                if ui
                    .selectable_label(chosen, display_name(&theme.filename))
                    .clicked()
                    && !chosen
                {
                    app.actions.push(Action::SetPairTheme {
                        dark,
                        filename: Some(theme.filename.clone()),
                    });
                }
            }
        });
    // As with the Theme picker, opening it lists the folder again.
    if response.response.clicked() {
        app.actions.push(Action::ReloadThemes);
    }
    response.response.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, ui.is_enabled(), name);
        info.current_text_value = Some(selected.clone());
        info
    });
}

/// Saving the equalizer as a named preset, and deleting the saved preset
/// that is in use.
fn eq_preset_controls(app: &mut App, ui: &mut egui::Ui, current: Option<&str>) {
    let palette = app.palette;
    let name_id = ui.make_persistent_id("eq-preset-name");
    let mut name = ui.data(|data| data.get_temp::<String>(name_id).unwrap_or_default());
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(8.0);
        let field = Frame::new()
            .fill(palette.surface)
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                widgets::text_edit(
                    ui,
                    egui::TextEdit::singleline(&mut name)
                        .hint_text("Preset name")
                        .font(theme::regular(14.0))
                        .frame(egui::Frame::NONE)
                        .desired_width(160.0),
                )
            })
            .inner;
        let entered = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        let ready = !name.trim().is_empty();
        let saved = ui
            .add_enabled_ui(ready, |ui| {
                theme::soft_button(ui, &palette, Some(Icon::Plus), "Save preset", false)
            })
            .inner
            .clicked();
        if ready && (saved || entered) {
            app.actions
                .push(Action::SaveEqPreset(name.trim().to_string()));
            name.clear();
        }
        if let Some(current) = current
            && theme::soft_button(
                ui,
                &palette,
                Some(Icon::Trash),
                &format!("Delete \u{201c}{current}\u{201d}"),
                false,
            )
            .clicked()
        {
            app.actions
                .push(Action::DeleteEqPreset(current.to_string()));
        }
    });
    ui.data_mut(|data| data.insert_temp(name_id, name));
}

/// A band's frequency the short way: 60, 170, 1K, 16K.
fn hertz(hz: f32) -> String {
    if hz >= 1000.0 {
        format!("{}K", (hz / 1000.0).round() as u32)
    } else {
        format!("{}", hz.round() as u32)
    }
}

/// One vertical slider in the app's own style: the track filled from
/// 0 dB, the handle in the middle when flat, a double-click to put it
/// back there. Returns whether it moved.
fn eq_slider(ui: &mut egui::Ui, palette: &Palette, label: &str, value: &mut f32, on: bool) -> bool {
    use egui::{Rect, Stroke, pos2, vec2};
    let range = crate::eq::RANGE_DB;
    ui.vertical(|ui| {
        let (rect, response) =
            ui.allocate_exact_size(vec2(30.0, 118.0), egui::Sense::click_and_drag());
        let track = Rect::from_center_size(rect.center(), vec2(4.0, rect.height() - 20.0));
        let y_of = |db: f32| track.bottom() - (db + range) / (2.0 * range) * track.height();
        let mut changed = false;
        if response.double_clicked() {
            *value = 0.0;
            changed = true;
        } else if (response.dragged() || response.clicked())
            && let Some(pos) = response.interact_pointer_pos()
        {
            let db = (track.bottom() - pos.y) / track.height() * 2.0 * range - range;
            let db = (db.clamp(-range, range) * 10.0).round() / 10.0;
            if db != *value {
                *value = db;
                changed = true;
            }
        }
        if ui.is_rect_visible(rect) {
            let painter = ui.painter();
            painter.rect_filled(track, 2.0, palette.surface_active);
            let fill = if on { palette.accent } else { palette.dim };
            let (top, bottom) = (y_of(value.max(0.0)), y_of(value.min(0.0)));
            painter.rect_filled(
                Rect::from_min_max(pos2(track.left(), top), pos2(track.right(), bottom)),
                2.0,
                fill,
            );
            painter.hline(
                (track.left() - 3.0)..=(track.right() + 3.0),
                y_of(0.0),
                Stroke::new(1.0, palette.dim),
            );
            let handle = pos2(track.center().x, y_of(*value));
            painter.circle_filled(handle, 7.0, palette.text);
            if response.hovered() || response.dragged() {
                painter.text(
                    pos2(track.center().x, rect.top() + 2.0),
                    egui::Align2::CENTER_TOP,
                    format!("{value:+.1}"),
                    theme::regular(11.0),
                    palette.secondary,
                );
            }
        }
        theme::text(ui, label, theme::regular(11.5), palette.secondary);
        changed
    })
    .inner
}

/// The equalizer's response over the audible range, the bands marked on
/// it: the shape says what a row of numbers cannot.
fn eq_curve(ui: &mut egui::Ui, palette: &Palette, settings: &crate::eq::EqSettings) {
    use egui::{Shape, Stroke, pos2, vec2};
    let width = ui.available_width().min(720.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 120.0), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, theme::RADIUS as f32, palette.surface);
    let plot = rect.shrink2(vec2(10.0, 12.0));
    let (low, high) = (20f32.log10(), 20_000f32.log10());
    let x_of = |hz: f32| plot.left() + (hz.log10() - low) / (high - low) * plot.width();
    let y_of = |db: f32| {
        plot.center().y
            - db.clamp(-crate::eq::RANGE_DB, crate::eq::RANGE_DB) / crate::eq::RANGE_DB
                * plot.height()
                / 2.0
    };
    for db in [-12.0, -6.0, 0.0, 6.0, 12.0] {
        let color = if db == 0.0 {
            palette.dim
        } else {
            palette.outline
        };
        painter.hline(plot.x_range(), y_of(db), Stroke::new(1.0, color));
    }
    for hz in crate::eq::BANDS {
        painter.vline(x_of(hz), plot.y_range(), Stroke::new(1.0, palette.outline));
    }
    let curve = settings.curve();
    let points: Vec<egui::Pos2> = (0..=240)
        .map(|step| {
            let t = step as f32 / 240.0;
            let hz = 10f32.powf(low + t * (high - low));
            pos2(plot.left() + t * plot.width(), y_of(curve.db_at(hz)))
        })
        .collect();
    let color = if settings.on {
        palette.accent
    } else {
        palette.dim
    };
    painter.add(Shape::line(points, Stroke::new(2.0, color)));
    for (hz, db) in crate::eq::BANDS.iter().zip(settings.bands_db) {
        painter.circle_filled(pos2(x_of(*hz), y_of(db + settings.preamp_db)), 3.0, color);
    }
}

#[cfg(test)]
mod tests {
    /// Save preset saves the typed name, and the saved preset in use offers
    /// its Delete.
    #[test]
    fn equalizer_preset_controls_save_and_delete_by_name() {
        use crate::model::Action;
        use egui::accesskit::{Action as AccessibleAction, ActionRequest, TreeId};
        let root = std::env::temp_dir().join(format!(
            "fastsonic-eq-presets-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let mut app = crate::app::App::new(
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
        );
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::theme::install(&ctx);
        let frame = |app: &mut crate::app::App, current: Option<&str>, events| {
            app.actions.clear();
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 400.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| super::eq_preset_controls(app, ui, current),
            );
            output.textures_delta.clear();
            output.platform_output.accesskit_update.unwrap()
        };
        let click = |tree: &egui::accesskit::TreeUpdate, label: &str| {
            let (id, node) = tree
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some(label))
                .unwrap_or_else(|| panic!("missing {label}"));
            assert!(!node.is_disabled(), "{label} is enabled");
            vec![egui::Event::AccessKitActionRequest(ActionRequest {
                target_tree: TreeId::ROOT,
                target_node: *id,
                action: AccessibleAction::Click,
                data: None,
            })]
        };
        let tree = frame(&mut app, None, vec![]);
        assert!(
            tree.nodes
                .iter()
                .any(|(_, node)| node.label() == Some("Save preset") && node.is_disabled()),
            "nothing to save without a name"
        );
        assert!(
            !tree.nodes.iter().any(|(_, node)| node
                .label()
                .is_some_and(|label| label.starts_with("Delete"))),
            "a built-in preset cannot be deleted"
        );
        // Type into the field: focus it first, then send the text.
        let field = tree
            .nodes
            .iter()
            .find(|(_, node)| node.role() == egui::accesskit::Role::TextInput)
            .map(|(id, _)| *id)
            .expect("the name field");
        frame(
            &mut app,
            None,
            vec![egui::Event::AccessKitActionRequest(ActionRequest {
                target_tree: TreeId::ROOT,
                target_node: field,
                action: AccessibleAction::Focus,
                data: None,
            })],
        );
        frame(&mut app, None, vec![egui::Event::Text("AirPods".into())]);
        let tree = frame(&mut app, None, vec![]);
        frame(&mut app, None, click(&tree, "Save preset"));
        assert!(
            app.actions
                .iter()
                .any(|action| matches!(action, Action::SaveEqPreset(name) if name == "AirPods")),
            "{:?}",
            app.actions
        );
        let tree = frame(&mut app, Some("AirPods"), vec![]);
        frame(
            &mut app,
            Some("AirPods"),
            click(&tree, "Delete \u{201c}AirPods\u{201d}"),
        );
        assert!(
            app.actions
                .iter()
                .any(|action| matches!(action, Action::DeleteEqPreset(name) if name == "AirPods"))
        );
        app.backend.shutdown();
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn release_notes_open_the_running_version_release_page() {
        assert_eq!(
            super::RELEASE_NOTES_URL,
            format!(
                "https://github.com/rwojsznis/fastsonic/releases/tag/v{}",
                env!("CARGO_PKG_VERSION")
            )
        );
    }

    /// macOS has a menu bar where Linux and Windows have a tray, and the
    /// start-up choices say so.
    #[test]
    fn starting_hidden_names_the_menu_bar_on_macos_and_the_tray_elsewhere() {
        use crate::autostart::{Start, State};
        let [_, _, (_, hidden)] = super::start_with_computer_choices();
        let texts = [
            hidden,
            super::start_with_computer_detail(
                Some(State::On(Start::Hidden)),
                Some(Start::Hidden),
                false,
            ),
            super::start_with_computer_detail(Some(State::Off), None, true),
        ];
        for text in texts {
            if cfg!(target_os = "macos") {
                assert!(
                    text.contains("menu bar") && !text.contains("tray"),
                    "{text}"
                );
            } else {
                assert!(
                    text.contains("tray") && !text.contains("menu bar"),
                    "{text}"
                );
            }
        }
    }

    #[test]
    fn the_slider_fill_stops_under_its_handle() {
        let ctx = egui::Context::default();
        let palette = crate::theme::Palette::dark();
        crate::theme::install(&ctx);
        crate::theme::apply(&ctx, &palette);
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let mut style = (**ui.style()).clone();
            super::slider_rail_style(&mut style, &palette);
            // egui paints the accent fill this far past the handle's centre,
            // and the handle's radius is at least this for a slider of the
            // settings' height.
            let overshoot = f32::from(style.visuals.widgets.inactive.corner_radius.nw);
            let handle = style.spacing.interact_size.y / 2.5;
            assert!(overshoot < handle, "{overshoot} >= {handle}");

            super::slider_value_style(&mut style, &palette);
            assert_eq!(
                style.visuals.widgets.inactive.corner_radius,
                egui::CornerRadius::same(14)
            );
        });
        output.textures_delta.clear();
    }

    #[test]
    fn a_setting_slider_draws_its_rail_and_value_box() {
        let ctx = egui::Context::default();
        let palette = crate::theme::Palette::dark();
        crate::theme::install(&ctx);
        crate::theme::apply(&ctx, &palette);
        let mut value = 42u32;
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let response =
                super::setting_slider(ui, &palette, &mut value, 2..=300, |s| s, |v| v.suffix(" s"));
            // The rail and the box sit side by side, so together they are
            // wider than the rail alone.
            assert!(response.rect.width() > ui.spacing().slider_width);
        });
        output.textures_delta.clear();
    }
}
