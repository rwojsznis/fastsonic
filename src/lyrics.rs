//! Lyrics for the playing track, from the music server or LRCLIB.
//!
//! [LRCLIB](https://lrclib.net) provides plain and LRC-synced lyrics without an
//! account or key. Fastsonic tries the server's lyrics first when the
//! playback session is signed in, then LRCLIB.
//!
//! Matching starts with an exact lookup, then ranks search results. Track
//! length is the strongest signal for distinguishing versions with the same
//! title.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};

const API: &str = "https://lrclib.net/api";
/// Lyrics do not change; a cached answer is good for this long.
const CACHE_LIFETIME: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// A cached "none" is good for this long. The server's changes as the
/// library gains lyrics, and LRCLIB's as people upload new songs.
const NONE_LIFETIME: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// A candidate this far from the playing track's length is another
/// recording, however well the names match.
const MAX_DRIFT_SECS: f64 = 30.0;
/// LRCLIB answers about one request a second and says how long to wait.
/// A search right after a missed exact lookup often lands in that second.
const RATE_LIMIT_RETRIES: u32 = 3;
const SERVICE_RETRIES: u32 = 1;
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(20);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// Any longer and the song may have moved on; the error shows instead,
/// and a click on it asks again.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(5);

/// Track metadata used for lyrics lookup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    pub artist: String,
    pub title: String,
    pub album: String,
    pub duration_ms: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    /// When the line starts; `None` in lyrics that carry no timing.
    pub at_ms: Option<u32>,
    pub text: String,
    /// When each of the line's words starts, in order. Empty when the lyrics
    /// time whole lines only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<Word>,
}

/// A word of a line that the lyrics time on its own.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Word {
    pub at_ms: u32,
    /// Where the word starts in its line's `text`, in bytes.
    pub start: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lyrics {
    pub lines: Vec<Line>,
    /// Every line has a time, so the panel can follow the song.
    pub synced: bool,
    /// The database knows there are no words.
    pub instrumental: bool,
}

impl Line {
    /// A line of lyrics that carry no timing.
    fn untimed(text: String) -> Self {
        Self {
            text,
            ..Self::default()
        }
    }

    /// A line sung from `at` milliseconds in, with `words` timed as they are
    /// where the line starts at `timed_from`: they move with the line. A time
    /// too early or too late for a `u32` becomes its nearest.
    fn sung(at: f64, timed_from: f64, text: &str, words: &[Word]) -> Self {
        let at_ms = at as u32;
        let mut words: Vec<Word> = words
            .iter()
            .map(|word| Word {
                at_ms: (f64::from(word.at_ms) - timed_from + at) as u32,
                start: word.start,
            })
            .collect();
        // Words before the first stamp are sung with the line.
        if words.first().is_some_and(|word| word.start > 0) {
            words.insert(0, Word { at_ms, start: 0 });
        }
        // A timed line with no words is the band playing on, which the views
        // draw as a note, and there is nothing in it to time.
        if text.is_empty() {
            words.clear();
        }
        Self {
            at_ms: Some(at_ms),
            text: text.to_owned(),
            words,
        }
    }

    /// Where the word at `index` ends: the next word's start, so the last
    /// word runs to the end of the line.
    pub fn word_end(&self, index: usize) -> usize {
        self.words
            .get(index + 1)
            .map_or(self.text.len(), |word| word.start)
    }
}

/// Of the starts of a line sung more than once, the one its words are timed
/// for: the closest to the first of them.
fn nearest_start(starts: impl Iterator<Item = f64>, words: &[Word]) -> Option<f64> {
    let first = f64::from(words.first()?.at_ms);
    starts.min_by(|a, b| (a - first).abs().total_cmp(&(b - first).abs()))
}

impl Lyrics {
    /// The line being sung at `position_ms`, or `None` before the first one
    /// starts and for lyrics without timing.
    pub fn active_line(&self, position_ms: u32) -> Option<usize> {
        if !self.synced {
            return None;
        }
        let started = self
            .lines
            .partition_point(|line| line.at_ms.is_some_and(|at| at <= position_ms));
        started.checked_sub(1)
    }
}

/// The server's own words, from `getLyricsBySongId`.
///
/// This replaces the former transcription source and is better than what it
/// replaces: `start` is already in milliseconds, per line, and the server
/// says outright whether the set is synced. A positive `offset` makes every
/// line start that much sooner, the way an `.lrc` file's `[offset:]` tag
/// does.
///
/// The words are timed beside the lines, under `songLyrics` v2, or by the
/// stamps an `.lrc` file puts before each word where the server does not know
/// them: Navidrome 0.58 leaves those in the line's `value`, and lists a line
/// sung more than once at each of its starts, with the same stamps in it.
///
/// A song may carry several sets — translations and pronunciations under
/// `songLyrics` v2 — so the main set in the first language is the one taken;
/// choosing between languages is an interface question nobody has asked yet.
pub fn from_subsonic(list: &crate::api::subsonic::LyricsList) -> Option<Lyrics> {
    let set = list
        .structured_lyrics
        .iter()
        .find(|set| set.kind.as_deref().unwrap_or("main") == "main")
        .or_else(|| list.structured_lyrics.first())?;
    let lines: Vec<_> = set
        .line
        .iter()
        .enumerate()
        .map(|(index, line)| {
            let (text, mut words) = words_without_stamps(line.value.trim_start());
            if words.is_empty() {
                words = cued_words(&set.cue_line, index, &text).unwrap_or_default();
            }
            (line, (text, words))
        })
        .filter(|(_, (text, _))| !text.is_empty() && text != "\u{266a}")
        .collect();
    if lines.is_empty() {
        return None;
    }
    let synced = set.synced && lines.iter().all(|(line, _)| line.start.is_some());
    let offset = set.offset.unwrap_or_default();
    let lines = lines
        .into_iter()
        .map(|(line, (text, words))| {
            let Some(start) = line.start.filter(|_| synced) else {
                return Line::untimed(text);
            };
            let copies = set.line.iter().filter(|copy| copy.value == line.value);
            let starts = copies.filter_map(|copy| copy.start);
            let timed_from = nearest_start(starts, &words).unwrap_or(start);
            Line::sung(start - offset, timed_from, &text, &words)
        })
        .collect();
    Some(Lyrics {
        lines,
        synced,
        instrumental: false,
    })
}

/// The words of the line at `index` as the server's cues time them. Where
/// several voices share the line they are the lead's, who comes first. `None`
/// when the cues do not fit `text`, whatever a server got wrong: each has to
/// start a character of it, none before the one it follows.
fn cued_words(
    lines: &[crate::api::subsonic::types::CueLine],
    index: usize,
    text: &str,
) -> Option<Vec<Word>> {
    let line = lines
        .iter()
        .find(|line| usize::try_from(line.index) == Ok(index))?;
    let sung = line.value.trim_start();
    let cut = line.value.len() - sung.len();
    let from = text.find(sung.trim_end())?;
    let mut words: Vec<Word> = Vec::with_capacity(line.cue.len());
    for cue in &line.cue {
        let start = usize::try_from(cue.byte_start).ok()?.saturating_sub(cut);
        let start = from.checked_add(start)?;
        let after = words.last().is_none_or(|word| word.start <= start);
        if !after || !text.is_char_boundary(start) {
            return None;
        }
        words.push(Word {
            at_ms: cue.start as u32,
            start,
        });
    }
    Some(words)
}

/// The cached answer at `path`, while it is fresh.
pub fn cached(path: &Path) -> Option<Option<Lyrics>> {
    read_cache(&path.to_path_buf())
}

/// Remember an answer at `path`, `None` included.
pub fn store(path: &Path, found: &Option<Lyrics>) {
    write_cache(path, found);
}

/// A previously found transcription still helps during an outage. An old
/// negative answer must never turn a failed request into "no lyrics".
pub fn previously_found(path: &Path) -> Option<Lyrics> {
    let mut lyrics = read_cache_contents(path)?.found?;
    // Before version 2 the stamps of a line's words were kept as its text.
    for line in lyrics.lines.iter_mut().filter(|line| line.words.is_empty()) {
        line.text = words_without_stamps(&line.text).0;
    }
    Some(lyrics)
}

/// Fetches lyrics for `query`, using the disk cache when available.
pub async fn fetch(
    http: &reqwest::Client,
    cache_dir: &Path,
    query: &Query,
) -> Result<Option<Lyrics>> {
    fetch_from(http, API, cache_dir, query).await
}

async fn fetch_from(
    http: &reqwest::Client,
    api: &str,
    cache_dir: &Path,
    query: &Query,
) -> Result<Option<Lyrics>> {
    let cache_path = cache_dir.join(format!("{}.json", cache_key(query)));
    if let Some(cached) = read_cache(&cache_path) {
        return Ok(cached);
    }
    let result = tokio::time::timeout(LOOKUP_TIMEOUT, lookup(http, api, query))
        .await
        .context("lyrics service did not respond in time")
        .and_then(|result| result);
    let found = match result {
        Ok(found) => found,
        Err(error) => return previously_found(&cache_path).map(Some).ok_or(error),
    };
    write_cache(&cache_path, &found);
    Ok(found)
}

async fn lookup(http: &reqwest::Client, api: &str, query: &Query) -> Result<Option<Lyrics>> {
    let title = clean_title(&query.title);
    let artist = clean_artist(&query.artist);
    if title.is_empty() || artist.is_empty() {
        return Ok(None);
    }
    let duration = (query.duration_ms / 1000).to_string();
    let mut exact = vec![
        ("artist_name", artist.as_str()),
        ("track_name", title.as_str()),
    ];
    if !query.album.trim().is_empty() {
        exact.push(("album_name", query.album.trim()));
    }
    if query.duration_ms > 0 {
        exact.push(("duration", duration.as_str()));
    }
    let exact_error = match get_from::<Record>(http, api, "/get", &exact).await {
        Ok(Some(record)) => {
            if let Some(lyrics) = record.lyrics() {
                return Ok(Some(lyrics));
            }
            None
        }
        Ok(None) => None,
        Err(error) => {
            // LRCLIB's exact lookup and search can fail independently. A
            // transient exact failure is not proof that search has no lyrics.
            let Some(wait) = search_after(&error) else {
                return Err(error);
            };
            tokio::time::sleep(wait).await;
            Some(error)
        }
    };
    let candidates = get_from::<Vec<Record>>(
        http,
        api,
        "/search",
        &[
            ("artist_name", artist.as_str()),
            ("track_name", title.as_str()),
        ],
    )
    .await?
    .unwrap_or_default();
    let found = pick(candidates, query).and_then(|record| record.lyrics());
    match (found, exact_error) {
        (None, Some(error)) => Err(error),
        (found, _) => Ok(found),
    }
}

#[derive(Debug)]
struct RequestFailure {
    status: reqwest::StatusCode,
    wait: Duration,
}

impl std::fmt::Display for RequestFailure {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "LRCLIB answered {}", self.status)
    }
}

impl std::error::Error for RequestFailure {}

fn service_busy(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 502..=504)
}

fn search_after(error: &anyhow::Error) -> Option<Duration> {
    if let Some(failure) = error.downcast_ref::<RequestFailure>() {
        return (service_busy(failure.status) && failure.wait <= MAX_RETRY_AFTER)
            .then_some(failure.wait);
    }
    error
        .downcast_ref::<reqwest::Error>()
        .filter(|error| error.is_connect() || error.is_timeout())
        .map(|_| Duration::from_secs(1))
}

fn retry_after(headers: &reqwest::header::HeaderMap) -> Duration {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .map_or(Duration::from_secs(1), |value| {
            value
                .to_str()
                .ok()
                .and_then(|value| value.parse::<u64>().ok())
                .map_or(Duration::MAX, Duration::from_secs)
        })
}

/// One LRCLIB request. A 404 is "nobody has transcribed this" and a 400 is
/// "that is not a question I can answer"; neither is a fault worth showing.
/// Retry short overloads, but stop when the requested wait exceeds our
/// budget. Never shorten Retry-After, including an unparsed HTTP date.
async fn get_from<T: DeserializeOwned>(
    http: &reqwest::Client,
    api: &str,
    path: &str,
    params: &[(&str, &str)],
) -> Result<Option<T>> {
    let mut attempt = 0;
    let response = loop {
        let response = http
            .get(format!("{api}{path}"))
            .query(params)
            .header("Accept", "application/json")
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await
            .map_err(reqwest::Error::without_url)
            .context("cannot reach LRCLIB")?;
        let retries = if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
            RATE_LIMIT_RETRIES
        } else if service_busy(response.status()) {
            SERVICE_RETRIES
        } else {
            0
        };
        let wait = retry_after(response.headers());
        if attempt >= retries || wait > MAX_RETRY_AFTER {
            break response;
        }
        attempt += 1;
        tokio::time::sleep(wait).await;
    };
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND || status == reqwest::StatusCode::BAD_REQUEST {
        return Ok(None);
    }
    if !status.is_success() {
        return Err(RequestFailure {
            status,
            wait: retry_after(response.headers()),
        }
        .into());
    }
    Ok(Some(
        response
            .json()
            .await
            .context("unexpected answer from LRCLIB")?,
    ))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Record {
    track_name: String,
    artist_name: String,
    duration: Option<f64>,
    instrumental: bool,
    synced_lyrics: Option<String>,
    plain_lyrics: Option<String>,
}

impl Record {
    fn synced(&self) -> Option<&str> {
        self.synced_lyrics
            .as_deref()
            .filter(|text| !text.trim().is_empty())
    }

    fn plain(&self) -> Option<&str> {
        self.plain_lyrics
            .as_deref()
            .filter(|text| !text.trim().is_empty())
    }

    fn lyrics(&self) -> Option<Lyrics> {
        if self.instrumental {
            return Some(Lyrics {
                instrumental: true,
                ..Lyrics::default()
            });
        }
        if let Some(synced) = self.synced() {
            let lines = parse_lrc(synced);
            if !lines.is_empty() {
                return Some(Lyrics {
                    lines,
                    synced: true,
                    instrumental: false,
                });
            }
        }
        let plain = self.plain()?;
        Some(Lyrics {
            lines: plain
                .lines()
                .map(|line| Line::untimed(words_without_stamps(line).0))
                .collect(),
            synced: false,
            instrumental: false,
        })
    }
}

/// How well a search result fits what is playing; `None` rules it out.
fn score(record: &Record, query: &Query) -> Option<i64> {
    if !loose_match(&record.track_name, &clean_title(&query.title)) {
        return None;
    }
    let mut score = 0;
    if loose_match(&record.artist_name, &clean_artist(&query.artist)) {
        score += 1000;
    }
    if query.duration_ms > 0
        && let Some(duration) = record.duration.filter(|duration| *duration > 0.0)
    {
        let drift = (duration - f64::from(query.duration_ms) / 1000.0).abs();
        if drift > MAX_DRIFT_SECS {
            return None;
        }
        score += ((MAX_DRIFT_SECS - drift) * 10.0) as i64;
    }
    // Timing is the point, so a synced upload wins a tie.
    if record.synced().is_some() {
        score += 200;
    } else if record.plain().is_some() {
        score += 50;
    }
    Some(score)
}

fn pick(records: Vec<Record>, query: &Query) -> Option<Record> {
    let mut best: Option<(i64, Record)> = None;
    for record in records {
        let Some(score) = score(&record, query) else {
            continue;
        };
        if best.as_ref().is_none_or(|(held, _)| score > *held) {
            best = Some((score, record));
        }
    }
    best.map(|(_, record)| record)
}

// ---- names ----------------------------------------------------------------

/// Words a title carries in brackets that a lyrics database does not.
const BRACKET_NOISE: &[&str] = &[
    "remaster",
    "remastered",
    "remix",
    "live",
    "acoustic",
    "version",
    "edit",
    "mix",
    "mono",
    "stereo",
    "deluxe",
    "bonus",
    "expanded",
    "explicit",
    "anniversary",
    "feat",
    "featuring",
    "with",
];

/// What a " - " suffix says when it is not part of the title.
const SUFFIX_NOISE: &[&str] = &[
    "remaster",
    "remastered",
    "radio edit",
    "single version",
    "album version",
    "live",
    "mono",
    "stereo",
    "rerecorded",
    "re-recorded",
];

/// Invisible characters that carry no meaning: a zero-width space, the word
/// joiner and the invisible operators, and a byte order mark. Not the
/// zero-width joiner or non-joiner, which hold emoji sequences and Indic
/// and Persian words together.
fn is_disposable(c: char) -> bool {
    matches!(c, '\u{200b}' | '\u{2060}'..='\u{2064}' | '\u{feff}')
}

/// Whether `text` contains `phrase` as whole words, case-insensitively.
fn has_phrase(text: &str, phrase: &str) -> bool {
    let words: Vec<String> = text
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '-')
        .filter(|word| !word.is_empty())
        .map(|word| word.trim_matches('-').to_string())
        .collect();
    let wanted: Vec<&str> = phrase.split(' ').collect();
    words
        .windows(wanted.len())
        .any(|window| window.iter().zip(&wanted).all(|(a, b)| a == b))
}

/// Strips what a player adds to a title and a database leaves out:
/// "(Remastered 2011)", " - Live at Wembley", "feat. Someone".
pub fn clean_title(title: &str) -> String {
    let original: String = title.chars().filter(|c| !is_disposable(*c)).collect();
    let mut cleaned = String::with_capacity(original.len());
    let mut rest = original.as_str();
    while let Some(open) = rest.find(['(', '[']) {
        let closer = if rest[open..].starts_with('(') {
            ')'
        } else {
            ']'
        };
        let Some(close) = rest[open..].find(closer) else {
            break;
        };
        let inner = &rest[open + 1..open + close];
        let noisy = BRACKET_NOISE.iter().any(|word| has_phrase(inner, word));
        if noisy {
            cleaned.push_str(rest[..open].trim_end());
        } else {
            cleaned.push_str(&rest[..open + close + 1]);
        }
        rest = &rest[open + close + 1..];
    }
    cleaned.push_str(rest);
    let mut cleaned = cleaned.trim().to_string();
    // " - Remastered 2009" and friends, from the first dash whose tail is
    // noise; a dash inside a real title stays.
    let mut cut = None;
    for (index, _) in cleaned.match_indices(" - ") {
        let tail = &cleaned[index + 3..];
        if SUFFIX_NOISE.iter().any(|phrase| has_phrase(tail, phrase))
            || tail
                .split_whitespace()
                .next()
                .is_some_and(|word| word.len() == 4 && word.chars().all(|c| c.is_ascii_digit()))
                && has_phrase(tail, "version")
        {
            cut = Some(index);
            break;
        }
    }
    if let Some(index) = cut {
        cleaned.truncate(index);
    }
    let cleaned = strip_featuring(cleaned.trim());
    if cleaned.is_empty() {
        original.trim().to_string()
    } else {
        cleaned
    }
}

/// Everything from a standalone "feat", "ft", or "featuring" on.
fn strip_featuring(text: &str) -> String {
    // The marker is looked for in a lower-cased copy and the cut is made in
    // `text`, and lower casing does not preserve length: Turkish 'İ' becomes
    // two characters and one byte longer, capital sharp s one byte shorter.
    // An offset measured in the copy therefore means somewhere else in the
    // title -- letters kept that should have gone, or, when it lands inside a
    // character, a panic. `starts` carries every offset in the copy back to
    // the same place in `text`, so no offset is ever used in the string it
    // was not measured in.
    let mut lower = String::with_capacity(text.len());
    let mut starts: Vec<usize> = Vec::with_capacity(text.len() + 1);
    for (at, character) in text.char_indices() {
        for lowered in character.to_lowercase() {
            for _ in 0..lowered.len_utf8() {
                starts.push(at);
            }
            lower.push(lowered);
        }
    }
    starts.push(text.len());
    let mut cut = None;
    for marker in ["featuring", "feat", "ft"] {
        let mut from = 0;
        while let Some(found) = lower[from..].find(marker) {
            let start = from + found;
            let end = start + marker.len();
            let before = lower[..start]
                .trim_end()
                .trim_end_matches(['-', '('])
                .trim_end();
            let preceded = before.len() < start && !before.is_empty();
            let followed = lower[end..]
                .strip_prefix('.')
                .unwrap_or(&lower[end..])
                .starts_with(' ');
            if preceded && followed {
                let at = before.len();
                cut = Some(cut.map_or(at, |held: usize| held.min(at)));
                break;
            }
            from = end;
        }
    }
    match cut {
        Some(at) => text[..starts[at]].trim().to_string(),
        None => text.trim().to_string(),
    }
}

/// Players report collaborations in ways a database does not file them, and
/// LRCLIB itself sometimes stores "TOOL;Tool" for one artist.
pub fn clean_artist(artist: &str) -> String {
    let original: String = artist.chars().filter(|c| !is_disposable(*c)).collect();
    let cleaned = strip_featuring(&original);
    let cleaned = cleaned.split(';').next().unwrap_or_default().trim();
    if cleaned.is_empty() {
        original.trim().to_string()
    } else {
        cleaned.to_string()
    }
}

/// Lowercase, accents folded, punctuation gone, one space between words.
fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        let folded = fold(c);
        if folded == '\'' || folded == '’' || folded == '`' {
            continue;
        }
        if folded == '&' {
            for word in [' ', 'a', 'n', 'd', ' '] {
                push_normalized(&mut out, &mut space, word);
            }
            continue;
        }
        push_normalized(&mut out, &mut space, folded);
    }
    out.trim().to_string()
}

fn push_normalized(out: &mut String, space: &mut bool, c: char) {
    if c.is_alphanumeric() {
        out.extend(c.to_lowercase());
        *space = false;
    } else if !*space {
        out.push(' ');
        *space = true;
    }
}

/// The plain letter behind the accents titles carry, in the Latin, Greek and
/// Cyrillic alphabets.
pub(crate) fn fold(c: char) -> char {
    match c {
        'À'..='Å' | 'à'..='å' | 'Ā'..='ą' | 'Ǎ' | 'ǎ' | 'Ạ'..='ặ' => 'a',
        'Ç' | 'ç' | 'Ć'..='č' => 'c',
        'Ď'..='đ' => 'd',
        'È'..='Ë' | 'è'..='ë' | 'Ē'..='ě' | 'Ẹ'..='ệ' => 'e',
        'Ĝ'..='ģ' => 'g',
        'Ĥ'..='ħ' => 'h',
        'Ì'..='Ï' | 'ì'..='ï' | 'Ĩ'..='ı' | 'Ǐ' | 'ǐ' | 'Ỉ'..='ị' => 'i',
        'Ĵ' | 'ĵ' => 'j',
        'Ķ' | 'ķ' => 'k',
        'Ĺ'..='ł' => 'l',
        'Ñ' | 'ñ' | 'Ń'..='ň' => 'n',
        'Ò'..='Ö' | 'Ø' | 'ò'..='ö' | 'ø' | 'Ō'..='ő' => 'o',
        'Ơ' | 'ơ' | 'Ǒ' | 'ǒ' | 'Ọ'..='ợ' => 'o',
        'Ŕ'..='ř' => 'r',
        'ß' | 'Ś'..='š' | 'Ș' | 'ș' => 's',
        'Ţ'..='ŧ' | 'Ț' | 'ț' => 't',
        'Ù'..='Ü' | 'ù'..='ü' | 'Ũ'..='ų' | 'Ư' | 'ư' | 'Ǔ'..='ǜ' | 'Ụ'..='ự' => 'u',
        'Ŵ' | 'ŵ' => 'w',
        'Ý' | 'ý' | 'ÿ' | 'Ŷ'..='Ÿ' | 'Ỳ'..='ỹ' => 'y',
        'Ź'..='ž' => 'z',
        'Ά' | 'ά' => 'α',
        'Έ' | 'έ' => 'ε',
        'Ή' | 'ή' => 'η',
        'Ί' | 'ΐ' | 'Ϊ' | 'ί' | 'ϊ' => 'ι',
        'Ό' | 'ό' => 'ο',
        'ς' => 'σ',
        'Ύ' | 'Ϋ' | 'ΰ' | 'ϋ' | 'ύ' => 'υ',
        'Ώ' | 'ώ' => 'ω',
        'Ѓ' | 'ѓ' => 'г',
        'Ѐ' | 'Ё' | 'ѐ' | 'ё' => 'е',
        'Ѝ' | 'Й' | 'ѝ' | 'й' => 'и',
        'Ї' | 'ї' => 'і',
        'Ќ' | 'ќ' => 'к',
        'Ў' | 'ў' => 'у',
        _ => c,
    }
}

fn loose_match(left: &str, right: &str) -> bool {
    let a = normalize(left);
    let b = normalize(right);
    if a.is_empty() || b.is_empty() {
        return false;
    }
    a == b || a.contains(&b) || b.contains(&a)
}

// ---- LRC ------------------------------------------------------------------

/// Parses `[mm:ss.xx]` lines. A line may open with several stamps when the
/// same words repeat, each copy starting where its stamp says; tags such as
/// `[ar:...]` carry no digits and are skipped. A line may also time each
/// word, as in `<00:12.50>We're <00:12.90>no`, and then starts at its first
/// word if it has no stamp of its own. The result is sorted by time.
pub fn parse_lrc(text: &str) -> Vec<Line> {
    // An `.lrc` file saved on Windows often starts with a byte order mark,
    // which LRCLIB keeps when it is uploaded. U+FEFF is not whitespace, so
    // `trim_start` would leave it in front of the first stamp and lose that
    // line.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = Vec::new();
    for raw in text.lines() {
        let mut rest = raw.trim_start();
        let mut starts = Vec::new();
        while let Some((at_ms, len)) = stamp(rest, '[', ']') {
            starts.push(f64::from(at_ms));
            rest = rest[len..].trim_start();
        }
        let (text, words) = words_without_stamps(rest);
        if starts.is_empty() {
            starts.extend(words.first().map(|word| f64::from(word.at_ms)));
        }
        let timed_from = nearest_start(starts.iter().copied(), &words);
        for at in starts {
            lines.push(Line::sung(at, timed_from.unwrap_or(at), &text, &words));
        }
    }
    lines.sort_by_key(|line| line.at_ms);
    lines
}

/// `text` without the stamps that time its words, and where and when each of
/// those words starts. Enhanced LRC puts a stamp before each word, as in
/// `<00:12.50>We're <00:12.90>no`, and some files write it `[00:12.90]`. A
/// stamp after the last word times its end. A `<3` or a `[Chorus]` is no
/// stamp, and stays.
fn words_without_stamps(text: &str) -> (String, Vec<Word>) {
    let mut words = String::with_capacity(text.len());
    let mut timed = Vec::new();
    let mut rest = text.trim_end();
    while let Some(open) = rest.find(['<', '[']) {
        words.push_str(&rest[..open]);
        rest = &rest[open..];
        let Some((at_ms, len)) = stamp(rest, '<', '>').or_else(|| stamp(rest, '[', ']')) else {
            words.push_str(&rest[..1]);
            rest = &rest[1..];
            continue;
        };
        rest = &rest[len..];
        // One space is enough where the stamp stood between two, and none
        // is needed where it opened the row.
        if words.is_empty() || words.ends_with([' ', '\n']) {
            rest = rest.trim_start_matches(' ');
        }
        timed.push(Word {
            at_ms,
            start: words.len(),
        });
    }
    words.push_str(rest);
    let len = words.trim_end().len();
    words.truncate(len);
    for word in &mut timed {
        word.start = word.start.min(len);
    }
    (words, timed)
}

/// The timestamp `text` opens with, between `open` and `close`: its
/// milliseconds and its length.
fn stamp(text: &str, open: char, close: char) -> Option<(u32, usize)> {
    let inner = text.strip_prefix(open)?;
    // Reads no further than a stamp could go, so a line full of openers that
    // never close is still read once.
    let end = inner.find(|c: char| !(c.is_ascii_digit() || matches!(c, ':' | '.')))?;
    if !inner[end..].starts_with(close) {
        return None;
    }
    let (minutes, seconds) = inner[..end].split_once(':')?;
    let (seconds, fraction) = match seconds.find(['.', ':']) {
        Some(dot) => (&seconds[..dot], Some(&seconds[dot + 1..])),
        None => (seconds, None),
    };
    let minutes: u32 = minutes.parse().ok()?;
    let seconds: u32 = seconds.parse().ok()?;
    let fraction_ms = match fraction {
        Some(digits) if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) => {
            let value: u32 = digits.chars().take(3).collect::<String>().parse().ok()?;
            value * 10u32.pow(3u32.saturating_sub(digits.len().min(3) as u32))
        }
        Some(_) => return None,
        None => 0,
    };
    // A time past what milliseconds can hold is no stamp.
    let at_ms = minutes
        .checked_mul(60_000)?
        .checked_add(seconds.checked_mul(1_000)?)?
        .checked_add(fraction_ms)?;
    Some((at_ms, open.len_utf8() + end + close.len_utf8()))
}

// ---- cache ------------------------------------------------------------------

/// The shape of a cached answer. One in another shape is asked for again, so
/// nobody waits a month for what the parser has since learned to read, or
/// for the end of a mistake: version 2 moved lines the wrong way for their
/// offset, and the cache only has where they ended up.
const CACHE_VERSION: u32 = 3;

#[derive(Serialize, Deserialize)]
struct Cached {
    #[serde(default)]
    version: u32,
    found: Option<Lyrics>,
}

fn cache_key(query: &Query) -> String {
    let digest = Sha1::digest(
        format!(
            "{}|{}|{}|{}",
            query.artist, query.title, query.album, query.duration_ms
        )
        .as_bytes(),
    );
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn read_cache(path: &PathBuf) -> Option<Option<Lyrics>> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let Cached { version, found } = read_cache_contents(path)?;
    let lifetime = if found.is_some() {
        CACHE_LIFETIME
    } else {
        NONE_LIFETIME
    };
    let age = modified.elapsed().unwrap_or(lifetime);
    (version == CACHE_VERSION && age < lifetime).then_some(found)
}

fn read_cache_contents(path: &Path) -> Option<Cached> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_cache(path: &Path, found: &Option<Lyrics>) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string(&Cached {
        version: CACHE_VERSION,
        found: found.clone(),
    }) {
        let _ = std::fs::write(path, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A local LRCLIB that gives each request, in turn, one of `answers`.
    async fn lrclib(
        answers: Vec<impl Into<String>>,
    ) -> (String, tokio::task::JoinHandle<Vec<String>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let answers: Vec<String> = answers.into_iter().map(Into::into).collect();
        let server = tokio::spawn(async move {
            let mut paths = Vec::new();
            for answer in answers {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut bytes = [0u8; 4096];
                let len = socket.read(&mut bytes).await.unwrap();
                assert!(len > 0);
                paths.push(
                    String::from_utf8_lossy(&bytes[..len])
                        .split_whitespace()
                        .nth(1)
                        .unwrap()
                        .split('?')
                        .next()
                        .unwrap()
                        .to_owned(),
                );
                socket.write_all(answer.as_bytes()).await.unwrap();
            }
            paths
        });
        (format!("http://{address}"), server)
    }

    const LIMITED: &str = "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    const UNAVAILABLE: &str = "HTTP/1.1 503 Service Unavailable\r\nRetry-After: 0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

    fn answer(body: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    fn outage_query() -> Query {
        Query {
            artist: "Artist".into(),
            title: "Song".into(),
            album: "Album".into(),
            duration_ms: 120_000,
        }
    }

    #[tokio::test]
    async fn search_recovers_when_the_exact_lookup_stays_unavailable() {
        let found = answer(
            r#"[{"trackName":"Song","artistName":"Artist","duration":120,"syncedLyrics":"[00:01.00] A test line"}]"#,
        );
        let (api, server) =
            lrclib(vec![UNAVAILABLE.to_owned(), UNAVAILABLE.to_owned(), found]).await;
        let http = crate::http_client_builder().no_proxy().build().unwrap();
        let lyrics = lookup(&http, &api, &outage_query()).await.unwrap().unwrap();
        assert!(lyrics.synced);
        assert_eq!(lyrics.lines[0].text, "A test line");
        assert_eq!(server.await.unwrap(), ["/get", "/get", "/search"]);
    }

    #[tokio::test]
    async fn a_short_503_is_retried_before_search() {
        let found = answer(r#"{"plainLyrics":"A test line"}"#);
        let (api, server) = lrclib(vec![UNAVAILABLE.to_owned(), found]).await;
        let http = crate::http_client_builder().no_proxy().build().unwrap();
        assert!(
            lookup(&http, &api, &outage_query())
                .await
                .unwrap()
                .is_some()
        );
        assert_eq!(server.await.unwrap(), ["/get", "/get"]);
    }

    #[tokio::test]
    async fn an_empty_search_after_a_failed_exact_lookup_is_not_a_cached_miss() {
        let (api, server) = lrclib(vec![
            UNAVAILABLE.to_owned(),
            UNAVAILABLE.to_owned(),
            answer("[]"),
        ])
        .await;
        let root =
            std::env::temp_dir().join(format!("fastsonic-lyrics-miss-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let http = crate::http_client_builder().no_proxy().build().unwrap();
        assert!(
            fetch_from(&http, &api, &root, &outage_query())
                .await
                .is_err()
        );
        assert!(
            !root
                .join(format!("{}.json", cache_key(&outage_query())))
                .exists()
        );
        assert_eq!(server.await.unwrap(), ["/get", "/get", "/search"]);
    }

    #[tokio::test]
    async fn outages_keep_old_lyrics_without_renewing_their_cache_or_reusing_old_misses() {
        let http = crate::http_client_builder().no_proxy().build().unwrap();
        let root =
            std::env::temp_dir().join(format!("fastsonic-lyrics-stale-{}", std::process::id()));
        let path = root.join(format!("{}.json", cache_key(&outage_query())));
        let words = Lyrics {
            lines: parse_lrc("[00:01.00] A test line"),
            synced: true,
            instrumental: false,
        };
        for found in [Some(words), None] {
            write_cache(&path, &found);
            let stale = std::time::SystemTime::now() - CACHE_LIFETIME - Duration::from_secs(60);
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_times(std::fs::FileTimes::new().set_modified(stale))
                .unwrap();
            assert!(read_cache(&path).is_none());
            let (api, server) = lrclib(vec![UNAVAILABLE; 4]).await;
            let result = fetch_from(&http, &api, &root, &outage_query()).await;
            if found.is_some() {
                assert_eq!(result.unwrap().unwrap().lines[0].text, "A test line");
            } else {
                assert!(result.is_err());
            }
            assert!(
                std::fs::metadata(&path)
                    .unwrap()
                    .modified()
                    .unwrap()
                    .elapsed()
                    .unwrap()
                    > CACHE_LIFETIME
            );
            assert_eq!(
                server.await.unwrap(),
                ["/get", "/get", "/search", "/search"]
            );
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Someone may upload a new song's words the day after it came out, and
    /// a library gains `.lrc` files, so a miss is asked again after a week
    /// while found words keep a month. The server's answers are read through
    /// `cached`, by the same rule.
    #[tokio::test]
    async fn a_miss_is_asked_again_after_a_week() {
        let http = crate::http_client_builder().no_proxy().build().unwrap();
        let root =
            std::env::temp_dir().join(format!("fastsonic-lyrics-week-{}", std::process::id()));
        let path = root.join(format!("{}.json", cache_key(&outage_query())));
        let age = |days: u64| {
            let written = std::time::SystemTime::now() - Duration::from_secs(60 * 60 * 24 * days);
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_times(std::fs::FileTimes::new().set_modified(written))
                .unwrap();
        };
        // Nobody answers: whatever comes back was in the cache.
        let silent = "http://127.0.0.1:9";
        let words = Some(Lyrics {
            lines: parse_lrc("[00:01.00] Kept"),
            synced: true,
            instrumental: false,
        });
        write_cache(&path, &words);
        age(8);
        assert_eq!(cached(&path), Some(words.clone()));
        let kept = fetch_from(&http, silent, &root, &outage_query()).await;
        assert_eq!(kept.unwrap(), words);

        write_cache(&path, &None);
        age(6);
        assert_eq!(cached(&path), Some(None), "a fresh miss needs no request");
        let missed = fetch_from(&http, silent, &root, &outage_query()).await;
        assert_eq!(missed.unwrap(), None);

        age(8);
        assert_eq!(cached(&path), None);
        let (api, server) = lrclib(vec![answer(r#"{"plainLyrics":"Uploaded since"}"#)]).await;
        let found = fetch_from(&http, &api, &root, &outage_query())
            .await
            .unwrap();
        assert_eq!(found.as_ref().unwrap().lines[0].text, "Uploaded since");
        assert_eq!(server.await.unwrap(), ["/get"]);
        assert_eq!(cached(&path), Some(found), "and the answer is kept");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn a_long_retry_after_is_not_shortened_or_bypassed_by_search() {
        let http = crate::http_client_builder().no_proxy().build().unwrap();
        for wait in ["60", "Thu, 29 Oct 2099 12:00:00 GMT"] {
            let response = format!(
                "HTTP/1.1 503 Service Unavailable\r\nRetry-After: {wait}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let (api, server) = lrclib(vec![response]).await;
            let result =
                tokio::time::timeout(Duration::from_secs(1), lookup(&http, &api, &outage_query()))
                    .await
                    .unwrap();
            assert!(result.unwrap_err().to_string().contains("503"));
            assert_eq!(server.await.unwrap(), ["/get"]);
        }
    }

    #[tokio::test]
    async fn a_busy_lrclib_is_asked_again_when_it_says() {
        let found = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]";
        let (api, server) = lrclib(vec![LIMITED, LIMITED, found]).await;
        let http = crate::http_client_builder().no_proxy().build().unwrap();
        let answer = get_from::<Vec<Record>>(&http, &api, "/search", &[]).await;
        assert!(matches!(answer, Ok(Some(records)) if records.is_empty()));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_lrclib_that_stays_busy_is_an_error() {
        let answers = vec![LIMITED; RATE_LIMIT_RETRIES as usize + 1];
        let (api, server) = lrclib(answers).await;
        let http = crate::http_client_builder().no_proxy().build().unwrap();
        let answer = get_from::<Vec<Record>>(&http, &api, "/search", &[]).await;
        let error = answer.expect_err("still limited");
        assert!(error.to_string().contains("429"), "{error}");
        server.await.unwrap();
    }

    #[test]
    fn a_featuring_is_cut_where_it_starts_whatever_the_case_costs() {
        // The cut is found in a lower-cased copy and applied to the original,
        // and lower casing is not always the same number of bytes. Turkish
        // 'İ' grows by one byte, so every offset past it points one byte too
        // far into the title, and the letters between are kept.
        assert_eq!(
            clean_title("\u{130}\u{130} feat. Someone"),
            "\u{130}\u{130}"
        );
        assert_eq!(clean_artist("\u{130}zel feat. Someone"), "\u{130}zel");

        // Capital sharp s shrinks by one, so the offset points one byte SHORT
        // -- and one byte short of the end of a character is a panic.
        assert_eq!(
            clean_title("\u{1e9e} caf\u{e9} feat. Someone"),
            "\u{1e9e} caf\u{e9}"
        );

        // The ASCII case, which already worked, still does.
        assert_eq!(clean_title("Song feat. Someone"), "Song");
        assert_eq!(clean_title("Song ft. Someone"), "Song");
        assert_eq!(clean_artist("Artist featuring Other"), "Artist");
    }

    #[test]
    fn titles_lose_what_a_database_leaves_out() {
        assert_eq!(clean_title("Song (Remastered 2011)"), "Song");
        assert_eq!(clean_title("Song - Live at Wembley"), "Song");
        assert_eq!(clean_title("Song - 2009 Remaster"), "Song");
        assert_eq!(clean_title("Song (feat. Someone)"), "Song");
        assert_eq!(clean_title("Song feat. Someone"), "Song");
        assert_eq!(clean_title("Song ft. Someone"), "Song");
        assert_eq!(clean_title("Song (Part One)"), "Song (Part One)");
        assert_eq!(clean_title("Hyphen - Ated"), "Hyphen - Ated");
        assert_eq!(clean_title("(Remastered)"), "(Remastered)", "never empty");
        assert_eq!(clean_title("Feat\u{200b}ure"), "Feature");
    }

    /// Some libraries tag a guest as "Title - feat. Guest", which used to be
    /// looked up as "Title -": the space between the dash and the marker hid
    /// the dash from the trim.
    #[test]
    fn a_featuring_after_a_dash_takes_the_dash_with_it() {
        assert_eq!(clean_title("Song - feat. Someone"), "Song");
        assert_eq!(clean_title("Song - ft. Someone"), "Song");
        assert_eq!(clean_title("Song - featuring Someone"), "Song");
        assert_eq!(clean_artist("Artist - feat. Guest"), "Artist");
        // A dash that belongs to the title stays.
        assert_eq!(clean_title("Hyphen - Ated feat. Someone"), "Hyphen - Ated");
    }

    #[test]
    fn artists_keep_their_first_name() {
        assert_eq!(clean_artist("TOOL;Tool"), "TOOL");
        assert_eq!(clean_artist("Artist feat. Guest"), "Artist");
        assert_eq!(clean_artist("Artist (feat. Guest)"), "Artist");
        assert_eq!(clean_artist("Beyoncé"), "Beyoncé");
    }

    #[test]
    fn matching_is_loose_about_case_accents_and_punctuation() {
        assert!(loose_match("Beyoncé", "beyonce"));
        assert!(loose_match("Rock & Roll", "rock and roll"));
        assert!(loose_match("Don't Stop", "dont stop"));
        assert!(loose_match("Song (Live)", "Song"));
        assert!(!loose_match("Something", "Else"));
        assert!(!loose_match("", "Else"));
    }

    fn record(track: &str, artist: &str, duration: f64, synced: bool) -> Record {
        Record {
            track_name: track.into(),
            artist_name: artist.into(),
            duration: Some(duration),
            instrumental: false,
            synced_lyrics: synced.then(|| "[00:01.00] a".to_string()),
            plain_lyrics: Some("a".to_string()),
        }
    }

    #[test]
    fn the_closest_length_wins_and_synced_breaks_ties() {
        let query = Query {
            artist: "Artist".into(),
            title: "Song".into(),
            album: String::new(),
            duration_ms: 200_000,
        };
        let picked = pick(
            vec![
                record("Song", "Artist", 260.0, true),
                record("Song", "Artist", 201.0, false),
                record("Song", "Artist", 202.0, true),
                record("Other", "Artist", 200.0, true),
            ],
            &query,
        )
        .unwrap();
        assert_eq!(picked.duration, Some(202.0));
        assert!(pick(vec![record("Song", "Artist", 400.0, true)], &query).is_none());
    }

    #[test]
    fn lrc_lines_parse_and_sort() {
        let lines = parse_lrc(
            "[ar:Someone]\n[00:12.50]First\n[00:05]Early\n[01:00.1][02:00.123]Twice\n\nNo stamp\n",
        );
        let times: Vec<u32> = lines.iter().filter_map(|line| line.at_ms).collect();
        assert_eq!(times, vec![5_000, 12_500, 60_100, 120_123]);
        assert_eq!(lines[0].text, "Early");
        assert_eq!(lines[2].text, "Twice");
        assert_eq!(lines[3].text, "Twice");
    }

    /// Synced words uploaded from a file saved with a byte order mark keep
    /// their first line, whose stamp the mark used to hide.
    #[test]
    fn lrc_text_with_a_byte_order_mark_keeps_its_first_line() {
        let lines = parse_lrc("\u{feff}[00:01.00]First line\n[00:02.00]Second line\n");
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "First line");
        assert_eq!(lines[0].at_ms, Some(1_000));
    }

    /// Each word of `line` with its time, as the line is cut into words.
    fn timed_words(line: &Line) -> Vec<(u32, &str)> {
        let word = |(index, word): (usize, &Word)| {
            let text = &line.text[word.start..line.word_end(index)];
            (word.at_ms, text.trim_end())
        };
        line.words.iter().enumerate().map(word).collect()
    }

    #[test]
    fn word_stamps_time_their_words_and_stay_out_of_them() {
        let lines = parse_lrc(
            "[00:18.89] <00:18.89>We're <00:19.25>no <00:19.53>strangers
             <00:22.82>You <00:23.23>know
             [00:30.00]Plain <00:30.40>line",
        );
        let times: Vec<u32> = lines.iter().filter_map(|line| line.at_ms).collect();
        assert_eq!(times, [18_890, 22_820, 30_000]);
        assert_eq!(lines[0].text, "We're no strangers");
        assert_eq!(
            timed_words(&lines[0]),
            [(18_890, "We're"), (19_250, "no"), (19_530, "strangers")]
        );
        assert_eq!(lines[1].text, "You know");
        // The word a line opens with takes the line's own time.
        assert_eq!(
            timed_words(&lines[2]),
            [(30_000, "Plain"), (30_400, "line")]
        );
    }

    /// The same line in the ways files write it: with a space after each
    /// stamp, with a stamp for the end, in square brackets, and by syllable.
    #[test]
    fn word_stamps_leave_the_line_as_it_is_sung() {
        for lrc in [
            "[00:10] <00:10> Hello <00:11> there <00:12> world",
            "[00:10]<00:10>Hello <00:11>there <00:12>world",
            "[00:10]<00:10>Hello<00:11> there<00:12> world",
            "[00:10]Hello [00:11]there [00:12]world",
            "[00:10] Hello <00:11>there <00:12>world",
        ] {
            let lines = parse_lrc(lrc);
            assert_eq!(lines.len(), 1, "{lrc}");
            assert_eq!(lines[0].text, "Hello there world", "{lrc}");
            let words = timed_words(&lines[0]).into_iter();
            assert_eq!(
                words
                    .map(|(at, word)| (at, word.trim()))
                    .collect::<Vec<_>>(),
                [(10_000, "Hello"), (11_000, "there"), (12_000, "world")],
                "{lrc}"
            );
        }
        let lines = parse_lrc("[00:10]<00:10>Hel<00:11>lo <00:12>you <00:13>");
        assert_eq!(lines[0].text, "Hello you");
        assert_eq!(
            timed_words(&lines[0]),
            [
                (10_000, "Hel"),
                (11_000, "lo"),
                (12_000, "you"),
                (13_000, "")
            ]
        );
    }

    #[test]
    fn a_repeated_line_sings_its_words_again_from_its_own_start() {
        // The words may be timed for any of the copies, and a copy that comes
        // earlier takes them with it.
        for lrc in [
            "[00:10][01:10]<00:10>one <00:11>two",
            "[00:10] [01:10] <00:10>one <00:11>two",
            "[01:10][00:10]<01:10>one <01:11>two",
            "[00:10][01:10]<01:10>one <01:11>two",
        ] {
            let lines = parse_lrc(lrc);
            assert_eq!(lines.len(), 2, "{lrc}");
            let first = [(10_000, "one"), (11_000, "two")];
            assert_eq!(timed_words(&lines[0]), first, "{lrc}");
            let second = [(70_000, "one"), (71_000, "two")];
            assert_eq!(timed_words(&lines[1]), second, "{lrc}");
        }
    }

    #[test]
    fn a_timed_line_with_no_words_keeps_its_note() {
        for lrc in ["[00:10]<00:10>", "[00:10] <00:10>  <00:11>"] {
            let lines = parse_lrc(lrc);
            assert_eq!(lines.len(), 1, "{lrc}");
            assert_eq!(lines[0].text, "", "{lrc}");
            assert!(lines[0].words.is_empty(), "{lrc}");
        }
    }

    /// What only looks like a stamp stays in the words: a heart, a section's
    /// name, and a time no song reaches, which used to overflow.
    #[test]
    fn a_word_stamp_that_is_not_one_is_a_word() {
        let lines = parse_lrc("[00:05.00]I <3 <00:05.50>you [x2]");
        assert_eq!(lines[0].text, "I <3 you [x2]");
        assert_eq!(
            timed_words(&lines[0]),
            [(5_000, "I <3"), (5_500, "you [x2]")]
        );
        let lines = parse_lrc("[00:01]one <71583:00>two");
        assert_eq!(lines[0].text, "one <71583:00>two");
        assert!(lines[0].words.is_empty());
        assert!(parse_lrc("[71583:00]Huge").is_empty());
    }

    /// A line full of openers that never close is read once, not again from
    /// each of them, which took over 20 seconds for this one.
    #[test]
    fn an_opener_that_never_closes_costs_one_pass() {
        let text = "<".repeat(1_000_000);
        let started = std::time::Instant::now();
        let lines = parse_lrc(&format!("[00:01]{text}"));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(lines[0].text == text && lines[0].words.is_empty());
    }

    /// What the server's lyrics become, from its lines with their starts.
    fn from_server(synced: bool, offset: f64, lines: &[(Option<f64>, &str)]) -> Lyrics {
        use crate::api::subsonic::types;
        let line = lines.iter().map(|&(start, value)| types::Line {
            value: value.into(),
            start,
        });
        let set = types::StructuredLyrics {
            synced,
            offset: Some(offset),
            line: line.collect(),
            ..Default::default()
        };
        from_subsonic(&types::LyricsList {
            structured_lyrics: vec![set],
        })
        .unwrap()
    }

    /// The server's lines carry an `.lrc` file's word stamps in their text.
    /// They time the words there as they do from LRCLIB, and each copy of a
    /// repeated line has words of its own. The set's offset moves the words
    /// with their line.
    #[test]
    fn the_servers_word_stamps_time_their_words_too() {
        let set = |offset| {
            let lines = [
                (Some(10_000.0), "<00:10.00>one <00:11.00>two"),
                (Some(20_000.0), "Whole line"),
                (
                    Some(30_000.0),
                    "[00:30.00]up <00:31.00>here\n<00:32.00> down",
                ),
                (Some(40_000.0), "<00:40.00> "),
                (Some(70_000.0), "<00:10.00>one <00:11.00>two"),
            ];
            from_server(true, offset, &lines)
        };
        let lyrics = set(0.0);
        assert!(lyrics.synced);
        let lines: Vec<_> = lyrics
            .lines
            .iter()
            .map(|line| (line.at_ms.unwrap(), line.text.as_str(), timed_words(line)))
            .collect();
        assert_eq!(
            lines,
            [
                (10_000, "one two", vec![(10_000, "one"), (11_000, "two")]),
                (20_000, "Whole line", vec![]),
                (
                    30_000,
                    "up here\ndown",
                    vec![(30_000, "up"), (31_000, "here"), (32_000, "down")]
                ),
                (70_000, "one two", vec![(70_000, "one"), (71_000, "two")]),
            ]
        );
        let from_line = |line: &Line| -> Vec<u32> {
            let at = line.at_ms.unwrap();
            line.words.iter().map(|word| word.at_ms - at).collect()
        };
        for offset in [-250.0, 250.0] {
            for (moved, line) in set(offset).lines.iter().zip(&lyrics.lines) {
                assert_ne!(moved.at_ms, line.at_ms);
                assert_eq!(from_line(moved), from_line(line), "offset {offset}");
            }
        }
    }

    /// "Positive means lyrics appear sooner, negative means later", says
    /// OpenSubsonic, and so does the tag of an `.lrc` file that the number
    /// comes from. A line cannot start before the song does.
    #[test]
    fn a_positive_offset_makes_the_servers_lines_sooner() {
        let lines = [(Some(400.0), "One"), (Some(10_000.0), "<00:10.00>Two")];
        for (offset, starts) in [
            (0.0, [400, 10_000]),
            (1_000.0, [0, 9_000]),
            (-1_000.0, [1_400, 11_000]),
        ] {
            let lyrics = from_server(true, offset, &lines);
            let at: Vec<_> = lyrics.lines.iter().map(|line| line.at_ms).collect();
            assert_eq!(at, starts.map(Some), "offset {offset}");
            let word = lyrics.lines[1].words[0].at_ms;
            assert_eq!(word, starts[1], "offset {offset}");
        }
    }

    /// The server's lyrics with the words timed beside the lines, as
    /// `songLyrics` version 2 sends them.
    fn cued(lines: serde_json::Value, cues: serde_json::Value, offset: f64) -> Vec<Line> {
        let list = serde_json::json!({"structuredLyrics": [
            {"kind": "translation", "synced": true, "line": [{"start": 0, "value": "no"}]},
            {"synced": true, "offset": offset, "line": lines, "cueLine": cues},
        ]});
        from_subsonic(&serde_json::from_value(list).unwrap())
            .unwrap()
            .lines
    }

    /// A server that keeps the stamps out of the text says beside it when
    /// each word is sung. A line without that is timed as a whole, one that
    /// repeats has words of its own, and the offset makes them all sooner.
    #[test]
    fn the_servers_cues_time_the_words() {
        let cue = |start: u32, at: usize| serde_json::json!({"start": start, "byteStart": at});
        let lines = serde_json::json!([
            {"start": 500, "value": "Word by word"},
            {"start": 2_500, "value": "Whole line"},
            {"start": 4_000, "value": " 눈을 뜬"},
            {"start": 9_000, "value": "Word by word"},
            {"start": 12_000, "value": "Hello echo"},
        ]);
        let cues = serde_json::json!([
            {"index": 0, "value": "Word by word",
             "cue": [cue(500, 0), cue(1_000, 5), cue(1_500, 8)]},
            {"index": 2, "value": " 눈을 뜬", "cue": [cue(4_000, 1), cue(4_600, 8)]},
            {"index": 3, "value": "Word by word",
             "cue": [cue(9_000, 0), cue(9_700, 5), cue(9_900, 8)]},
            {"index": 4, "agentId": "lead", "value": "Hello", "cue": [cue(12_300, 0)]},
            {"index": 4, "agentId": "echo", "value": "echo", "cue": [cue(12_900, 0)]},
        ]);
        let sung = cued(lines.clone(), cues.clone(), 0.0);
        let expected = [
            vec![(500, "Word "), (1_000, "by "), (1_500, "word")],
            vec![],
            vec![(4_000, "눈을 "), (4_600, "뜬")],
            vec![(9_000, "Word "), (9_700, "by "), (9_900, "word")],
            // The lead's words, the last with what the others sing after it.
            vec![(12_300, "Hello echo")],
        ];
        for (line, expected) in sung.iter().zip(expected) {
            let words: Vec<_> = (line.words.iter().enumerate())
                .map(|(index, word)| (word.at_ms, &line.text[word.start..line.word_end(index)]))
                .collect();
            assert_eq!(words, expected, "{}", line.text);
        }
        for (moved, line) in cued(lines, cues, 200.0).iter().zip(&sung) {
            assert_eq!(moved.at_ms.unwrap(), line.at_ms.unwrap() - 200);
            for (moved, word) in moved.words.iter().zip(&line.words) {
                assert_eq!((moved.at_ms, moved.start), (word.at_ms - 200, word.start));
            }
        }
    }

    /// Cues that do not fit their line, whatever a server got wrong, leave it
    /// timed as a whole: the text is cut nowhere it could not be.
    #[test]
    fn cues_that_do_not_fit_their_line_are_not_used() {
        for (index, value, starts) in [
            (0, "눈을 뜬", vec![0, 1]),
            (0, "눈을 뜬", vec![0, 99]),
            (0, "눈을 뜬", vec![-1]),
            (0, "눈을 뜬", vec![i64::MAX]),
            (0, "눈을 뜬", vec![7, 0]),
            (0, "another line", vec![0, 8]),
            (1, "눈을 뜬", vec![0]),
            (-1, "눈을 뜬", vec![0]),
        ] {
            let cues: Vec<_> = (starts.iter())
                .map(|at| serde_json::json!({"start": 1_000, "byteStart": at}))
                .collect();
            let lines = serde_json::json!([{"start": 1_000, "value": "눈을 뜬"}]);
            let cues = serde_json::json!([{"index": index, "value": value, "cue": cues}]);
            let line = Line {
                at_ms: Some(1_000),
                ..Line::untimed("눈을 뜬".into())
            };
            assert_eq!(cued(lines, cues, 0.0), [line], "{index} {value} {starts:?}");
        }
    }

    /// Lyrics nobody can follow keep the stamps out of their text all the
    /// same, and have no times: the server's when it calls them unsynced or
    /// leaves a line's start out, and LRCLIB's plain ones.
    #[test]
    fn untimed_lyrics_never_show_word_stamps() {
        const STAMPED: &str = "<00:10.00>one <00:11.00>two";
        let plain = Record {
            plain_lyrics: Some(format!("{STAMPED}\n  indented")),
            ..Record::default()
        };
        for lyrics in [
            from_server(false, 0.0, &[(None, STAMPED)]),
            from_server(true, 0.0, &[(Some(10_000.0), STAMPED), (None, "three")]),
            plain.lyrics().unwrap(),
        ] {
            assert!(!lyrics.synced);
            assert_eq!(lyrics.lines[0], Line::untimed("one two".into()));
        }
        assert_eq!(plain.lyrics().unwrap().lines[1].text, "  indented");
    }

    /// An answer cached before words had times is asked for again. While
    /// nobody answers it still serves, without the stamps it kept as text.
    #[test]
    fn a_cached_answer_from_an_older_version_is_asked_for_again() {
        let root =
            std::env::temp_dir().join(format!("fastsonic-lyrics-shape-{}", std::process::id()));
        let path = root.join("old.json");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            &path,
            r#"{"found":{"lines":[{"at_ms":10000,"text":"<00:10.00>one <00:11.00>two"},
                {"at_ms":12000,"text":"I <3 you"}],"synced":true,"instrumental":false}}"#,
        )
        .unwrap();
        assert_eq!(cached(&path), None);
        let kept = previously_found(&path).unwrap();
        assert!(kept.synced);
        assert_eq!(kept.lines[0].at_ms, Some(10_000));
        assert_eq!(kept.lines[0].text, "one two");
        assert_eq!(kept.lines[1].text, "I <3 you");

        // Version 2 knew the words but not which way an offset goes.
        let old = r#"{"version":2,"found":{"lines":[{"at_ms":12000,"text":"Late"}],
            "synced":true,"instrumental":false}}"#;
        std::fs::write(&path, old).unwrap();
        assert_eq!(cached(&path), None);

        // This version's own answer comes back as it was, words and all.
        let words = Some(Lyrics {
            lines: parse_lrc("[00:10]<00:10>one <00:11>two\n[00:12]Whole line"),
            synced: true,
            instrumental: false,
        });
        store(&path, &words);
        assert_eq!(cached(&path), Some(words.clone()));
        assert_eq!(previously_found(&path), words);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_active_line_is_the_last_one_started() {
        let lyrics = Lyrics {
            lines: parse_lrc("[00:05]a\n[00:10]b\n[00:15]c"),
            synced: true,
            instrumental: false,
        };
        assert_eq!(lyrics.active_line(0), None);
        assert_eq!(lyrics.active_line(5_000), Some(0));
        assert_eq!(lyrics.active_line(12_000), Some(1));
        assert_eq!(lyrics.active_line(99_000), Some(2));
        let plain = Lyrics {
            lines: vec![Line::default()],
            synced: false,
            instrumental: false,
        };
        assert_eq!(plain.active_line(5_000), None);
    }

    #[test]
    fn records_turn_into_lyrics() {
        let mut instrumental = record("Song", "Artist", 100.0, false);
        instrumental.instrumental = true;
        assert!(instrumental.lyrics().unwrap().instrumental);
        let synced = record("Song", "Artist", 100.0, true).lyrics().unwrap();
        assert!(synced.synced);
        let plain = record("Song", "Artist", 100.0, false).lyrics().unwrap();
        assert!(!plain.synced);
        assert_eq!(plain.lines.len(), 1);
        let nothing = Record::default();
        assert!(nothing.lyrics().is_none());
    }
}
