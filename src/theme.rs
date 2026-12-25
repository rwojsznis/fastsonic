//! Shared palette, typography, icons, and base widgets.
//!
//! Inter provides real font weights, and Lucide provides a consistent icon set.
//! All colors use [`Palette`] so light, dark, and album-art-tinted themes stay
//! consistent.

pub mod custom;

use egui::load::{
    ImagePoll, LoadError, SizeHint, SizedTexture, TextureLoadResult, TextureLoader, TexturePoll,
};
use egui::{Color32, CornerRadius, Response, Sense, Stroke, Vec2};

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Palette {
    pub dark: bool,
    pub window: Color32,
    pub panel: Color32,
    pub surface: Color32,
    pub surface_hover: Color32,
    pub surface_active: Color32,
    pub outline: Color32,
    pub text: Color32,
    pub secondary: Color32,
    pub dim: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub on_accent: Color32,
    pub danger: Color32,
    pub warning: Color32,
    pub overlay: Color32,
    pub shadow: Color32,
    /// The colour a page's header fades from when album art does not tint
    /// it; its alpha is the strength. Transparent leaves the plain window.
    #[serde(default)]
    pub tint: Color32,
}

impl Palette {
    pub fn dark() -> Self {
        Self {
            dark: true,
            window: Color32::from_rgb(0x0f, 0x11, 0x14),
            panel: Color32::from_rgb(0x15, 0x18, 0x1c),
            surface: Color32::from_rgb(0x1d, 0x21, 0x27),
            surface_hover: Color32::from_rgb(0x26, 0x2b, 0x33),
            surface_active: Color32::from_rgb(0x2f, 0x35, 0x3f),
            outline: Color32::from_rgb(0x2a, 0x30, 0x38),
            text: Color32::from_rgb(0xf2, 0xf4, 0xf6),
            secondary: Color32::from_rgb(0xa9, 0xb1, 0xbc),
            dim: Color32::from_rgb(0x6e, 0x77, 0x84),
            accent: Color32::from_rgb(0x1e, 0xd7, 0x60),
            accent_hover: Color32::from_rgb(0x3c, 0xe8, 0x7a),
            on_accent: Color32::from_rgb(0x0a, 0x14, 0x0e),
            danger: Color32::from_rgb(0xf5, 0x71, 0x7f),
            warning: Color32::from_rgb(0xf2, 0xb8, 0x5c),
            overlay: Color32::from_rgb(0x22, 0x27, 0x2e),
            shadow: Color32::from_black_alpha(140),
            tint: Color32::TRANSPARENT,
        }
    }

    pub fn light() -> Self {
        Self {
            dark: false,
            window: Color32::from_rgb(0xf8, 0xf9, 0xfb),
            panel: Color32::from_rgb(0xff, 0xff, 0xff),
            surface: Color32::from_rgb(0xee, 0xf0, 0xf3),
            surface_hover: Color32::from_rgb(0xe3, 0xe6, 0xeb),
            surface_active: Color32::from_rgb(0xd7, 0xdb, 0xe1),
            outline: Color32::from_rgb(0xdd, 0xe1, 0xe6),
            text: Color32::from_rgb(0x14, 0x17, 0x1a),
            secondary: Color32::from_rgb(0x53, 0x5b, 0x66),
            dim: Color32::from_rgb(0x8b, 0x93, 0x9e),
            accent: Color32::from_rgb(0x15, 0xa6, 0x4a),
            accent_hover: Color32::from_rgb(0x12, 0x8f, 0x40),
            on_accent: Color32::WHITE,
            danger: Color32::from_rgb(0xd6, 0x3b, 0x4c),
            warning: Color32::from_rgb(0xb8, 0x7a, 0x14),
            overlay: Color32::from_rgb(0xff, 0xff, 0xff),
            shadow: Color32::from_black_alpha(50),
            tint: Color32::TRANSPARENT,
        }
    }

    /// The hover fill of a disc filled with `text`, such as the play button.
    /// On a dark palette it is `text` a quarter brighter in linear light,
    /// capped at full brightness: the built-in dark text becomes white, and a
    /// custom theme's text colour stays its colour. On a light palette it is
    /// `text` itself.
    pub fn text_hover(&self) -> Color32 {
        if !self.dark {
            return self.text;
        }
        // Premultiplied, so full brightness is the text's own alpha.
        let text = egui::Rgba::from(self.text);
        let brighter = |channel: f32| (channel * 1.25).min(text.a());
        egui::Rgba::from_rgba_premultiplied(
            brighter(text.r()),
            brighter(text.g()),
            brighter(text.b()),
            text.a(),
        )
        .into()
    }

    /// A colour derived from album art, softened so it can sit behind text.
    pub fn tint_from_art(&self, rgb: [u8; 3]) -> Color32 {
        let [r, g, b] = rgb.map(|c| c as f32 / 255.0);
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let lightness = (max + min) / 2.0;
        let target = if self.dark { 0.30 } else { 0.72 };
        let (r, g, b) = if lightness < 0.01 {
            (target, target, target)
        } else {
            let scale = target / lightness;
            (
                (r * scale).min(1.0),
                (g * scale).min(1.0),
                (b * scale).min(1.0),
            )
        };
        Color32::from_rgb((r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8)
    }
}

pub const RADIUS: u8 = 8;
pub const RADIUS_SMALL: u8 = 4;
pub const ROW_HEIGHT: f32 = 56.0;
pub const COMPACT_ROW_HEIGHT: f32 = 48.0;
/// The compact track list: one line, no cover.
pub const THIN_ROW_HEIGHT: f32 = 36.0;
pub const PLAYER_BAR_HEIGHT: f32 = 88.0;
/// The narrowest either right-hand panel goes. The queue and the lyrics
/// take the same edge and swap places there, so a width that suits one
/// has to suit the other, or the window would jump on the swap.
pub const SIDE_PANEL_MIN_WIDTH: f32 = 280.0;
pub const TOP_BAR_HEIGHT: f32 = 56.0;
pub const CUSTOM_TOP_BAR_HEIGHT: f32 = 48.0;

/// The top bar's height. The custom Windows title bar keeps it close to its
/// 36-point caption buttons; Linux's custom title bar keeps the ordinary
/// height.
pub fn top_bar_height() -> f32 {
    top_bar_height_for(cfg!(windows), crate::window::custom_titlebar())
}

const fn top_bar_height_for(on_windows: bool, custom_titlebar: bool) -> f32 {
    if on_windows && custom_titlebar {
        CUSTOM_TOP_BAR_HEIGHT
    } else {
        TOP_BAR_HEIGHT
    }
}

/// macOS hides the titlebar and draws the window content all the way to the
/// top edge, so whatever sits at the top of the window has to leave room for
/// the traffic lights. Zero everywhere else, and in fullscreen, where the
/// buttons are gone.
pub fn titlebar_inset(ctx: &egui::Context) -> f32 {
    if cfg!(target_os = "macos") && !ctx.input(|input| input.viewport().fullscreen.unwrap_or(false))
    {
        28.0
    } else {
        0.0
    }
}

const INTER_MEDIUM: &str = "inter-medium";
const INTER_SEMIBOLD: &str = "inter-semibold";
const INTER_BOLD: &str = "inter-bold";

pub fn regular(size: f32) -> egui::FontId {
    egui::FontId::new(size, egui::FontFamily::Proportional)
}

/// The weights' families, made once: text asks for them every frame, and
/// a clone costs a reference count where a new name costs an allocation.
static WEIGHTS: std::sync::LazyLock<[egui::FontFamily; 3]> = std::sync::LazyLock::new(|| {
    [INTER_MEDIUM, INTER_SEMIBOLD, INTER_BOLD].map(|name| egui::FontFamily::Name(name.into()))
});

pub fn medium(size: f32) -> egui::FontId {
    egui::FontId::new(size, WEIGHTS[0].clone())
}

pub fn semibold(size: f32) -> egui::FontId {
    egui::FontId::new(size, WEIGHTS[1].clone())
}

pub fn bold(size: f32) -> egui::FontId {
    egui::FontId::new(size, WEIGHTS[2].clone())
}

/// Install fonts, icons, and the base style once.
pub fn install(ctx: &egui::Context) {
    install_fonts(ctx);
    register_icons(ctx);
    egui_extras::install_image_loaders(ctx);
    ctx.add_texture_loader(std::sync::Arc::new(IconTextures::default()));
}

/// Applies the palette to egui's own widgets so dialogs, menus, and text
/// fields agree with the custom views.
pub fn apply(ctx: &egui::Context, palette: &Palette) {
    let mut style = (*ctx.global_style()).clone();
    apply_to_style(&mut style, palette, crate::motion::reduced(ctx));
    ctx.set_global_style(style);
}

/// Applies a palette to this view and children without changing global style.
pub fn apply_local(ui: &mut egui::Ui, palette: &Palette) {
    let reduced = crate::motion::reduced(ui.ctx());
    apply_to_style(ui.style_mut(), palette, reduced);
}

fn apply_to_style(style: &mut egui::Style, palette: &Palette, reduced_motion: bool) {
    let visuals = &mut style.visuals;
    *visuals = if palette.dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    visuals.dark_mode = palette.dark;
    // Hinting and coverage as the desktop draws its own text; replacing the
    // visuals above reset them.
    crate::text_rendering::current().apply_to_visuals(visuals);
    visuals.panel_fill = palette.panel;
    visuals.window_fill = palette.overlay;
    visuals.extreme_bg_color = palette.surface;
    visuals.faint_bg_color = palette.surface;
    visuals.code_bg_color = palette.surface;
    visuals.override_text_color = Some(palette.text);
    visuals.weak_text_color = Some(palette.secondary);
    visuals.hyperlink_color = palette.text;
    visuals.selection.bg_fill = palette.accent.gamma_multiply(0.35);
    visuals.selection.stroke = Stroke::new(1.0, palette.accent);
    visuals.window_stroke = Stroke::new(1.0, palette.outline);
    visuals.window_corner_radius = CornerRadius::same(RADIUS + 2);
    visuals.menu_corner_radius = CornerRadius::same(RADIUS);
    visuals.window_shadow = egui::epaint::Shadow {
        offset: [0, 6],
        blur: 24,
        spread: 0,
        color: palette.shadow,
    };
    visuals.popup_shadow = egui::epaint::Shadow {
        offset: [0, 4],
        blur: 16,
        spread: 0,
        color: palette.shadow,
    };
    let corner = CornerRadius::same(RADIUS_SMALL + 2);
    for widget in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        widget.corner_radius = corner;
        widget.bg_stroke = Stroke::NONE;
        widget.fg_stroke = Stroke::new(1.0, palette.text);
        widget.expansion = 0.0;
    }
    visuals.widgets.noninteractive.corner_radius = corner;
    visuals.widgets.noninteractive.bg_fill = palette.panel;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, palette.outline);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, palette.text);
    visuals.widgets.inactive.bg_fill = palette.surface;
    visuals.widgets.inactive.weak_bg_fill = palette.surface;
    visuals.widgets.hovered.bg_fill = palette.surface_hover;
    visuals.widgets.hovered.weak_bg_fill = palette.surface_hover;
    visuals.widgets.active.bg_fill = palette.surface_active;
    visuals.widgets.active.weak_bg_fill = palette.surface_active;
    visuals.widgets.open.bg_fill = palette.surface_hover;
    visuals.widgets.open.weak_bg_fill = palette.surface_hover;
    visuals.text_cursor.stroke = Stroke::new(2.0, palette.accent);
    visuals.striped = false;
    visuals.slider_trailing_fill = true;
    visuals.handle_shape = egui::style::HandleShape::Circle;

    use egui::FontFamily::{Monospace, Proportional};
    use egui::{FontId, TextStyle};
    style.text_styles = [
        (TextStyle::Small, FontId::new(11.5, Proportional)),
        (TextStyle::Body, FontId::new(14.0, Proportional)),
        (TextStyle::Button, FontId::new(14.0, Proportional)),
        (TextStyle::Heading, FontId::new(22.0, Proportional)),
        (TextStyle::Monospace, FontId::new(13.0, Monospace)),
    ]
    .into();
    style.spacing.item_spacing = Vec2::new(8.0, 6.0);
    style.spacing.button_padding = Vec2::new(12.0, 6.0);
    style.spacing.interact_size = Vec2::new(40.0, 28.0);
    style.spacing.menu_margin = egui::Margin::same(6);
    style.spacing.window_margin = egui::Margin::same(16);
    style.spacing.scroll = egui::style::ScrollStyle {
        bar_width: 8.0,
        floating_width: 6.0,
        floating_allocated_width: 0.0,
        handle_min_length: 28.0,
        bar_inner_margin: 3.0,
        bar_outer_margin: 2.0,
        dormant_background_opacity: 0.0,
        dormant_handle_opacity: 0.0,
        active_background_opacity: 0.0,
        active_handle_opacity: 0.55,
        interact_handle_opacity: 0.85,
        foreground_color: true,
        ..egui::style::ScrollStyle::floating()
    };
    style.interaction.selectable_labels = false;
    style.interaction.tooltip_delay = 0.4;
    crate::motion::set_style(style, reduced_motion);
    style.url_in_tooltip = false;
}

fn install_fonts(ctx: &egui::Context) {
    use egui::epaint::text::VariationCoords;
    use egui::{FontData, FontDefinitions, FontFamily};
    use std::sync::Arc;

    let mut fonts = FontDefinitions::default();
    let inter = include_bytes!("../assets/fonts/InterVariable.ttf");
    let weighted = |weight: f32| {
        let mut data = FontData::from_static(inter);
        data.tweak.coords = VariationCoords::new([(b"wght", weight)]);
        Arc::new(data)
    };
    fonts.font_data.insert("inter".to_owned(), weighted(400.0));
    fonts
        .font_data
        .insert(INTER_MEDIUM.to_owned(), weighted(500.0));
    fonts
        .font_data
        .insert(INTER_SEMIBOLD.to_owned(), weighted(600.0));
    fonts
        .font_data
        .insert(INTER_BOLD.to_owned(), weighted(700.0));

    let noto_emoji = include_bytes!("../assets/fonts/NotoEmoji.ttf");
    fonts.font_data.insert(
        "noto_emoji".to_owned(),
        Arc::new(FontData::from_static(noto_emoji)),
    );

    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "inter".to_owned());
    // Right behind the text face, ahead of the emoji subset and the icon
    // font egui bundles, so every emoji comes from the one full face and
    // wears the same style; egui's pair still serves what Noto lacks.
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(1, "noto_emoji".to_owned());
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .insert(1, "noto_emoji".to_owned());
    let fallbacks: Vec<String> = fonts.families[&FontFamily::Proportional]
        .iter()
        .skip(1)
        .cloned()
        .collect();
    for name in [INTER_MEDIUM, INTER_SEMIBOLD, INTER_BOLD] {
        let mut family = vec![name.to_owned()];
        family.extend(fallbacks.iter().cloned());
        fonts.families.insert(FontFamily::Name(name.into()), family);
    }

    // Add installed fallbacks for scripts Inter does not cover. Keep them after
    // Inter and the emoji font to preserve Latin shapes and color emoji.
    for font in crate::system_fonts::fallbacks() {
        // Reuse cached font bytes to avoid copying large collections whenever
        // epaint rebuilds the glyph atlas.
        let mut data = FontData::from_static(&font.bytes);
        data.index = font.index;
        if font.name == "fallback-arabic" {
            data.tweak.scale = crate::system_fonts::arabic_scale(inter, &font.bytes, font.index);
        }
        let offset = fallback_baseline_y_offset(&font.bytes, font.index);
        if offset.abs() > 0.001 {
            data.tweak.y_offset_factor = offset;
        }
        if let Some(weight) = crate::system_fonts::regular_weight(&font.bytes, font.index) {
            data.tweak.coords = VariationCoords::new([(b"wght", weight)]);
        }
        fonts.font_data.insert(font.name.clone(), Arc::new(data));
        for family in fonts.families.values_mut() {
            family.push(font.name.clone());
        }
    }

    crate::text_rendering::current().apply_to(&mut fonts);
    ctx.set_fonts(fonts);
}

/// The shift, in ems, that puts a fallback face's baseline on Inter's.
///
/// epaint places a fallback glyph by centring the two faces' line boxes:
///
/// ```text
/// glyph.pos.y = fallback.ascent + 0.5 * (primary.row_height - fallback.row_height)
/// ```
///
/// A face with other vertical metrics, such as Hiragino Sans on macOS with
/// its 0.5 em line gap, then sits above or below the Latin text beside it.
/// Offsetting by the difference in baseline-to-centre distances undoes the
/// centring at every size.
fn fallback_baseline_y_offset(bytes: &[u8], index: u32) -> f32 {
    use skrifa::MetadataProvider as _;

    // Inter's metrics, from assets/fonts/InterVariable.ttf: 2048 units per
    // em, ascender 1984, descender -494, no line gap.
    const INTER_BASELINE_CENTER: f32 = (1984.0 / 2048.0) - 0.5 * ((1984.0 + 494.0) / 2048.0);

    let Ok(font) = skrifa::FontRef::from_index(bytes, index) else {
        return 0.0;
    };
    let metrics = font.metrics(
        skrifa::instance::Size::unscaled(),
        skrifa::instance::LocationRef::default(),
    );
    let units = f32::from(metrics.units_per_em);
    let height = metrics.ascent - metrics.descent + metrics.leading;
    if units <= 0.0 || height <= 0.0 {
        return 0.0;
    }
    INTER_BASELINE_CENTER - (metrics.ascent - 0.5 * height) / units
}

macro_rules! icons {
    ($($variant:ident => $file:literal),* $(,)?) => {
        &[$((
            Icon::$variant,
            concat!("bytes://fastsonic-icon-", $file, ".svg"),
            include_bytes!(concat!("../assets/icons/", $file, ".svg")).as_slice(),
        )),*]
    };
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Icon {
    ArrowLeft,
    ArrowRight,
    AudioLines,
    BadgeCheck,
    Bookmark,
    BookmarkFilled,
    Car,
    Cast,
    Check,
    ChevronDown,
    ChevronLeft,
    ChevronRight,
    ChevronUp,
    CircleAlert,
    CircleCheck,
    CirclePlay,
    CirclePlus,
    CircleX,
    Clock,
    Compass,
    Copy,
    Disc,
    Ellipsis,
    Expand,
    ExternalLink,
    Gamepad,
    Globe,
    GripVertical,
    Headphones,
    Heart,
    HeartFilled,
    House,
    Info,
    Laptop,
    Library,
    LayoutGrid,
    LayoutList,
    ListEnd,
    ListMusic,
    ListPlus,
    ListVideo,
    Loader,
    Lock,
    LogOut,
    Mic,
    Minus,
    Monitor,
    Moon,
    Music,
    Pause,
    PauseFilled,
    PanelLeft,
    PictureInPicture,
    Pin,
    PinOff,
    Pencil,
    Play,
    PlayFilled,
    Plus,
    Radio,
    Refresh,
    Repeat,
    Repeat1,
    Search,
    Settings,
    Shrink,
    Shuffle,
    SkipBack,
    SkipBackFilled,
    SkipForward,
    SkipForwardFilled,
    Smartphone,
    Sparkles,
    Speaker,
    Square,
    SquarePen,
    Sun,
    Tablet,
    Trash,
    TrendingUp,
    Tv,
    User,
    Users,
    Volume,
    Volume1,
    Volume2,
    VolumeX,
    Watch,
    X,
    Zap,
}

const ICONS: &[(Icon, &str, &[u8])] = icons! {
    ArrowLeft => "arrow-left",
    ArrowRight => "arrow-right",
    AudioLines => "audio-lines",
    BadgeCheck => "badge-check",
    Bookmark => "bookmark",
    BookmarkFilled => "bookmark-filled",
    Car => "car",
    Cast => "cast",
    Check => "check",
    ChevronDown => "chevron-down",
    ChevronLeft => "chevron-left",
    ChevronRight => "chevron-right",
    ChevronUp => "chevron-up",
    CircleAlert => "circle-alert",
    CircleCheck => "circle-check",
    CirclePlay => "circle-play",
    CirclePlus => "circle-plus",
    CircleX => "circle-x",
    Clock => "clock",
    Compass => "compass",
    Copy => "copy",
    Disc => "disc-3",
    Ellipsis => "ellipsis",
    Expand => "expand",
    ExternalLink => "external-link",
    Gamepad => "gamepad-2",
    Globe => "globe",
    GripVertical => "grip-vertical",
    Headphones => "headphones",
    Heart => "heart",
    HeartFilled => "heart-filled",
    House => "house",
    Info => "info",
    Laptop => "laptop",
    Library => "library",
    LayoutGrid => "layout-grid",
    LayoutList => "layout-list",
    ListEnd => "list-end",
    ListMusic => "list-music",
    ListPlus => "list-plus",
    ListVideo => "list-video",
    Loader => "loader-circle",
    Lock => "lock",
    LogOut => "log-out",
    Mic => "mic",
    Minus => "minus",
    Monitor => "monitor",
    Moon => "moon",
    Music => "music",
    Pause => "pause",
    PauseFilled => "pause-filled",
    PanelLeft => "panel-left",
    PictureInPicture => "picture-in-picture",
    Pin => "pin",
    PinOff => "pin-off",
    Pencil => "pencil",
    Play => "play",
    PlayFilled => "play-filled",
    Plus => "plus",
    Radio => "radio",
    Refresh => "refresh-cw",
    Repeat => "repeat",
    Repeat1 => "repeat-1",
    Search => "search",
    Settings => "settings",
    Shrink => "shrink",
    Shuffle => "shuffle",
    SkipBack => "skip-back",
    SkipBackFilled => "skip-back-filled",
    SkipForward => "skip-forward",
    SkipForwardFilled => "skip-forward-filled",
    Smartphone => "smartphone",
    Sparkles => "sparkles",
    Speaker => "speaker",
    Square => "square",
    SquarePen => "square-pen",
    Sun => "sun",
    Tablet => "tablet",
    Trash => "trash-2",
    TrendingUp => "trending-up",
    Tv => "tv",
    User => "user",
    Users => "users",
    Volume => "volume",
    Volume1 => "volume-1",
    Volume2 => "volume-2",
    VolumeX => "volume-x",
    Watch => "watch",
    X => "x",
    Zap => "zap",
};

impl Icon {
    pub fn uri(self) -> &'static str {
        ICONS
            .iter()
            .find(|(icon, _, _)| *icon == self)
            .map_or("", |(_, uri, _)| *uri)
    }

    /// The icon's SVG source, for a surface egui does not draw.
    pub fn svg(self) -> &'static [u8] {
        ICONS
            .iter()
            .find(|(icon, _, _)| *icon == self)
            .map_or(&[], |(_, _, bytes)| *bytes)
    }

    pub fn image(self, color: Color32, size: f32) -> egui::Image<'static> {
        egui::Image::new(self.uri())
            .tint(color)
            .fit_to_exact_size(Vec2::splat(size))
    }
}

const LOGO_URI: &str = "bytes://fastsonic-logo.svg";

fn register_icons(ctx: &egui::Context) {
    for (_, uri, bytes) in ICONS {
        ctx.include_bytes(*uri, *bytes);
    }
    ctx.include_bytes(
        LOGO_URI,
        include_bytes!("../packaging/icons/fastsonic.svg").as_slice(),
    );
}

/// The most icon textures [`IconTextures`] keeps. Every icon at every size
/// it is drawn at comes to far fewer, until the zoom changes them all.
const ICON_TEXTURES: usize = 512;

/// Keeps the texture of each size an icon has been drawn at. egui drops
/// one after a pass that does not draw it when the icon has another size,
/// so an icon that shows a second size under the pointer, or shrinks while
/// it is pressed, was drawn from its SVG and uploaded again every time.
#[derive(Default)]
struct IconTextures {
    kept: egui::mutex::Mutex<std::collections::HashMap<IconTexture, (Vec2, egui::TextureHandle)>>,
}

/// An icon by its URI, at a size, with its texture's options.
type IconTexture = (String, SizeHint, egui::TextureOptions);

impl TextureLoader for IconTextures {
    fn id(&self) -> &str {
        egui::generate_loader_id!(IconTextures)
    }

    fn load(
        &self,
        ctx: &egui::Context,
        uri: &str,
        options: egui::TextureOptions,
        size: SizeHint,
    ) -> TextureLoadResult {
        if !(uri.starts_with("bytes://") && uri.ends_with(".svg")) {
            return Err(LoadError::NotSupported);
        }
        let key = (uri.to_owned(), size, options);
        if let Some((source_size, texture)) = self.kept.lock().get(&key) {
            let texture = SizedTexture::new(texture.id(), *source_size);
            return Ok(TexturePoll::Ready { texture });
        }
        match ctx.try_load_image(uri, size)? {
            ImagePoll::Pending { size } => Ok(TexturePoll::Pending { size }),
            ImagePoll::Ready { image } => {
                let source_size = image.source_size;
                let handle = ctx.load_texture(uri, image, options);
                let texture = SizedTexture::new(handle.id(), source_size);
                let mut kept = self.kept.lock();
                if kept.len() >= ICON_TEXTURES {
                    kept.clear();
                }
                kept.insert(key, (source_size, handle));
                Ok(TexturePoll::Ready { texture })
            }
        }
    }

    fn forget(&self, uri: &str) {
        self.kept.lock().retain(|(kept, _, _), _| kept != uri);
    }

    fn forget_all(&self) {
        self.kept.lock().clear();
    }

    fn byte_size(&self) -> usize {
        let kept = self.kept.lock();
        kept.values().map(|(_, texture)| texture.byte_size()).sum()
    }
}

/// A static icon.
pub fn icon(ui: &mut egui::Ui, icon: Icon, size: f32, color: Color32) -> Response {
    ui.add(icon.image(color, size))
}

/// Paints an icon centred in `rect` without allocating space.
pub fn paint_icon(ui: &egui::Ui, icon: Icon, rect: egui::Rect, size: f32, color: Color32) {
    let icon_rect = egui::Rect::from_center_size(
        rect.center() + play_glyph_offset(icon, size),
        Vec2::splat(size),
    );
    icon.image(color, size).paint_at(ui, icon_rect);
}

/// Make keyboard focus visible without changing the control's layout.
pub fn focus_ring(ui: &egui::Ui, response: &Response) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect.expand(2.0),
            4.0,
            ui.visuals().selection.stroke,
            egui::StrokeKind::Outside,
        );
    }
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
}

/// The padding [`icon_button`] keeps around its glyph on every side. A
/// caller that places an icon button inside a fixed box must give the box
/// at least `size + ICON_BUTTON_PAD`: in a tighter one, egui clamps the
/// centered layout to the box's top edge and the glyph lands off-center.
pub const ICON_BUTTON_PAD: f32 = 12.0;

/// A frameless icon control whose colour lifts on hover.
pub fn icon_button(
    ui: &mut egui::Ui,
    icon: Icon,
    size: f32,
    color: Color32,
    hover: Color32,
    tooltip: &str,
) -> Response {
    let edge = size + ICON_BUTTON_PAD;
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(edge), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), tooltip)
    });
    if ui.is_rect_visible(rect) {
        let tint = if response.hovered() || response.has_focus() {
            hover
        } else {
            color
        };
        let scale = if response.is_pointer_button_down_on() {
            0.92
        } else {
            1.0
        };
        paint_icon(ui, icon, rect, size * scale, tint);
    }
    focus_ring(ui, &response);
    if tooltip.is_empty() {
        response
    } else {
        response.on_hover_text(tooltip)
    }
}

/// Horizontal offset that optically centers play triangles.
///
/// Lucide includes a 1/24-width shift; a measured 3% shift centers the icon at
/// Fastsonic's sizes. Use this everywhere instead of per-call adjustments.
pub fn play_glyph_offset(icon: Icon, icon_size: f32) -> Vec2 {
    if matches!(icon, Icon::PlayFilled | Icon::Play) {
        Vec2::new(icon_size * (0.03 - 1.0 / 24.0), 0.0)
    } else {
        Vec2::ZERO
    }
}

/// The app's mark, the packaged icon, drawn the same wherever it appears.
pub fn logo(ui: &egui::Ui, center: egui::Pos2, side: f32) {
    egui::Image::new(LOGO_URI)
        .fit_to_exact_size(Vec2::splat(side))
        .paint_at(ui, egui::Rect::from_center_size(center, Vec2::splat(side)));
}

pub fn circle_button(
    ui: &mut egui::Ui,
    icon: Icon,
    diameter: f32,
    fill: Color32,
    fill_hover: Color32,
    icon_color: Color32,
    tooltip: &str,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(diameter), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), tooltip)
    });
    if ui.is_rect_visible(rect) {
        let hovered = response.hovered();
        let grow = if hovered { 1.05 } else { 1.0 };
        let radius = diameter / 2.0 * grow;
        let fill = if hovered { fill_hover } else { fill };
        ui.painter().circle_filled(rect.center(), radius, fill);
        let icon_size = diameter * 0.46;
        let offset = play_glyph_offset(icon, icon_size);
        let icon_rect =
            egui::Rect::from_center_size(rect.center() + offset, Vec2::splat(icon_size));
        icon.image(icon_color, icon_size).paint_at(ui, icon_rect);
    }
    focus_ring(ui, &response);
    if tooltip.is_empty() {
        response
    } else {
        response.on_hover_text(tooltip)
    }
}

/// A disc the size of a [`circle_button`] whose icon is replaced by a
/// spinner: the pressed play button itself shows that the backend is reacting.
///
/// The arc fades in over [`crate::motion::ANIMATION_TIME`], so an answer that
/// comes in a frame or two leaves only a faint trace instead of a dark arc
/// flashing across the disc. It is gone the frame the button returns.
pub fn circle_spinner(
    ui: &mut egui::Ui,
    diameter: f32,
    fill: Color32,
    spin: Color32,
    tooltip: &str,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(diameter), Sense::hover());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::ProgressIndicator,
            ui.is_enabled(),
            tooltip,
        )
    });
    let strength = spinner_strength(ui.ctx(), response.id.with("spinner-strength"));
    if ui.is_rect_visible(rect) {
        ui.painter()
            .circle_filled(rect.center(), diameter / 2.0, fill);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(
            egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
        ));
        spinner(&mut child, diameter * 0.55, spin.gamma_multiply(strength));
    }
    if tooltip.is_empty() {
        response
    } else {
        response.on_hover_text(tooltip)
    }
}

/// How strongly the spinner kept under `id` is drawn, from 0 on the frame it
/// first shows to 1 after [`crate::motion::ANIMATION_TIME`]. A spinner
/// missing for a frame starts over, so each wait fades in its own arc.
fn spinner_strength(ctx: &egui::Context, id: egui::Id) -> f32 {
    let now = ctx.input(|input| input.time);
    let frame = ctx.cumulative_frame_nr();
    let started = ctx
        .data(|data| data.get_temp::<(f64, u64)>(id))
        .filter(|(_, seen)| frame.saturating_sub(*seen) <= 1)
        .map_or(now, |(started, _)| started);
    ctx.data_mut(|data| data.insert_temp(id, (started, frame)));
    ((now - started) / f64::from(crate::motion::ANIMATION_TIME)).clamp(0.0, 1.0) as f32
}

/// A pill-shaped text button: filled for the primary action, outlined otherwise.
pub fn pill_button(ui: &mut egui::Ui, palette: &Palette, label: &str, primary: bool) -> Response {
    let font = semibold(13.0);
    let color = if primary {
        palette.on_accent
    } else {
        palette.text
    };
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, color);
    let padding = Vec2::new(18.0, 8.0);
    let size = galley.size() + padding * 2.0;
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    if ui.is_rect_visible(rect) {
        let hovered = response.hovered();
        let radius = rect.height() / 2.0;
        if primary {
            let fill = if hovered {
                palette.accent_hover
            } else {
                palette.accent
            };
            ui.painter().rect_filled(rect, radius, fill);
        } else {
            let stroke_color = if hovered { palette.text } else { palette.dim };
            ui.painter().rect_stroke(
                rect,
                radius,
                Stroke::new(1.0, stroke_color),
                egui::StrokeKind::Inside,
            );
        }
        let pos = rect.center() - galley.size() / 2.0;
        ui.painter().galley(pos, galley, color);
    }
    focus_ring(ui, &response);
    response
}

/// A muted button with an icon and label, for row and header actions.
pub fn soft_button(
    ui: &mut egui::Ui,
    palette: &Palette,
    icon: Option<Icon>,
    label: &str,
    active: bool,
) -> Response {
    soft_button_inner(ui, palette, icon, label, active, false).0
}

/// A [`soft_button`] whose icon turns into a cross on hover, allowing the
/// entry to be dismissed. The returned flag reports clicks on that cross.
pub fn soft_button_dismiss(
    ui: &mut egui::Ui,
    palette: &Palette,
    icon: Icon,
    label: &str,
) -> (Response, bool) {
    soft_button_inner(ui, palette, Some(icon), label, false, true)
}

/// The width `soft_button` gives a button without an icon, for laying out
/// a row of them before drawing it.
pub fn soft_button_width(ui: &egui::Ui, label: &str) -> f32 {
    let galley = ui.painter().layout_no_wrap(
        crate::bidi::display_text(label).into_owned(),
        medium(13.0),
        Color32::WHITE,
    );
    galley.size().x + 24.0
}

fn soft_button_inner(
    ui: &mut egui::Ui,
    palette: &Palette,
    icon: Option<Icon>,
    label: &str,
    active: bool,
    dismissible: bool,
) -> (Response, bool) {
    let font = medium(13.0);
    let color = if active { palette.window } else { palette.text };
    let galley =
        ui.painter()
            .layout_no_wrap(crate::bidi::display_text(label).into_owned(), font, color);
    let icon_size = 15.0;
    let icon_width = if icon.is_some() { icon_size + 6.0 } else { 0.0 };
    let padding = Vec2::new(12.0, 7.0);
    let size = Vec2::new(galley.size().x + icon_width, galley.size().y) + padding * 2.0;
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + padding.x + icon_size / 2.0, rect.center().y),
        Vec2::splat(icon_size),
    );
    // Claimed after the button, so the cross sits on top and keeps its own click.
    let dismiss = (dismissible && icon.is_some()).then(|| {
        let dismiss = ui.interact(
            icon_rect.expand(3.0),
            response.id.with("dismiss"),
            Sense::click(),
        );
        dismiss.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                ui.is_enabled(),
                format!("Remove {label}"),
            )
        });
        dismiss
    });
    let dismissed = dismiss.as_ref().is_some_and(Response::clicked);
    let over_dismiss = dismiss
        .as_ref()
        .is_some_and(|dismiss| dismiss.hovered() || dismiss.has_focus());
    if ui.is_rect_visible(rect) {
        let hovered = response.hovered() || over_dismiss;
        let fill = if active {
            palette.text
        } else if hovered {
            palette.surface_hover
        } else {
            palette.surface
        };
        ui.painter().rect_filled(rect, rect.height() / 2.0, fill);
        let mut x = rect.left() + padding.x;
        if let Some(icon) = icon {
            let icon = if dismiss.is_some() && hovered {
                Icon::X
            } else {
                icon
            };
            icon.image(color, icon_size).paint_at(ui, icon_rect);
            x += icon_width;
        }
        let pos = egui::pos2(x, rect.center().y - galley.size().y / 2.0);
        ui.painter().galley(pos, galley, color);
    }
    focus_ring(ui, &response);
    if let Some(dismiss) = dismiss {
        focus_ring(ui, &dismiss);
    }
    (response, dismissed)
}

/// Asks for the next frame `interval` from now.
///
/// egui takes one predicted frame off every delayed repaint, and egui-winit
/// leaves that prediction at 1/60 s whatever the display, so asking egui
/// for 33 ms brought the frame back after 16 ms. The prediction is added
/// back here, for animations that mean to run slower than the display.
pub fn repaint_after(ctx: &egui::Context, interval: std::time::Duration) {
    let predicted = ctx.input(|input| input.predicted_dt);
    ctx.request_repaint_after(interval + std::time::Duration::from_secs_f32(predicted));
}

/// The frame an uncapped visualiser asks for where nothing paces it: sixty
/// times a second, as Winamp drew its analyser.
const UNPACED_FRAME: std::time::Duration = std::time::Duration::from_micros(16_667);

/// Asks for a moving visualiser's next frame at `rate` frames a second, from
/// [`crate::power::visualiser_fps`]: 0 is the display's own rate, and `None`
/// asks for nothing, since nobody can see it.
pub fn visualiser_frame(ctx: &egui::Context, rate: Option<u32>) {
    let Some(rate) = rate else {
        return;
    };
    if rate == 0 {
        // egui subtracts one predicted frame from delayed repaints; the
        // display supplies it through the vsync swap, or, without vsync,
        // `animation_repaint_delay` asks for it so nothing spins.
        ctx.request_repaint_after(crate::window::animation_repaint_delay(UNPACED_FRAME));
        return;
    }
    let interval = 1.0 / f64::from(rate);
    let id = egui::Id::new("visualiser-frame-due");
    let now = ctx.input(|input| input.time);
    let pass = ctx.cumulative_pass_nr();
    let (mut due, seen) = ctx
        .data(|data| data.get_temp::<(f64, u64)>(id))
        .unwrap_or((now, u64::MAX));
    // Count each pass once, however many visualisers it draws.
    if seen != pass {
        due = next_beat(due, now, interval);
    }
    ctx.data_mut(|data| data.insert_temp(id, (due, pass)));
    let wait = due - now;
    if wait <= 0.0 {
        ctx.request_repaint();
    } else {
        repaint_after(ctx, std::time::Duration::from_secs_f64(wait));
    }
}

/// When the frame after one drawn at `now` is due, when this one was `due`.
///
/// Frames are due on a fixed beat, each one interval after the last was due
/// rather than after it was drawn, so a rate the display does not divide
/// evenly (60 on a 144 Hz screen) still averages out to the rate asked for,
/// and a rate equal to the display's does not slip to every other refresh.
/// A frame up to a millisecond early counts as on time; one drawn before
/// that (something else asked for it) keeps the beat; and after a pause
/// the beat starts again from now rather than rushing to catch up.
fn next_beat(due: f64, now: f64, interval: f64) -> f64 {
    if now + 0.001 < due {
        due
    } else if now - due > interval {
        now + interval
    } else {
        due + interval
    }
}

/// An animated busy indicator paced independently of the graphics driver.
pub fn spinner(ui: &mut egui::Ui, size: f32, color: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(33));
        let radius = size / 2.0 - 2.0;
        let start = ui.input(|input| input.time) * std::f64::consts::TAU * 1.2;
        let sweep = 250_f64.to_radians();
        let points = (0..20)
            .map(|index| {
                let angle = start + sweep * f64::from(index) / 19.0;
                let (sin, cos) = angle.sin_cos();
                rect.center() + radius * egui::vec2(cos as f32, sin as f32)
            })
            .collect();
        ui.painter()
            .add(egui::Shape::line(points, Stroke::new(2.0, color)));
    }
    response
}

/// Truncated single-line text in a given font and colour.
pub fn text(
    ui: &mut egui::Ui,
    text: impl Into<String>,
    font: egui::FontId,
    color: Color32,
) -> Response {
    let text = text.into();
    if crate::bidi::is_rtl(&text) {
        // Laid out here so a cut lands at the reading end, on the left.
        let galley = crate::bidi::layout(
            ui.painter(),
            &text,
            font,
            color,
            ui.available_width(),
            1,
            Some(crate::bidi::ELLIPSIS),
        );
        return ui.add(egui::Label::new(galley).selectable(false));
    }
    ui.add(
        egui::Label::new(egui::RichText::new(text).font(font).color(color))
            .truncate()
            .selectable(false),
    )
}

/// Single-line text that acts like a link: underlines on hover, clickable.
pub fn link(
    ui: &mut egui::Ui,
    text: impl Into<String>,
    font: egui::FontId,
    color: Color32,
) -> Response {
    let text = text.into();
    let response = if crate::bidi::is_rtl(&text) {
        let galley = crate::bidi::layout(
            ui.painter(),
            &text,
            font,
            color,
            ui.available_width(),
            1,
            Some(crate::bidi::ELLIPSIS),
        );
        ui.add(
            egui::Label::new(galley)
                .selectable(false)
                .sense(Sense::click()),
        )
    } else {
        ui.add(
            egui::Label::new(egui::RichText::new(text.clone()).font(font).color(color))
                .truncate()
                .selectable(false)
                .sense(Sense::click()),
        )
    };
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Link, ui.is_enabled(), &text));
    focus_ring(ui, &response);
    if response.hovered() {
        let rect = response.rect;
        ui.painter()
            .hline(rect.x_range(), rect.bottom() - 1.0, Stroke::new(1.0, color));
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn section_title(ui: &mut egui::Ui, palette: &Palette, label: &str) -> Response {
    text(ui, label, bold(17.0), palette.text)
}

pub fn subtle(ui: &mut egui::Ui, palette: &Palette, label: &str) -> Response {
    text(ui, label, regular(13.0), palette.secondary)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The play disc's hover follows the palette's text: the built-in dark
    /// theme's is white as it always was, a custom theme's stays that
    /// theme's colour, and a light palette keeps its text.
    #[test]
    fn the_play_discs_hover_follows_the_palettes_text() {
        assert_eq!(Palette::dark().text_hover(), Color32::WHITE);
        assert_eq!(Palette::light().text_hover(), Palette::light().text);

        let red = Palette {
            text: Color32::from_rgb(0xff, 0x00, 0x3c),
            ..Palette::dark()
        };
        let hover = red.text_hover();
        assert_ne!(hover, Color32::WHITE);
        assert_eq!((hover.r(), hover.g()), (0xff, 0x00), "{hover:?}");
        assert!(hover.b() >= 0x3c && hover.b() < 0x50, "{hover:?}");
    }

    /// Each weight names its family, and asking again shares the name
    /// rather than allocating it: text asks every frame.
    #[test]
    fn each_weight_has_one_family() {
        assert_eq!(regular(12.0).family, egui::FontFamily::Proportional);
        for (weight, name) in [
            (medium as fn(f32) -> egui::FontId, INTER_MEDIUM),
            (semibold, INTER_SEMIBOLD),
            (bold, INTER_BOLD),
        ] {
            let (egui::FontFamily::Name(first), egui::FontFamily::Name(again)) =
                (weight(12.0).family, weight(20.0).family)
            else {
                panic!("{name} draws with a named family");
            };
            assert_eq!(&*first, name);
            assert!(std::sync::Arc::ptr_eq(&first, &again), "{name}");
        }
    }

    /// The sign-in card and About draw the packaged icon, which has to be
    /// registered for the image loader to find it.
    #[test]
    fn the_logo_is_the_packaged_icon() {
        let ctx = egui::Context::default();
        register_icons(&ctx);
        let Ok(egui::load::BytesPoll::Ready { bytes, .. }) = ctx.try_load_bytes(LOGO_URI) else {
            panic!("the logo is registered");
        };
        assert_eq!(&*bytes, include_bytes!("../packaging/icons/fastsonic.svg"));
    }

    /// Only the custom Windows title bar slims the top bar down to its
    /// caption buttons; Linux's custom title bar and macOS keep the height.
    #[test]
    fn only_the_custom_windows_title_bar_slims_the_top_bar() {
        assert_eq!(top_bar_height_for(true, true), CUSTOM_TOP_BAR_HEIGHT);
        assert_eq!(top_bar_height_for(true, false), TOP_BAR_HEIGHT);
        assert_eq!(top_bar_height_for(false, true), TOP_BAR_HEIGHT);
        assert_eq!(top_bar_height_for(false, false), TOP_BAR_HEIGHT);
    }

    #[test]
    fn fallback_baseline_offset_is_zero_for_inter() {
        let inter = include_bytes!("../assets/fonts/InterVariable.ttf");
        let offset = fallback_baseline_y_offset(inter, 0);
        assert!(offset.abs() < 1e-4, "Inter against itself: {offset}");
        assert!(fallback_baseline_y_offset(b"not a font", 0).abs() < f32::EPSILON);
    }

    #[test]
    fn fallback_baseline_offset_is_bounded_for_installed_fonts() {
        for font in crate::system_fonts::fallbacks() {
            let offset = fallback_baseline_y_offset(&font.bytes, font.index);
            assert!(
                offset.is_finite() && (-1.0..=1.0).contains(&offset),
                "{} offset {offset}",
                font.name
            );
        }
    }

    #[test]
    fn fonts_install_and_layout_mixed_cjk() {
        let ctx = egui::Context::default();
        install(&ctx);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let galley = ui.painter().layout_no_wrap(
                "Track 87: 恋におちて -Fall in love- (Live)".to_string(),
                regular(14.0),
                Color32::WHITE,
            );
            assert!(!galley.rows.is_empty());
            assert!(galley.rows[0].glyphs.len() >= 10);
        });
        output.textures_delta.clear();
    }

    /// The texture `icon` is drawn with at `size` pixels.
    fn icon_texture(ctx: &egui::Context, icon: Icon, size: u32) -> egui::TextureId {
        let size = SizeHint::Size {
            width: size,
            height: size,
            maintain_aspect_ratio: true,
        };
        match ctx.try_load_texture(icon.uri(), egui::TextureOptions::LINEAR, size) {
            Ok(TexturePoll::Ready { texture }) => texture.id,
            other => panic!("the icon is not ready: {:?}", other.err()),
        }
    }

    /// An icon that shows another size while it is hovered or pressed keeps
    /// the textures of both, instead of drawing the second one anew each
    /// time.
    #[test]
    fn an_icon_keeps_the_texture_of_every_size_it_is_drawn_at() {
        let ctx = egui::Context::default();
        install(&ctx);
        let usual = icon_texture(&ctx, Icon::PlayFilled, 24);
        let hovered = icon_texture(&ctx, Icon::PlayFilled, 18);
        assert_ne!(usual, hovered);
        for _ in 0..4 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |_ui| {
                assert_eq!(icon_texture(&ctx, Icon::PlayFilled, 24), usual);
            });
            output.textures_delta.clear();
        }
        assert_eq!(icon_texture(&ctx, Icon::PlayFilled, 18), hovered);
    }

    /// Native desktop apps keep the arrow over buttons and switch to the
    /// hand only over links (#508).
    #[test]
    fn only_links_show_the_hand_cursor() {
        let ctx = egui::Context::default();
        install(&ctx);
        let palette = Palette::dark();
        let draw = |ctx: &egui::Context, pointer: Option<egui::Pos2>| {
            let mut rects = (egui::Rect::NOTHING, egui::Rect::NOTHING);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(400.0, 200.0),
                )),
                events: pointer
                    .map(|at| vec![egui::Event::PointerMoved(at)])
                    .unwrap_or_default(),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                rects.0 = pill_button(ui, &palette, "Play", true).rect;
                rects.1 = link(ui, "Bonobo", regular(14.0), palette.text).rect;
            });
            output.textures_delta.clear();
            (rects, output.platform_output.cursor_icon)
        };
        draw(&ctx, None);
        let ((button, link_rect), _) = draw(&ctx, None);
        let (_, over_button) = draw(&ctx, Some(button.center()));
        assert_eq!(over_button, egui::CursorIcon::Default);
        let (_, over_link) = draw(&ctx, Some(link_rect.center()));
        assert_eq!(over_link, egui::CursorIcon::PointingHand);
    }

    #[test]
    fn every_palette_carries_the_desktops_text_rendering() {
        let rendering = crate::text_rendering::current();
        for palette in [Palette::dark(), Palette::light()] {
            let ctx = egui::Context::default();
            apply(&ctx, &palette);
            let options = ctx.global_style().visuals.text_options;
            assert_eq!(
                options.color_transfer_function,
                rendering.color_transfer_function(palette.dark),
                "dark: {}",
                palette.dark
            );
            assert_eq!(
                options.font_hinting,
                rendering.hinting != crate::text_rendering::Hinting::None
            );
        }
        // Linux draws coverage as is in both themes, macOS without hinting.
        if cfg!(target_os = "macos") {
            assert_eq!(rendering.hinting, crate::text_rendering::Hinting::None);
        }
        if cfg!(all(unix, not(target_os = "macos"))) {
            assert_eq!(rendering.coverage, crate::text_rendering::Coverage::Linear);
        }
    }

    #[test]
    fn a_local_palette_keeps_fastpotifys_widget_style_local() {
        let ctx = egui::Context::default();
        apply(&ctx, &Palette::light());
        let dark = Palette::dark();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            apply_local(ui, &dark);
            let style = ui.style();
            assert!(style.visuals.dark_mode);
            assert_eq!(
                style.visuals.widgets.inactive.corner_radius,
                CornerRadius::same(RADIUS_SMALL + 2)
            );
            assert_eq!(
                style.visuals.selection.stroke,
                Stroke::new(1.0, dark.accent)
            );
            assert_eq!(style.spacing.button_padding, Vec2::new(12.0, 6.0));
        });
        output.textures_delta.clear();
        assert!(!ctx.global_style().visuals.dark_mode);
    }

    #[test]
    fn fonts_install_and_layout_emojis() {
        let ctx = egui::Context::default();
        install(&ctx);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let galley = ui.painter().layout_no_wrap(
                "Rosewood 🔥 Otomo 🎵 ❤️ 🚀".to_string(),
                regular(14.0),
                Color32::WHITE,
            );
            assert!(galley.rows[0].glyphs.len() >= 5);
        });
        output.textures_delta.clear();
    }

    #[test]
    fn inter_figures_are_tabular() {
        let ctx = egui::Context::default();
        install(&ctx);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let width = |text: &str| {
                ui.painter()
                    .layout_no_wrap(text.to_owned(), regular(13.0), Color32::WHITE)
                    .rect
                    .width()
            };
            // The narrow "1" is the tell: with proportional figures "1:11" is
            // far narrower than "8:88", so time and date labels jitter as the
            // value changes. Frozen tabular figures keep every digit equal.
            assert!(
                (width("1:11") - width("8:88")).abs() < 0.01,
                "bundled Inter should draw tabular figures"
            );
        });
        output.textures_delta.clear();
    }

    /// An animation asking for its next frame in 33 ms gets it in 33 ms, not
    /// in the 16 ms left after egui's predicted frame.
    #[test]
    fn a_timed_repaint_waits_the_whole_interval() {
        let ctx = egui::Context::default();
        let delays = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = std::sync::Arc::clone(&delays);
        ctx.set_request_repaint_callback(move |info| seen.lock().unwrap().push(info.delay));
        repaint_after(&ctx, std::time::Duration::from_millis(33));
        let delays = delays.lock().unwrap();
        assert_eq!(delays.len(), 1);
        let ms = delays[0].as_secs_f64() * 1_000.0;
        assert!((ms - 33.0).abs() < 0.5, "{ms} ms");
    }

    /// A visualiser nobody can see asks for no frames at all.
    #[test]
    fn an_unseen_visualiser_asks_for_no_frame() {
        let ctx = egui::Context::default();
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let seen = std::sync::Arc::clone(&asked);
        ctx.set_request_repaint_callback(move |_| {
            seen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        });
        visualiser_frame(&ctx, None);
        assert_eq!(asked.load(std::sync::atomic::Ordering::Relaxed), 0);
        visualiser_frame(&ctx, Some(30));
        assert_eq!(asked.load(std::sync::atomic::Ordering::Relaxed), 1);
    }

    /// Frames drawn in one second of a display refreshing `hz` times, when
    /// the visualiser asks for `rate`: each frame lands on the first refresh
    /// at or after it is due.
    fn frames_in_a_second(hz: u32, rate: u32) -> u32 {
        let refresh = 1.0 / f64::from(hz);
        let interval = 1.0 / f64::from(rate);
        let mut due = 0.0;
        let mut drawn = 0;
        for tick in 0..hz {
            let now = f64::from(tick) * refresh;
            if now + 0.001 >= due {
                drawn += 1;
                due = next_beat(due, now, interval);
            }
        }
        drawn
    }

    /// The beat holds the rate asked for whether or not the display divides
    /// it, and a rate equal to the display's draws every refresh.
    #[test]
    fn the_visualiser_keeps_its_beat_on_any_display() {
        assert_eq!(frames_in_a_second(144, 144), 144, "no slipped refreshes");
        assert_eq!(frames_in_a_second(60, 60), 60);
        assert_eq!(frames_in_a_second(144, 72), 72);
        let sixty = frames_in_a_second(144, 60);
        assert!((59..=61).contains(&sixty), "60 on 144 Hz drew {sixty}");
        let thirty = frames_in_a_second(165, 30);
        assert!((29..=31).contains(&thirty), "30 on 165 Hz drew {thirty}");
        assert_eq!(frames_in_a_second(60, 144), 60, "never above the display");
    }

    /// A frame something else asked for keeps the beat, and a pause starts
    /// it again from now instead of rushing frames to catch up.
    #[test]
    fn the_visualiser_beat_ignores_extra_frames_and_restarts_after_a_pause() {
        let interval = 1.0 / 60.0;
        assert_eq!(next_beat(1.0, 0.99, interval), 1.0, "early frame");
        assert_eq!(next_beat(1.0, 1.0, interval), 1.0 + interval);
        assert_eq!(
            next_beat(1.0, 5.0, interval),
            5.0 + interval,
            "after a pause"
        );
    }

    /// Draws a play disc's spinner in one frame at `time` (or nothing, for a
    /// frame that shows the button instead), and answers the alpha its arc is
    /// drawn with, or `None` when it draws no arc.
    fn spinner_alpha(ctx: &egui::Context, time: f64, drawn: bool) -> Option<u8> {
        let input = egui::RawInput {
            time: Some(time),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            if drawn {
                circle_spinner(ui, 36.0, Color32::WHITE, Color32::BLACK, "");
            }
        });
        output.textures_delta.clear();
        fn arc_alpha(shape: &egui::Shape) -> Option<u8> {
            match shape {
                egui::Shape::Vec(shapes) => shapes.iter().find_map(arc_alpha),
                egui::Shape::Path(path) => match path.stroke.color {
                    egui::epaint::ColorMode::Solid(color) => Some(color.a()),
                    egui::epaint::ColorMode::UV(_) => None,
                },
                _ => None,
            }
        }
        output
            .shapes
            .iter()
            .find_map(|clipped| arc_alpha(&clipped.shape))
    }

    /// A play button's spinner fades its arc in, so an answer that comes
    /// within a frame or two never flashes a dark arc on the disc.
    #[test]
    fn a_play_spinner_fades_its_arc_in() {
        let ctx = egui::Context::default();
        assert_eq!(spinner_alpha(&ctx, 10.0, true), Some(0), "first frame");
        let partway = spinner_alpha(&ctx, 10.06, true).expect("an arc");
        assert!(
            (1..255).contains(&partway),
            "a faint arc, got alpha {partway}"
        );
        assert_eq!(spinner_alpha(&ctx, 10.2, true), Some(255), "faded in");
        assert_eq!(spinner_alpha(&ctx, 11.0, true), Some(255), "stays drawn");
    }

    /// Each wait fades in its own arc: a spinner that went away for a frame
    /// starts again from nothing rather than coming back fully drawn.
    #[test]
    fn a_play_spinner_starts_over_after_the_button_returns() {
        let ctx = egui::Context::default();
        spinner_alpha(&ctx, 10.0, true);
        assert_eq!(spinner_alpha(&ctx, 10.5, true), Some(255));
        spinner_alpha(&ctx, 10.6, false);
        assert_eq!(spinner_alpha(&ctx, 10.7, true), Some(0));
    }
}
