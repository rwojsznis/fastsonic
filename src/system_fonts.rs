//! System fallback fonts for scripts not covered by the interface font.
//!
//! Inter covers Latin, Greek, and Cyrillic. Bundling fonts for every other
//! script would greatly increase the binary size, so Fastsonic registers one
//! suitable fallback per script from what the desktop already carries.
//!
//! macOS answers this itself, in the language the user reads, and the
//! `mac_fonts` module asks it. That module is compiled only there, so this
//! names it in prose rather than linking to it. Linux and Windows offer
//! nothing equivalent, so there the fonts are read and ranked here.

#[cfg(not(target_os = "macos"))]
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use skrifa::MetadataProvider as _;
#[cfg(not(target_os = "macos"))]
use skrifa::raw::TableProvider as _;

#[cfg(any(target_os = "macos", test))]
pub(crate) mod han;

/// Registered font name, file bytes, and face index.
pub struct Fallback {
    pub name: String,
    pub bytes: Vec<u8>,
    pub index: u32,
}

/// Scripts Inter does not cover, with a probe character and family-name hint.
///
/// One face is selected per entry in this order. A face covering multiple
/// scripts is registered once. Glyphs are rasterized only when used.
///
/// The hint ranks a face by name where the fonts are ranked here. CoreText
/// needs only the probe.
pub(crate) const FALLBACK_SCRIPTS: &[(&str, char, &str)] = &[
    ("han", '\u{4e2d}', "cjk"),
    // 们, a simplified character a Japanese face lacks. Where the Han face
    // is Japanese, this registers a Chinese face behind it, so 们, 谢 and 联
    // do not draw as boxes. Where the Han face already draws it, nothing is
    // added. macOS covers this gap in its Han faces instead.
    ("hans", '\u{4eec}', "cjk"),
    ("kana", '\u{3042}', "cjk"),
    ("hangul", '\u{d55c}', "cjk"),
    ("arabic", '\u{0627}', "arabic"),
    ("hebrew", '\u{05d0}', "hebrew"),
    ("thai", '\u{0e01}', "thai"),
    ("lao", '\u{0e81}', "lao"),
    ("khmer", '\u{1780}', "khmer"),
    ("myanmar", '\u{1000}', "myanmar"),
    ("devanagari", '\u{0915}', "devanagari"),
    ("bengali", '\u{0995}', "bengali"),
    ("gurmukhi", '\u{0a15}', "gurmukhi"),
    ("gujarati", '\u{0a95}', "gujarati"),
    ("tamil", '\u{0ba4}', "tamil"),
    ("telugu", '\u{0c15}', "telugu"),
    ("kannada", '\u{0c95}', "kannada"),
    ("malayalam", '\u{0d15}', "malayalam"),
    ("sinhala", '\u{0d9a}', "sinhala"),
    ("armenian", '\u{0531}', "armenian"),
    ("georgian", '\u{10d0}', "georgian"),
    ("ethiopic", '\u{1200}', "ethiopic"),
    ("cherokee", '\u{13a0}', "cherokee"),
    ("yi", '\u{a248}', "yi"),
    // Scripts people write their names in, each with a face Windows ships
    // or one from Noto's main set, and some borrowed as Latin look-alikes:
    // `Jᥱ́᥉᥉ιᥴᥲ` writes Tai Le and a Limbu digit, and Lisu capitals pass for
    // Latin ones.
    ("tibetan", '\u{0f40}', "tibetan"),
    ("mongolian", '\u{1820}', "mongolian"),
    ("thaana", '\u{0780}', "thaana"),
    ("syriac", '\u{0710}', "syriac"),
    ("oriya", '\u{0b15}', "oriya"),
    ("ol-chiki", '\u{1c5a}', "ol chiki"),
    ("chakma", '\u{11107}', "chakma"),
    ("meetei-mayek", '\u{abc0}', "meetei mayek"),
    ("limbu", '\u{1901}', "limbu"),
    ("tai-le", '\u{1950}', "tai le"),
    ("new-tai-lue", '\u{1980}', "new tai lue"),
    ("nko", '\u{07ca}', "nko"),
    ("tifinagh", '\u{2d30}', "tifinagh"),
    ("vai", '\u{a500}', "vai"),
    ("adlam", '\u{1e900}', "adlam"),
    ("canadian-syllabics", '\u{1401}', "canadian aboriginal"),
    ("osage", '\u{104b0}', "osage"),
    ("lisu", '\u{a4d0}', "lisu"),
    // Ornamental and styled characters people put in names.
    ("javanese", '\u{a9c1}', "javanese"),
    ("math", '\u{1d4d0}', "math"),
    ("enclosed", '\u{24b6}', "symbol"),
    ("symbols", '\u{2605}', "symbol"),
    ("suits", '\u{2661}', "symbol"),
];

/// How much to enlarge an Arabic face so it reads as large as `inter`.
///
/// Arabic letters sit lower than Latin ones, and many system faces draw them
/// small beside Inter. The body of heh (ه), a letter without ascenders or
/// descenders, plays the part of the x-height. Faces already drawn to match
/// Latin text are left alone.
pub fn arabic_scale(inter: &[u8], bytes: &[u8], index: u32) -> f32 {
    let height = |bytes: &[u8], index: u32, probe: char| -> Option<f32> {
        let font = skrifa::FontRef::from_index(bytes, index).ok()?;
        let glyph = font.charmap().map(probe)?;
        let size = skrifa::instance::Size::unscaled();
        let location = skrifa::instance::LocationRef::default();
        let bounds = font.glyph_metrics(size, location).bounds(glyph)?;
        let units = f32::from(font.metrics(size, location).units_per_em);
        Some((bounds.y_max - bounds.y_min.max(0.0)) / units)
    };
    match (height(inter, 0, 'x'), height(bytes, index, '\u{0647}')) {
        (Some(latin), Some(arabic)) if arabic > 0.0 => scale_for(latin, arabic),
        _ => 1.0,
    }
}

/// The scale that brings `arabic` to `latin`: never smaller, at most 25%
/// larger so Arabic stays in proportion, and 1 for differences too small to
/// see.
fn scale_for(latin: f32, arabic: f32) -> f32 {
    let scale = (latin / arabic).clamp(1.0, 1.25);
    if scale < 1.04 {
        1.0
    } else {
        (scale * 100.0).round() / 100.0
    }
}

/// Whether a face carries an outline for `character`, rather than only a
/// character map entry pointing at one: bitmap and colour-only fonts map
/// characters and draw nothing epaint can rasterize.
pub(crate) fn draws(font: &skrifa::FontRef, character: char) -> bool {
    let outlines = font.outline_glyphs();
    font.charmap()
        .map(character)
        .is_some_and(|glyph| outlines.get(glyph).is_some())
}

/// The weight to draw a variable fallback face at: regular (400), held to
/// the face's own range, or `None` for a face without a weight axis, which
/// keeps its weight. A variable CJK face can default to Thin (100), as
/// Noto Sans CJK's does, and fallbacks are picked as regular faces.
pub(crate) fn regular_weight(bytes: &[u8], index: u32) -> Option<f32> {
    use skrifa::MetadataProvider as _;
    let font = skrifa::FontRef::from_index(bytes, index).ok()?;
    let axis = font
        .axes()
        .iter()
        .find(|axis| axis.tag().to_be_bytes() == *b"wght")?;
    Some(400.0_f32.clamp(axis.min_value(), axis.max_value()))
}

/// Whether a face already registered draws `probe`.
#[cfg(any(not(target_os = "macos"), test))]
fn already_draws(fonts: &[Fallback], probe: char) -> bool {
    fonts.iter().any(|face| {
        skrifa::FontRef::from_index(&face.bytes, face.index).is_ok_and(|font| draws(&font, probe))
    })
}

/// The regional cut of a pan-CJK font a locale should be shown, longest
/// prefix first.
#[cfg(not(target_os = "macos"))]
const HAN_REGIONS: &[(&str, &str)] = &[
    ("zh_tw", "tc"),
    ("zh_hant", "tc"),
    ("zh_hk", "hk"),
    ("zh_mo", "hk"),
    ("zh", "sc"),
    ("ja", "jp"),
    ("ko", "kr"),
];

/// How deep to walk each font directory. Distributions nest a level or two
/// (`/usr/share/fonts/truetype/noto`); nothing legitimate goes deeper, and the
/// bound also ends any symlink loop.
const FONT_SCAN_DEPTH: usize = 4;

/// A collection says how many faces it holds, and a corrupt or hostile file
/// can say billions. No real one holds more than a few dozen.
pub(crate) const MAX_FACES: u32 = 64;

/// One system fallback face per unsupported script.
///
/// The answer is found once per process: `theme::install` runs again for
/// every window the app creates, and finding it costs a walk of every font
/// on the machine, or a question per script to CoreText.
pub fn fallbacks() -> &'static [Fallback] {
    static FONTS: OnceLock<Vec<Fallback>> = OnceLock::new();
    #[cfg(target_os = "macos")]
    return FONTS.get_or_init(crate::mac_fonts::load);
    #[cfg(not(target_os = "macos"))]
    return FONTS.get_or_init(scan);
}

/// The face Winamp's playlists were drawn in, or the nearest this desktop
/// carries: Arial, then the metric twins that stand in for it on Linux,
/// then a plain sans. `None` leaves it to the interface font.
pub fn pledit_face() -> Option<&'static Fallback> {
    static FACE: OnceLock<Option<Fallback>> = OnceLock::new();
    FACE.get_or_init(|| {
        find_family(&[
            "arial",
            "liberation sans",
            "arimo",
            "helvetica",
            "helvetica neue",
            "nimbus sans",
            "dejavu sans",
        ])
    })
    .as_ref()
}

/// The regular face of the first family in `wanted` that is installed.
fn find_family(wanted: &[&str]) -> Option<Fallback> {
    let mut best: Option<(usize, PathBuf, u32)> = None;
    for dir in font_dirs() {
        walk_fonts(&dir, 0, &mut |path| rank_family(path, wanted, &mut best));
    }
    let (_, path, index) = best?;
    let bytes = std::fs::read(&path).ok()?;
    log::debug!("playlist face: {} (face {index})", path.display());
    Some(Fallback {
        name: "pledit".to_string(),
        bytes,
        index,
    })
}

/// Visits every font file below `dir`.
fn walk_fonts(dir: &Path, depth: usize, visit: &mut dyn FnMut(&Path)) {
    if depth >= FONT_SCAN_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() || (kind.is_symlink() && path.is_dir()) {
            walk_fonts(&path, depth + 1, visit);
        } else if is_font_file(&path) {
            visit(&path);
        }
    }
}

/// Keeps the file if it holds a regular face of a wanted family that ranks
/// above the one held so far.
fn rank_family(path: &Path, wanted: &[&str], best: &mut Option<(usize, PathBuf, u32)>) {
    let Ok(file) = std::fs::File::open(path) else {
        return;
    };
    // Safety: as in `probe_file`, a read-only mapping that lives inside
    // this call.
    let Ok(map) = (unsafe { memmap2::Mmap::map(&file) }) else {
        return;
    };
    let faces: Vec<(u32, skrifa::FontRef)> = match skrifa::raw::FileRef::new(&map) {
        Ok(skrifa::raw::FileRef::Font(font)) => vec![(0, font)],
        Ok(skrifa::raw::FileRef::Collection(collection)) => (0..collection.len().min(MAX_FACES))
            .filter_map(|index| collection.get(index).ok().map(|font| (index, font)))
            .collect(),
        Err(_) => return,
    };
    for (index, font) in faces {
        let attributes = font.attributes();
        if attributes.style != skrifa::attribute::Style::Normal
            || !(350.0..=450.0).contains(&attributes.weight.value())
        {
            continue;
        }
        let family = font
            .localized_strings(skrifa::string::StringId::FAMILY_NAME)
            .english_or_first()
            .map(|name| name.to_string())
            .unwrap_or_default()
            .to_lowercase();
        let Some(rank) = wanted.iter().position(|name| *name == family) else {
            continue;
        };
        if best
            .as_ref()
            .is_none_or(|(held, held_path, _)| (rank, path) < (*held, held_path.as_path()))
        {
            *best = Some((rank, path.to_path_buf(), index));
        }
    }
}

/// A face that covers a script, and how well it suits the interface.
#[cfg(not(target_os = "macos"))]
struct Candidate {
    /// Drawn for another Han region than the locale's. A Japanese face draws
    /// 中 and so passes the coverage probe, but every simplified character it
    /// lacks would come from whatever fallback follows, at that font's size
    /// and baseline, so it ranks below any face from the right region and
    /// serves only when it is all there is.
    foreign: bool,
    score: u32,
    path: PathBuf,
    index: u32,
}

/// Finds the best face for each of [`FALLBACK_SCRIPTS`] and reads the files
/// they live in.
///
/// Asking every installed font what it covers is the only question that
/// survives a distribution renaming its packages, and the answer comes from
/// the parser epaint already uses to rasterize the glyphs.
#[cfg(not(target_os = "macos"))]
fn scan() -> Vec<Fallback> {
    let han = han_region(&locale());
    let started = std::time::Instant::now();
    let mut best: BTreeMap<&str, Candidate> = BTreeMap::new();
    for dir in font_dirs() {
        probe_dir(&dir, 0, han, &mut best);
    }
    log::debug!(
        "probed the system fonts in {:.1} ms, {} of {} scripts covered",
        started.elapsed().as_secs_f32() * 1e3,
        best.len(),
        FALLBACK_SCRIPTS.len()
    );

    // A face that covers several scripts -- a pan-CJK collection covers three
    // of them alone -- is read and registered once, under the first script
    // that chose it.
    let mut fonts: Vec<Fallback> = Vec::new();
    let mut taken: Vec<(PathBuf, u32)> = Vec::new();
    // The scripts each registered face was chosen for, by position in
    // FALLBACK_SCRIPTS.
    let mut serves: Vec<Vec<usize>> = Vec::new();
    for (position, (script, probe, _)) in FALLBACK_SCRIPTS.iter().enumerate() {
        if *script == "hans" && already_draws(&fonts, *probe) {
            continue;
        }
        let Some(candidate) = best.get(script) else {
            log::debug!("no fallback face covers {script}");
            continue;
        };
        log::info!(
            "{script} fallback: {} (face {})",
            candidate.path.display(),
            candidate.index
        );
        if let Some(face) = taken
            .iter()
            .position(|(path, index)| *path == candidate.path && *index == candidate.index)
        {
            serves[face].push(position);
            continue;
        }
        let bytes = match std::fs::read(&candidate.path) {
            Ok(bytes) => bytes,
            Err(error) => {
                log::warn!("cannot read {}: {error}", candidate.path.display());
                continue;
            }
        };
        taken.push((candidate.path.clone(), candidate.index));
        serves.push(vec![position]);
        fonts.push(Fallback {
            name: format!("fallback-{script}"),
            bytes,
            index: candidate.index,
        });
    }
    in_coverage_order(fonts, &serves)
}

/// `fonts` reordered by [`coverage_order`], given the scripts (by position
/// in [`FALLBACK_SCRIPTS`]) each face was chosen for.
#[cfg(not(target_os = "macos"))]
fn in_coverage_order(fonts: Vec<Fallback>, serves: &[Vec<usize>]) -> Vec<Fallback> {
    // Each face is asked once per script, not once per comparison.
    let coverage: Vec<Vec<bool>> = fonts
        .iter()
        .map(|face| {
            let font = skrifa::FontRef::from_index(&face.bytes, face.index).ok();
            FALLBACK_SCRIPTS
                .iter()
                .map(|(_, probe, _)| font.as_ref().is_some_and(|font| draws(font, *probe)))
                .collect()
        })
        .collect();
    let order = coverage_order(serves, |face, script| coverage[face][script]);
    let mut fonts: Vec<Option<Fallback>> = fonts.into_iter().map(Some).collect();
    order
        .into_iter()
        .filter_map(|face| fonts[face].take())
        .collect()
}

/// The order to register faces in, so each script is drawn by the face
/// chosen for it.
///
/// epaint draws a grapheme cluster with the first face in the family that
/// maps its first character, so a face chosen for one script shadows the
/// face chosen for any other script it also maps. On Windows, Arial Unicode
/// MS, chosen for Hangul, mapped Bengali and drew it ahead of Noto Sans
/// Bengali, and the conjuncts of a Bengali title fell apart. A face
/// therefore moves behind every face chosen for a script it maps but was
/// not chosen for.
///
/// `serves[face]` lists the scripts `face` was chosen for, and
/// `draws(face, script)` says whether it draws that script's probe.
/// Otherwise the registration order is kept, and where faces each draw
/// another's script in a cycle, the one registered first goes first.
#[cfg(any(not(target_os = "macos"), test))]
fn coverage_order(serves: &[Vec<usize>], draws: impl Fn(usize, usize) -> bool) -> Vec<usize> {
    // Whether `face` must follow `other`, which was chosen for a script
    // `face` also draws. Each script has one face chosen for it.
    let follows = |face: usize, other: usize| {
        face != other && serves[other].iter().any(|script| draws(face, *script))
    };
    let mut remaining: Vec<usize> = (0..serves.len()).collect();
    let mut order = Vec::with_capacity(remaining.len());
    while !remaining.is_empty() {
        let next = remaining
            .iter()
            .position(|&face| !remaining.iter().any(|&other| follows(face, other)))
            .unwrap_or(0);
        order.push(remaining.remove(next));
    }
    order
}

/// Probes every font file below `dir`, keeping the best face per script.
#[cfg(not(target_os = "macos"))]
fn probe_dir(dir: &Path, depth: usize, han: &str, best: &mut BTreeMap<&str, Candidate>) {
    if depth >= FONT_SCAN_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        // The kind comes back with the directory listing, so only a symlink
        // (Debian nests its font tree behind them, as does a Flatpak's
        // `/run/host/fonts`) costs a look at the target.
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() || (kind.is_symlink() && path.is_dir()) {
            probe_dir(&path, depth + 1, han, best);
        } else if is_font_file(&path) {
            probe_file(&path, han, best);
        }
    }
}

/// Whether a path names a font this can open.
fn is_font_file(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "ttf" | "otf" | "ttc" | "otc"
            )
        })
}

/// Offers every face in one font file to every script that still wants one.
#[cfg(not(target_os = "macos"))]
fn probe_file(path: &Path, han: &str, best: &mut BTreeMap<&str, Candidate>) {
    let Ok(file) = std::fs::File::open(path) else {
        return;
    };
    // Mapping the file rather than reading it keeps this to the few pages
    // holding each font's header, names, and character map: reading every
    // font on a normal Linux tree whole costs half a second, mapping them
    // costs a tenth of that.
    //
    // Safety: the mapping is read-only and lives inside this call. A font
    // file rewritten underneath it during that window would fault, which is
    // the same bet every font enumerator on the platform makes.
    let Ok(map) = (unsafe { memmap2::Mmap::map(&file) }) else {
        return;
    };
    let faces: Vec<(u32, skrifa::FontRef)> = match skrifa::raw::FileRef::new(&map) {
        Ok(skrifa::raw::FileRef::Font(font)) => vec![(0, font)],
        Ok(skrifa::raw::FileRef::Collection(collection)) => (0..collection.len().min(MAX_FACES))
            .filter_map(|index| collection.get(index).ok().map(|font| (index, font)))
            .collect(),
        Err(_) => return,
    };
    for (index, font) in faces {
        let attributes = font.attributes();
        if attributes.style != skrifa::attribute::Style::Normal {
            continue;
        }
        let family = font
            .localized_strings(skrifa::string::StringId::FAMILY_NAME)
            .english_or_first()
            .map(|name| name.to_string())
            .unwrap_or_default()
            .to_lowercase();
        let charmap = font.charmap();
        let outlines = font.outline_glyphs();
        // A face must draw the character, not merely map it: a bitmap or
        // colour-only font passes the charmap and renders nothing.
        let draws = |character: char| {
            charmap
                .map(character)
                .is_some_and(|glyph| outlines.get(glyph).is_some())
        };
        for (script, probe, hint) in FALLBACK_SCRIPTS {
            if !draws(*probe) {
                continue;
            }
            let score = face_score(&family, attributes.weight.value(), han, hint);
            let foreign = *script == "han" && {
                let code_pages = font.os2().ok().and_then(|os2| os2.ul_code_page_range_1());
                !covers_han_region(code_pages, han)
            };
            // Ties break on the path so two machines carrying the same fonts
            // resolve the same face, whatever order their directories list.
            if best.get(script).is_none_or(|held| {
                (foreign, score, path) < (held.foreign, held.score, held.path.as_path())
            }) {
                best.insert(
                    script,
                    Candidate {
                        foreign,
                        score,
                        path: path.to_path_buf(),
                        index,
                    },
                );
            }
        }
    }
}

/// Ranks a face as interface text for the script named by `hint`, lowest
/// first.
///
/// Serif, monospace, and display cuts lose to a plain sans, and anything far
/// from regular weight loses to something near it, so the fallback sits
/// beside Inter rather than shouting over it.
#[cfg(not(target_os = "macos"))]
fn face_score(family: &str, weight: f32, han: &str, hint: &str) -> u32 {
    let mut score = ((weight - 400.0).abs() / 25.0) as u32;
    // Windows' interface faces are sized for screen text. Prefer them to
    // older print faces that can cover the same script but draw much smaller.
    if cfg!(target_os = "windows") && windows_ui_face(hint).is_some_and(|ui| family == ui) {
        return score;
    }
    let windows_own = WINDOWS_SCRIPT_FACES.contains(&(hint, family));
    if windows_own {
        score += 1;
    }
    // A face that names the script was drawn for it. Liberation Sans carries
    // enough Hebrew to pass the coverage test, but Noto Sans Hebrew is the
    // one a reader wants.
    if !family.contains(hint) && !windows_own {
        score += 25;
    }
    // A family that calls itself sans is asking to be read at interface size.
    // The rest of a Noto set are the specialised cuts -- Nastaliq for Urdu
    // poetry, Rashi for rabbinic commentary, Kufi for display -- which are
    // correct typography for a body of text and wrong for a track title.
    // Windows' own interface faces end in "UI" instead (Segoe UI, Yu Gothic
    // UI), and Malgun Gothic, its Korean one, says neither. Emoji and
    // symbol faces do not necessarily include "sans" in their family names.
    let interface = family.contains("sans")
        || family.ends_with(" ui")
        || WINDOWS_INTERFACE.contains(&family)
        || windows_own;
    if !interface && hint != "emoji" && hint != "symbol" {
        score += 50;
    }
    for (fragment, penalty) in [
        ("serif", 200),
        ("mono", 120),
        ("kufi", 80),
        ("naskh", 80),
        ("looped", 80),
        ("display", 80),
        ("condensed", 60),
        ("caption", 40),
        // Novelty and handwriting faces: Comic Sans MS calls itself sans
        // and maps Armenian, but is no interface face.
        ("comic", 80),
        ("script", 80),
        ("print", 80),
        ("handwriting", 80),
        // Faces mapping many scripts thinly (Arial Unicode MS, Lucida Sans
        // Unicode), often without the shaping complex scripts need, serve
        // only where nothing better covers the script.
        ("unicode", 60),
    ] {
        if family.contains(fragment) {
            score += penalty;
        }
    }
    // Han characters are unified in Unicode, so 直 and 骨 have a Japanese
    // shape and a Chinese one and the font decides which a reader sees. A
    // pan-CJK family names its regional cut last ("Noto Sans CJK SC",
    // "PingFang TC"); prefer the cut this locale reads.
    if let Some(region) = family
        .rsplit(' ')
        .next()
        .filter(|region| han_code_page(region).is_some())
        && region != han
    {
        score += 40;
    }
    score
}

/// Windows' interface faces whose names say neither "sans" nor "UI".
#[cfg(not(target_os = "macos"))]
const WINDOWS_INTERFACE: &[&str] = &["malgun gothic"];

/// The face Windows itself draws a script with, by the script's hint, where
/// the face's name says neither the script nor "UI". Each counts as drawn
/// for that script and as an interface face, one point behind a face that
/// names the script and calls itself sans, so an installed Noto face still
/// wins and any other face that maps the script loses.
///
/// Most of the Chinese, Japanese and Korean ones do end in "UI", but any
/// installed font that calls itself sans would tie with them and could win on
/// its file name. TI-Nspire Sans, from a calculator's software, did, and draws
/// many Han characters as blanks.
#[cfg(not(target_os = "macos"))]
const WINDOWS_SCRIPT_FACES: &[(&str, &str)] = &[
    ("cjk", "microsoft yahei ui"),
    ("cjk", "microsoft jhenghei ui"),
    ("cjk", "yu gothic ui"),
    ("cjk", "meiryo ui"),
    ("cjk", "malgun gothic"),
    ("tai le", "microsoft tai le"),
    ("new tai lue", "microsoft new tai lue"),
    ("tibetan", "microsoft himalaya"),
    ("mongolian", "mongolian baiti"),
    ("thaana", "mv boli"),
    ("syriac", "estrangelo edessa"),
    ("ethiopic", "ebrima"),
    ("nko", "ebrima"),
    ("tifinagh", "ebrima"),
    ("vai", "ebrima"),
    ("adlam", "ebrima"),
    ("cherokee", "gadugi"),
    ("canadian aboriginal", "gadugi"),
    ("osage", "gadugi"),
    ("javanese", "javanese text"),
    ("myanmar", "myanmar text"),
    ("yi", "microsoft yi baiti"),
];

#[cfg(not(target_os = "macos"))]
fn windows_ui_face(script: &str) -> Option<&'static str> {
    match script {
        "arabic" | "hebrew" => Some("segoe ui"),
        "thai" | "khmer" => Some("leelawadee ui"),
        "devanagari" | "bengali" | "gurmukhi" | "gujarati" | "tamil" | "telugu" | "kannada"
        | "malayalam" | "sinhala" => Some("nirmala ui"),
        _ => None,
    }
}

/// The OS/2 `ulCodePageRange1` bit a face sets to declare it covers a
/// region's legacy character set: Shift JIS, GB 2312, Wansung, or Big5.
#[cfg(not(target_os = "macos"))]
fn han_code_page(region: &str) -> Option<u32> {
    match region {
        "jp" => Some(17),
        "sc" => Some(18),
        "kr" => Some(19),
        "tc" | "hk" => Some(20),
        _ => None,
    }
}

/// Whether a face's declared code pages include the region's character set.
/// A face too old to declare any is taken at its word: none.
#[cfg(not(target_os = "macos"))]
fn covers_han_region(code_pages: Option<u32>, han: &str) -> bool {
    han_code_page(han)
        .zip(code_pages)
        .is_some_and(|(bit, pages)| pages & (1 << bit) != 0)
}

/// The user's locale, in the shape [`han_region`] matches, or an empty
/// string when none is set. A variable that is set but empty does not
/// count, as POSIX has it.
#[cfg(not(target_os = "macos"))]
fn locale() -> String {
    let named = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|key| std::env::var(key).ok().filter(|value| !value.is_empty()));
    // A Windows desktop sets none of those, so without asking the system
    // every listener there would be shown the default cut, whatever they
    // read. The variables still come first, so setting one overrides it.
    #[cfg(windows)]
    let named = named.or_else(windows_language);
    normalise(named.unwrap_or_default())
}

/// A language name as [`HAN_REGIONS`] writes them: lowercase, with `_`
/// between the language and its region. Windows and BCP 47 hyphenate.
#[cfg(not(target_os = "macos"))]
fn normalise(name: String) -> String {
    name.to_lowercase().replace('-', "_")
}

/// The language a Windows desktop is read in.
///
/// The display language comes first, since that is what `LANG` names on the
/// other two platforms. A machine whose display language is not one of the
/// installed ones still has a user locale, which carries the region.
#[cfg(windows)]
fn windows_language() -> Option<String> {
    use windows_sys::Win32::Globalization::{
        GetUserDefaultLocaleName, GetUserPreferredUILanguages, MUI_LANGUAGE_NAME,
    };

    /// `LOCALE_NAME_MAX_LENGTH`, which windows-sys does not carry.
    const NAME_LENGTH: usize = 85;

    let mut names = [0u16; NAME_LENGTH * 8];
    let mut count = 0u32;
    let mut length = names.len() as u32;
    // SAFETY: both calls write at most `length` (or `len`) units into the
    // buffer they are handed, which is the buffer's own length.
    let preferred = unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut count,
            names.as_mut_ptr(),
            &mut length,
        )
    };
    if preferred != 0
        && count > 0
        && let Some(first) = first_name(&names)
    {
        return Some(first);
    }

    let mut name = [0u16; NAME_LENGTH];
    let read = unsafe { GetUserDefaultLocaleName(name.as_mut_ptr(), name.len() as i32) };
    (read > 0).then(|| first_name(&name)).flatten()
}

/// The first string of a null-terminated list of them.
#[cfg(windows)]
fn first_name(names: &[u16]) -> Option<String> {
    let end = names.iter().position(|unit| *unit == 0)?;
    (end > 0).then(|| String::from_utf16_lossy(&names[..end]))
}

/// The pan-CJK cut a locale reads, defaulting to Simplified Chinese -- the
/// most widely read of them, and what a desktop that never set a locale gets.
#[cfg(not(target_os = "macos"))]
fn han_region(locale: &str) -> &'static str {
    HAN_REGIONS
        .iter()
        .find(|(prefix, _)| locale.starts_with(prefix))
        .map_or("sc", |(_, region)| *region)
}

/// Where the platform keeps installed fonts.
fn font_dirs() -> Vec<PathBuf> {
    let user = directories::UserDirs::new();
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut add = |dir: PathBuf| {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    };
    if cfg!(target_os = "macos") {
        add(PathBuf::from("/System/Library/Fonts"));
        add(PathBuf::from("/Library/Fonts"));
    } else if cfg!(target_os = "windows") {
        add(std::env::var_os("SystemRoot")
            .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from)
            .join("Fonts"));
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            add(PathBuf::from(local).join(r"Microsoft\Windows\Fonts"));
        }
    } else {
        for dir in fontconfig_dirs() {
            add(dir);
        }
        // Every data directory fontconfig looks in, in its order, so a
        // distribution that keeps its fonts elsewhere (Guix) is covered
        // along with the usual two.
        let data_dirs = std::env::var("XDG_DATA_DIRS")
            .ok()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "/usr/local/share:/usr/share".to_string());
        for dir in data_dirs.split(':').filter(|dir| !dir.is_empty()) {
            add(PathBuf::from(dir).join("fonts"));
        }
        // What a Flatpak sees of the host's fonts.
        add(PathBuf::from("/run/host/fonts"));
        // The pre-XDG per-user directory, which fontconfig still honours.
        if let Some(user) = &user {
            add(user.home_dir().join(".fonts"));
        }
    }
    // `~/Library/Fonts` on macOS and `$XDG_DATA_HOME/fonts` on Linux: where a
    // font the user installed by hand lands. Windows keeps none, and its
    // per-user store is the `LOCALAPPDATA` path above.
    if let Some(font_dir) = user.as_ref().and_then(|user| user.font_dir()) {
        add(font_dir.to_path_buf());
    }
    dirs
}

/// The font directories fontconfig's own configuration names. NixOS keeps
/// each font package in its own store path and lists those paths only there,
/// so asking the data directories alone finds none of them.
fn fontconfig_dirs() -> Vec<PathBuf> {
    let root = std::env::var_os("FONTCONFIG_FILE")
        .map(PathBuf::from)
        .filter(|file| file.is_absolute())
        .unwrap_or_else(|| {
            std::env::var_os("FONTCONFIG_PATH")
                .map_or_else(|| PathBuf::from("/etc/fonts"), PathBuf::from)
                .join("fonts.conf")
        });
    let home = directories::UserDirs::new().map(|user| user.home_dir().to_path_buf());
    let mut dirs = Vec::new();
    let mut read = Vec::new();
    read_fontconfig(&root, home.as_deref(), 0, &mut read, &mut dirs);
    dirs
}

/// How deeply configuration files may include one another.
const FONTCONFIG_INCLUDE_DEPTH: usize = 8;

/// Collects the `<dir>` entries of one configuration file and of the files
/// and directories it includes. Paths relative to a file are relative to the
/// directory it is in; `prefix="xdg"` entries are left out, because the data
/// directories are asked for separately.
fn read_fontconfig(
    path: &Path,
    home: Option<&Path>,
    depth: usize,
    read: &mut Vec<PathBuf>,
    dirs: &mut Vec<PathBuf>,
) {
    if depth > FONTCONFIG_INCLUDE_DEPTH || read.iter().any(|seen| seen == path) {
        return;
    }
    read.push(path.to_path_buf());
    if path.is_dir() {
        let Ok(entries) = std::fs::read_dir(path) else {
            return;
        };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|file| {
                file.extension()
                    .is_some_and(|extension| extension == "conf")
            })
            .collect();
        files.sort();
        for file in files {
            read_fontconfig(&file, home, depth + 1, read, dirs);
        }
        return;
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    let base = path.parent().unwrap_or(Path::new("/"));
    for (tag, attributes, value) in fontconfig_elements(&text) {
        if attributes.contains("prefix=\"xdg\"") {
            continue;
        }
        let Some(resolved) = fontconfig_path(&value, base, home) else {
            continue;
        };
        match tag {
            "dir" => {
                if !dirs.contains(&resolved) {
                    dirs.push(resolved);
                }
            }
            _ => read_fontconfig(&resolved, home, depth + 1, read, dirs),
        }
    }
}

/// The `<dir>` and `<include>` elements of a configuration file, with their
/// attributes and text, outside comments.
fn fontconfig_elements(text: &str) -> Vec<(&'static str, String, String)> {
    let mut elements = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        rest = &rest[open..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = comment.find("-->").map_or("", |end| &comment[end + 3..]);
            continue;
        }
        let tag = ["dir", "include"].into_iter().find(|tag| {
            rest[1..].starts_with(tag)
                && rest[1 + tag.len()..].starts_with(|c: char| c == '>' || c.is_whitespace())
        });
        let Some(tag) = tag else {
            rest = &rest[1..];
            continue;
        };
        let Some(head_end) = rest.find('>') else {
            break;
        };
        let attributes = rest[1 + tag.len()..head_end].trim().to_string();
        let body = &rest[head_end + 1..];
        let close = format!("</{tag}>");
        let Some(body_end) = body.find(&close) else {
            break;
        };
        let value = body[..body_end]
            .trim()
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&");
        elements.push((tag, attributes, value));
        rest = &body[body_end + close.len()..];
    }
    elements
}

/// Resolves a path from a configuration file: `~` is the home directory and
/// a relative path is relative to the file's own directory.
fn fontconfig_path(value: &str, base: &Path, home: Option<&Path>) -> Option<PathBuf> {
    if value.is_empty() {
        return None;
    }
    if let Some(rest) = value.strip_prefix('~') {
        return Some(home?.join(rest.trim_start_matches('/')));
    }
    let path = PathBuf::from(value);
    Some(if path.is_absolute() {
        path
    } else {
        base.join(path)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arabic_is_enlarged_to_latin_size_within_limits() {
        assert!((scale_for(0.55, 0.50) - 1.1).abs() < 1e-6);
        assert!((scale_for(0.55, 0.54) - 1.0).abs() < 1e-6, "close enough");
        assert!((scale_for(0.55, 0.70) - 1.0).abs() < 1e-6, "never shrunk");
        assert!((scale_for(0.55, 0.30) - 1.25).abs() < 1e-6, "at most 25%");
        let inter = include_bytes!("../assets/fonts/InterVariable.ttf");
        let yi = std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/yi/YiTest.ttf"),
        )
        .unwrap();
        assert!(
            (arabic_scale(inter, &yi, 0) - 1.0).abs() < f32::EPSILON,
            "a face without heh is left alone"
        );
        assert!((arabic_scale(inter, b"not a font", 0) - 1.0).abs() < f32::EPSILON);
    }

    /// A variable face that defaults to Thin, as Noto Sans CJK's can, is
    /// drawn at regular, held to its range; a static face keeps its weight,
    /// and a collection's chosen face is the one read.
    #[test]
    fn variable_fallbacks_are_drawn_at_regular_weight() {
        let fixture = |name: &str| {
            std::fs::read(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/fixtures")
                    .join(name),
            )
            .unwrap()
        };
        let variable = fixture("cjk/CjkVariableTest.otf");
        let thin_by_default = skrifa::FontRef::new(&variable).is_ok_and(|font| {
            use skrifa::MetadataProvider as _;
            font.axes().iter().any(|axis| axis.default_value() == 100.0)
        });
        assert!(thin_by_default, "the fixture defaults to Thin");
        assert_eq!(regular_weight(&variable, 0), Some(400.0));
        let medium_to_black = fixture("cjk/CjkMediumToBlackTest.otf");
        assert_eq!(regular_weight(&medium_to_black, 0), Some(500.0));
        let collection = fixture("cjk/CjkCollectionTest.ttc");
        assert_eq!(regular_weight(&collection, 0), None, "the static Yi face");
        assert_eq!(regular_weight(&collection, 1), Some(400.0));
        assert_eq!(regular_weight(&fixture("yi/YiTest.ttf"), 0), None);
        assert_eq!(regular_weight(b"not a font", 0), None);
    }

    #[test]
    fn a_registered_face_covers_only_characters_it_can_draw() {
        let yi = Fallback {
            name: "fallback-yi".to_string(),
            bytes: std::fs::read(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/yi/YiTest.ttf"),
            )
            .unwrap(),
            index: 0,
        };
        assert!(already_draws(std::slice::from_ref(&yi), '\u{a248}'));
        assert!(!already_draws(&[yi], '们'));
        assert!(!already_draws(&[], '们'));
        let invalid = Fallback {
            name: "fallback-han".to_string(),
            bytes: b"invalid".to_vec(),
            index: 0,
        };
        assert!(!already_draws(&[invalid], '们'));
    }

    /// A Japanese face passes the Han probe but lacks simplified characters,
    /// so a second probe that only a Chinese face draws follows it.
    #[test]
    fn simplified_han_has_a_probe_of_its_own_behind_han() {
        let position = |name: &str| {
            FALLBACK_SCRIPTS
                .iter()
                .position(|(script, _, _)| *script == name)
        };
        let han = position("han").unwrap();
        let hans = position("hans").unwrap();
        assert_eq!(hans, han + 1);
        assert_eq!(FALLBACK_SCRIPTS[hans].1, '们');
        assert_ne!(FALLBACK_SCRIPTS[han].1, FALLBACK_SCRIPTS[hans].1);
    }

    #[test]
    fn only_font_files_are_probed() {
        assert!(is_font_file(Path::new("/x/NotoSans.ttf")));
        assert!(is_font_file(Path::new("/x/NotoSansCJK.TTC")));
        assert!(is_font_file(Path::new("/x/PingFang.otf")));
        assert!(!is_font_file(Path::new("/x/fonts.dir")));
        assert!(!is_font_file(Path::new("/x/README")));
    }

    /// The position of a script in [`FALLBACK_SCRIPTS`].
    fn position(name: &str) -> usize {
        FALLBACK_SCRIPTS
            .iter()
            .position(|(script, _, _)| *script == name)
            .unwrap()
    }

    /// Arial Unicode MS, chosen for Hangul, and Nirmala UI, chosen for
    /// Devanagari, both map Bengali. Registered in script order they drew
    /// Bengali ahead of Noto Sans Bengali, and its conjuncts fell apart.
    #[test]
    fn each_script_is_drawn_by_the_face_chosen_for_it() {
        let (hangul, devanagari, bengali) = (
            position("hangul"),
            position("devanagari"),
            position("bengali"),
        );
        // Arial Unicode MS, Nirmala UI, Noto Sans Bengali.
        let serves = [vec![hangul], vec![devanagari], vec![bengali]];
        let draws = |face: usize, script: usize| match face {
            0 => true,
            1 => script == devanagari || script == bengali,
            _ => script == bengali,
        };
        assert_eq!(coverage_order(&serves, draws), [2, 1, 0]);
    }

    #[test]
    fn faces_that_do_not_overlap_keep_their_order() {
        let serves = [
            vec![position("han")],
            vec![position("arabic")],
            vec![position("thai")],
        ];
        let draws = |face: usize, script: usize| serves[face].contains(&script);
        assert_eq!(coverage_order(&serves, draws), [0, 1, 2]);
        assert!(coverage_order(&[], |_, _| true).is_empty());
    }

    /// Every script a face was chosen for counts, not only the one it is
    /// registered under: Segoe UI, registered for Arabic, was also chosen
    /// for Hebrew, so a face drawing Hebrew follows it.
    #[test]
    fn a_face_chosen_for_several_scripts_is_honoured_for_each() {
        let (arabic, hebrew, armenian) =
            (position("arabic"), position("hebrew"), position("armenian"));
        let serves = [vec![armenian], vec![arabic, hebrew]];
        let draws = |face: usize, script: usize| face == 0 || serves[face].contains(&script);
        assert_eq!(coverage_order(&serves, draws), [1, 0]);
    }

    #[test]
    fn faces_drawing_each_others_scripts_keep_the_registration_order() {
        let serves = [vec![position("arabic")], vec![position("hebrew")]];
        assert_eq!(coverage_order(&serves, |_, _| true), [0, 1]);
        // A face moves ahead only of a face that shadows it.
        let serves = [
            vec![position("arabic")],
            vec![position("hebrew")],
            vec![position("armenian")],
        ];
        let draws = |face: usize, script: usize| face == 0 || serves[face].contains(&script);
        assert_eq!(coverage_order(&serves, draws), [1, 2, 0]);
    }

    /// Ebrima, chosen on Windows for N'Ko and Vai, also maps Tifinagh;
    /// where a Tifinagh face was chosen too, Ebrima goes behind it. Gadugi,
    /// chosen for Cherokee and the syllabics, keeps its place ahead of
    /// faces for scripts it does not map.
    #[test]
    fn a_windows_face_chosen_for_several_scripts_follows_their_own_faces() {
        let (nko, vai, tifinagh) = (position("nko"), position("vai"), position("tifinagh"));
        let (cherokee, syllabics, tai_le) = (
            position("cherokee"),
            position("canadian-syllabics"),
            position("tai-le"),
        );
        // Gadugi, Ebrima, Noto Sans Tifinagh, Microsoft Tai Le.
        let serves = [
            vec![cherokee, syllabics],
            vec![nko, vai],
            vec![tifinagh],
            vec![tai_le],
        ];
        let draws = |face: usize, script: usize| {
            serves[face].contains(&script) || (face == 1 && script == tifinagh)
        };
        assert_eq!(coverage_order(&serves, draws), [0, 2, 1, 3]);
    }

    /// macOS ships Tai Le and Limbu faces, which CoreText now names for the
    /// letters of `Jᥱ́᥉᥉ιᥴᥲ`.
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_draws_a_tai_le_name() {
        for character in ['\u{1971}', '\u{1949}'] {
            assert!(
                already_draws(fallbacks(), character),
                "U+{:04X}",
                u32::from(character)
            );
        }
    }

    #[test]
    fn asking_the_system_never_panics() {
        // Whatever fonts this machine has, including none.
        let _ = fallbacks();
    }
}

/// The ranking that serves the platforms with no answer of their own.
#[cfg(all(test, not(target_os = "macos")))]
mod ranking_tests {
    use super::*;

    #[test]
    fn windows_ui_faces_cover_the_interface_scripts() {
        assert_eq!(windows_ui_face("arabic"), Some("segoe ui"));
        assert_eq!(windows_ui_face("hebrew"), Some("segoe ui"));
        assert_eq!(windows_ui_face("thai"), Some("leelawadee ui"));
        assert_eq!(windows_ui_face("devanagari"), Some("nirmala ui"));
        assert_eq!(windows_ui_face("han"), None);
    }

    #[test]
    fn selects_a_font_that_draws_a_yi_artist_name() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/yi/YiTest.ttf");
        let mut candidates = BTreeMap::new();
        probe_file(&path, "sc", &mut candidates);
        let selected = candidates
            .values()
            .next()
            .expect("the installed Yi font must be selected as a fallback");
        let bytes = std::fs::read(&selected.path).unwrap();
        let font = skrifa::FontRef::from_index(&bytes, selected.index).unwrap();
        for character in "ꉈꀧ꒒꒒ꁄꍈꍈꀧ꒦ꉈ ꉣꅔꎡꅔꁕꁄ"
            .chars()
            .filter(|c| !c.is_whitespace())
        {
            let glyph = font
                .charmap()
                .map(character)
                .expect("artist glyph is mapped");
            assert!(
                font.outline_glyphs().get(glyph).is_some(),
                "{character} has an outline"
            );
        }
    }

    #[test]
    fn locales_choose_a_pan_cjk_cut() {
        assert_eq!(han_region("zh_cn.utf-8"), "sc");
        assert_eq!(han_region("zh_tw.utf-8"), "tc");
        assert_eq!(han_region("zh_hk.utf-8"), "hk");
        assert_eq!(han_region("ja_jp.utf-8"), "jp");
        assert_eq!(han_region("ko_kr.utf-8"), "kr");
        assert_eq!(han_region("en_us.utf-8"), "sc", "the default");
        assert_eq!(han_region(""), "sc", "no locale set");
    }

    /// Windows and BCP 47 write `ko-KR` where POSIX writes `ko_KR`, and the
    /// prefixes above are POSIX-shaped.
    #[test]
    fn hyphenated_language_names_choose_a_cut_too() {
        let cut = |name: &str| han_region(&normalise(name.to_owned()));
        assert_eq!(cut("ko-KR"), "kr");
        assert_eq!(cut("ja-JP"), "jp");
        assert_eq!(cut("zh-TW"), "tc");
        assert_eq!(cut("zh-Hant-TW"), "tc");
        assert_eq!(cut("zh-HK"), "hk");
        assert_eq!(cut("zh-CN"), "sc");
        assert_eq!(cut("en-US"), "sc", "the default");
    }

    /// A Windows desktop sets none of the POSIX variables, so the language
    /// has to come from the system. An empty answer puts every Japanese and
    /// Korean listener on the Simplified Chinese cut.
    #[cfg(windows)]
    #[test]
    fn windows_names_the_language_it_is_read_in() {
        let locale = locale();
        assert!(!locale.is_empty(), "Windows named no language");
        assert!(
            !locale.contains('-'),
            "{locale} keeps a hyphen no region prefix matches"
        );
        assert_eq!(locale, locale.to_lowercase());
    }

    #[test]
    fn a_face_declares_the_regions_it_covers() {
        // Hiragino Sans covers 中 but declares only Shift JIS.
        let japanese = Some(1 << 17);
        assert!(covers_han_region(japanese, "jp"));
        assert!(!covers_han_region(japanese, "sc"));
        assert!(!covers_han_region(None, "sc"), "no OS/2 table, no claim");
        for (_, region) in HAN_REGIONS {
            assert!(han_code_page(region).is_some(), "{region} has a code page");
        }
    }

    #[test]
    fn interface_faces_outrank_display_ones() {
        let sans = face_score("noto sans arabic", 400.0, "sc", "arabic");
        assert!(sans < face_score("noto naskh arabic", 400.0, "sc", "arabic"));
        assert!(sans < face_score("noto kufi arabic", 400.0, "sc", "arabic"));
        assert!(sans < face_score("noto nastaliq urdu", 400.0, "sc", "arabic"));
        assert!(sans < face_score("noto serif arabic", 400.0, "sc", "arabic"));
        assert!(sans < face_score("noto sans arabic", 700.0, "sc", "arabic"));
    }

    #[test]
    fn a_face_drawn_for_the_script_wins() {
        // Liberation Sans covers Hebrew, but Noto Sans Hebrew is drawn for it.
        assert!(
            face_score("noto sans hebrew", 400.0, "sc", "hebrew")
                < face_score("liberation sans", 400.0, "sc", "hebrew")
        );
    }

    #[test]
    fn the_locale_picks_between_regional_cuts() {
        let simplified = face_score("noto sans cjk sc", 400.0, "sc", "cjk");
        assert!(simplified < face_score("noto sans cjk jp", 400.0, "sc", "cjk"));
        assert_eq!(
            face_score("noto sans cjk tc", 400.0, "tc", "cjk"),
            simplified,
            "each locale ranks its own cut the same"
        );
    }

    #[test]
    fn symbols_faces_are_scored_fairly() {
        let symbol = face_score("noto sans symbols", 400.0, "sc", "symbol");
        let non_symbol = face_score("noto sans arabic", 400.0, "sc", "symbol");
        assert!(symbol < non_symbol);
    }

    /// NixOS lists each font package's store path in fontconfig's own
    /// configuration, often through an included directory of files, and
    /// nowhere else. Fontconfig paths follow Unix rules, and only Linux
    /// reads them.
    #[cfg(unix)]
    #[test]
    fn fontconfig_configuration_names_the_font_directories() {
        let root =
            std::env::temp_dir().join(format!("spotifast-fontconfig-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("conf.d")).unwrap();
        std::fs::write(
            root.join("fonts.conf"),
            r#"<?xml version="1.0"?>
<!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">
<fontconfig>
  <!-- <dir>/commented/out</dir> -->
  <dir>/nix/store/abc-noto-fonts-cjk-sans/share/fonts</dir>
  <dir prefix="xdg">fonts</dir>
  <dir>~/.local/fonts</dir>
  <include ignore_missing="yes">conf.d</include>
  <include ignore_missing="yes">missing.conf</include>
  <include>fonts.conf</include>
</fontconfig>"#,
        )
        .unwrap();
        std::fs::write(
            root.join("conf.d/10-extra.conf"),
            "<fontconfig><dir>relative/fonts</dir><dir>/a&amp;b</dir></fontconfig>",
        )
        .unwrap();
        std::fs::write(root.join("conf.d/README"), "<dir>/not/a/conf</dir>").unwrap();

        let mut dirs = Vec::new();
        let mut read = Vec::new();
        read_fontconfig(
            &root.join("fonts.conf"),
            Some(Path::new("/home/listener")),
            0,
            &mut read,
            &mut dirs,
        );
        assert_eq!(
            dirs,
            vec![
                PathBuf::from("/nix/store/abc-noto-fonts-cjk-sans/share/fonts"),
                PathBuf::from("/home/listener/.local/fonts"),
                root.join("conf.d/relative/fonts"),
                PathBuf::from("/a&b"),
            ]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// `Jᥱ́᥉᥉ιᥴᥲ` writes Tai Le letters and a Limbu digit, which no face
    /// was probed for, so they drew as boxes.
    #[test]
    fn a_tai_le_name_finds_a_face_for_every_letter() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tai-le");
        let mut best = BTreeMap::new();
        probe_file(&fixtures.join("TaiLeTest.ttf"), "sc", &mut best);
        probe_file(&fixtures.join("LimbuTest.ttf"), "sc", &mut best);
        let chosen: Vec<Vec<u8>> = ["tai-le", "limbu"]
            .iter()
            .map(|script| {
                let candidate = best.get(script).unwrap_or_else(|| panic!("{script}"));
                std::fs::read(&candidate.path).unwrap()
            })
            .collect();
        for character in "ᥱ᥉᥉ᥴᥲ".chars() {
            assert!(
                chosen
                    .iter()
                    .any(|bytes| draws(&skrifa::FontRef::new(bytes).unwrap(), character)),
                "U+{:04X}",
                u32::from(character)
            );
        }
        assert_eq!(
            best.keys().copied().collect::<Vec<_>>(),
            ["limbu", "tai-le"],
            "neither face claims another script"
        );
    }

    #[test]
    fn tai_le_is_drawn_by_a_tai_le_face() {
        let score = |family: &str| face_score(family, 400.0, "sc", "tai le");
        // Linux's Noto face first, then Windows' own.
        assert!(score("noto sans tai le") < score("microsoft tai le"));
        for other in [
            "segoe ui",
            "segoe ui historic",
            "arial unicode ms",
            "code2000",
            "microsoft new tai lue",
            "noto sans new tai lue",
        ] {
            assert!(score("microsoft tai le") < score(other), "{other}");
        }
        // New Tai Lue is another script, whose faces name it too.
        let lue = |family: &str| face_score(family, 400.0, "sc", "new tai lue");
        assert!(lue("microsoft new tai lue") < lue("microsoft tai le"));
        assert!(lue("noto sans new tai lue") < lue("noto sans tai le"));
    }

    /// Each script's own Windows face beats a face that only maps it, and
    /// loses only to a sans face named for the script.
    #[test]
    fn windows_own_script_faces_win_over_incidental_ones() {
        for (hint, face) in WINDOWS_SCRIPT_FACES {
            assert!(
                FALLBACK_SCRIPTS.iter().any(|(_, _, script)| script == hint),
                "{hint} is no script's hint"
            );
            let score = |family: &str| face_score(family, 400.0, "sc", hint);
            assert!(
                score(&format!("noto sans {hint}")) < score(face),
                "noto sans {hint} over {face}"
            );
            for other in [
                "segoe ui",
                "segoe ui historic",
                "segoe ui symbol",
                "arial unicode ms",
                "code2000",
                "nyala",
                "noto serif tibetan",
            ] {
                assert!(score(face) < score(other), "{face} over {other} for {hint}");
            }
        }
        // Gadugi, Windows' Cherokee face since Windows 8, beats the older
        // Plantagenet Cherokee.
        assert!(
            face_score("gadugi", 400.0, "sc", "cherokee")
                < face_score("plantagenet cherokee", 400.0, "sc", "cherokee")
        );
        // Only for its own scripts: Ebrima is no Tai Le face.
        assert_eq!(
            face_score("ebrima", 400.0, "sc", "tai le"),
            face_score("ebrima", 400.0, "sc", "thai")
        );
    }

    /// Windows drew Armenian with Comic Sans MS, Hebrew with Lucida Sans
    /// Unicode and Hangul with Arial Unicode MS: each tied with Windows'
    /// own face and won on its file name.
    #[test]
    fn windows_own_faces_win_over_novelty_and_pan_unicode_ones() {
        let score = |family: &str, hint: &str| face_score(family, 400.0, "sc", hint);
        for (interface, others, hint) in [
            (
                "segoe ui",
                &["comic sans ms", "segoe print", "segoe script", "arial"][..],
                "armenian",
            ),
            ("segoe ui", &["lucida sans unicode"][..], "hebrew"),
            ("segoe ui", &["comic sans ms", "sylfaen"][..], "georgian"),
            (
                "malgun gothic",
                &["arial unicode ms", "gulim", "batang"][..],
                "cjk",
            ),
            ("nirmala ui", &["arial unicode ms"][..], "bengali"),
            ("leelawadee ui", &["arial unicode ms"][..], "thai"),
        ] {
            for other in others {
                assert!(
                    score(interface, hint) < score(other, hint),
                    "{interface} over {other} for {hint}"
                );
            }
        }
        for interface in [
            "microsoft yahei ui",
            "microsoft jhenghei ui",
            "yu gothic ui",
            "meiryo ui",
            "malgun gothic",
        ] {
            assert!(
                score(interface, "cjk") < score("ti-nspire sans", "cjk"),
                "{interface} over TI-Nspire Sans"
            );
        }
        // A novelty face loses even to a plain face that is not sans.
        assert!(score("arial", "armenian") < score("comic sans ms", "armenian"));
        assert!(score("noto sans cjk sc", "cjk") < score("malgun gothic", "cjk"));
        // A face drawn for the script still beats Windows' own, except where
        // Windows' interface face is chosen outright.
        if !cfg!(windows) {
            assert!(score("noto sans bengali", "bengali") < score("nirmala ui", "bengali"));
        }
    }
}
