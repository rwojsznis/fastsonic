//! One track, open: the HTTP body, the container reader, the decoder, and
//! the conversion to what the output takes.
//!
//! Everything above this asks for the next chunk of interleaved stereo at
//! the device's rate and does not care what the file was. That is the whole
//! point of the arrangement: a library holds FLAC beside MP3 beside 48 kHz
//! Opus, and only this module knows.
//!
//! Decoding goes through [`crate::opus::codecs`] rather than symphonia's own
//! registry, which has no Opus decoder in it (D14).
//!
//! The bytes come from [`super::source`], or from [`super::cache`] reading
//! through it — which one is a setting, and the difference is only in what
//! opening a track costs.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use symphonia::core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::well_known::FORMAT_ID_MP3;
use symphonia::core::formats::{
    FormatId, FormatOptions, FormatReader, SeekMode, SeekTo, TrackType,
};
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{Time, TimeBase};

use crate::resample::Resampler;

use super::cache::{Cache, CachedSource};
use super::output::CHANNELS;
use super::source::{Http, HttpSource, Stats};
use super::state::Format;

/// How much of one packet a warm-up or a padding trim may take before the
/// sums behind it are not to be believed. No encoder's warm-up is a second
/// long; if the arithmetic says it is, this build has the file's timeline
/// wrong and cutting a second of music would be the worse mistake.
const MAX_TRIM_SECONDS: u32 = 1;

/// The frames of a track that are music, in the track's own timeline.
///
/// A block encoder writes more frames than the music has: a warm-up at the
/// start, padding at the end. Playing them is the click at a gapless join,
/// and 6.5 ms of Opus warm-up at every track of an album is what P3.4 is
/// about. Symphonia reports the two in two different currencies and no
/// container uses both — see [`window`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Window {
    /// The first frame that is music.
    start: i64,
    /// One past the last, where the track says how long it is.
    end: Option<i64>,
}

/// What one decoded packet is worth keeping, in frames, and where the first
/// of them sits in the track.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Trim {
    /// Frames to drop from the front of the decoded buffer.
    head: usize,
    /// Frames to drop from the back of it.
    tail: usize,
}

pub(crate) struct Decoder {
    reader: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    time_base: Option<TimeBase>,
    /// The music inside the encoder's frames, in the track's timeline —
    /// used only once the rate is known to be the timeline's unit.
    window: Option<Window>,
    /// Whether the track's timestamps count frames at the rate being
    /// decoded, which is what makes [`Decoder::window`] comparable with a
    /// packet's timestamp.
    timeline: bool,
    /// The rate the device wants. Everything handed out is at this rate.
    out_rate: u32,
    /// The rate the file decodes at, known once a packet has been decoded.
    source_rate: u32,
    resampler: Option<Resampler>,
    /// What the server said about the file, kept only when the stream is
    /// that file.
    described: Described,
    stats: Arc<Stats>,
    /// Scratch, kept across packets so a track decodes without allocating.
    raw: Vec<f32>,
    stereo: Vec<f32>,
    chunk: Vec<f32>,
}

/// One track to open: where its bytes are, what the server said they are,
/// and where they may be kept.
///
/// Owned rather than borrowed because the track after this one is opened on
/// the runtime and moved onto a blocking task to do it (P3.4).
#[derive(Clone)]
pub(crate) struct Stream {
    /// The `stream.view` URL, credential and all.
    pub(crate) url: String,
    /// The song's id, which is what the cache keys on: the URL carries a
    /// per-request salt, and the same file must not be cached twice.
    pub(crate) id: String,
    /// How long the server says the file is, so that a copy in the cache
    /// of a file that has since been re-encoded is noticed before it is
    /// played.
    pub(crate) size: Option<u64>,
    /// What the server said the file is. symphonia takes both as a hint
    /// and still checks for itself.
    pub(crate) suffix: Option<String>,
    pub(crate) mime: Option<String>,
    /// The file's bitrate in kbps and its bits per sample, as the server
    /// read them from the file it keeps.
    pub(crate) kbps: Option<u32>,
    pub(crate) bit_depth: Option<u32>,
    /// Where bytes read from the server are kept, if the cache is on.
    pub(crate) cache: Option<Arc<Cache>>,
}

/// What the server said about a file that its decoder cannot tell: the
/// bitrate, which symphonia's codec parameters do not carry, and a bit
/// depth that a container may not state.
#[derive(Clone, Copy, Debug, Default)]
struct Described {
    kbps: Option<u32>,
    bit_depth: Option<u32>,
}

/// An error that is the connection failing under the stream rather than
/// anything about the file: what [`stalled`] looks for. It reads as the
/// error it carries.
#[derive(Debug)]
struct Stalled(anyhow::Error);

impl std::fmt::Display for Stalled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}

impl std::error::Error for Stalled {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.0.source()
    }
}

/// Whether a [`Decoder`] failed because the song's audio stopped arriving,
/// which makes it worth opening again where it got to.
pub(crate) fn stalled(error: &anyhow::Error) -> bool {
    error.is::<Stalled>()
}

/// The error, marked as [`Stalled`] when the stream's connection failed
/// under it.
fn classify(error: anyhow::Error, stats: &Stats) -> anyhow::Error {
    if stats.stalled() {
        anyhow::Error::new(Stalled(error))
    } else {
        error
    }
}

impl Decoder {
    /// Opens a stream and gets as far as a decoder for its audio track.
    ///
    /// With the cache on, a track played before opens without asking the
    /// server anything at all — which is three requests and three round
    /// trips saved before the first note.
    pub(crate) fn open(http: Http, stream: Stream, out_rate: u32) -> Result<Self> {
        let stats = Arc::new(Stats::default());
        Self::open_with(http, stream, out_rate, Arc::clone(&stats))
            .map_err(|error| classify(error, &stats))
    }

    fn open_with(http: Http, stream: Stream, out_rate: u32, stats: Arc<Stats>) -> Result<Self> {
        let source: Box<dyn symphonia::core::io::MediaSource> = match &stream.cache {
            Some(cache) => Box::new(
                CachedSource::new(
                    http,
                    stream.url.clone(),
                    Arc::clone(&stats),
                    cache.entry(&stream.id, stream.size),
                    &stream.id,
                )
                .context("unable to open the audio stream")?,
            ),
            None => Box::new(
                HttpSource::new(http, stream.url.clone(), Arc::clone(&stats))
                    .context("unable to open the audio stream")?,
            ),
        };
        // The server's numbers are about the file it keeps, and describe
        // this stream only when the stream is that file, which its length
        // says. A server that transcodes on its own sends something of
        // another length, or of none.
        let described = if stream.size.is_some() && source.byte_len() == stream.size {
            Described {
                kbps: stream.kbps,
                bit_depth: stream.bit_depth,
            }
        } else {
            Described::default()
        };
        let stream_source = MediaSourceStream::new(source, MediaSourceStreamOptions::default());

        let mut hint = Hint::new();
        if let Some(suffix) = &stream.suffix {
            hint.with_extension(suffix);
        }
        if let Some(mime) = &stream.mime {
            hint.mime_type(mime);
        }
        let reader = symphonia::default::get_probe()
            .probe(
                &hint,
                stream_source,
                FormatOptions::default(),
                MetadataOptions::default(),
            )
            .context("this file is not in a format the app can read")?;

        let track = reader
            .first_track_known_codec(TrackType::Audio)
            .ok_or_else(|| anyhow!("the file holds no audio track this build can decode"))?;
        let track_id = track.id;
        let time_base = track.time_base;
        let window = window(reader.format_info().format, track);
        let params: AudioCodecParameters = track
            .codec_params
            .as_ref()
            .and_then(|params| params.audio())
            .ok_or_else(|| anyhow!("the audio track carries no codec parameters"))?
            .clone();
        let decoder = crate::opus::codecs()
            .make_audio_decoder(&params, &AudioDecoderOptions::default())
            .map_err(|error| anyhow!("this build cannot decode the file ({error})"))?;

        Ok(Self {
            reader,
            decoder,
            track_id,
            time_base,
            window,
            timeline: false,
            out_rate,
            source_rate: 0,
            resampler: None,
            described,
            stats,
            raw: Vec::new(),
            stereo: Vec::new(),
            chunk: Vec::new(),
        })
    }

    /// The name of the codec being decoded, for the log.
    pub(crate) fn codec(&self) -> &'static str {
        self.decoder.codec_info().short_name
    }

    /// What is being decoded, for the song `uri`: the codec and the rate as
    /// the decoder has them, the bit depth from the file's header or else
    /// the server, and the bitrate from the server.
    pub(crate) fn format(&self, uri: &str) -> Format {
        let params = self.decoder.codec_params();
        let sample_rate = Some(self.source_rate)
            .filter(|rate| *rate != 0)
            .or(params.sample_rate);
        let mut format = Format {
            uri: uri.to_owned(),
            codec: self.codec(),
            sample_rate,
            bit_depth: None,
            kbps: self.described.kbps,
            output_rate: sample_rate
                .filter(|rate| *rate != self.out_rate)
                .map(|_| self.out_rate),
        };
        if format.lossless() {
            format.bit_depth = params.bits_per_sample.or(self.described.bit_depth);
        }
        format
    }

    /// How many HTTP requests this track has cost so far.
    pub(crate) fn requests(&self) -> u32 {
        self.stats.gets()
    }

    /// The next chunk of interleaved stereo at the output's rate, or `None`
    /// at the end of the track.
    ///
    /// A packet that will not decode is skipped rather than ending the
    /// track: one bad frame in the middle of a file is a glitch, not the
    /// end of the music.
    pub(crate) fn next(&mut self) -> Result<Option<&[f32]>> {
        loop {
            let packet = match self.reader.next_packet() {
                Ok(Some(packet)) => packet,
                Ok(None) => return Ok(None),
                // Some readers still signal the end of a stream this way.
                Err(SymphoniaError::IoError(error))
                    if error.kind() == std::io::ErrorKind::UnexpectedEof
                        && !self.stats.stalled() =>
                {
                    return Ok(None);
                }
                Err(error) => {
                    return Err(classify(
                        anyhow!("the audio stream stopped: {error}"),
                        &self.stats,
                    ));
                }
            };
            if packet.track_id != self.track_id {
                continue;
            }
            // Read before the packet is consumed by the decoder: what
            // frames of it are music depends on all four of these.
            let timing = Timing {
                pts: packet.pts.get(),
                dur: packet.dur.get(),
                trim_start: packet.trim_start.get(),
                trim_end: packet.trim_end.get(),
            };
            // The scratch buffer is moved out for the length of the decode:
            // what comes back borrows the decoder, and the rate it reports
            // is needed before anything can be done with the samples.
            let mut raw = std::mem::take(&mut self.raw);
            let decoded = match self.decoder.decode(&packet) {
                Ok(decoded) => Some(decoded),
                Err(SymphoniaError::DecodeError(reason)) => {
                    log::warn!("skipped a packet that would not decode: {reason}");
                    None
                }
                Err(error) => {
                    self.raw = raw;
                    return Err(anyhow!("the audio stopped decoding: {error}"));
                }
            };
            let spec = match decoded {
                Some(decoded) if decoded.frames() > 0 => {
                    let spec = (decoded.spec().rate(), decoded.spec().channels().count());
                    decoded.copy_to_vec_interleaved(&mut raw);
                    Some(spec)
                }
                _ => None,
            };
            self.raw = raw;
            let Some((rate, channels)) = spec else {
                continue;
            };
            self.prepare(rate);
            // The encoder's warm-up and padding, dropped here rather than
            // played as a click at the join into the next track.
            let frames = self.raw.len().checked_div(channels).unwrap_or(0);
            let trim = trim(
                timing,
                frames,
                self.timeline.then_some(self.window).flatten(),
                rate * MAX_TRIM_SECONDS,
            );
            if trim.head + trim.tail >= frames {
                continue;
            }
            let kept = &self.raw[trim.head * channels..(frames - trim.tail) * channels];
            to_stereo(kept, channels, &mut self.stereo);
            match &mut self.resampler {
                Some(resampler) => {
                    self.chunk = resampler.process(&self.stereo);
                }
                None => std::mem::swap(&mut self.chunk, &mut self.stereo),
            }
            if self.chunk.is_empty() {
                // The resampler holds the last few frames back until the
                // next chunk arrives; there is simply nothing to play yet.
                continue;
            }
            return Ok(Some(&self.chunk));
        }
    }

    /// Builds the resampler when the rate is first known, and again if a
    /// file changes rate part way through — which is legal in Ogg and which
    /// nothing else in the chain would survive.
    fn prepare(&mut self, rate: u32) {
        if rate == self.source_rate {
            return;
        }
        if self.source_rate != 0 {
            log::info!(
                "the track changed rate from {} to {rate} Hz",
                self.source_rate
            );
        }
        self.source_rate = rate;
        // A packet's timestamp is in the track's time base, and the window
        // of music inside the encoder's frames is in frames. The two are
        // the same thing only when the time base is the reciprocal of the
        // rate being decoded — which is the ordinary case, and is checked
        // rather than assumed because a container is free to count in
        // anything (an MP4 timescale, most obviously).
        self.timeline = self
            .time_base
            .is_some_and(|base| base.numer.get() == 1 && base.denom.get() == rate);
        match self.window.filter(|_| self.timeline) {
            Some(window) => log::debug!(
                "the music is frames {}..{:?} of what the file decodes to",
                window.start,
                window.end
            ),
            None => log::debug!(
                "the track does not say which of its frames are music, so all of them play"
            ),
        }
        self.resampler = Resampler::new(rate, self.out_rate, CHANNELS);
        if self.resampler.is_some() {
            log::info!(
                "decoding at {rate} Hz for an output at {} Hz",
                self.out_rate
            );
        }
    }

    /// Decodes to another rate from here on, for a device that was opened
    /// again at one. What the resampler held back goes with it, so this is
    /// for a caller about to seek, or one that has not decoded yet.
    pub(crate) fn set_out_rate(&mut self, rate: u32) {
        if rate == self.out_rate {
            return;
        }
        self.out_rate = rate;
        if self.source_rate != 0 {
            self.resampler = Resampler::new(self.source_rate, rate, CHANNELS);
        }
    }

    /// Jumps to a point in the track, by HTTP `Range` under the container
    /// (D12), and answers with where it actually landed — a seek lands on
    /// the packet boundary before the time asked for.
    pub(crate) fn seek(&mut self, to: Duration) -> Result<Duration> {
        let time = Time::try_from_secs_f64(to.as_secs_f64())
            .ok_or_else(|| anyhow!("{to:?} is not a time in this track"))?;
        let landed = self
            .reader
            .seek(
                SeekMode::Accurate,
                SeekTo::Time {
                    time,
                    track_id: Some(self.track_id),
                },
            )
            .map_err(|error| {
                classify(anyhow!("this track cannot be seeked: {error}"), &self.stats)
            })?;
        self.decoder.reset();
        // The resampler carries the tail of the audio before the jump, and
        // playing that after it would be a click.
        if self.source_rate != 0 {
            self.resampler = Resampler::new(self.source_rate, self.out_rate, CHANNELS);
        }
        self.chunk.clear();
        let landed = self
            .time_base
            .and_then(|base| base.calc_time(landed.actual_ts))
            .map(time_to_duration)
            .unwrap_or(to);
        Ok(landed)
    }
}

fn time_to_duration(time: Time) -> Duration {
    Duration::from_secs_f64(time.as_secs_f64().max(0.0))
}

/// What one packet says about itself, in the track's time base.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Timing {
    /// The timestamp of the first frame encoded in it, music or not.
    pts: i64,
    /// How many of its frames are music, or for MP3 how many there are:
    /// see [`Timing::trimmed`].
    dur: u64,
    trim_start: u64,
    trim_end: u64,
}

impl Timing {
    /// Whether a decoder that handed back `frames` has applied the trims.
    ///
    /// `dur` is meant to leave the trimmed frames out, and does for Ogg.
    /// Symphonia 0.6 counts them in for MP3, so there the trims are what is
    /// missing from it.
    fn trimmed(&self, frames: u64) -> bool {
        frames == self.dur || frames + self.trim_start + self.trim_end == self.dur
    }
}

/// The music inside the frames a track's encoder wrote.
///
/// Symphonia reports the encoder's warm-up and padding in two places, and
/// what a file has in them depends on its container:
///
/// - **On the packet** (`trim_start` / `trim_end`). MP3 takes them from the
///   LAME tag and Ogg from the granule positions; the MP3 and Vorbis
///   *decoders* then apply them themselves, and no other decoder does —
///   including `src/opus.rs`, which leaves an Opus file its padding.
/// - **On the track** (`delay` / `padding`), which nothing applies. For MP3
///   and Vorbis it repeats what is on the packets. Ogg Opus puts the
///   pre-skip here and nowhere else.
///
/// `start_ts + delay` is the first frame of music, except for MP3: its
/// frames are numbered from `-delay` so that the music starts at zero, but
/// `start_ts` says zero as well. The end is `num_frames` later, which is
/// exact for the containers that count only playable frames (MP3, FLAC,
/// MP4) and an over-estimate for Ogg, which counts the encoder's as well —
/// harmless, because Ogg reports its padding on the packets.
fn window(format: FormatId, track: &symphonia::core::formats::Track) -> Option<Window> {
    let start = if format == FORMAT_ID_MP3 {
        0
    } else {
        let delay = i64::from(track.delay.unwrap_or(0));
        track.start_ts.get().checked_add(delay)?
    };
    let end = track
        .num_frames
        .and_then(|frames| i64::try_from(frames).ok())
        .and_then(|frames| start.checked_add(frames));
    Some(Window { start, end })
}

/// What to drop from one decoded packet: the encoder's frames, and nothing
/// else.
///
/// `frames` is what the decoder produced, `most` the largest trim to
/// believe. A packet whose own trims have already been applied by its
/// decoder is recognised by its frame count ([`Timing::trimmed`]), which is
/// the only honest way to tell: symphonia leaves the choice to each decoder
/// and they disagree.
fn trim(packet: Timing, frames: usize, window: Option<Window>, most: u32) -> Trim {
    let mut head = 0;
    let mut tail = 0;
    let trims = packet.trim_start + packet.trim_end;
    // Where the frame at index 0 sits in the track. A decoder that trimmed
    // for us handed back the music, which starts `trim_start` in.
    let mut first = packet.pts;
    if trims > 0 && packet.trimmed(frames as u64) {
        first += packet.trim_start as i64;
    } else if trims > 0 {
        head = (packet.trim_start as usize).min(frames);
        tail = (packet.trim_end as usize).min(frames - head);
        first += head as i64;
    }
    let Some(window) = window else {
        return Trim { head, tail };
    };
    let held = frames.saturating_sub(head + tail) as i64;
    // How far this packet reaches outside the music, before being held to
    // the packet's own length: a warm-up the length of a second is this
    // build reading the file's timeline wrong rather than an encoder being
    // strange, and the check has to see the number it distrusts.
    let warm_up = window.start - first;
    let padding = match window.end {
        Some(end) => first + held - end,
        None => 0,
    };
    if warm_up > i64::from(most) || padding > i64::from(most) {
        log::warn!(
            "{warm_up} frames before the music and {padding} after it are not an encoder's; not trimming them"
        );
        return Trim { head, tail };
    }
    let warm_up = warm_up.clamp(0, held);
    let padding = padding.clamp(0, held - warm_up);
    Trim {
        head: head + warm_up as usize,
        tail: tail + padding as usize,
    }
}

/// Whatever the file holds, as interleaved stereo.
///
/// Mono plays on both sides. More than two channels keeps the first two,
/// which are the front pair in every layout symphonia reports: a proper
/// downmix of a surround file is a job this does not pretend to do, and a
/// surround file in a music library is rare enough to be a curiosity.
fn to_stereo(samples: &[f32], channels: usize, out: &mut Vec<f32>) {
    out.clear();
    match channels {
        0 => {}
        1 => {
            out.reserve(samples.len() * 2);
            for sample in samples {
                out.push(*sample);
                out.push(*sample);
            }
        }
        2 => out.extend_from_slice(samples),
        more => {
            let frames = samples.len() / more;
            out.reserve(frames * CHANNELS);
            for frame in 0..frames {
                out.push(samples[frame * more]);
                out.push(samples[frame * more + 1]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::num::NonZero;

    use symphonia::core::formats::Track;
    use symphonia::core::formats::well_known::{FORMAT_ID_FLAC, FORMAT_ID_OGG};
    use symphonia::core::units::Timestamp;

    /// One second of frames at 48 kHz, the cap the real decoder passes.
    const MOST: u32 = 48_000;

    fn track(delay: Option<u32>, start_ts: i64, num_frames: Option<u64>) -> Track {
        let mut track = Track::new(0);
        track.with_start_ts(Timestamp::new(start_ts));
        if let Some(delay) = delay {
            track.with_delay(delay);
        }
        if let Some(frames) = num_frames {
            track.with_num_frames(frames);
        }
        track
    }

    /// Opus in Ogg, as symphonia describes the fixture: the pre-skip is on
    /// the track and nothing applies it, the padding is on the last page's
    /// packets, and `num_frames` counts the encoder's frames as well as the
    /// music's. 8 seconds at 48 kHz, 312 frames of warm-up, 648 of padding.
    #[test]
    fn an_opus_track_loses_its_pre_skip() {
        let music = 384_000;
        let track = track(Some(312), 0, Some(music + 312 + 648));
        let window = window(FORMAT_ID_OGG, &track).expect("a window");
        assert_eq!(
            window,
            Window {
                start: 312,
                end: Some(385_272)
            }
        );
        // The first packet: 960 frames decoded, the first 312 of them the
        // encoder warming up.
        let first = Timing {
            pts: 0,
            dur: 960,
            ..Timing::default()
        };
        assert_eq!(
            trim(first, 960, Some(window), MOST),
            Trim { head: 312, tail: 0 }
        );
        // The middle of the track is untouched.
        let middle = Timing {
            pts: 96_000,
            dur: 960,
            ..Timing::default()
        };
        assert_eq!(trim(middle, 960, Some(window), MOST), Trim::default());
        // The last packet carries its padding on the packet, and the
        // decoder did not apply it: 960 decoded, 312 of them music.
        let last = Timing {
            pts: 384_000,
            dur: 312,
            trim_start: 0,
            trim_end: 648,
        };
        assert_eq!(
            trim(last, 960, Some(window), MOST),
            Trim { head: 0, tail: 648 }
        );
    }

    /// MP3, as symphonia describes a file from LAME: the delay is on the
    /// track, which says it starts at zero, and on the first packet, which
    /// is numbered from `-delay`. The decoder trims by itself, and `dur`
    /// counts what it trimmed. Nothing is left to do here.
    #[test]
    fn an_mp3_is_trimmed_by_its_decoder_alone() {
        let music = 441_000;
        let track = track(Some(1_105), 0, Some(music));
        let window = window(FORMAT_ID_MP3, &track).expect("a window");
        assert_eq!(
            window,
            Window {
                start: 0,
                end: Some(441_000)
            }
        );
        let packet = |pts, trim_start, trim_end| Timing {
            pts,
            dur: 1_152,
            trim_start,
            trim_end,
        };
        for (packet, frames) in [
            (packet(-1_105, 1_105, 0), 47),
            (packet(47, 0, 0), 1_152),
            (packet(440_111, 0, 263), 889),
        ] {
            assert_eq!(
                trim(packet, frames, Some(window), MOST),
                Trim::default(),
                "{packet:?} lost music"
            );
        }
    }

    /// Vorbis packets are trimmed by their decoder too, and there `dur`
    /// leaves the trimmed frames out. The frame count decides: a decoder
    /// that trimmed handed back `dur` frames, one that did not handed back
    /// all of them.
    #[test]
    fn a_decoder_that_trimmed_for_us_is_not_trimmed_twice() {
        let track = track(Some(64), -64, Some(352_800));
        let window = window(FORMAT_ID_OGG, &track).expect("a window");
        assert_eq!(window.start, 0);
        let packet = Timing {
            pts: -64,
            dur: 960,
            trim_start: 64,
            trim_end: 0,
        };
        // 960 frames back for a packet whose music is 960 frames long: the
        // decoder dropped the warm-up already.
        assert_eq!(trim(packet, 960, Some(window), MOST), Trim::default());
        // The same packet from a decoder that did not: 1024 frames back,
        // and the first 64 are the encoder's.
        assert_eq!(
            trim(packet, 1_024, Some(window), MOST),
            Trim { head: 64, tail: 0 }
        );
    }

    /// FLAC has no encoder delay and its frame count is the music's, so
    /// every frame of every packet is kept — including the short last one.
    #[test]
    fn a_track_without_an_encoder_delay_keeps_every_frame() {
        let whole = window(FORMAT_ID_FLAC, &track(None, 0, Some(441_000))).expect("a window");
        for pts in [0, 220_500, 436_904] {
            let packet = Timing {
                pts,
                dur: 4_096,
                ..Timing::default()
            };
            assert_eq!(
                trim(packet, 4_096, Some(whole), MOST),
                Trim::default(),
                "the packet at {pts} lost frames"
            );
        }
        // A track that will not say how long it is keeps its tail.
        let endless = window(FORMAT_ID_FLAC, &track(None, 0, None)).expect("a window");
        assert_eq!(endless.end, None);
    }

    /// The guard: if the sums say a second of the track is the encoder
    /// warming up, the sums are wrong about the file and a click at the
    /// join is the lesser mistake.
    #[test]
    fn a_trim_that_looks_wrong_is_not_applied() {
        let window = Window {
            start: 100_000,
            end: Some(200_000),
        };
        let packet = Timing {
            pts: 0,
            dur: 1_024,
            ..Timing::default()
        };
        assert_eq!(trim(packet, 1_024, Some(window), MOST), Trim::default());
        // And with no window at all — a container that counts time in
        // something other than frames — nothing is trimmed either.
        assert_eq!(trim(packet, 1_024, None, MOST), Trim::default());
    }

    /// A time base that is not one over the rate makes the window
    /// meaningless, which is what the decoder checks before using it.
    #[test]
    fn only_a_frame_counting_time_base_is_a_frame_count() {
        let frames = TimeBase::new(
            NonZero::new(1).expect("one"),
            NonZero::new(44_100).expect("44100"),
        );
        assert!(frames.numer.get() == 1 && frames.denom.get() == 44_100);
        let milliseconds = TimeBase::new(
            NonZero::new(1).expect("one"),
            NonZero::new(1_000).expect("1000"),
        );
        assert!(milliseconds.denom.get() != 44_100);
    }

    #[test]
    fn mono_plays_on_both_sides() {
        let mut out = Vec::new();
        to_stereo(&[0.5, -0.25], 1, &mut out);
        assert_eq!(out, vec![0.5, 0.5, -0.25, -0.25]);
    }

    #[test]
    fn stereo_passes_through() {
        let mut out = Vec::new();
        to_stereo(&[0.1, 0.2, 0.3, 0.4], 2, &mut out);
        assert_eq!(out, vec![0.1, 0.2, 0.3, 0.4]);
    }

    /// A surround file keeps its front pair rather than refusing to play.
    #[test]
    fn more_channels_keep_the_front_pair() {
        let mut out = Vec::new();
        let frames = [
            [1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
            [7.0, 8.0, 9.0, 10.0, 11.0, 12.0],
        ]
        .concat();
        to_stereo(&frames, 6, &mut out);
        assert_eq!(out, vec![1.0, 2.0, 7.0, 8.0]);
    }

    /// Scratch buffers are reused between packets, so what was in them
    /// before must never leak into the next chunk.
    #[test]
    fn the_scratch_buffer_does_not_leak_between_chunks() {
        let mut out = vec![9.0; 16];
        to_stereo(&[0.1, 0.2], 2, &mut out);
        assert_eq!(out, vec![0.1, 0.2]);
    }
}

#[cfg(test)]
pub(crate) mod stall_tests {
    use super::*;

    use crate::engine::source::tests::{Server, Silence, http};

    const RATE: u32 = 44_100;

    /// Stereo 16-bit PCM in a WAV at `rate`, `frames` long.
    pub(crate) fn wav(frames: usize, rate: u32) -> Vec<u8> {
        wav_of(frames, rate, |frame| ((frame % 100) as i16 - 50) * 300)
    }

    /// The same, with `sample` in both channels of each frame.
    pub(crate) fn wav_of(frames: usize, rate: u32, sample: impl Fn(usize) -> i16) -> Vec<u8> {
        let data = (frames * 4) as u32;
        let mut file = Vec::with_capacity(44 + data as usize);
        file.extend_from_slice(b"RIFF");
        file.extend_from_slice(&(36 + data).to_le_bytes());
        file.extend_from_slice(b"WAVEfmt ");
        file.extend_from_slice(&16_u32.to_le_bytes());
        file.extend_from_slice(&1_u16.to_le_bytes());
        file.extend_from_slice(&2_u16.to_le_bytes());
        file.extend_from_slice(&rate.to_le_bytes());
        file.extend_from_slice(&(rate * 4).to_le_bytes());
        file.extend_from_slice(&4_u16.to_le_bytes());
        file.extend_from_slice(&16_u16.to_le_bytes());
        file.extend_from_slice(b"data");
        file.extend_from_slice(&data.to_le_bytes());
        for sample in (0..frames).map(sample) {
            file.extend_from_slice(&sample.to_le_bytes());
            file.extend_from_slice(&sample.to_le_bytes());
        }
        file
    }

    fn stream(server: &Server, size: usize) -> Stream {
        Stream {
            url: server.url.clone(),
            id: "1".into(),
            size: Some(size as u64),
            suffix: Some("wav".into()),
            mime: None,
            kbps: None,
            bit_depth: None,
            cache: None,
        }
    }

    /// What the engine sees of a dead route under a playing song: an error
    /// it can tell from a broken file, and a song that opens again where
    /// its sound got to and plays to its end, nothing skipped.
    #[test]
    fn a_song_whose_audio_stops_arriving_opens_again_where_it_got_to() {
        let frames = 2 * RATE as usize;
        let file = wav(frames, RATE);
        // The third request: symphonia reads the head, then the tail for
        // metadata, and then plays from the start.
        let server = Server::new(
            file.clone(),
            Silence::At {
                request: 2,
                byte: file.len() / 2,
            },
        );
        let http = http();

        let mut decoder = Decoder::open(http.clone(), stream(&server, file.len()), RATE).unwrap();
        let mut played = 0;
        let error = loop {
            match decoder.next() {
                Ok(Some(chunk)) => played += chunk.len() / 2,
                Ok(None) => panic!(
                    "the song ended where its audio stopped {:?}",
                    server.asked()
                ),
                Err(error) => break error,
            }
        };
        assert!(stalled(&error), "{error:#}");
        assert!(played > 0 && played < frames, "{played}");

        let at = Duration::from_secs_f64(played as f64 / f64::from(RATE));
        let mut decoder = Decoder::open(http, stream(&server, file.len()), RATE).unwrap();
        let landed = decoder.seek(at).unwrap();
        let mut rest = 0;
        while let Some(chunk) = decoder.next().unwrap() {
            rest += chunk.len() / 2;
        }
        let landed = (landed.as_secs_f64() * f64::from(RATE)).round() as usize;
        assert!(landed <= played, "{landed} after {played}");
        assert_eq!(landed + rest, frames);
    }

    /// A server that answers, however unhelpfully, is not a dead route:
    /// that song fails as it always did.
    #[test]
    fn a_refusal_is_not_a_stall() {
        use crate::api::subsonic::headers::tests::{Listener, reply};
        let server = Listener::new("127.0.0.1", |_| reply("404 Not Found", "", "gone"));
        let stream = Stream {
            url: format!("{}/rest/stream.view?id=1", server.base),
            id: "1".into(),
            size: None,
            suffix: None,
            mime: None,
            kbps: None,
            bit_depth: None,
            cache: None,
        };
        let error = Decoder::open(http(), stream, RATE)
            .err()
            .expect("nothing to play");
        assert!(!stalled(&error), "{error:#}");
    }
}

#[cfg(test)]
pub(crate) mod format_tests {
    use super::*;

    use super::stall_tests::{wav, wav_of};
    use crate::engine::source::tests::{Server, Silence, http};

    /// A tenth of a second of WAV at `rate`, served whole and opened for
    /// an output at `out_rate`. The server calls it 1411 kbps and says it
    /// is `size` bytes long, or as long as it is.
    pub(crate) fn served(rate: u32, out_rate: u32, size: Option<u64>) -> Decoder {
        opened(wav(rate as usize / 10, rate), out_rate, size)
    }

    /// `ms` milliseconds of one steady `level`, which tells the song from
    /// another when it is played. At 44.1 kHz, for an output that is too.
    pub(crate) fn steady(ms: u32, level: i16) -> Decoder {
        let file = wav_of(44_100 * ms as usize / 1_000, 44_100, |_| level);
        opened(file, 44_100, None)
    }

    fn opened(file: Vec<u8>, out_rate: u32, size: Option<u64>) -> Decoder {
        opened_as("wav", file, out_rate, size)
    }

    fn opened_as(suffix: &str, file: Vec<u8>, out_rate: u32, size: Option<u64>) -> Decoder {
        let server = Server::new(file.clone(), Silence::Never);
        let stream = Stream {
            url: server.url.clone(),
            id: "1".into(),
            size: Some(size.unwrap_or(file.len() as u64)),
            suffix: Some(suffix.into()),
            mime: None,
            kbps: Some(1_411),
            bit_depth: Some(24),
            cache: None,
        };
        Decoder::open(http(), stream, out_rate).expect("it opens")
    }

    /// The song `tone.<suffix>` of `tests/fixtures/audio`, opened for an
    /// output at `rate`, which is its own.
    fn encoded(suffix: &str, rate: u32) -> Decoder {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/audio/tone")
            .with_extension(suffix);
        let file = std::fs::read(path).expect("a fixture");
        opened_as(suffix, file, rate, None)
    }

    /// The tone those songs were encoded from, a sample for each frame.
    fn tone(rate: u32) -> Vec<f32> {
        (0..=rate / 4)
            .map(|frame| {
                let t = f64::from(frame) / f64::from(rate);
                let turns = 300.0 * t + 1_000.0 * t * t;
                0.5 * (std::f64::consts::TAU * turns).sin() as f32
            })
            .collect()
    }

    /// Everything `decoder` still has, a sample for each frame.
    fn rest_of(mut decoder: Decoder) -> Vec<f32> {
        let mut heard = Vec::new();
        while let Some(chunk) = decoder.next().expect("it decodes") {
            heard.extend(chunk.iter().step_by(CHANNELS));
        }
        heard
    }

    /// How far the worst frame of `heard` is from its frame of `tone`.
    fn furthest(heard: &[f32], tone: &[f32]) -> f32 {
        let off = |(heard, tone): (&f32, &f32)| (heard - tone).abs();
        heard.iter().zip(tone).map(off).fold(0.0, f32::max)
    }

    /// Encoders put silence around the music, and each of these files says
    /// how much in its own way: see [`window`]. All of the music plays and
    /// nothing else, so two songs join without a gap or a jump.
    #[test]
    fn an_encoded_song_plays_from_its_first_frame_to_its_last() {
        for (suffix, rate) in [("mp3", 44_100), ("ogg", 44_100), ("opus", 48_000)] {
            let (heard, tone) = (rest_of(encoded(suffix, rate)), tone(rate));
            assert_eq!(heard.len(), tone.len(), "{suffix}");
            let furthest = furthest(&heard, &tone);
            assert!(furthest < 0.05, "{suffix}: {furthest} from the tone");
        }
    }

    /// A seek into the first packets of an MP3 plays from where it says it
    /// landed, rather than from the end of the encoder's delay after that.
    #[test]
    fn an_mp3_plays_from_where_a_seek_landed() {
        let tone = tone(44_100);
        for ms in [0, 10, 40, 100] {
            let mut decoder = encoded("mp3", 44_100);
            let landed = decoder.seek(Duration::from_millis(ms)).expect("it seeks");
            assert!(landed <= Duration::from_millis(ms), "{landed:?}");
            let from = (landed.as_secs_f64() * 44_100.0).round() as usize;
            let heard = rest_of(decoder);
            assert_eq!(heard.len(), tone.len() - from, "{ms} ms");
            // An MP3 packet builds on those before it, so the first few after
            // a jump are not yet the music.
            let caught_up = 3 * 1_152;
            let furthest = furthest(&heard[caught_up..], &tone[from + caught_up..]);
            assert!(furthest < 0.05, "{ms} ms: {furthest} from the tone");
        }
    }

    /// The codec, the rate and the bit depth are the file's own, from its
    /// header rather than the server, which says 24 bits for this 16-bit
    /// file. The server's bitrate is the stream's only while the stream
    /// is the file the server described.
    #[test]
    fn the_format_is_what_the_decoder_has() {
        let format = served(44_100, 44_100, None).format("sonic:track:1");
        assert_eq!(
            format,
            Format {
                uri: "sonic:track:1".into(),
                codec: "pcm_s16le",
                sample_rate: Some(44_100),
                bit_depth: Some(16),
                kbps: Some(1_411),
                output_rate: None,
            }
        );
        assert_eq!(format.label(), "PCM 16/44.1");

        // A stream of another length than the file is something the server
        // made of it, and the file's bitrate is not its own.
        let transcoded = served(44_100, 44_100, Some(1)).format("sonic:track:1");
        assert_eq!(transcoded.kbps, None);
        assert_eq!(transcoded.bit_depth, Some(16));
    }

    /// A device at another rate shows as the output, until it is the
    /// song's own rate again.
    #[test]
    fn a_resampled_song_names_the_output_rate() {
        let mut decoder = served(44_100, 48_000, None);
        assert_eq!(decoder.format("sonic:track:1").output_rate, Some(48_000));
        while decoder.next().expect("it decodes").is_some() {}
        let format = decoder.format("sonic:track:1");
        assert_eq!(format.sample_rate, Some(44_100), "the decoded rate");
        assert_eq!(format.output_rate, Some(48_000));
        decoder.set_out_rate(44_100);
        assert_eq!(decoder.format("sonic:track:1").output_rate, None);
    }
}
