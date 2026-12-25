//! Modal dialogs: playlist details, confirmations, shortcuts.

use egui::{Align, CornerRadius, Frame, Layout, Margin, Stroke};

use crate::app::App;
use crate::model::{Action, CoverChange, Dialog, Loadable, PlaylistEditor};
use crate::theme;

pub fn show(app: &mut App, ctx: &egui::Context) {
    super::palette::show(app, ctx);
    if super::palette::is_open(app) {
        return;
    }
    let Some(dialog) = app.dialog.clone() else {
        return;
    };
    if let Dialog::CoverArt { url, shown, title } = &dialog {
        cover_art(app, ctx, url, shown.as_deref(), title);
        return;
    }
    let palette = app.palette;
    let frame = Frame::new()
        .fill(palette.overlay)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(theme::RADIUS + 4))
        .inner_margin(Margin::same(24))
        .shadow(egui::epaint::Shadow {
            offset: [0, 10],
            blur: 40,
            spread: 0,
            color: palette.shadow,
        });
    let response = egui::Modal::new(egui::Id::new("dialog"))
        .frame(frame)
        .backdrop_color(backdrop(&palette))
        .show(ctx, |ui| {
            let cover = matches!(&dialog, Dialog::EditPlaylist(editor)
                if !matches!(editor.uploaded, Loadable::NotLoaded));
            let room = ctx.content_rect().width() - 64.0;
            ui.set_width(if cover { 510.0_f32.min(room) } else { 420.0 });
            match dialog {
                // Drawn above, each in a modal of its own.
                Dialog::CoverArt { .. } | Dialog::Palette { .. } => {}
                Dialog::CreatePlaylist { .. } => create_playlist(app, ui),
                Dialog::EditPlaylist(_) => edit_playlist(app, ui),
                Dialog::ConfirmDeletePlaylist { id, name, owned } => {
                    theme::text(
                        ui,
                        if owned {
                            "Delete playlist?"
                        } else {
                            "Remove from Your Library?"
                        },
                        theme::bold(20.0),
                        palette.text,
                    );
                    ui.add_space(8.0);
                    let body = if owned {
                        format!("Delete “{name}”? This cannot be undone.")
                    } else {
                        format!("“{name}” will no longer appear in Your Library.")
                    };
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(body)
                                .font(theme::regular(14.0))
                                .color(palette.secondary),
                        )
                        .wrap(),
                    );
                    ui.add_space(20.0);
                    buttons(ui, |ui| {
                        if theme::pill_button(
                            ui,
                            &palette,
                            if owned { "Delete" } else { "Remove" },
                            true,
                        )
                        .clicked()
                        {
                            app.actions.push(Action::DeletePlaylist(id.clone()));
                        }
                        if theme::pill_button(ui, &palette, "Cancel", false).clicked() {
                            app.actions.push(Action::CloseDialog);
                        }
                    });
                }
                Dialog::Shortcuts => {
                    theme::text(ui, "Keyboard shortcuts", theme::bold(20.0), palette.text);
                    ui.add_space(12.0);
                    // `theme::text` truncates, which in a grid makes each cell
                    // claim almost no width and turns "Ctrl+Shift+A" into
                    // "Ctrl…". A shortcut is unusable when abbreviated, so
                    // these cells are sized to their content.
                    let cell = |ui: &mut egui::Ui, text: &str, font: egui::FontId, color| {
                        ui.add(
                            egui::Label::new(egui::RichText::new(text).font(font).color(color))
                                .extend()
                                .selectable(false),
                        );
                    };
                    // The list is longer than a small screen is tall, so it
                    // scrolls inside the dialog rather than running off the
                    // bottom with the Done button beyond reach.
                    let room = ui.ctx().content_rect().height() - 190.0;
                    crate::autoscroll::show(
                        ui,
                        egui::ScrollArea::vertical()
                            .max_height(room.max(120.0))
                            .auto_shrink([false, true]),
                        egui::Vec2b::new(false, true),
                        |ui| {
                            egui::Grid::new("shortcuts")
                                .num_columns(2)
                                .spacing([24.0, 8.0])
                                .show(ui, |ui| {
                                    for (keys, description) in super::keys::SHORTCUTS {
                                        cell(ui, keys, theme::semibold(13.0), palette.text);
                                        cell(
                                            ui,
                                            description,
                                            theme::regular(13.5),
                                            palette.secondary,
                                        );
                                        ui.end_row();
                                    }
                                });
                        },
                    );
                    ui.add_space(16.0);
                    buttons(ui, |ui| {
                        if theme::pill_button(ui, &palette, "Done", true).clicked() {
                            app.actions.push(Action::CloseDialog);
                        }
                    });
                }
            }
        });
    app.dialog_rect = Some(response.response.rect);
    if response.should_close() {
        app.actions.push(Action::CloseDialog);
    }
}

/// What dims the page behind a dialog.
pub(super) fn backdrop(palette: &theme::Palette) -> egui::Color32 {
    egui::Color32::from_black_alpha(if palette.dark { 150 } else { 80 })
}

/// A page's header cover, as large as the window allows, over the dimmed
/// page. A click anywhere, on the cover or around it, or Esc closes it.
fn cover_art(app: &mut App, ctx: &egui::Context, url: &str, shown: Option<&str>, title: &str) {
    let palette = app.palette;
    let side = cover_art_side(ctx.content_rect().size());
    let response = egui::Modal::new(egui::Id::new("cover-art"))
        .frame(Frame::new().shadow(egui::epaint::Shadow {
            offset: [0, 10],
            blur: 40,
            spread: 0,
            color: palette.shadow,
        }))
        .backdrop_color(egui::Color32::from_black_alpha(if palette.dark {
            190
        } else {
            150
        }))
        .show(ctx, |ui| {
            let (rect, cover) =
                ui.allocate_exact_size(egui::Vec2::splat(side), egui::Sense::click());
            cover.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, title));
            // A cover-art request asks the server for the size the cover
            // covers here; the header's copy stands in until it arrives.
            super::widgets::paint_cover_with_thumbnail(
                ui,
                &palette,
                super::widgets::CoverSources {
                    requested: Some(url),
                    previous: shown,
                    ..Default::default()
                },
                rect,
                8.0,
                theme::Icon::Music,
                Some(app.backend.art()),
            );
            cover.clicked()
        });
    app.dialog_rect = Some(response.response.rect);
    if response.inner || response.should_close() {
        app.actions.push(Action::CloseDialog);
    }
}

/// The enlarged cover's side: as much of the window as leaves a margin
/// around it, and no larger than 640 points.
fn cover_art_side(window: egui::Vec2) -> f32 {
    (window.x.min(window.y) - 96.0).clamp(120.0, 640.0)
}

/// A dialog's button row, right-aligned and only as tall as a button. Every
/// dialog shares one modal area, and a row given the whole height left over
/// would keep it as tall as the last, larger dialog.
fn buttons(ui: &mut egui::Ui, add_buttons: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), ui.spacing().interact_size.y),
        Layout::right_to_left(Align::Center),
        add_buttons,
    );
}

fn text_field(
    ui: &mut egui::Ui,
    palette: &theme::Palette,
    id: &str,
    text: &mut String,
    hint: &str,
    focus: bool,
) -> egui::Response {
    let response = Frame::new()
        .fill(palette.surface)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            super::widgets::text_edit(
                ui,
                egui::TextEdit::singleline(text)
                    .id(egui::Id::new(id))
                    .hint_text(egui::RichText::new(hint).color(palette.dim))
                    .font(theme::regular(14.0))
                    .frame(egui::Frame::NONE)
                    .desired_width(f32::INFINITY),
            )
        })
        .inner;
    if focus && ui.memory(|memory| memory.focused().is_none()) {
        response.request_focus();
    }
    response
}

fn create_playlist(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let busy = app.playlist_busy;
    let Some(Dialog::CreatePlaylist {
        name,
        public,
        add_uris,
    }) = &mut app.dialog
    else {
        return;
    };
    theme::text(ui, "New playlist", theme::bold(20.0), palette.text);
    ui.add_space(12.0);
    theme::text(ui, "Name", theme::medium(13.0), palette.secondary);
    let field = text_field(ui, &palette, "playlist-name", name, "My playlist", true);
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        super::widgets::switch(ui, &palette, "Public playlist", public);
        theme::text(ui, "Public playlist", theme::regular(14.0), palette.text);
    });
    if !add_uris.is_empty() {
        ui.add_space(6.0);
        let count = add_uris.len();
        theme::text(
            ui,
            format!(
                "{count} song{} will be added.",
                if count == 1 { "" } else { "s" }
            ),
            theme::regular(13.0),
            palette.secondary,
        );
    }
    ui.add_space(20.0);
    let submit = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
    let name_value = name.trim().to_string();
    let public_value = *public;
    let uris = add_uris.clone();
    buttons(ui, |ui| {
        if busy {
            theme::spinner(ui, 18.0, palette.accent);
        } else {
            let create = theme::pill_button(ui, &palette, "Create", true).clicked() || submit;
            if create && !name_value.is_empty() {
                app.actions.push(Action::CreatePlaylist {
                    name: name_value.clone(),
                    public: public_value,
                    add_uris: uris.clone(),
                });
            }
            if theme::pill_button(ui, &palette, "Cancel", false).clicked() {
                app.actions.push(Action::CloseDialog);
            }
        }
    });
}

fn edit_playlist(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let Some(Dialog::EditPlaylist(editor)) = &mut app.dialog else {
        return;
    };
    let busy = app.playlist_busy || editor.saving;
    theme::text(ui, "Edit details", theme::bold(20.0), palette.text);
    ui.add_space(12.0);
    ui.add_enabled_ui(!busy, |ui| {
        if matches!(editor.uploaded, Loadable::NotLoaded) {
            edit_fields(ui, &palette, editor);
        } else {
            let width = ui.available_width();
            let side = (width - 264.0).clamp(128.0, 148.0);
            ui.allocate_ui_with_layout(
                egui::vec2(width, 0.0),
                Layout::left_to_right(Align::Min),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 20.0;
                    ui.allocate_ui_with_layout(
                        egui::vec2(side, 0.0),
                        Layout::top_down(Align::Center),
                        |ui| {
                            ui.set_width(side);
                            cover_editor(ui, &palette, editor, app.backend.art(), &mut app.actions);
                        },
                    );
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        edit_fields(ui, &palette, editor);
                    });
                },
            );
        }
    });
    if let Some(error) = &editor.error {
        ui.add_space(8.0);
        ui.add(
            egui::Label::new(
                egui::RichText::new(error)
                    .font(theme::regular(13.0))
                    .color(palette.danger),
            )
            .wrap(),
        );
    }
    ui.add_space(20.0);
    buttons(ui, |ui| {
        if busy {
            theme::spinner(ui, 18.0, palette.accent);
        } else {
            let save = if editor.error.is_some() && !matches!(editor.change, CoverChange::Unchanged)
            {
                "Retry"
            } else {
                "Save"
            };
            let ready = !editor.choosing && !editor.name.trim().is_empty();
            if ui
                .add_enabled_ui(ready, |ui| theme::pill_button(ui, &palette, save, true))
                .inner
                .clicked()
            {
                app.actions.push(Action::UpdatePlaylist);
            }
            if theme::pill_button(ui, &palette, "Cancel", false).clicked() {
                app.actions.push(Action::CloseDialog);
            }
        }
        let status = match editor.change {
            CoverChange::UseDefault => "Use default on save",
            CoverChange::Upload(_) => "New cover selected",
            CoverChange::Unchanged => "",
        };
        if !status.is_empty() {
            theme::text(ui, status, theme::regular(12.0), palette.secondary);
        }
    });
}

fn cover_editor(
    ui: &mut egui::Ui,
    palette: &theme::Palette,
    editor: &PlaylistEditor,
    art: &crate::images::ArtLoader,
    actions: &mut Vec<Action>,
) {
    use super::widgets;
    use crate::theme::Icon;
    let ready = editor.uploaded.get().is_some() && !editor.choosing && ui.is_enabled();
    let side = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(
        egui::Vec2::splat(side),
        if ready {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    match &editor.change {
        CoverChange::Upload(upload) => widgets::paint_cover_texture(
            ui,
            egui::load::SizedTexture::from_handle(&upload.preview),
            rect,
            CornerRadius::same(7),
        ),
        CoverChange::UseDefault => {
            widgets::paint_cover(ui, palette, None, rect, 7.0, Icon::Music, None)
        }
        CoverChange::Unchanged => widgets::paint_cover(
            ui,
            palette,
            crate::api::models::pick_image(&editor.original.images, 300),
            rect,
            7.0,
            Icon::Music,
            Some(art),
        ),
    }
    if ready {
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Choose playlist cover")
        });
        theme::focus_ring(ui, &response);
        if response.clicked() {
            actions.push(Action::ChoosePlaylistCover(None));
        }
        if response.hovered() {
            let (dragging, dropped) = ui.input(|input| {
                (
                    !input.raw.hovered_files.is_empty(),
                    input
                        .raw
                        .dropped_files
                        .first()
                        .map(|file| file.path().to_path_buf()),
                )
            });
            if dragging {
                ui.painter().rect_stroke(
                    rect,
                    7.0,
                    Stroke::new(2.0, palette.accent),
                    egui::StrokeKind::Inside,
                );
            }
            if let Some(path) = dropped {
                actions.push(Action::ChoosePlaylistCover(Some(path)));
            }
        }
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Choose or drop a JPEG, PNG, WebP or GIF");
    }
    ui.add_space(4.0);
    match &editor.uploaded {
        Loadable::Failed(message) => {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(message)
                        .font(theme::regular(13.0))
                        .color(palette.secondary),
                )
                .wrap(),
            );
        }
        Loadable::Loaded(uploaded) if !editor.choosing => {
            let change = egui::Button::image_and_text(
                Icon::Pencil.image(palette.text, 14.0),
                egui::RichText::new("Change cover…")
                    .font(theme::semibold(13.0))
                    .color(palette.text),
            )
            .frame(false);
            if ui.add(change).clicked() {
                actions.push(Action::ChoosePlaylistCover(None));
            }
            let pending = !matches!(editor.change, CoverChange::Unchanged);
            if (*uploaded || pending)
                && theme::link(
                    ui,
                    if pending { "Undo" } else { "Use default" },
                    theme::regular(13.0),
                    palette.secondary,
                )
                .clicked()
            {
                actions.push(Action::ResetPlaylistCover);
            }
        }
        _ => {
            theme::spinner(ui, 18.0, palette.accent);
        }
    }
}

fn edit_fields(ui: &mut egui::Ui, palette: &theme::Palette, editor: &mut PlaylistEditor) {
    let PlaylistEditor {
        name,
        description,
        public,
        ..
    } = editor;
    theme::text(ui, "Name", theme::medium(13.0), palette.secondary);
    text_field(ui, palette, "edit-name", name, "Playlist name", true);
    ui.add_space(10.0);
    theme::text(ui, "Description", theme::medium(13.0), palette.secondary);
    Frame::new()
        .fill(palette.surface)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            super::widgets::text_edit(
                ui,
                egui::TextEdit::multiline(description)
                    .id(egui::Id::new("edit-description"))
                    .hint_text(egui::RichText::new("Optional description").color(palette.dim))
                    .font(theme::regular(14.0))
                    .frame(egui::Frame::NONE)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY),
            );
        });
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        super::widgets::switch(ui, palette, "Public playlist", public);
        theme::text(ui, "Public playlist", theme::regular(14.0), palette.text);
    });
}

#[cfg(test)]
mod tests {
    use super::cover_art_side;

    #[test]
    fn the_enlarged_cover_fits_the_window_up_to_640_points() {
        assert_eq!(cover_art_side(egui::vec2(1240.0, 800.0)), 640.0);
        assert_eq!(cover_art_side(egui::vec2(760.0, 620.0)), 524.0);
        assert_eq!(cover_art_side(egui::vec2(100.0, 100.0)), 120.0);
    }
}
