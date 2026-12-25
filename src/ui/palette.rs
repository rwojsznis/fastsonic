//! The palette Ctrl+K opens (Cmd+K on macOS): a field over the page, and under
//! it the pages, playlists and recent searches that its text leaves.
//!
//! It goes places and does nothing else. Its rows come from what the app
//! already holds, so typing asks the server for nothing, and each row does
//! what the sidebar or the Search page does for the same place.
//!
//! [`Dialog::Palette`] holds the typed text. The rest lives in egui's memory
//! beside the field, for one frame longer than the dialog: until the dialog
//! is gone, egui takes the keyboard from anything under it.

use std::sync::Arc;

use egui::{Align, Align2, CornerRadius, Id, Key, Layout, Margin, Modifiers, Rect, Sense};
use egui::{UiBuilder, Vec2, Vec2b, pos2, vec2};

use crate::app::App;
use crate::model::{Action, Dialog, Page};
use crate::theme::{self, Icon, Palette};

use super::widgets;

const HINT: &str = "Go to a page, playlist or recent search";

/// The height of every line of the list, a row or a heading, so that only
/// the ones on screen need laying out.
const LINE_HEIGHT: f32 = 32.0;
const MARGIN: f32 = 8.0;
const GAP: f32 = 6.0;
/// What stands above and below the list: the margins, the field and the gap
/// under it.
const AROUND_LIST: f32 = 2.0 * MARGIN + 34.0 + GAP;

#[derive(Clone, Debug)]
enum Line {
    Heading(&'static str),
    Row(Row),
}

/// A place to go, and the action that goes there.
#[derive(Clone, Debug)]
struct Row {
    icon: Icon,
    label: String,
    action: Action,
}

/// What the palette keeps between frames beside its text.
#[derive(Clone, Default)]
struct State {
    list: Arc<[Line]>,
    /// The text and the number of playlists that `list` was made from.
    made_from: Option<(String, usize)>,
    /// The highlighted line, which is always a row.
    selected: usize,
    /// What had the keyboard when the palette opened. It gets it back when
    /// the palette closes, unless a row was chosen.
    came_from: Option<Id>,
    chosen: bool,
}

impl State {
    /// The widget a line is. It belongs to the list it was drawn for, so a
    /// click never lands on the row that has taken its place in a new one.
    fn line_id(&self, index: usize) -> Id {
        state_id().with((&self.made_from, index))
    }

    /// Makes the list again once the text has changed or playlists have
    /// arrived, and answers whether it was the text. A library can hold
    /// thousands of playlists, so no other frame looks at their names.
    fn refresh(&mut self, app: &App, query: &str) -> bool {
        let playlists = app.library.playlists.get().map_or(0, Vec::len);
        let (typed, arrived) = match &self.made_from {
            Some((text, held)) => (text != query, *held != playlists),
            None => (true, true),
        };
        if typed || arrived {
            let old = std::mem::replace(&mut self.list, lines(app, query).into());
            // New text starts at the first row. Playlists that arrive move the
            // rows under them, and the highlight goes along with its row.
            let same = |line: &Line| match (old.get(self.selected), line) {
                (Some(Line::Row(old)), Line::Row(new)) => {
                    (old.icon, &old.label) == (new.icon, &new.label)
                }
                _ => false,
            };
            self.selected = (!typed)
                .then(|| self.list.iter().position(same))
                .flatten()
                .or_else(|| rows(&self.list).next())
                .unwrap_or(0);
            self.made_from = Some((query.to_owned(), playlists));
        }
        typed
    }
}

fn state_id() -> Id {
    Id::new("go-to-palette")
}

fn field_id() -> Id {
    state_id().with("field")
}

pub fn is_open(app: &App) -> bool {
    matches!(app.dialog, Some(Dialog::Palette { .. }))
}

/// Whether the palette may open: never over a dialog, which may be waiting
/// for an answer, nor before there is a library to list. The mini player
/// draws no dialogs, so it would open unseen there.
pub fn can_open(app: &App) -> bool {
    app.is_connected() && app.user.is_some() && !app.settings.winamp_window && app.dialog.is_none()
}

/// Opens the palette if it may open; the macOS menu bar asks whatever the
/// window is showing. The field takes the keyboard at once rather than when it
/// is first drawn, or the letter typed right after Ctrl+K would go to whatever
/// had the keyboard before.
pub fn open(app: &mut App, ctx: &egui::Context, query: String) {
    if !can_open(app) {
        return;
    }
    let came_from = ctx.memory(|memory| memory.focused());
    ctx.memory_mut(|memory| memory.request_focus(field_id()));
    let state = State {
        came_from,
        ..State::default()
    };
    ctx.data_mut(|data| data.insert_temp(state_id(), state));
    app.dialog = Some(Dialog::Palette { query });
}

/// The pages that need nothing but their name to be opened.
fn pages() -> [Row; 8] {
    let row = |icon, label: &str, action| Row {
        icon,
        label: label.to_owned(),
        action,
    };
    [
        row(Icon::House, "Home", Action::Open(Page::Home)),
        // As the sidebar's Search does: the page, with its field ready.
        row(Icon::Search, "Search", Action::FocusSearch),
        row(Icon::Heart, "Liked Songs", Action::Open(Page::LikedSongs)),
        row(Icon::Disc, "Albums", Action::Open(Page::Albums)),
        row(Icon::Users, "Artists", Action::Open(Page::Artists)),
        row(
            Icon::TrendingUp,
            "Your top songs",
            Action::Open(Page::TopSongs),
        ),
        row(Icon::ListVideo, "Queue", Action::Open(Page::Queue)),
        row(Icon::Settings, "Settings", Action::Open(Page::Settings)),
    ]
}

/// The rows whose name holds the typed text, each kind under its heading. When
/// there are none, one row searches the server for the text instead.
fn lines(app: &App, query: &str) -> Vec<Line> {
    let query = query.trim();
    let needle = search_key(query);
    let matches = |name: &str| needle.is_empty() || search_key(name).contains(&needle);
    let mut lines = Vec::new();
    let mut group = |heading, rows: Vec<Row>| {
        if !rows.is_empty() {
            lines.push(Line::Heading(heading));
            lines.extend(rows.into_iter().map(Line::Row));
        }
    };
    group(
        "Go to",
        pages()
            .into_iter()
            .filter(|row| matches(&row.label))
            .collect(),
    );
    let playlists = app.library.playlists.get().into_iter().flatten();
    group(
        "Playlists",
        playlists
            .filter(|playlist| matches(&playlist.name))
            .map(|playlist| Row {
                icon: Icon::ListMusic,
                label: playlist.name.clone(),
                action: Action::Open(Page::Playlist(playlist.id.clone())),
            })
            .collect(),
    );
    let searches = app.settings.search_history.iter();
    group(
        "Recent searches",
        searches
            .filter(|search| matches(search))
            .map(|search| Row {
                icon: Icon::Clock,
                label: search.clone(),
                action: Action::Search(search.clone()),
            })
            .collect(),
    );
    if lines.is_empty() {
        lines.push(Line::Row(Row {
            icon: Icon::Search,
            label: format!("Search your library for “{query}”"),
            action: Action::Search(query.to_owned()),
        }));
    }
    lines
}

/// The letters a Korean syllable is typed with, in the order Unicode numbers
/// its first letter, its vowel and its last letter, which it may not have.
const INITIALS: [&str; 19] = [
    "ㄱ", "ㄲ", "ㄴ", "ㄷ", "ㄸ", "ㄹ", "ㅁ", "ㅂ", "ㅃ", "ㅅ", "ㅆ", "ㅇ", "ㅈ", "ㅉ", "ㅊ", "ㅋ",
    "ㅌ", "ㅍ", "ㅎ",
];
const VOWELS: [&str; 21] = [
    "ㅏ", "ㅐ", "ㅑ", "ㅒ", "ㅓ", "ㅔ", "ㅕ", "ㅖ", "ㅗ", "ㅗㅏ", "ㅗㅐ", "ㅗㅣ", "ㅛ", "ㅜ",
    "ㅜㅓ", "ㅜㅔ", "ㅜㅣ", "ㅠ", "ㅡ", "ㅡㅣ", "ㅣ",
];
const FINALS: [&str; 28] = [
    "", "ㄱ", "ㄲ", "ㄱㅅ", "ㄴ", "ㄴㅈ", "ㄴㅎ", "ㄷ", "ㄹ", "ㄹㄱ", "ㄹㅁ", "ㄹㅂ", "ㄹㅅ",
    "ㄹㅌ", "ㄹㅍ", "ㄹㅎ", "ㅁ", "ㅂ", "ㅂㅅ", "ㅅ", "ㅆ", "ㅇ", "ㅈ", "ㅊ", "ㅋ", "ㅌ", "ㅍ",
    "ㅎ",
];

/// `text` the way it is compared, so that what is typed finds a name however
/// the name is written: without case or accents, with plain quotes, dashes and
/// full-width letters, and with each Korean syllable as the letters it is
/// typed with, so that one still being typed already matches. All else stays,
/// so a name in any script, or of nothing but symbols, can be found.
fn search_key(text: &str) -> String {
    let mut key = String::with_capacity(text.len());
    for c in text.chars().flat_map(char::to_lowercase) {
        let code = c as usize;
        match c {
            // An accent stored after its letter, as macOS writes file names.
            '\u{300}'..='\u{36f}' => {}
            'ß' => key.push_str("ss"),
            'æ' => key.push_str("ae"),
            'œ' => key.push_str("oe"),
            '\u{2018}' | '\u{2019}' => key.push('\''),
            '\u{201c}' | '\u{201d}' => key.push('"'),
            '\u{2010}'..='\u{2015}' => key.push('-'),
            '\u{3000}' => key.push(' '),
            '\u{ff01}'..='\u{ff5e}' => key.push((code - 0xfee0) as u8 as char),
            // A kana's voicing mark, stored after it too. The voiced kana
            // come right after the plain one.
            '\u{3099}' | '\u{309a}' => match key.pop() {
                Some('う') => key.push('ゔ'),
                Some('ウ') => key.push('ヴ'),
                Some(kana) => key.extend(char::from_u32(kana as u32 + c as u32 - 0x3098)),
                None => {}
            },
            '가'..='힣' => {
                let syllable = code - 0xac00;
                key.push_str(INITIALS[syllable / 588]);
                key.push_str(VOWELS[syllable % 588 / 28]);
                key.push_str(FINALS[syllable % 28]);
            }
            // The same letters, stored one after the other.
            '\u{1100}'..='\u{1112}' => key.push_str(INITIALS[code - 0x1100]),
            '\u{1161}'..='\u{1175}' => key.push_str(VOWELS[code - 0x1161]),
            '\u{11a8}'..='\u{11c2}' => key.push_str(FINALS[code - 0x11a7]),
            _ => key.push(crate::lyrics::fold(c)),
        }
    }
    key
}

/// Where the rows are in `list`, which has headings between them.
fn rows(list: &[Line]) -> impl Iterator<Item = usize> {
    list.iter()
        .enumerate()
        .filter(|(_, line)| matches!(line, Line::Row(_)))
        .map(|(index, _)| index)
}

/// The row `step` rows below `from`, or above it when negative, going round
/// from either end to the other.
fn moved(list: &[Line], from: usize, step: isize) -> usize {
    let rows: Vec<usize> = rows(list).collect();
    let Some(at) = rows.iter().position(|row| *row == from) else {
        return from;
    };
    rows[(at as isize + step).rem_euclid(rows.len() as isize) as usize]
}

/// The most height the list takes in a window this tall. A longer one ends in
/// half a line, which shows that it goes on.
fn list_room(window: f32) -> f32 {
    let room = (window * 0.6).min(window - AROUND_LIST - 100.0);
    ((room / LINE_HEIGHT).floor().max(3.0) - 0.5) * LINE_HEIGHT
}

/// Draws the palette while it is open, and gives the keyboard back once it has
/// closed.
pub fn show(app: &mut App, ctx: &egui::Context) {
    let kept = ctx.data_mut(|data| data.remove_temp::<State>(state_id()));
    let Some(Dialog::Palette { query }) = &app.dialog else {
        if let Some(state) = kept {
            if let Some(id) = state.came_from.filter(|_| !state.chosen) {
                ctx.memory_mut(|memory| memory.request_focus(id));
            }
            ctx.request_repaint();
        }
        return;
    };
    let mut query = query.clone();
    let mut state = kept.unwrap_or_default();
    // The arrows and Enter are the list's while the field has the keyboard.
    // On a row reached with Tab they do what they do in any other list.
    let typing = ctx.memory(|memory| memory.focused().is_none_or(|id| id == field_id()));
    let (step, enter) = if typing {
        ctx.input_mut(|input| {
            let down = input.count_and_consume_key(Modifiers::NONE, Key::ArrowDown);
            let up = input.count_and_consume_key(Modifiers::NONE, Key::ArrowUp);
            let enter = input.consume_key(Modifiers::NONE, Key::Enter);
            (down as isize - up as isize, enter)
        })
    } else {
        (0, false)
    };
    // A pointer at rest leaves the highlight to the keyboard.
    let pointer_moved = ctx.input(|input| input.pointer.delta() != Vec2::ZERO);
    let palette = app.palette;
    let window = ctx.content_rect().size();
    let room = list_room(window.y);
    // Held by its top edge, where the longest list would put it, so that the
    // field stays in place while the list under it grows and shrinks.
    let top = ((window.y - room - AROUND_LIST) / 2.0).max(0.0);
    let response = egui::Modal::new(state_id())
        .area(egui::Modal::default_area(state_id()).anchor(Align2::CENTER_TOP, vec2(0.0, top)))
        .frame(
            widgets::menu_frame(&palette)
                .inner_margin(Margin::same(MARGIN as i8))
                .corner_radius(CornerRadius::same(theme::RADIUS + 4)),
        )
        .backdrop_color(super::dialogs::backdrop(&palette))
        .show(ctx, |ui| {
            ui.set_width((window.x - 80.0).clamp(260.0, 520.0));
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let width = ui.available_width();
            let field = widgets::search_field(ui, &palette, field_id(), &mut query, HINT, width);
            if ui.memory(|memory| memory.focused().is_none()) {
                field.request_focus();
            }
            // The field has taken this frame's text, so the list drawn and
            // run below is the one for all that has been typed.
            let typed = state.refresh(app, &query);
            if step != 0 {
                state.selected = moved(&state.list, state.selected, step);
            }
            ui.add_space(GAP);
            let list = state.list.clone();
            let height = (list.len() as f32 * LINE_HEIGHT).min(room);
            let area = egui::ScrollArea::vertical()
                .id_salt("go-to-list")
                .min_scrolled_height(LINE_HEIGHT)
                .auto_shrink([false, false]);
            let mut clicked = None;
            ui.allocate_ui(vec2(width, height), |ui| {
                if typed {
                    // At the top, and no longer gliding to a row of the list
                    // before, which a new offset alone would not stop.
                    let id = ui.make_persistent_id(egui::IdSalt::new("go-to-list"));
                    egui::scroll_area::State::default().store(ui.ctx(), id);
                }
                crate::autoscroll::show(ui, area, Vec2b::new(false, true), |ui| {
                    if step != 0 {
                        scroll_to_line(ui, &list, state.selected);
                    }
                    let highlighted = state.selected;
                    widgets::virtual_rows(ui, list.len(), LINE_HEIGHT, |ui, index| {
                        let (_, rect) = ui.allocate_space(vec2(width, LINE_HEIGHT));
                        let line = match &list[index] {
                            Line::Heading(text) => return heading(ui, &palette, rect, text),
                            Line::Row(line) => line,
                        };
                        let id = state.line_id(index);
                        let response = row(ui, &palette, rect, id, line, index == highlighted);
                        let pointed = pointer_moved && !typed && ui.rect_contains_pointer(rect);
                        if pointed || response.has_focus() {
                            state.selected = index;
                        }
                        if response.clicked() {
                            clicked = Some(index);
                        }
                    });
                });
            });
            clicked
        });
    app.dialog_rect = Some(response.response.rect);
    let chosen = response.inner.or(enter.then_some(state.selected));
    if let Some(Line::Row(row)) = chosen.and_then(|index| state.list.get(index)) {
        // Going there closes the palette, as going anywhere does.
        app.actions.push(row.action.clone());
        state.chosen = true;
    } else if response.should_close() {
        app.actions.push(Action::CloseDialog);
    }
    if let Some(Dialog::Palette { query: held }) = &mut app.dialog {
        *held = query;
    }
    ctx.data_mut(|data| data.insert_temp(state_id(), state));
}

/// Scrolls the least that shows the whole line, and the heading over it.
fn scroll_to_line(ui: &egui::Ui, list: &[Line], index: usize) {
    let under_heading = index > 0 && matches!(list[index - 1], Line::Heading(_));
    let first = index - usize::from(under_heading);
    let line = |index: usize| ui.cursor().top() + index as f32 * LINE_HEIGHT;
    let rect = Rect::from_x_y_ranges(ui.max_rect().x_range(), line(first)..=line(index + 1));
    ui.scroll_to_rect(rect, None);
}

fn heading(ui: &mut egui::Ui, palette: &Palette, rect: Rect, text: &str) {
    let mut line = ui.new_child(
        UiBuilder::new()
            .max_rect(rect.shrink2(vec2(10.0, 5.0)))
            .layout(Layout::left_to_right(Align::Max)),
    );
    theme::text(&mut line, text, theme::semibold(12.0), palette.secondary);
}

/// One place to go. Only the highlighted row stands out, never one that merely
/// has the pointer over it, so there is no doubt about what Enter opens. The
/// tint a menu item takes under the pointer is too faint to say that alone, so
/// the accent marks its edge.
fn row(
    ui: &egui::Ui,
    palette: &Palette,
    rect: Rect,
    id: Id,
    row: &Row,
    highlighted: bool,
) -> egui::Response {
    let response = ui.interact(rect, id, Sense::click());
    if ui.is_rect_visible(rect) {
        if highlighted {
            let corner = CornerRadius::same(6);
            ui.painter()
                .rect_filled(rect, corner, palette.surface_hover);
            let edge = Rect::from_min_size(rect.min, vec2(3.0, rect.height()));
            ui.painter()
                .rect_filled(edge.shrink2(vec2(0.0, 6.0)), 1.0, palette.accent);
        }
        let icon = Rect::from_center_size(
            pos2(rect.left() + 18.0, rect.center().y),
            Vec2::splat(LINE_HEIGHT),
        );
        theme::paint_icon(ui, row.icon, icon, 16.0, palette.secondary);
        let (left, right) = (rect.left() + 36.0, rect.right() - 10.0);
        let galley = crate::bidi::layout(
            ui.painter(),
            &row.label,
            theme::regular(14.0),
            palette.text,
            (right - left).max(0.0),
            1,
            Some(crate::bidi::ELLIPSIS),
        );
        let text = Rect::from_x_y_ranges(
            left..=right,
            egui::Rangef::point(rect.center().y).expand(galley.size().y / 2.0),
        );
        ui.painter()
            .galley(crate::bidi::galley_pos(text, &galley), galley, palette.text);
    }
    response.widget_info(|| {
        let mut info =
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &row.label);
        if highlighted {
            info.selected = Some(true);
        }
        info
    });
    theme::focus_ring(ui, &response);
    crate::autoscroll::row(ui, &response);
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::AppOptions;
    use crate::model::Loadable;
    use crate::paths::AppDirs;
    use crate::settings::{Settings, ThemeChoice};
    use egui::accesskit::{Node, NodeId, Role, Toggled};
    use egui::{Event, PointerButton, Pos2};

    /// The demo app in a window, with a screen reader listening.
    struct Window {
        ctx: egui::Context,
        app: App,
        size: Vec2,
        /// What the screen reader has of the last frame.
        nodes: Vec<(NodeId, Node)>,
        focus: Option<NodeId>,
        root: std::path::PathBuf,
    }

    /// A row of the palette as the last frame drew it.
    struct Drawn {
        name: String,
        selected: bool,
        rect: Rect,
    }

    impl Drop for Window {
        fn drop(&mut self) {
            self.app.backend.shutdown();
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    impl Window {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir()
                .join(format!("fastsonic-palette-{name}-{}", std::process::id()));
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let waker = crate::backend::Waker::default();
            waker.attach(&ctx);
            let mut app = App::new(
                &waker,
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
            );
            app.attach(&ctx);
            crate::demo::populate(&mut app);
            Self {
                ctx,
                app,
                size: vec2(1280.0, 800.0),
                nodes: Vec::new(),
                focus: None,
                root,
            }
        }

        /// A window with the palette open in it, by its shortcut.
        fn open(name: &str) -> Self {
            let mut window = Self::new(name);
            window.frame(Vec::new());
            window.shortcut();
            window.settle();
            assert!(is_open(&window.app), "Ctrl+K opens the palette");
            window
        }

        fn frame(&mut self, events: Vec<Event>) {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
                events,
                ..Default::default()
            };
            let app = &mut self.app;
            let mut output = self.ctx.run_ui(input, |ui| app.frame_ui(ui));
            output.textures_delta.clear();
            let tree = output.platform_output.accesskit_update;
            let tree = tree.expect("a screen reader's tree");
            self.focus = Some(tree.focus);
            self.nodes = tree.nodes;
        }

        fn settle(&mut self) {
            for _ in 0..3 {
                self.frame(Vec::new());
            }
        }

        /// Long enough for an animated scroll to have finished.
        fn scroll(&mut self) {
            for _ in 0..30 {
                self.frame(Vec::new());
            }
        }

        fn press(&mut self, key: Key) {
            self.frame(vec![pressed(key, Modifiers::NONE)]);
        }

        fn shortcut(&mut self) {
            self.frame(vec![pressed(Key::K, command())]);
        }

        fn type_text(&mut self, text: &str) {
            self.frame(vec![Event::Text(text.into())]);
        }

        fn point(&mut self, at: Pos2) {
            self.frame(vec![Event::PointerMoved(at)]);
        }

        /// Moves to `at`, lets a frame draw the pointer there, and clicks.
        fn click(&mut self, at: Pos2) {
            self.point(at);
            self.frame(Vec::new());
            self.frame(vec![button(at, true)]);
            self.frame(vec![button(at, false)]);
        }

        fn state(&self) -> State {
            self.ctx
                .data(|data| data.get_temp(state_id()))
                .expect("the palette is open")
        }

        fn query(&self) -> &str {
            match &self.app.dialog {
                Some(Dialog::Palette { query }) => query,
                other => panic!("the palette is not open: {other:?}"),
            }
        }

        fn node(&self, id: Id) -> Option<&Node> {
            let id = NodeId(id.value());
            let found = self.nodes.iter().find(|(node, _)| *node == id);
            found.map(|(_, node)| node)
        }

        /// The rows that were laid out, from the top.
        fn drawn(&self) -> Vec<Drawn> {
            let state = self.state();
            let row = |index| {
                let node = self.node(state.line_id(index))?;
                assert_eq!(node.role(), Role::Button, "a row can be pressed");
                let bounds = node.bounds().expect("a row has a place");
                Some(Drawn {
                    name: node.label().expect("a row has a name").to_owned(),
                    // How egui tells a screen reader of a selected button.
                    selected: node.toggled() == Some(Toggled::True),
                    rect: Rect::from_min_max(
                        pos2(bounds.x0 as f32, bounds.y0 as f32),
                        pos2(bounds.x1 as f32, bounds.y1 as f32),
                    ),
                })
            };
            rows(&state.list).filter_map(row).collect()
        }

        fn row(&self, name: &str) -> Rect {
            let drawn = self.drawn();
            let row = drawn.iter().find(|row| row.name == name);
            row.unwrap_or_else(|| panic!("no row {name:?}")).rect
        }

        /// The highlighted row, which has to be the only one, and drawn.
        fn highlighted(&self) -> String {
            let mut selected = self.drawn().into_iter().filter(|row| row.selected);
            let name = selected.next().expect("a highlighted row").name;
            assert_eq!(selected.next().map(|row| row.name), None, "just the one");
            name
        }

        fn has_keyboard(&self, id: Id) -> bool {
            self.ctx.memory(|memory| memory.has_focus(id))
        }
    }

    fn search_field() -> Id {
        Id::new("global-search")
    }

    fn pressed(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    /// The modifiers as the platform reports its command key.
    fn command() -> Modifiers {
        if cfg!(target_os = "macos") {
            Modifiers::MAC_CMD | Modifiers::COMMAND
        } else {
            Modifiers::CTRL | Modifiers::COMMAND
        }
    }

    fn button(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    /// The list as it reads from the top, with a # before each heading.
    fn listed(app: &App, query: &str) -> Vec<String> {
        lines(app, query)
            .iter()
            .map(|line| match line {
                Line::Heading(text) => format!("# {text}"),
                Line::Row(row) => row.label.clone(),
            })
            .collect()
    }

    fn action(app: &App, name: &str) -> Action {
        lines(app, "")
            .into_iter()
            .find_map(|line| match line {
                Line::Row(row) if row.label == name => Some(row.action),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no row {name:?}"))
    }

    fn many_playlists(app: &mut App, count: usize) {
        let mut playlists = app.library.playlists.get().cloned().unwrap_or_default();
        let sample = playlists[0].clone();
        playlists.extend((0..count).map(|index| crate::api::models::Playlist {
            id: format!("more{index}"),
            name: format!("Overflow {index:04}"),
            ..sample.clone()
        }));
        app.library.playlists = Loadable::Loaded(playlists);
    }

    #[test]
    fn the_groups_come_out_pages_then_playlists_then_recent_searches() {
        let window = Window::new("groups");
        assert_eq!(
            listed(&window.app, ""),
            [
                "# Go to",
                "Home",
                "Search",
                "Liked Songs",
                "Albums",
                "Artists",
                "Your top songs",
                "Queue",
                "Settings",
                "# Playlists",
                "Everything ambient",
                "Late night focus",
                "Sunday morning",
                "Running 2026",
                "New this month",
                "Berlin nights",
                "Dinner party",
                "Deep work",
                "Road trip",
                "Kitchen jams",
                "# Recent searches",
                "Khruangbin",
                "ambient",
                "immunity",
            ]
        );
    }

    #[test]
    fn typing_narrows_by_any_part_of_a_name() {
        let window = Window::new("narrowing");
        let app = &window.app;
        assert_eq!(listed(app, "GHT F"), ["# Playlists", "Late night focus"]);
        assert_eq!(listed(app, "jams"), ["# Playlists", "Kitchen jams"]);
        assert_eq!(listed(app, "liked"), ["# Go to", "Liked Songs"]);
        assert_eq!(
            listed(app, "  home  "),
            ["# Go to", "Home"],
            "the space around it does not count"
        );
        assert_eq!(
            listed(app, "am"),
            [
                "# Playlists",
                "Everything ambient",
                "Kitchen jams",
                "# Recent searches",
                "ambient",
            ],
            "what matches keeps its order and its heading"
        );
    }

    #[test]
    fn a_search_is_offered_only_when_nothing_matches() {
        let window = Window::new("fallback");
        let app = &window.app;
        for query in ["", "   ", "home", "que", "ambient"] {
            let offered = listed(app, query);
            assert!(
                !offered.iter().any(|row| row.starts_with("Search your")),
                "{query:?} matches something: {offered:?}"
            );
        }
        for query in ["nowhere to be found", "  nowhere to be found "] {
            let found = lines(app, query);
            let [Line::Row(row)] = found.as_slice() else {
                panic!("one row and no heading: {found:?}");
            };
            assert_eq!(row.label, "Search your library for “nowhere to be found”");
            assert!(matches!(&row.action, Action::Search(text) if text == "nowhere to be found"));
        }
    }

    /// What is typed finds a name whatever way the name is written, and the
    /// letters of every script count.
    #[test]
    fn names_are_found_without_case_accents_or_width() {
        for (name, typed) in [
            ("Café del Mar", "cafe"),
            ("Cafe del Mar", "CAFÉ"),
            ("Cafe\u{301} del Mar", "café"),
            ("Łódź nocą", "lodz noca"),
            ("Türkçe Şarkılar", "turkce sarkilar"),
            ("Nhạc Đỏ", "nhac do"),
            ("Große Straße", "grosse strasse"),
            ("Ærø & cœur", "aero & coeur"),
            ("Don’t Stop", "don't"),
            ("Lo‐Fi", "lo-fi"),
            ("Чай и ёлка", "ЕЛКА"),
            ("Чаи\u{306}", "чай"),
            ("Ρεμπέτικα της νύχτας", "ΡΕΜΠΕΤΙΚΑ ΤΗΣ ΝΥΧΤΑΣ"),
            ("夜に駆ける", "駆け"),
            ("华语经典", "经典"),
            ("ＣＩＴＹ　ＰＯＰ １９８０", "city pop 1980"),
            ("City Pop", "ｃｉｔｙ　ｐ"),
            ("カ\u{3099}ラスのホ\u{309a}ップ", "ガラスのポップ"),
            ("밤편지", "편지"),
            (
                "\u{1107}\u{1161}\u{11b7}\u{1111}\u{1167}\u{11ab}\u{110c}\u{1175}",
                "밤편지",
            ),
            ("🔥🔥 / ???", "🔥 / ?"),
        ] {
            assert!(
                search_key(name).contains(&search_key(typed)),
                "{typed:?} finds {name:?}: {:?} in {:?}",
                search_key(typed),
                search_key(name)
            );
        }
        for (name, typed) in [("Café", "cafés"), ("夜に駆ける", "夜を"), ("밤편지", "봄")]
        {
            assert!(
                !search_key(name).contains(&search_key(typed)),
                "{typed:?} is not in {name:?}"
            );
        }
    }

    /// An input method hands over a Korean syllable while it is being put
    /// together. Each step already matches, or the list would empty and fill
    /// again between any two letters.
    #[test]
    fn a_korean_name_matches_while_it_is_being_typed() {
        for (name, steps) in [
            ("밤편지", "ㅂ 바 밤 밤ㅍ 밤펴 밤편 밤편ㅈ 밤편지"),
            // A letter that first closes one syllable, then opens the next.
            ("사과 닭갈비", "사 삭 사고 사과"),
            ("닭갈비", "ㄷ 다 달 닭 닭ㄱ 닭가 닭갈 닭갈ㅂ 닭갈비"),
            ("달과 별", "달 닭 달고 달과"),
        ] {
            for step in steps.split(' ') {
                assert!(
                    search_key(name).contains(&search_key(step)),
                    "{step:?}, on the way to {name:?}"
                );
            }
        }
    }

    #[test]
    fn up_and_down_go_round_the_rows_and_pass_the_headings() {
        let window = Window::new("moving");
        // A heading, two playlists, a heading, a recent search.
        let list = lines(&window.app, "am");
        assert_eq!(rows(&list).collect::<Vec<_>>(), [1, 2, 4]);
        assert_eq!(moved(&list, 1, 1), 2);
        assert_eq!(moved(&list, 2, 1), 4, "over the heading");
        assert_eq!(moved(&list, 4, 1), 1, "from the last row to the first");
        assert_eq!(moved(&list, 1, -1), 4, "and from the first to the last");
        assert_eq!(moved(&list, 1, 5), 4, "several presses in one frame");
        assert_eq!(moved(&lines(&window.app, "zzzz"), 0, 1), 0, "the only row");
    }

    #[test]
    fn rows_run_the_actions_the_app_already_has() {
        let window = Window::new("actions");
        let app = &window.app;
        for (name, page) in [
            ("Home", Page::Home),
            ("Liked Songs", Page::LikedSongs),
            ("Albums", Page::Albums),
            ("Artists", Page::Artists),
            ("Your top songs", Page::TopSongs),
            ("Queue", Page::Queue),
            ("Settings", Page::Settings),
            ("Late night focus", Page::Playlist("pl1".into())),
        ] {
            let action = action(app, name);
            assert!(
                matches!(&action, Action::Open(opens) if *opens == page),
                "{name}: {action:?}"
            );
        }
        assert!(matches!(action(app, "Search"), Action::FocusSearch));
        assert!(matches!(action(app, "immunity"), Action::Search(text) if text == "immunity"));
    }

    /// What a screen reader is told: a labelled field that has the keyboard,
    /// rows it can press by name, and which of them Enter opens.
    #[test]
    fn the_palette_names_its_field_and_its_rows() {
        let window = Window::open("names");
        let field = window.node(field_id()).expect("the field");
        assert_eq!(field.role(), Role::TextInput);
        assert_eq!(field.label(), Some(HINT));
        assert_eq!(window.focus, Some(NodeId(field_id().value())));
        let drawn: Vec<_> = window.drawn().into_iter().map(|row| row.name).collect();
        assert_eq!(drawn[..3], ["Home", "Search", "Liked Songs"]);
        assert_eq!(window.highlighted(), "Home");
        let heading = |text| {
            let labels = window.nodes.iter().map(|(_, node)| node);
            labels.filter(|node| node.value() == Some(text)).count()
        };
        assert_eq!(heading("Go to"), 1);
    }

    #[test]
    fn typing_narrows_the_list_and_the_arrows_choose_from_it() {
        let mut window = Window::open("keys");
        window.type_text("night");
        window.frame(Vec::new());
        assert_eq!(window.query(), "night");
        let drawn: Vec<_> = window.drawn().into_iter().map(|row| row.name).collect();
        assert_eq!(drawn, ["Late night focus", "Berlin nights"]);
        assert_eq!(window.highlighted(), "Late night focus");
        for (key, expected) in [
            (Key::ArrowDown, "Berlin nights"),
            (Key::ArrowUp, "Late night focus"),
            (Key::ArrowUp, "Berlin nights"),
        ] {
            window.press(key);
            assert_eq!(window.highlighted(), expected);
        }
        assert_eq!(window.query(), "night", "the arrows leave the text alone");
        window.press(Key::Enter);
        assert_eq!(window.app.page(), &Page::Playlist("pl5".into()));
        assert!(
            window.app.dialog.is_none(),
            "going there closes the palette"
        );
    }

    #[test]
    fn a_text_without_a_match_offers_the_search_and_enter_runs_it() {
        let mut window = Window::open("search");
        window.type_text("zzzz");
        window.frame(Vec::new());
        assert_eq!(window.highlighted(), "Search your library for “zzzz”");
        window.press(Key::Enter);
        assert_eq!(window.app.search.query, "zzzz");
        assert_eq!(window.app.page(), &Page::Search);
        assert!(window.app.dialog.is_none());
    }

    #[test]
    fn the_shortcut_keeps_the_palette_that_is_open() {
        let mut window = Window::open("again");
        window.type_text("night");
        window.press(Key::ArrowDown);
        window.shortcut();
        window.settle();
        assert_eq!(window.query(), "night");
        assert_eq!(window.highlighted(), "Berlin nights");
        window.press(Key::Escape);
        assert!(window.app.dialog.is_none(), "there was only the one");
    }

    /// Ctrl+K and the letters after it can come close together. They are the
    /// palette's, even where the search field had the keyboard, whose text
    /// and shortcuts they would otherwise be.
    #[test]
    fn a_letter_typed_right_after_the_shortcut_is_the_palettes() {
        let mut window = Window::new("early");
        window.app.apply(Action::FocusSearch, &window.ctx.clone());
        window.settle();
        assert!(window.has_keyboard(search_field()));
        let before = window.app.search.query.clone();
        window.shortcut();
        window.type_text("ber");
        window.type_text("l");
        window.settle();
        assert_eq!(window.query(), "berl");
        assert_eq!(window.highlighted(), "Berlin nights");
        assert_eq!(window.app.search.query, before);
    }

    #[test]
    fn enter_opens_the_match_for_text_that_arrives_with_it() {
        let mut window = Window::open("enter-text");
        window.frame(vec![
            Event::Text("berlin".into()),
            pressed(Key::Enter, Modifiers::NONE),
        ]);
        assert_eq!(window.app.page(), &Page::Playlist("pl5".into()));
        assert!(window.app.dialog.is_none());
    }

    /// A pointer resting over a row must not take the highlight back from
    /// the keyboard.
    #[test]
    fn a_parked_pointer_does_not_override_the_keyboard() {
        let mut window = Window::open("parked");
        let home = window.row("Home").center();
        window.point(home);
        window.settle();
        assert_eq!(window.highlighted(), "Home");
        for _ in 0..3 {
            window.press(Key::ArrowDown);
            window.frame(Vec::new());
        }
        assert_eq!(window.highlighted(), "Albums");
        window.press(Key::Enter);
        assert_eq!(window.app.page(), &Page::Albums);
    }

    /// Text, a nudge of the pointer and Enter in one frame open the first
    /// match, not whichever row the shorter list has under the pointer.
    #[test]
    fn a_pointer_nudged_while_typing_leaves_the_first_match_highlighted() {
        let mut window = Window::open("nudge");
        window.type_text("night");
        window.frame(Vec::new());
        let second = window.row("Berlin nights").center();
        window.press(Key::Backspace);
        window.point(second);
        window.settle();
        window.frame(vec![
            Event::PointerMoved(second + vec2(1.0, 0.0)),
            Event::Text("t".into()),
            pressed(Key::Enter, Modifiers::NONE),
        ]);
        assert_eq!(window.app.page(), &Page::Playlist("pl1".into()));
    }

    /// A click belongs to the row it was aimed at. When playlists arrive
    /// under it, it does nothing rather than open what took that row's place.
    #[test]
    fn a_click_never_lands_on_a_row_that_took_the_place_of_another() {
        let mut window = Window::new("stale-click");
        let playlists = window.app.library.playlists.clone();
        window.app.library.playlists = Loadable::Loading;
        window.frame(Vec::new());
        window.shortcut();
        window.settle();
        let page = window.app.page().clone();
        let at = window.row("Khruangbin").center();
        window.point(at);
        window.frame(Vec::new());
        window.frame(vec![button(at, true)]);
        window.app.library.playlists = playlists;
        window.frame(vec![button(at, false)]);
        assert_eq!(window.app.page(), &page, "not the playlist now there");
        assert_eq!(window.query(), "", "and the palette stays");
    }

    /// Hovering a row takes the highlight and nothing else. If it also
    /// scrolled the list, the list would move under a still pointer, and the
    /// click that follows would land on another row.
    #[test]
    fn hovering_a_row_does_not_scroll_the_list_from_under_the_pointer() {
        let mut window = Window::new("hover");
        many_playlists(&mut window.app, 30);
        window.frame(Vec::new());
        window.shortcut();
        window.settle();
        // The lowest row that is drawn whole, with more below it.
        let panel = window.app.dialog_rect.expect("the palette drew itself");
        let drawn = window.drawn();
        let whole = drawn.iter().rfind(|row| panel.contains_rect(row.rect));
        let (name, rect) = whole.map(|row| (row.name.clone(), row.rect)).unwrap();
        assert!(drawn.iter().any(|row| row.rect.top() >= rect.bottom()));
        window.point(rect.center() - vec2(1.0, 0.0));
        window.point(rect.center());
        window.scroll();
        assert_eq!(window.highlighted(), name);
        assert_eq!(window.row(&name), rect, "{name} stays under the pointer");
        let expected = action(&window.app, &name);
        window.click(rect.center());
        assert!(matches!(expected, Action::Open(page) if page == *window.app.page()));
    }

    /// The arrows bring the row they reach into view, with the heading over
    /// it when it is the first of its group.
    #[test]
    fn the_arrows_scroll_to_the_row_they_reach() {
        let mut window = Window::open("scroll");
        let panel = window.app.dialog_rect.expect("the palette drew itself");
        let list = Rect::from_min_max(
            pos2(panel.left(), panel.top() + MARGIN + 34.0 + GAP),
            panel.max - vec2(0.0, MARGIN),
        );
        window.press(Key::ArrowUp);
        window.scroll();
        assert_eq!(window.highlighted(), "immunity", "round to the last row");
        assert!(list.expand(1.0).contains_rect(window.row("immunity")));
        window.press(Key::ArrowDown);
        window.scroll();
        assert_eq!(window.highlighted(), "Home");
        let home = window.row("Home");
        assert!(
            home.top() >= list.top() + LINE_HEIGHT - 1.0,
            "Go to is over it"
        );
        // Text typed while scrolled down shows its matches from the top.
        window.press(Key::ArrowUp);
        window.scroll();
        window.type_text("n");
        let first = &window.drawn()[0];
        assert!(first.selected && list.expand(1.0).contains_rect(first.rect));
    }

    /// The list may still be gliding to the row an arrow key reached when
    /// the next letter is typed. The matches show from the top all the same.
    #[test]
    fn typing_while_the_list_still_scrolls_shows_the_first_match() {
        let mut window = Window::new("gliding");
        many_playlists(&mut window.app, 200);
        window.frame(Vec::new());
        window.shortcut();
        window.settle();
        window.press(Key::ArrowUp);
        window.settle();
        window.type_text("overflow");
        window.scroll();
        assert_eq!(window.highlighted(), "Overflow 0000");
        assert_eq!(window.drawn()[0].name, "Overflow 0000");
    }

    /// Tab moves the keyboard on to the rows, as in any other list. The
    /// highlight goes with it, so Enter still opens the row that shows it.
    #[test]
    fn a_row_reached_with_tab_is_the_highlighted_one() {
        let mut window = Window::open("tab");
        window.type_text("night");
        window.frame(Vec::new());
        assert_eq!(window.highlighted(), "Late night focus");
        // Past the button that clears the field and the first row.
        for _ in 0..3 {
            window.press(Key::Tab);
        }
        window.settle();
        assert_eq!(window.highlighted(), "Berlin nights");
        let state = window.state();
        assert!(window.has_keyboard(state.line_id(state.selected)));
        window.press(Key::Enter);
        assert_eq!(window.app.page(), &Page::Playlist("pl5".into()));
        assert!(window.app.dialog.is_none());
    }

    #[test]
    fn a_library_of_thousands_is_neither_drawn_whole_nor_read_every_frame() {
        let mut window = Window::new("thousands");
        many_playlists(&mut window.app, 5000);
        window.frame(Vec::new());
        window.shortcut();
        window.settle();
        let made = window.state().list;
        assert_eq!(rows(&made).count(), 5000 + 21, "all are listed");
        assert!(window.drawn().len() < 24, "but not all are laid out");
        window.press(Key::ArrowDown);
        window.point(window.row("Artists").center());
        window.settle();
        assert!(
            Arc::ptr_eq(&made, &window.state().list),
            "and nothing but the text makes the list again"
        );
        window.type_text("4321");
        assert!(!Arc::ptr_eq(&made, &window.state().list));
        assert_eq!(window.highlighted(), "Overflow 4321");
    }

    /// Playlists can arrive while the palette is open. They push the recent
    /// searches down, and the highlight goes along with its row.
    #[test]
    fn playlists_that_arrive_leave_the_highlight_on_its_row() {
        let mut window = Window::new("arriving");
        let playlists = window.app.library.playlists.clone();
        window.app.library.playlists = Loadable::Loading;
        window.frame(Vec::new());
        window.shortcut();
        window.settle();
        window.press(Key::ArrowUp);
        window.press(Key::ArrowUp);
        assert_eq!(window.highlighted(), "ambient");
        window.app.library.playlists = playlists.clone();
        window.frame(Vec::new());
        window.press(Key::Enter);
        assert_eq!(window.app.search.query, "ambient");
        window.settle();

        // The offer to search goes once there is a match.
        window.app.library.playlists = Loadable::Loading;
        window.shortcut();
        window.type_text("berlin");
        window.settle();
        assert_eq!(window.highlighted(), "Search your library for “berlin”");
        window.app.library.playlists = playlists;
        window.settle();
        assert_eq!(window.highlighted(), "Berlin nights");
    }

    /// The panel ends where its list does, whatever the text leaves of it,
    /// and its field stays where it is while the list grows and shrinks.
    #[test]
    fn the_panel_is_as_tall_as_its_list() {
        let mut window = Window::open("height");
        let whole = window.app.dialog_rect.expect("the palette drew itself");
        let height = |lines: f32| lines * LINE_HEIGHT + AROUND_LIST + 2.0;
        assert_eq!(whole.height(), height(14.5), "ending in half a row");
        for (text, lines) in [("night", 3.0), ("zzzz", 1.0)] {
            window.type_text(text);
            window.settle();
            let panel = window.app.dialog_rect.unwrap();
            assert_eq!(panel.height(), height(lines), "{text}");
            assert_eq!(panel.min, whole.min, "{text}");
            window.frame(vec![pressed(Key::A, command())]);
            window.press(Key::Backspace);
        }
    }

    #[test]
    fn the_palette_fits_narrow_and_short_windows() {
        for size in [
            vec2(760.0, 520.0),
            vec2(400.0, 360.0),
            vec2(360.0, 500.0),
            vec2(300.0, 200.0),
        ] {
            for theme in [ThemeChoice::Dark, ThemeChoice::Light] {
                let mut window = Window::new("small");
                window.size = size;
                window.app.settings.theme = theme;
                window.app.actions.push(Action::SettingsChanged);
                window.frame(Vec::new());
                window.shortcut();
                window.settle();
                let panel = window.app.dialog_rect.expect("the palette drew itself");
                let screen = Rect::from_min_size(Pos2::ZERO, size);
                assert!(screen.contains_rect(panel), "{panel:?} in {size:?}");
                assert!(panel.contains_rect(window.row("Home")));
            }
        }
    }

    #[test]
    fn clicking_a_row_goes_there() {
        let mut window = Window::open("click");
        let at = window.row("Late night focus").center();
        window.click(at);
        assert_eq!(window.app.page(), &Page::Playlist("pl1".into()));
        assert!(window.app.dialog.is_none());
    }

    #[test]
    fn clicking_the_dimmed_page_closes_the_palette() {
        let mut window = Window::open("outside");
        let page = window.app.page().clone();
        // The Liked Songs row of the sidebar, under the dimming.
        let outside = pos2(130.0, 308.0);
        let panel = window.app.dialog_rect.expect("the palette drew itself");
        assert!(!panel.contains(outside));
        window.click(outside);
        assert!(window.app.dialog.is_none(), "the palette closes");
        window.settle();
        assert_eq!(window.app.page(), &page, "and what is under it waits");
        window.click(outside);
        assert_eq!(
            window.app.page(),
            &Page::LikedSongs,
            "for a click of its own"
        );
    }

    /// Opened from the search field, the palette takes the keyboard without
    /// the field losing its text to egui's own Ctrl+K. Closed without going
    /// anywhere, it gives the keyboard back and stays on the page.
    #[test]
    fn closing_the_palette_returns_the_keyboard_to_where_it_was() {
        let mut window = Window::new("give-back");
        window.app.apply(Action::FocusSearch, &window.ctx.clone());
        window.settle();
        window.type_text("ambient");
        window.press(Key::Home);
        window.app.open(Page::Albums);
        window.settle();
        assert!(window.has_keyboard(search_field()));
        for close in ["with Escape", "with a click outside"] {
            // As Linux and Windows report it. There a text field has the
            // same key for cutting the rest of its line.
            let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
            window.frame(vec![pressed(Key::K, ctrl)]);
            window.settle();
            assert!(window.has_keyboard(field_id()), "{close}");
            if close == "with Escape" {
                window.press(Key::Escape);
            } else {
                window.click(pos2(24.0, 776.0));
            }
            assert!(window.app.dialog.is_none(), "{close}");
            window.settle();
            assert!(window.has_keyboard(search_field()), "{close}");
            assert_eq!(window.app.page(), &Page::Albums, "{close}");
            assert_eq!(window.app.search.query, "ambient", "{close}");
        }
        // Going somewhere leaves the field behind.
        window.shortcut();
        window.type_text("queue");
        window.press(Key::Enter);
        window.settle();
        assert_eq!(window.app.page(), &Page::Queue);
        assert!(!window.has_keyboard(search_field()));
    }

    /// Search is the page with its field ready, from the palette too. The
    /// palette is still in the way of the field as it closes.
    #[test]
    fn choosing_search_gives_its_field_the_keyboard() {
        let mut window = Window::open("to-search");
        window.press(Key::ArrowDown);
        assert_eq!(window.highlighted(), "Search");
        window.press(Key::Enter);
        window.settle();
        assert_eq!(window.app.page(), &Page::Search);
        assert!(window.has_keyboard(search_field()));
        window.type_text("moss");
        assert_eq!(window.app.search.query, "moss", "typing starts afresh");
    }

    /// Another way of going somewhere closes the palette as its own rows do:
    /// Ctrl+F, the mouse's back button, a link opened from outside.
    #[test]
    fn going_somewhere_past_the_palette_closes_it() {
        let mut window = Window::open("past");
        window.frame(vec![pressed(Key::F, command())]);
        assert!(window.app.dialog.is_none());
        window.settle();
        assert_eq!(window.app.page(), &Page::Search);
        assert!(window.has_keyboard(search_field()));

        window.shortcut();
        window.settle();
        window.app.actions.push(Action::Back);
        window.frame(Vec::new());
        assert!(window.app.dialog.is_none());
        assert_eq!(window.app.page(), &Page::Home);
    }

    /// A search opens the Search page, so it leaves full screen lyrics as
    /// opening any page does. Staying there left the results behind them.
    #[test]
    fn a_search_from_the_palette_leaves_full_screen_lyrics() {
        for recent in [true, false] {
            let mut window = Window::new("lyrics");
            window.app.lyrics_fullscreen = Some(false);
            window.frame(Vec::new());
            window.shortcut();
            window.settle();
            assert!(window.app.lyrics_fullscreen.is_some(), "it opens over them");
            let expected = if recent {
                window.press(Key::ArrowUp);
                "immunity"
            } else {
                window.type_text("zzzz");
                "zzzz"
            };
            window.press(Key::Enter);
            assert_eq!(window.app.search.query, expected);
            assert_eq!(window.app.page(), &Page::Search);
            assert!(window.app.lyrics_fullscreen.is_none(), "{expected}");
        }
    }

    /// Escape closes the palette and leaves all under it as it was: the
    /// songs picked in the table, the queue panel, full screen lyrics.
    #[test]
    fn escape_closes_the_palette_and_nothing_else() {
        let mut window = Window::new("escape");
        window.app.open(Page::Playlist("pl1".into()));
        window.app.show_queue_panel = true;
        window.settle();
        window.frame(vec![pressed(Key::A, command())]);
        let page = window.app.page().clone();
        let picked = |window: &Window| window.app.picked_rows(&page).map(|rows| rows.len());
        let songs = picked(&window);
        assert!(songs.is_some());
        window.shortcut();
        window.settle();
        window.press(Key::Escape);
        window.settle();
        assert!(window.app.dialog.is_none());
        assert_eq!(picked(&window), songs);
        assert!(window.app.show_queue_panel);
        window.press(Key::Escape);
        assert_eq!(picked(&window), None, "the next one is the table's");

        window.app.lyrics_fullscreen = Some(false);
        window.settle();
        window.shortcut();
        window.settle();
        window.press(Key::Escape);
        window.settle();
        assert!(window.app.dialog.is_none());
        assert!(window.app.lyrics_fullscreen.is_some());
    }

    /// The palette waits for a dialog to be answered, and for a library to
    /// list. The mini player draws no dialogs, so it would open unseen there.
    /// The macOS menu bar asks in those places too.
    #[test]
    fn the_palette_opens_over_no_dialog_and_neither_signed_out_nor_in_the_mini_player() {
        let ask = || {
            Action::ShowDialog(Dialog::Palette {
                query: String::new(),
            })
        };
        let mut window = Window::new("gates");
        let mut opens = |set: &dyn Fn(&mut App), what: &str| {
            let app = &mut window.app;
            crate::demo::populate(app);
            app.settings.winamp_window = false;
            app.dialog = None;
            set(app);
            let ctx = egui::Context::default();
            let mut left = false;
            let input = egui::RawInput {
                events: vec![pressed(Key::K, command())],
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                super::super::keys::handle(app, ui.ctx());
                left = ui.input(|input| input.key_pressed(Key::K));
            });
            output.textures_delta.clear();
            assert_eq!(left, app.actions.is_empty(), "{what}: a field keeps it");
            let by_key = !std::mem::take(&mut app.actions).is_empty();
            app.apply(ask(), &ctx);
            assert_eq!(is_open(app), by_key, "{what}: by the menu bar");
            by_key
        };
        assert!(opens(&|_| (), "a page"));
        assert!(opens(&|app| app.lyrics_fullscreen = Some(false), "lyrics"));
        assert!(!opens(
            &|app| app.dialog = Some(Dialog::Shortcuts),
            "a dialog"
        ));
        assert!(!opens(
            &|app| app.settings.winamp_window = true,
            "the mini player"
        ));
        assert!(!opens(&|app| app.user = None, "no account yet"));
        assert!(!opens(
            &|app| app.auth = crate::backend::AuthStatus::SignedOut,
            "signed out"
        ));
    }

    /// One palette means one dimmed backdrop, without the ordinary dialog's
    /// empty frame under it.
    #[test]
    fn the_palettes_modal_is_the_only_one_drawn() {
        let window = Window::open("one-modal");
        let drawn = |id| {
            let layer = egui::LayerId::new(egui::Order::Foreground, id);
            let areas = |memory: &egui::Memory| memory.areas().visible_last_frame(&layer);
            window.ctx.memory(areas)
        };
        assert!(drawn(state_id()));
        assert!(!drawn(Id::new("dialog")));
    }

    #[cfg(feature = "demo")]
    #[test]
    fn a_screenshot_can_show_the_palette_with_text_in_it() {
        let mut window = Window::new("flags");
        for (flag, text) in [("palette", ""), ("light,palette=night", "night")] {
            crate::demo::apply_flags(&mut window.app, None, Some(flag));
            assert_eq!(window.query(), text);
            window.settle();
            assert!(window.has_keyboard(field_id()), "as Ctrl+K leaves it");
        }
        assert_eq!(window.highlighted(), "Late night focus");
    }
}
