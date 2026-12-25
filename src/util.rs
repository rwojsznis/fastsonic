//! Small helpers shared across the application.

/// `3:45` for track lengths, `1:02:03` past an hour.
pub fn format_duration_ms(ms: u32) -> String {
    let total = ms / 1000;
    let hours = total / 3600;
    let minutes = (total / 60) % 60;
    let seconds = total % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// `2 hr 13 min` for playlist totals, `45 min 12 sec` under an hour.
pub fn format_total_ms(ms: u64) -> String {
    let total = ms / 1000;
    let hours = total / 3600;
    let minutes = (total / 60) % 60;
    let seconds = total % 60;
    if hours > 0 {
        format!("{hours} hr {minutes} min")
    } else if minutes > 0 {
        format!("{minutes} min {seconds} sec")
    } else {
        format!("{seconds} sec")
    }
}

pub fn format_count(count: u64) -> String {
    let digits = count.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, character) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(character);
    }
    out
}

/// `Jan 5, 2024` from an ISO-8601 timestamp or a bare date.
pub fn format_date(iso: &str) -> String {
    let date = iso.get(..10).unwrap_or(iso);
    let mut parts = date.split('-');
    let (Some(year), Some(month)) = (parts.next(), parts.next()) else {
        return iso.to_string();
    };
    let day = parts.next();
    let month_name = match month {
        "01" => "Jan",
        "02" => "Feb",
        "03" => "Mar",
        "04" => "Apr",
        "05" => "May",
        "06" => "Jun",
        "07" => "Jul",
        "08" => "Aug",
        "09" => "Sep",
        "10" => "Oct",
        "11" => "Nov",
        "12" => "Dec",
        _ => return iso.to_string(),
    };
    match day.and_then(|day| day.trim_start_matches('0').parse::<u8>().ok()) {
        Some(day) => format!("{month_name} {day}, {year}"),
        None => format!("{month_name} {year}"),
    }
}

/// How long a date is shown relatively, in seconds.
const RELATIVE_DATE_LIMIT_SECONDS: i64 = 30 * 24 * 60 * 60;

/// How long until [`format_relative_date`] words `iso` differently, or
/// `None` while it shows a plain date.
///
/// An idle window sleeps until then instead of drawing every second for a
/// label such as "3 days ago".
pub fn relative_date_refresh_after(iso: &str, now: jiff::Timestamp) -> Option<std::time::Duration> {
    let added = iso.parse::<jiff::Timestamp>().ok()?;
    let elapsed = added.duration_until(now);
    let seconds = elapsed.as_secs_f64().floor() as i64;
    if !(0..RELATIVE_DATE_LIMIT_SECONDS).contains(&seconds) {
        return None;
    }
    let unit = if seconds < 60 {
        1
    } else if seconds < 60 * 60 {
        60
    } else if seconds < 24 * 60 * 60 {
        60 * 60
    } else if seconds < 7 * 24 * 60 * 60 {
        24 * 60 * 60
    } else {
        7 * 24 * 60 * 60
    };
    let next = ((seconds / unit + 1) * unit).min(RELATIVE_DATE_LIMIT_SECONDS);
    let remaining = jiff::SignedDuration::from_secs(next) - elapsed;
    let wait = std::time::Duration::try_from(remaining).unwrap_or(std::time::Duration::ZERO);
    // A frame drawn a moment early must not ask for the next one at once.
    Some(wait.max(std::time::Duration::from_millis(100)))
}

/// `5 minutes ago` for recent ISO-8601 timestamps, otherwise the usual date.
///
/// Dates are shown relatively for their first 30 days, matching the playlist
/// table's compact, time-aware presentation. `now` is an argument so callers
/// can render against one instant and the boundary behaviour stays testable.
pub fn format_relative_date(iso: &str, now: jiff::Timestamp) -> String {
    let Ok(added) = iso.parse::<jiff::Timestamp>() else {
        return format_date(iso);
    };
    let seconds = added.duration_until(now).as_secs_f64().floor() as i64;
    if !(0..RELATIVE_DATE_LIMIT_SECONDS).contains(&seconds) {
        return format_date(iso);
    }

    let (count, unit) = if seconds < 60 {
        (seconds, "second")
    } else if seconds < 60 * 60 {
        (seconds / 60, "minute")
    } else if seconds < 24 * 60 * 60 {
        (seconds / (60 * 60), "hour")
    } else if seconds < 7 * 24 * 60 * 60 {
        (seconds / (24 * 60 * 60), "day")
    } else {
        (seconds / (7 * 24 * 60 * 60), "week")
    };
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {unit}{plural} ago")
}

/// Tears the id out of `sonic:track:abc` and friends.
pub fn uri_id(uri: &str) -> Option<&str> {
    uri.rsplit(':').next().filter(|id| !id.is_empty())
}

pub fn uri_kind(uri: &str) -> Option<&str> {
    let mut parts = uri.split(':');
    parts.next()?;
    parts.next()
}

/// The packaged app icon, the stripes on their dark rounded square.
const APP_ICON_SVG: &[u8] = include_bytes!("../packaging/icons/fastsonic.svg");
/// The stripes alone, filling the square, for single-colour trays.
const SYMBOLIC_ICON_SVG: &[u8] = include_bytes!("../packaging/icons/fastsonic-symbolic.svg");

/// The menu-bar shape for macOS: the stripes, black on transparent. macOS
/// template images use only the alpha channel and paint the shape
/// themselves, black in a light menu bar and white in a dark one.
pub fn tray_template_rgba(size: usize) -> Vec<u8> {
    rasterize_rgba(SYMBOLIC_ICON_SVG, size)
}

/// The tray icon as Settings asks for it on Linux and Windows: the colour
/// icon, or the shape of the macOS menu-bar template painted white or
/// black, its transparency kept, to match the panel or taskbar.
pub fn tray_icon_rgba(choice: crate::settings::TrayIcon, size: usize) -> Vec<u8> {
    use crate::settings::TrayIcon;
    let rgb = match choice {
        TrayIcon::Colour => return app_icon_rgba(size),
        TrayIcon::White => [255, 255, 255],
        TrayIcon::Black => [0, 0, 0],
    };
    let mut rgba = tray_template_rgba(size);
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel[..3].copy_from_slice(&rgb);
    }
    rgba
}

/// The packaged icon as pixels for the window icon and the trays, where no
/// egui painter exists.
pub fn app_icon_rgba(size: usize) -> Vec<u8> {
    rasterize_rgba(APP_ICON_SVG, size)
}

/// A square SVG drawn at `size` pixels as straight (not premultiplied)
/// RGBA, which is what window and tray icons take.
fn rasterize_rgba(svg: &[u8], size: usize) -> Vec<u8> {
    use resvg::{tiny_skia, usvg};
    let side = size as u32;
    let (Ok(tree), Some(mut pixmap)) = (
        usvg::Tree::from_data(svg, &usvg::Options::default()),
        tiny_skia::Pixmap::new(side, side),
    ) else {
        return vec![0; size * size * 4];
    };
    let scale = side as f32 / tree.size().width().max(tree.size().height());
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    pixmap
        .pixels()
        .iter()
        .flat_map(|pixel| {
            let colour = pixel.demultiply();
            [colour.red(), colour.green(), colour.blue(), colour.alpha()]
        })
        .collect()
}

pub fn greeting() -> &'static str {
    match local_hour() {
        5..=11 => "Good morning",
        12..=17 => "Good afternoon",
        _ => "Good evening",
    }
}

fn local_hour() -> u8 {
    jiff::Zoned::now().hour() as u8
}

/// Strips HTML embedded in playlist descriptions.
pub fn strip_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_tag = false;
    for character in text.chars() {
        match character {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(character),
            _ => {}
        }
    }
    decode_entities(&out)
}

/// The text [`strip_html`] gives, with the byte range of each web link in
/// it and where the link points, in reading order: every `<a>` with an
/// `http` or `https` target, and every bare `http://` or `https://`
/// address written as plain text, which is how a Subsonic comment carries
/// one.
pub fn html_links(text: &str) -> (String, Vec<(std::ops::Range<usize>, String)>) {
    let mut out = String::with_capacity(text.len());
    let mut links = Vec::new();
    let mut open: Option<(usize, String)> = None;
    let mut run = String::new();
    let mut tag: Option<String> = None;
    for character in text.chars() {
        match character {
            '<' => {
                out.push_str(&decode_entities(&std::mem::take(&mut run)));
                tag = Some(String::new());
            }
            '>' => {
                let Some(tag) = tag.take() else { continue };
                if let Some(href) = link_target(&tag) {
                    open = Some((out.len(), href));
                } else if tag.trim().eq_ignore_ascii_case("/a")
                    && let Some((start, href)) = open.take()
                    && start < out.len()
                {
                    links.push((start..out.len(), href));
                }
            }
            _ => match &mut tag {
                Some(tag) => tag.push(character),
                None => run.push(character),
            },
        }
    }
    out.push_str(&decode_entities(&run));
    links.retain(|(_, href)| is_web_address(href));
    for range in bare_addresses(&out) {
        if !links
            .iter()
            .any(|(link, _)| link.start < range.end && range.start < link.end)
        {
            links.push((range.clone(), out[range].to_string()));
        }
    }
    links.sort_by_key(|(range, _)| range.start);
    (out, links)
}

fn is_web_address(text: &str) -> bool {
    let lower = text.get(..8).unwrap_or(text).to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

/// The `http://` and `https://` addresses written out in `text`: each
/// starts a word and runs to the next space, less the punctuation that
/// closes the sentence or the brackets around it.
fn bare_addresses(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(offset) = text[from..].find("http") {
        let start = from + offset;
        let word_start = text[..start]
            .chars()
            .next_back()
            .is_none_or(|before| before.is_whitespace() || "([{<'\"".contains(before));
        let end = text[start..]
            .find(char::is_whitespace)
            .map_or(text.len(), |space| start + space);
        from = end.max(start + 4);
        let mut address = &text[start..end];
        loop {
            let trimmed = address.trim_end_matches(['.', ',', ';', ':', '!', '?', '\'', '"']);
            let trimmed = match trimmed.chars().next_back() {
                Some(close @ (')' | ']' | '}' | '>')) => {
                    let opening = match close {
                        ')' => '(',
                        ']' => '[',
                        '}' => '{',
                        _ => '<',
                    };
                    if trimmed.matches(opening).count() < trimmed.matches(close).count() {
                        &trimmed[..trimmed.len() - 1]
                    } else {
                        trimmed
                    }
                }
                _ => trimmed,
            };
            if trimmed.len() == address.len() {
                break;
            }
            address = trimmed;
        }
        let scheme = if address.starts_with("https://") {
            "https://".len()
        } else if address.starts_with("http://") {
            "http://".len()
        } else {
            continue;
        };
        if word_start && address.len() > scheme {
            found.push(start..start + address.len());
        }
    }
    found
}

/// Where an opening `<a>` tag points: its `href`, quoted or not. The
/// attributes are read one by one, so a `data-href`, or an `href` inside
/// another attribute's value, is not taken for it.
fn link_target(tag: &str) -> Option<String> {
    let mut rest = tag.strip_prefix(['a', 'A'])?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    loop {
        rest = rest.trim_start();
        let end = rest
            .find(|c: char| c == '=' || c.is_whitespace())
            .unwrap_or(rest.len());
        if end == 0 {
            return None;
        }
        let (name, after) = rest.split_at(end);
        let Some(after) = after.trim_start().strip_prefix('=') else {
            rest = after;
            continue;
        };
        let after = after.trim_start();
        let (value, next) = match after.chars().next() {
            Some(quote @ ('"' | '\'')) => after[1..].split_once(quote)?,
            _ => after.split_once(char::is_whitespace).unwrap_or((after, "")),
        };
        if name.eq_ignore_ascii_case("href") {
            return Some(decode_entities(value)).filter(|href| !href.is_empty());
        }
        rest = next;
    }
}

fn decode_entities(text: &str) -> String {
    text.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&#x2F;", "/")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

thread_local! {
    static UI_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Marks the calling thread as the one that draws the window. Durable
/// writes on it are refused from then on; it hands them to a
/// [`crate::file_writer::FileWriter`] instead.
pub fn mark_ui_thread() {
    UI_THREAD.with(|ui| ui.set(true));
}

/// A durable write on the UI thread stops the window until the disk
/// answers. A debug or test build panics, so such a write fails the tests
/// instead of shipping; a release build logs it and still writes, rather
/// than lose what was saved.
fn refuse_ui_thread(path: &std::path::Path) {
    if !UI_THREAD.with(std::cell::Cell::get) {
        return;
    }
    let message = format!(
        "{} was written on the UI thread, which then waits for the disk; \
         hand it to the file writer",
        path.display()
    );
    if cfg!(debug_assertions) {
        panic!("{message}");
    }
    log::error!("{message}");
}

/// Who may read a file [`write_with`] replaces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Access {
    /// The system's default for a new file.
    #[default]
    Default,
    /// Its owner only (0600 on Unix, and 0700 for the folders the write
    /// creates). Windows keeps a user's profile private already, so there it
    /// is the same as `Default`.
    Private,
}

/// Replaces `path` with `contents`, creating its folder if needed. See
/// [`write_with`].
pub fn write_file(path: &std::path::Path, contents: impl AsRef<[u8]>) -> std::io::Result<()> {
    write_with(path, Access::Default, |file| {
        std::io::Write::write_all(file, contents.as_ref())
    })
}

/// Replaces `path` with `contents` only its owner may read.
pub fn write_private(path: &std::path::Path, contents: impl AsRef<[u8]>) -> std::io::Result<()> {
    write_with(path, Access::Private, |file| {
        std::io::Write::write_all(file, contents.as_ref())
    })
}

/// Replaces `path` with what `fill` writes into a fresh file, so a reader,
/// or the next start after a crash or a power cut, sees the old contents
/// or the new ones and never part of either.
///
/// The new file is written beside the target under a name no other write
/// uses, in this process or another, synced to the disk before it moves
/// over the target (written through on Windows), and then the folder is
/// synced so the move itself lasts (Unix). If anything fails, `path` keeps
/// its old contents and the temporary file is removed. When `path` is a
/// symbolic link (a dotfiles manager's, say), the link stays and the file
/// it leads to is replaced. Syncing can take a while on a busy disk, so the
/// UI thread hands its writes to a [`crate::file_writer::FileWriter`]
/// instead, and is refused here once [`mark_ui_thread`] has marked it.
pub fn write_with(
    path: &std::path::Path,
    access: Access,
    fill: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    refuse_ui_thread(path);
    let path = &follow_links(path)?;
    let folder = match path.parent() {
        Some(folder) if !folder.as_os_str().is_empty() => folder,
        _ => std::path::Path::new("."),
    };
    create_dir(folder, access)?;
    let temporary = temporary_path(path);
    let result = (|| {
        let mut file = create_new(&temporary, access)?;
        fill(&mut file)?;
        std::io::Write::flush(&mut file)?;
        // The contents reach the disk before the move, or a crash just after
        // it could leave the new name pointing at nothing.
        file.sync_all()?;
        // Windows moves only a closed file.
        drop(file);
        replace_file(&temporary, path)?;
        sync_folder(folder)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

/// How many symbolic links [`follow_links`] follows before it gives up, as
/// Linux does.
const MAX_LINKS: usize = 40;

/// The file `path` names once the symbolic links at its end are followed,
/// or `path` itself when it is not a link. The file need not exist.
///
/// A dotfiles manager keeps the settings in its repository and leaves a link
/// where the app looks. Moving the new file over the link would put a plain
/// file in its place, and the copy the user keeps would stop being the one
/// the app uses. Writing beside the file the link leads to keeps the move
/// within one folder, and so in one step. Links among the folders on the
/// way are the system's to follow.
///
/// More links than [`MAX_LINKS`], as a link that leads back to itself has,
/// is an error, and so is a path that cannot be looked at: nothing is
/// written then.
fn follow_links(path: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    let mut file = path.to_path_buf();
    for _ in 0..=MAX_LINKS {
        match file.symlink_metadata() {
            Ok(found) if found.file_type().is_symlink() => {}
            Ok(_) => return Ok(file),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(file),
            Err(error) => return Err(error),
        }
        // A relative target starts at the link's folder; an absolute one
        // replaces it.
        let target = std::fs::read_link(&file)?;
        file = match file.parent() {
            Some(folder) => folder.join(target),
            None => target,
        };
    }
    Err(std::io::Error::other(format!(
        "{} leads through more than {MAX_LINKS} symbolic links",
        path.display()
    )))
}

/// A name beside `path` that no other write uses at the same time:
/// `.<name>.<pid>.<n>.tmp`, hidden from a folder listing while it lives.
fn temporary_path(path: &std::path::Path) -> std::path::PathBuf {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    path.with_file_name(format!(".{name}.{}.{n}.tmp", std::process::id()))
}

/// Creates `dir` and any missing folders above it. For a private file they
/// are its owner's alone (0700 on Unix), as the file is: in a folder others
/// can list, they would see that it is there, and its name and size. Folders
/// already there keep their permissions.
pub fn create_dir(dir: &std::path::Path, access: Access) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    if access == Access::Private {
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    }
    #[cfg(not(unix))]
    let _ = access;
    builder.create(dir)
}

/// Opens the log at `path` with `options`, readable by its owner alone
/// (0600 on Unix). A log can hold what the user did and the names of their
/// files and server, and the folders above it may be readable by others. A
/// log an older version left readable is made private too, as far as the
/// system lets its owner change it: a log it cannot change is still
/// written.
pub fn open_log(
    path: &std::path::Path,
    options: &mut std::fs::OpenOptions,
) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
    let file = options.open(path)?;
    #[cfg(unix)]
    restrict(&file, path);
    Ok(file)
}

/// Makes the log at `path` readable by its owner alone (0600 on Unix), as
/// far as the system allows. A link there is left alone, as [`open_log`]
/// says.
pub fn make_log_private(path: &std::path::Path) {
    #[cfg(unix)]
    if std::fs::symlink_metadata(path).is_ok_and(|found| found.is_file())
        && let Ok(file) = std::fs::File::open(path)
    {
        restrict(&file, path);
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Makes `file`, open at `path`, readable by its owner alone, unless `path`
/// is something other than that file. A link may lead to a file shared with
/// others, or to a device, whose permissions are not the log's to change.
/// The change goes through the open file, never the path, so what was
/// checked is what changes, whatever lands at the path meanwhile.
#[cfg(unix)]
fn restrict(file: &std::fs::File, path: &std::path::Path) {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let the_same = match (file.metadata(), std::fs::symlink_metadata(path)) {
        (Ok(open), Ok(found)) => {
            found.is_file() && open.dev() == found.dev() && open.ino() == found.ino()
        }
        _ => false,
    };
    if the_same {
        let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
    }
}

/// A new file, never one already there, so the write cannot go through a
/// link someone left at the temporary name.
fn create_new(path: &std::path::Path, access: Access) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if access == Access::Private {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = access;
    options.open(path)
}

/// Makes the move itself durable: on Unix a rename lives in the folder,
/// which has to reach the disk too. Windows's write-through move covers it.
#[cfg(unix)]
fn sync_folder(folder: &std::path::Path) -> std::io::Result<()> {
    std::fs::File::open(folder)?.sync_all()
}

#[cfg(not(unix))]
fn sync_folder(_folder: &std::path::Path) -> std::io::Result<()> {
    Ok(())
}

/// The temporary files a replacement left in `dir`, which a finished or
/// failed one never does.
#[cfg(test)]
pub(crate) fn temporary_files(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name.ends_with(".tmp"))
                .collect()
        })
        .unwrap_or_default()
}

/// Moves `temporary` over `path` in one step.
#[cfg(not(windows))]
fn replace_file(temporary: &std::path::Path, path: &std::path::Path) -> std::io::Result<()> {
    std::fs::rename(temporary, path)
}

/// Moves `temporary` over `path` in one step, written through to the disk.
#[cfg(windows)]
fn replace_file(temporary: &std::path::Path, path: &std::path::Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };

    let temporary: Vec<u16> = temporary.as_os_str().encode_wide().chain(Some(0)).collect();
    let path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let moved = unsafe {
        MoveFileExW(
            temporary.as_ptr(),
            path.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if moved == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Colour is the app icon; white and black paint the menu-bar
    /// template's shape, keeping its transparency, so the gaps between the
    /// stripes stay holes.
    #[test]
    fn white_and_black_tray_icons_paint_the_template_shape() {
        use crate::settings::TrayIcon;
        assert_eq!(tray_icon_rgba(TrayIcon::Colour, 32), app_icon_rgba(32));
        let template = tray_template_rgba(32);
        for (choice, rgb) in [(TrayIcon::White, [255; 3]), (TrayIcon::Black, [0; 3])] {
            let painted = tray_icon_rgba(choice, 32);
            let (pixels, _) = painted.as_chunks::<4>();
            let (shape, _) = template.as_chunks::<4>();
            for (pixel, outline) in pixels.iter().zip(shape) {
                assert_eq!(pixel[..3], rgb);
                assert_eq!(pixel[3], outline[3], "the shape stays");
            }
        }
        let alpha = |rgba: &[u8], x: usize, y: usize| rgba[(y * 32 + x) * 4 + 3];
        let white = tray_icon_rgba(TrayIcon::White, 32);
        assert_eq!(alpha(&white, 20, 3), 255, "the top stripe");
        assert_eq!(alpha(&white, 28, 10), 0, "beside the short second stripe");
    }

    /// The window icon is the packaged drawing: the dark square with its
    /// rounded corners cut away.
    #[test]
    fn app_icon_draws_the_packaged_square() {
        let rgba = app_icon_rgba(64);
        let pixel = |x: usize, y: usize| &rgba[(y * 64 + x) * 4..][..4];
        assert_eq!(pixel(0, 0)[3], 0, "a rounded corner");
        assert_eq!(pixel(32, 60), [0x12, 0x12, 0x12, 255], "the background");
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "fastsonic-write-{name}-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ))
    }

    #[test]
    fn a_file_is_written_and_then_replaced_whole() {
        let dir = scratch("whole");
        let path = dir.join("nested/settings.json");
        write_file(&path, "first").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "first");
        write_file(&path, "second, longer").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "second, longer");
        write_file(&path, "3").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "3", "no tail left");
        assert!(temporary_files(path.parent().unwrap()).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_write_keeps_the_old_contents_and_leaves_nothing_behind() {
        let dir = scratch("failed");
        let path = dir.join("session.json");
        write_file(&path, "kept").unwrap();
        let failed = write_with(&path, Access::Default, |file| {
            std::io::Write::write_all(file, b"half")?;
            Err(std::io::Error::other("the encoder gave up"))
        });
        assert_eq!(failed.unwrap_err().to_string(), "the encoder gave up");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "kept");
        assert!(temporary_files(&dir).is_empty());

        // A folder where the file should be cannot be replaced.
        let blocked = dir.join("blocked.json");
        std::fs::create_dir_all(blocked.join("inside")).unwrap();
        assert!(write_file(&blocked, "new").is_err());
        assert!(temporary_files(&dir).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn writes_at_the_same_time_never_share_a_temporary_file() {
        let path = std::path::Path::new("/x/settings.json");
        let (a, b) = (temporary_path(path), temporary_path(path));
        assert_ne!(a, b);
        let name = a.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with(".settings.json.") && name.ends_with(".tmp"));
        assert_eq!(a.parent(), path.parent(), "beside the file, on its disk");
        assert_eq!(
            temporary_path(std::path::Path::new("x")).parent(),
            Some(std::path::Path::new("")),
            "a bare name is written in the current folder"
        );
    }

    /// A durable write on the UI thread fails tests, so a save that would
    /// freeze the window cannot come back unnoticed.
    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "UI thread")]
    fn the_ui_thread_cannot_wait_for_the_disk() {
        mark_ui_thread();
        let _ = write_file(&scratch("ui-thread").join("settings.json"), "{}");
    }

    /// A release build logs the mistake but still writes, rather than lose
    /// what was saved.
    #[cfg(not(debug_assertions))]
    #[test]
    fn a_release_build_still_writes_on_the_ui_thread() {
        mark_ui_thread();
        let dir = scratch("ui-thread");
        let path = dir.join("settings.json");
        write_file(&path, "{}").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_private_file_is_readable_by_its_owner_alone() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("private");
        let path = dir.join("credentials.json");
        // Over a file others could read, as an older version wrote it.
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, "old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_private(&path, "secret").unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "secret");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A dotfiles manager's link stays, and the file in its repository is
    /// the one that changes.
    #[cfg(unix)]
    #[test]
    fn a_link_stays_and_the_file_it_leads_to_is_replaced() {
        let dir = scratch("link");
        let kept = dir.join("dotfiles/settings.json");
        std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
        std::fs::write(&kept, "old").unwrap();
        let config = dir.join("config");
        std::fs::create_dir(&config).unwrap();
        let link = config.join("settings.json");
        std::os::unix::fs::symlink("../dotfiles/settings.json", &link).unwrap();

        write_file(&link, "new").unwrap();

        let still_a_link = link.symlink_metadata().unwrap().file_type().is_symlink();
        let contents = std::fs::read_to_string(&kept).unwrap();
        let left = (
            temporary_files(&config),
            temporary_files(kept.parent().unwrap()),
        );
        std::fs::remove_dir_all(dir).unwrap();
        assert!(still_a_link);
        assert_eq!(contents, "new");
        assert_eq!(left, (Vec::new(), Vec::new()));
    }

    #[cfg(unix)]
    #[test]
    fn a_chain_of_links_is_followed_to_its_file() {
        let dir = scratch("link-chain");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("file");
        let middle = dir.join("middle");
        let first = dir.join("first");
        std::os::unix::fs::symlink(&file, &middle).unwrap();
        std::os::unix::fs::symlink("middle", &first).unwrap();

        write_file(&first, "through two links").unwrap();

        let links =
            [&first, &middle].map(|link| link.symlink_metadata().unwrap().file_type().is_symlink());
        let contents = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(links, [true, true]);
        assert_eq!(contents, "through two links");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_that_leads_back_to_itself_writes_nothing() {
        let dir = scratch("link-loop");
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a"), dir.join("b"));
        std::os::unix::fs::symlink(&b, &a).unwrap();
        std::os::unix::fs::symlink(&a, &b).unwrap();

        let error = write_file(&a, "lost").unwrap_err();

        let still_a_link = a.symlink_metadata().unwrap().file_type().is_symlink();
        let left = temporary_files(&dir);
        std::fs::remove_dir_all(dir).unwrap();
        assert!(error.to_string().contains("symbolic links"), "{error}");
        assert!(still_a_link);
        assert!(left.is_empty());
    }

    #[test]
    fn a_path_that_is_not_a_link_is_written_where_it_is() {
        let dir = scratch("no-link");
        let path = dir.join("missing/settings.json");
        assert_eq!(follow_links(&path).unwrap(), path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{}").unwrap();
        let found = follow_links(&path).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(found, path);
    }

    #[cfg(unix)]
    fn mode(path: &std::path::Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[cfg(unix)]
    #[test]
    fn the_folders_made_for_a_private_file_are_its_owners_alone() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("private-folders");
        let shared = dir.join("shared");
        std::fs::create_dir_all(&shared).unwrap();
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o755)).unwrap();
        write_private(&shared.join("state/app/credentials.json"), "secret").unwrap();
        write_file(&shared.join("config/settings.json"), "{}").unwrap();
        let modes = (
            mode(&shared.join("state")),
            mode(&shared.join("state/app")),
            mode(&shared),
            mode(&shared.join("config")) & 0o077 != 0,
        );
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(modes, (0o700, 0o700, 0o755, true));
    }

    #[cfg(unix)]
    #[test]
    fn a_log_others_could_read_is_made_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("log-mode");
        std::fs::create_dir_all(&dir).unwrap();
        let old = dir.join("old.log");
        std::fs::write(&old, "last run\n").unwrap();
        std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o644)).unwrap();
        make_log_private(&old);
        let fresh = dir.join("fresh.log");
        std::fs::write(&fresh, "").unwrap();
        std::fs::set_permissions(&fresh, std::fs::Permissions::from_mode(0o644)).unwrap();
        open_log(&fresh, std::fs::OpenOptions::new().append(true)).unwrap();
        let new = dir.join("new.log");
        open_log(&new, std::fs::OpenOptions::new().write(true).create(true)).unwrap();
        let modes = (mode(&old), mode(&fresh), mode(&new));
        let kept = std::fs::read_to_string(&old).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(modes, (0o600, 0o600, 0o600));
        assert_eq!(kept, "last run\n");
    }

    /// A link may lead to a file shared with others, or to a device.
    #[cfg(unix)]
    #[test]
    fn a_linked_log_keeps_its_targets_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("log-link");
        std::fs::create_dir_all(&dir).unwrap();
        let shared = dir.join("shared.log");
        std::fs::write(&shared, "").unwrap();
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o644)).unwrap();
        let path = dir.join("fastsonic.log");
        std::os::unix::fs::symlink(&shared, &path).unwrap();
        let opened = open_log(&path, std::fs::OpenOptions::new().create(true).append(true));
        make_log_private(&path);
        let shared_mode = mode(&shared);
        std::fs::remove_dir_all(dir).unwrap();
        opened.unwrap();
        assert_eq!(shared_mode, 0o644);
    }

    #[test]
    fn durations() {
        assert_eq!(format_duration_ms(225_000), "3:45");
        assert_eq!(format_duration_ms(3_723_000), "1:02:03");
        assert_eq!(format_total_ms(7_980_000), "2 hr 13 min");
        assert_eq!(format_total_ms(2_712_000), "45 min 12 sec");
    }

    #[test]
    fn counts_and_dates() {
        assert_eq!(format_count(1_234_567), "1,234,567");
        assert_eq!(format_count(12), "12");
        assert_eq!(format_date("2024-01-05T10:00:00Z"), "Jan 5, 2024");
        assert_eq!(format_date("2024-03"), "Mar 2024");
        assert_eq!(format_date("2024"), "2024");
    }

    #[test]
    fn recent_dates_are_relative_for_the_first_month() {
        let now: jiff::Timestamp = "2026-08-31T12:00:00Z".parse().unwrap();
        assert_eq!(
            format_relative_date("2026-08-31T11:59:30Z", now),
            "30 seconds ago"
        );
        assert_eq!(
            format_relative_date("2026-08-31T11:59:00Z", now),
            "1 minute ago"
        );
        assert_eq!(
            format_relative_date("2026-08-31T11:00:00Z", now),
            "1 hour ago"
        );
        assert_eq!(
            format_relative_date("2026-08-30T12:00:00Z", now),
            "1 day ago"
        );
        assert_eq!(
            format_relative_date("2026-08-17T12:00:00Z", now),
            "2 weeks ago"
        );
        assert_eq!(
            format_relative_date("2026-08-01T12:00:00Z", now),
            "Aug 1, 2026"
        );
    }

    #[test]
    fn a_relative_date_waits_for_its_next_words() {
        use std::time::Duration;
        const HOUR: u64 = 60 * 60;
        const DAY: u64 = 24 * HOUR;
        let now: jiff::Timestamp = "2026-08-31T12:00:00Z".parse().unwrap();
        for (iso, expected) in [
            // 30 seconds ago, then 31.
            ("2026-08-31T11:59:30Z", 1),
            // 9 minutes 45 seconds: "10 minutes ago" in 15 s.
            ("2026-08-31T11:50:15Z", 15),
            // 2 hours ago, then 3.
            ("2026-08-31T10:00:00Z", HOUR),
            // 2 days ago, then 3.
            ("2026-08-29T12:00:00Z", DAY),
            // 14 days: "3 weeks ago" in 7 more.
            ("2026-08-17T12:00:00Z", 7 * DAY),
            // 28 days: a plain date after 30, not after 5 weeks.
            ("2026-08-03T12:00:00Z", 2 * DAY),
        ] {
            let wait = relative_date_refresh_after(iso, now).expect("a relative date");
            assert_eq!(wait, Duration::from_secs(expected), "for {iso}");
            let later = now + jiff::SignedDuration::try_from(wait).unwrap();
            assert_ne!(
                format_relative_date(iso, now),
                format_relative_date(iso, later),
                "{iso} reads differently after {wait:?}"
            );
        }
        for iso in [
            "2026-08-01T12:00:00Z",
            "2026-09-01T12:00:00Z",
            "2026-08-31",
            "not-a-date",
        ] {
            assert_eq!(relative_date_refresh_after(iso, now), None, "for {iso}");
        }
    }

    #[test]
    fn relative_dates_fall_back_for_future_and_invalid_timestamps() {
        let now: jiff::Timestamp = "2026-08-31T12:00:00Z".parse().unwrap();
        assert_eq!(
            format_relative_date("2026-09-01T12:00:00Z", now),
            "Sep 1, 2026"
        );
        assert_eq!(format_relative_date("not-a-date", now), "not-a-date");
    }

    #[test]
    fn uris() {
        assert_eq!(uri_id("sonic:track:abc"), Some("abc"));
        assert_eq!(uri_kind("sonic:playlist:x"), Some("playlist"));
    }

    #[test]
    fn html_is_stripped() {
        assert_eq!(
            strip_html("Hi <a href=\"x\">there</a> &amp; you"),
            "Hi there & you"
        );
        assert_eq!(strip_html("ONE&#x2F;TWO&#x2F;THREE"), "ONE/TWO/THREE");
    }

    #[test]
    fn html_links_keep_where_each_link_points() {
        let html = "Mood: <a href=https://example.com/chill>Chill &amp; Co</a>, more at \
                    <a href=\"https://example.com/?a=1&amp;b=2\">example</a>. <b>Enjoy</b>";
        let (text, links) = html_links(html);
        assert_eq!(text, strip_html(html));
        assert_eq!(text, "Mood: Chill & Co, more at example. Enjoy");
        let found: Vec<_> = links
            .iter()
            .map(|(range, href)| (&text[range.clone()], href.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                ("Chill & Co", "https://example.com/chill"),
                ("example", "https://example.com/?a=1&b=2"),
            ]
        );
        // An anchor without a target, or never closed, is plain text.
        assert!(html_links("<a name=x>x</a> <a href='y'>y").1.is_empty());
        // Only a web address opens; other schemes stay plain text.
        assert!(html_links("<a href=ftp://x.example>x</a>").1.is_empty());
        // Only the attribute named href counts, spaced or not.
        let spoofed = "<a data-href=\"https://spoof.example\" title='href=x' \
                       HREF = \"https://example.com\">x</a>";
        assert_eq!(
            html_links(spoofed).1,
            [(0..1, "https://example.com".to_string())]
        );
    }

    #[test]
    fn bare_addresses_in_a_comment_are_links() {
        let comment = "Liner notes at https://example.com/notes. Mirror \
                       (http://example.org/a_(b)), not xhttps://no or https://";
        let (text, links) = html_links(comment);
        assert_eq!(text, comment);
        let found: Vec<_> = links
            .iter()
            .map(|(range, href)| (&text[range.clone()], href.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                ("https://example.com/notes", "https://example.com/notes"),
                ("http://example.org/a_(b)", "http://example.org/a_(b)"),
            ]
        );
        // An address an anchor already links is not taken twice.
        let anchored = "<a href=https://a.example>https://a.example</a>";
        assert_eq!(html_links(anchored).1.len(), 1);
    }
}
