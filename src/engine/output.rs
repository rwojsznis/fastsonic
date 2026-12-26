//! The audio device, and the clock that says how much of what was fed to it
//! has actually been heard.
//!
//! The device handling itself — which device, what buffer, following the
//! system default when it moves — is `src/sink.rs`'s, shared rather than
//! copied: that code was tuned per platform (`buffer_ms`, commit `41dee71`)
//! and there should not be two of it. What is new here is that the rate is
//! no longer one number for the life of the program. The old service sent one codec
//! at 44.1 kHz; a music library has 48 kHz Opus next to 44.1 kHz FLAC, so
//! the device is opened once and the engine converts each track to its rate
//! (`src/resample.rs`).
//!
//! Failure is soft, for the reason `src/sink.rs` exists: a release build
//! aborts on panic, and a machine with no sound card must get a message in
//! the interface instead.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering, fence};
use std::time::{Duration, Instant};

use cpal::traits::DeviceTrait;
use rodio::Source;

use crate::sink::{DefaultWatch, DeviceStream, ErrorHook, OpenError, open_stream, pick_device};

/// The chain is stereo, from the decoder to the device.
pub(crate) const CHANNELS: usize = 2;

/// The rate to ask the device for. Not a promise about the music: it is
/// where most of a library is, so it is the rate that converts nothing most
/// of the time. The device decides in the end, and whatever it says the
/// engine converts to.
pub(crate) const PREFERRED_RATE: u32 = 44_100;

/// How much sound the engine tries to keep in front of the device. Enough
/// that a slow read does not empty it, short enough that a pause or a seek
/// is not heard late.
pub(crate) const TARGET_QUEUE: Duration = Duration::from_millis(500);

/// How long Play takes to come up, and Pause to go down: long enough not
/// to click, short enough that the button feels like it does it at once.
const TRANSPORT_FADE: Duration = Duration::from_millis(50);

/// How long a change of volume takes to arrive. rodio would apply it in one
/// step, which clicks when the slider jumps.
const VOLUME_RAMP: Duration = Duration::from_millis(30);

/// How long a playing stream's clock may stand still before it counts as
/// stuck: a few times the longest device buffer, and longer than any chunk.
const STALL: Duration = Duration::from_secs(2);

/// How long a device that went away may take to open again before playback
/// stops. The first try often fails, because the system is still moving its
/// sound over, and one a moment later works.
const REOPEN_GRACE: Duration = Duration::from_secs(2);

/// How often it is tried meanwhile.
const REOPEN_EVERY: Duration = Duration::from_millis(100);

/// How much silence the device takes before it rests. It holds sound that it
/// has taken and not yet played, and resting it at once would keep that for
/// the next Play, which would begin with the end of the song before. More
/// than the longest buffer Settings allows and what a sound server adds.
const REST_AFTER: Duration = Duration::from_secs(1);

/// What a look at the device found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Maintained {
    /// It plays on, or has nothing to play.
    Unchanged,
    /// It went away and has not opened again yet. Nothing plays meanwhile,
    /// and [`Output::heard`] stays where the speaker had got to.
    Away,
    /// It was opened again, and what was queued went with the old one.
    /// This is where the speaker had got to, `None` with nothing heard
    /// since the last [`Output::restart`].
    Reopened(Option<Heard>),
}

/// Wakes the engine once the device has made room in a full queue. It is
/// called on the device's own thread, so it must not wait on anything.
pub(crate) type Waker = Arc<dyn Fn() + Send + Sync>;

/// Which track a chunk of sound belongs to.
///
/// Two tracks are in the sink at a gapless join (P3.4), and the interface
/// must hear about the second one when the *speaker* reaches it rather than
/// when the decoder does — half a second earlier. So everything appended
/// carries a tag, and [`Output::heard`] says which tag is coming out.
pub(crate) type Token = u64;

/// What the device is playing right now: which track, and how far into it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Heard {
    pub(crate) token: Token,
    pub(crate) position: Duration,
}

/// The device, once it is open.
struct Stream {
    sink: rodio::Sink,
    /// Paused once Pause or the last song has played out, so a player at
    /// rest costs the device and the mixer nothing.
    stream: DeviceStream,
    /// The name of the device the stream was opened on.
    device_name: Option<String>,
    /// Set from the audio thread when the stream dies (device unplugged).
    failed: Arc<AtomicBool>,
    /// The rate the device runs at. Everything appended is at this rate.
    rate: u32,
    clock: QueueClock,
    /// The track appended last, and who has it.
    track: Option<(Token, Arc<Claim>)>,
    /// Whether anything has been appended since the last reset.
    fed: bool,
    last_append: Option<Instant>,
    /// Sample-clocked Play/Pause ramp, after the visualizer tap and before
    /// output volume.
    transport: Arc<Envelope>,
    /// The output volume, on the same sample clock. It lives here rather
    /// than on the sink so that a ramp crosses a restart's new sink.
    volume: Arc<VolumeRamp>,
    /// Pause waits for the ramp to reach silence before pausing rodio.
    pause_pending: bool,
    /// With nothing more to give the device: how many frames it will have
    /// taken when it has played all the sound among them, and rests.
    rest_at: Option<u64>,
    /// The device's underruns, as last logged.
    underruns: Underruns,
}

impl Stream {
    fn new(
        mut stream: DeviceStream,
        device_name: Option<String>,
        failed: Arc<AtomicBool>,
        volume: f32,
        playing: bool,
    ) -> Self {
        let rate = stream.sample_rate;
        let sink = rodio::Sink::connect_new(&stream.mixer);
        let transport = if playing {
            Envelope::rising(rate)
        } else {
            sink.pause();
            stream.pause(&failed);
            Envelope::closed(rate)
        };
        Self {
            sink,
            stream,
            device_name,
            failed,
            rate,
            clock: QueueClock::default(),
            track: None,
            fed: false,
            last_append: None,
            transport,
            volume: VolumeRamp::at(rate, volume),
            pause_pending: false,
            rest_at: None,
            underruns: Underruns::default(),
        }
    }

    fn failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }

    /// Logs the gaps the device played since the last line, if it is time.
    fn log_underruns(&mut self, now: Instant) {
        let count = self.stream.underruns();
        if let Some(new) = self.underruns.take_new(count, now) {
            log::warn!("audio device underran {new} times; {count} since the output opened");
        }
    }

    fn resume_device(&mut self) {
        self.rest_at = None;
        self.stream.resume(&self.failed);
    }

    /// Has the device rest once it has played what it holds: see
    /// [`REST_AFTER`].
    fn rest_device(&mut self) {
        let silence = u64::from(self.rate) * REST_AFTER.as_millis() as u64 / 1_000;
        self.rest_at = Some(self.stream.taken() + silence);
    }
}

/// What is kept of a device that went away, until it opens again.
struct Lost {
    /// Where the speaker had got to, `None` with nothing heard since the
    /// last [`Output::restart`].
    heard: Option<Heard>,
    /// The rate it ran at.
    rate: u32,
    /// When it first would not open again, and when it last would not.
    /// Forgotten by Pause, so that Play gives it the whole wait.
    refused: Option<(Instant, Instant)>,
}

/// Opens a stream on the device named, or on the system's default, with a
/// buffer this long, at this gain, and playing or at rest.
type Opener = Box<dyn FnMut(Option<&str>, u32, f32, bool) -> Result<Stream, OpenError>>;

pub(crate) struct Output {
    /// The device name from Settings; `None` means the system default.
    device: Option<String>,
    buffer_ms: u32,
    on_error: ErrorHook,
    opener: Opener,
    open: Option<Stream>,
    /// Set only while `open` is not.
    lost: Option<Lost>,
    watch: Option<DefaultWatch>,
    /// The interface's volume, 0..=`u16::MAX`.
    volume: u16,
    /// Desired transport state, including before the device is opened.
    playing: bool,
    /// What is in the sink, counted for the engine's wait for room.
    room: Arc<Room>,
    /// Watches a playing stream for a clock that stands still.
    stall: Option<Stall>,
}

impl Output {
    pub(crate) fn new(
        device: Option<String>,
        buffer_ms: u32,
        volume: u16,
        on_error: ErrorHook,
        on_room: Waker,
    ) -> Self {
        #[cfg(windows)]
        crate::sink::hold_com();
        Self {
            device,
            buffer_ms,
            on_error,
            opener: Box::new(open_device),
            open: None,
            lost: None,
            watch: None,
            volume,
            playing: false,
            room: Room::new(on_room),
            stall: None,
        }
    }

    /// The rate everything appended has to be at, opening the device if it
    /// is not open yet, or again if it died or the default moved since.
    ///
    /// For a device that went away and is not back this is the rate it had,
    /// so that a track can be opened meanwhile. It may come back at another,
    /// which [`Output::maintain`] tells the engine.
    pub(crate) fn rate(&mut self) -> Result<u32, String> {
        self.rate_at(Instant::now())
    }

    fn rate_at(&mut self, now: Instant) -> Result<u32, String> {
        if self.must_reopen() {
            self.lose();
        }
        self.recover(now)?;
        match &self.lost {
            Some(lost) => Ok(lost.rate),
            None => Ok(self.ensure_open()?.rate),
        }
    }

    /// The same, for a caller that must not open a device to ask — the
    /// engine reads it every time round its loop so the chain's filters
    /// follow the device when the system default moves to one running at
    /// another rate. `None` while nothing is open, when there is no rate to
    /// follow.
    pub(crate) fn current_rate(&self) -> Option<u32> {
        self.open.as_ref().map(|stream| stream.rate)
    }

    /// Keeps a playing device playing, for the engine to call every time
    /// round its loop. The device is opened again when it failed, when the
    /// system's default output moved (headphones connected, or a new
    /// default chosen) and Settings names none, or when its clock stood
    /// still for [`STALL`] while playing: a stream can stop asking for
    /// sound without reporting an error, and then nothing would ever make
    /// room in the queue. Only a device that stays away for
    /// [`REOPEN_GRACE`] is an error.
    pub(crate) fn maintain(&mut self) -> Result<Maintained, String> {
        self.maintain_at(Instant::now())
    }

    fn maintain_at(&mut self, now: Instant) -> Result<Maintained, String> {
        if let Some(stream) = &mut self.open {
            stream.log_underruns(now);
            if !self.must_reopen() {
                if !self.stalled(now) {
                    return Ok(Maintained::Unchanged);
                }
                log::warn!("the audio output stopped playing for {STALL:?}; opening it again");
            }
            self.lose();
        }
        self.recover(now)
    }

    /// Whether the device went away and has not opened again yet.
    pub(crate) fn away(&self) -> bool {
        self.lost.is_some()
    }

    /// Lets go of a stream that has to be opened again, keeping its place.
    fn lose(&mut self) {
        let heard = self.heard();
        self.stall = None;
        if let Some(stream) = self.open.take() {
            self.lost = Some(Lost {
                heard,
                rate: stream.rate,
                refused: None,
            });
        }
    }

    /// Opens a lost device again, when it is time for a try. Only the first
    /// refusal is logged, and only the one that ends the wait is an error.
    fn recover(&mut self, now: Instant) -> Result<Maintained, String> {
        let Some(mut lost) = self.lost.take() else {
            return Ok(Maintained::Unchanged);
        };
        let due = lost
            .refused
            .is_none_or(|(_, last)| now.duration_since(last) >= REOPEN_EVERY);
        if due {
            let error = match self.open_now() {
                Ok(()) => return Ok(Maintained::Reopened(lost.heard)),
                Err(error) => error,
            };
            let first = lost.refused.map_or(now, |(first, _)| first);
            if now.duration_since(first) >= REOPEN_GRACE {
                return Err(self.gone(&error));
            }
            if lost.refused.is_none() {
                log::warn!("{error}; trying again for {REOPEN_GRACE:?}");
            }
            lost.refused = Some((first, now));
        }
        self.lost = Some(lost);
        Ok(Maintained::Away)
    }

    /// Whether the open stream is meant to be playing and its clock has
    /// not moved for [`STALL`].
    fn stalled(&mut self, now: Instant) -> bool {
        let Some(stream) = &self.open else {
            return false;
        };
        if !self.playing || stream.sink.is_paused() || stream.sink.empty() {
            self.stall = None;
            return false;
        }
        let progress = (self.room.played(), stream.sink.get_pos());
        match &mut self.stall {
            Some(stall) => stall.observe(progress, now),
            None => {
                self.stall = Some(Stall::new(progress, now));
                false
            }
        }
    }

    /// Opens the device if it is not open.
    fn ensure_open(&mut self) -> Result<&mut Stream, String> {
        if self.open.is_none() {
            self.open_now().map_err(|error| self.gone(&error))?;
            self.lost = None;
        }
        Ok(self.open.as_mut().expect("just opened"))
    }

    fn open_now(&mut self) -> Result<(), OpenError> {
        let volume = attenuation(self.volume);
        let stream = (self.opener)(self.device.as_deref(), self.buffer_ms, volume, self.playing)?;
        self.open = Some(stream);
        Ok(())
    }

    /// Reports a device that will not open, and returns the message.
    fn gone(&self, error: &OpenError) -> String {
        let message = error.to_string();
        log::error!("{message}");
        (self.on_error)(message.clone());
        message
    }

    /// Whether the open stream has to be opened again: it died, or the
    /// system's default output moved and Settings did not name a device.
    fn must_reopen(&mut self) -> bool {
        let Some(open) = &self.open else {
            return false;
        };
        if open.failed() {
            log::warn!("the audio output stopped working; reopening it");
            return true;
        }
        self.default_moved()
    }

    /// Whether the system's default output is no longer the open one, as
    /// long as Settings did not name a device.
    ///
    /// Windows and macOS need explicit polling; PipeWire and PulseAudio move
    /// streams themselves, and ALSA's answer does not change.
    fn default_moved(&mut self) -> bool {
        if cfg!(target_os = "linux") || self.device.is_some() {
            return false;
        }
        let Some(open) = &self.open else {
            return false;
        };
        let watch = self.watch.get_or_insert_with(DefaultWatch::start);
        let current = watch.name();
        if current.is_some() && current != open.device_name {
            log::info!(
                "the default audio output is now {}; moving playback to it",
                current.as_deref().unwrap_or("[unknown device]")
            );
            return true;
        }
        false
    }

    /// Hands one decoded chunk to the device and answers with how long it
    /// is. `samples` are interleaved stereo at [`Output::rate`]; `token`
    /// says which track they belong to and `from` where in that track they
    /// start, which together are what [`Output::heard`] reports back.
    pub(crate) fn append(
        &mut self,
        samples: &[f32],
        token: Token,
        from: Duration,
    ) -> Result<Duration, String> {
        if samples.is_empty() {
            return Ok(Duration::ZERO);
        }
        let room = Arc::clone(&self.room);
        // An open device is used as it is, even one that failed or that the
        // default moved away from: `maintain` opens it again and keeps the
        // speaker's place, where opening it here would skip what is queued.
        if self.open.is_none() {
            self.ensure_open()?;
        }
        let stream = self.open.as_mut().expect("just opened");
        if !stream.sink.is_paused() {
            stream.resume_device();
        }
        let frames = samples.len() / CHANNELS;
        let now = Instant::now();
        if stream.fed && stream.sink.empty() && !stream.sink.is_paused() {
            let late = stream
                .last_append
                .map(|last| now.duration_since(last).as_millis())
                .unwrap_or(0);
            log::warn!("audio queue ran dry; the next chunk arrived after {late} ms");
        }
        let source = rodio::buffer::SamplesBuffer::new(
            CHANNELS as rodio::ChannelCount,
            stream.rate as rodio::SampleRate,
            samples,
        );
        room.appended(frames as u64);
        if stream.track.as_ref().is_none_or(|(last, _)| *last != token) {
            stream.track = Some((token, Arc::default()));
        }
        let (_, claim) = stream.track.as_ref().expect("the track just named");
        stream.sink.append(TransitionSource::new(
            source,
            Arc::clone(&stream.transport),
            Arc::clone(&stream.volume),
            room,
            Arc::clone(claim),
        ));
        let dur = Duration::from_secs_f64(frames as f64 / f64::from(stream.rate));
        stream.clock.push(Chunk { dur, token, from });
        stream.fed = true;
        stream.last_append = Some(now);
        Ok(dur)
    }

    /// Takes back a track appended behind another, so that the device plays
    /// none of it and the queue ends where the other track does. `false` if
    /// the device has begun it, which makes it the one being heard.
    pub(crate) fn take_back(&self, token: Token) -> bool {
        self.open
            .as_ref()
            .and_then(|stream| stream.track.as_ref())
            .filter(|(last, _)| *last == token)
            // Nothing of it is queued, here or on a device that went away.
            .is_none_or(|(_, claim)| claim.take_back())
    }

    /// Arms the wake for when the device has played `refill` of what is
    /// queued, for a caller about to wait for it. `false` when nothing is
    /// queued and there is no room to wait for.
    pub(crate) fn wait_for_room(&self, refill: Duration) -> bool {
        let Some(stream) = &self.open else {
            return false;
        };
        let frames = u64::from(stream.rate) * refill.as_millis() as u64 / 1_000;
        self.room.arm(frames)
    }

    /// The wait is over, however it ended.
    pub(crate) fn stop_waiting(&self) {
        self.room.disarm();
    }

    /// How much sound is waiting to be heard.
    pub(crate) fn queued(&mut self) -> Duration {
        match &mut self.open {
            Some(stream) => {
                settle(stream);
                stream.clock.queued(stream.sink.len())
            }
            None => Duration::ZERO,
        }
    }

    /// The same, to the frame the device is actually on rather than to the
    /// front of the chunk it is in. This is how far in front of the music
    /// everything upstream is — what the visualisers have to look back
    /// through so that they move with the speaker (P3.8).
    pub(crate) fn ahead(&mut self) -> Duration {
        match &mut self.open {
            Some(stream) => {
                settle(stream);
                stream.clock.ahead(stream.sink.len(), stream.sink.get_pos())
            }
            None => Duration::ZERO,
        }
    }

    /// What the device is playing: the track the sound belongs to and how
    /// far into it the speaker has got. It counts what the device has
    /// taken, not what the decoder has produced, so it neither runs half a
    /// second ahead of the music nor announces the next track early.
    ///
    /// `None` before anything has been appended since the last
    /// [`Output::restart`].
    pub(crate) fn heard(&mut self) -> Option<Heard> {
        let Some(stream) = &mut self.open else {
            return self.lost.as_ref()?.heard;
        };
        settle(stream);
        stream.clock.heard(stream.sink.len(), stream.sink.get_pos())
    }

    /// Whether everything appended has been played.
    pub(crate) fn drained(&mut self) -> bool {
        let Some(stream) = &mut self.open else {
            return true;
        };
        settle(stream);
        stream.sink.empty()
    }

    pub(crate) fn play(&mut self) {
        self.playing = true;
        if let Some(stream) = &mut self.open {
            stream.resume_device();
            stream.pause_pending = false;
            stream.transport.fade_in();
            stream.sink.play();
        }
    }

    pub(crate) fn pause(&mut self) {
        self.playing = false;
        if let Some(lost) = &mut self.lost {
            lost.refused = None;
        }
        if let Some(stream) = &mut self.open {
            stream.transport.fade_out();
            stream.pause_pending = true;
            settle(stream);
        }
    }

    /// A pending Pause needs short engine ticks until its sample-clocked ramp
    /// has reached silence; no thread waits for the device.
    pub(crate) fn transitioning(&self) -> bool {
        self.open
            .as_ref()
            .is_some_and(|stream| stream.pause_pending)
    }

    /// Throws away what is queued and starts the clock again, for a seek or
    /// a new track.
    ///
    /// It replaces the sink rather than calling `rodio::Sink::clear`, which
    /// waits for the queue to empty: nothing on the audio thread may wait on
    /// the device, and a fresh sink on the same stream costs a channel.
    pub(crate) fn restart(&mut self, playing: bool) {
        self.playing = playing;
        // One that is away comes back to where the jump goes, not to the
        // place it was lost at.
        if let Some(lost) = &mut self.lost {
            lost.heard = None;
            if !playing {
                lost.refused = None;
            }
        }
        let Some(stream) = &mut self.open else {
            return;
        };
        stream.sink = rodio::Sink::connect_new(&stream.stream.mixer);
        stream.pause_pending = false;
        if playing {
            stream.resume_device();
            stream.transport.fade_in();
        } else {
            stream.transport.close();
            stream.sink.pause();
            stream.rest_device();
        }
        stream.clock.reset();
        stream.fed = false;
        stream.last_append = None;
    }

    /// The volume applies at the output, so a change is heard at once
    /// rather than after the half second already queued.
    pub(crate) fn set_volume(&mut self, volume: u16) {
        self.volume = volume;
        if let Some(stream) = &self.open {
            stream.volume.set(attenuation(volume));
        }
    }
}

/// Finishes a Pause whose fade has gone to the device, and has the device
/// stop asking for sound once it has played that too. The engine looks at
/// the queue every time round its loop, which is what gets here in time.
fn settle(stream: &mut Stream) {
    if stream.pause_pending && (stream.transport.silent() || stream.sink.empty()) {
        stream.sink.pause();
        stream.transport.close();
        stream.pause_pending = false;
        stream.rest_device();
    }
    if stream.rest_at.is_some_and(|at| stream.stream.taken() >= at) {
        stream.rest_at = None;
        stream.stream.pause(&stream.failed);
    }
}

/// The least time between two logs of the device's underruns, so a stretch
/// of them under load leaves a line now and then, not one per gap.
const UNDERRUN_LOG_EVERY: Duration = Duration::from_secs(10);

/// Which of the device's underruns have been logged. "audio queue ran dry"
/// is the engine being late to fill the queue; an underrun is the device
/// playing silence because its own callback came too late, so a log shows
/// both kinds of gap.
#[derive(Debug, Default)]
struct Underruns {
    logged: u64,
    at: Option<Instant>,
}

impl Underruns {
    /// The gaps to log now, out of `count` so far: only when it has grown,
    /// and at most once every [`UNDERRUN_LOG_EVERY`], holding the rest for
    /// the next line.
    fn take_new(&mut self, count: u64, now: Instant) -> Option<u64> {
        if count <= self.logged
            || self
                .at
                .is_some_and(|at| now.duration_since(at) < UNDERRUN_LOG_EVERY)
        {
            return None;
        }
        let new = count - self.logged;
        self.logged = count;
        self.at = Some(now);
        Some(new)
    }
}

/// Frames handed to the sink and not yet played or thrown away, and the
/// level at which a waiting engine wants to hear about it.
///
/// The count goes down as rodio lets go of each chunk, which it does on the
/// device's thread when the chunk has played out or when a restart throws
/// it away. The engine waits on its own channel, so the wake is a message.
struct Room {
    frames: AtomicU64,
    /// Every frame rodio has let go of, for telling a stream that plays
    /// from one that stands still.
    played: AtomicU64,
    /// While the engine waits for room, the level at or below which it is
    /// woken; zero while nothing waits.
    wake_at: AtomicU64,
    wake: Waker,
}

impl Room {
    fn new(wake: Waker) -> Arc<Self> {
        Arc::new(Self {
            frames: AtomicU64::new(0),
            played: AtomicU64::new(0),
            wake_at: AtomicU64::new(0),
            wake,
        })
    }

    fn appended(&self, frames: u64) {
        self.frames.fetch_add(frames, Ordering::Relaxed);
    }

    fn played(&self) -> u64 {
        self.played.load(Ordering::Relaxed)
    }

    /// Asks to be woken once `refill` frames of what is queued have gone.
    /// A chunk thrown away by a restart counts as gone: that is room too.
    fn arm(&self, refill: u64) -> bool {
        let queued = self.frames.load(Ordering::Relaxed);
        let wake_at = queued.saturating_sub(refill).max(1);
        self.wake_at.store(wake_at, Ordering::Relaxed);
        // Pairs with the fence in `consumed`: either the chunk that reaches
        // the level sees it armed, or this sees that chunk already gone.
        fence(Ordering::SeqCst);
        if self.frames.load(Ordering::Relaxed) > wake_at {
            return true;
        }
        self.disarm();
        false
    }

    fn disarm(&self) {
        self.wake_at.store(0, Ordering::Relaxed);
    }

    /// rodio has let go of a chunk: wakes the engine once the queue has
    /// drained to the level it waits for, and only then.
    fn consumed(&self, frames: u64) {
        self.played.fetch_add(frames, Ordering::Relaxed);
        let left = self
            .frames
            .fetch_sub(frames, Ordering::Relaxed)
            .saturating_sub(frames);
        fence(Ordering::SeqCst);
        let wake_at = self.wake_at.load(Ordering::Relaxed);
        if wake_at != 0
            && left <= wake_at
            && self
                .wake_at
                .compare_exchange(wake_at, 0, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            (self.wake)();
        }
    }
}

/// Who has a track whose sound waits in the sink behind another's: the
/// device, from the first sample it plays of it, or the engine, if it took
/// the track back before that. Whoever asks first has it for good, so a
/// track is either played or not heard at all.
#[derive(Debug, Default)]
struct Claim(AtomicU8);

impl Claim {
    const PLAYED: u8 = 1;
    const TAKEN_BACK: u8 = 2;

    /// Asked on the device's thread: whether to play the track.
    fn play(&self) -> bool {
        self.settle(Self::PLAYED)
    }

    fn take_back(&self) -> bool {
        self.settle(Self::TAKEN_BACK)
    }

    fn settle(&self, wanted: u8) -> bool {
        // An engine that asks too late then also sees the chunks before the
        // track as played, and [`Output::heard`] names the track.
        match self
            .0
            .compare_exchange(0, wanted, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => true,
            Err(settled) => settled == wanted,
        }
    }
}

/// Watches a playing stream for a clock that does not move.
#[derive(Debug)]
struct Stall {
    /// The chunks played out, and how far into the current one.
    progress: (u64, Duration),
    /// When `progress` last moved.
    since: Instant,
    /// When it was last looked at.
    seen: Instant,
}

impl Stall {
    fn new(progress: (u64, Duration), now: Instant) -> Self {
        Self {
            progress,
            since: now,
            seen: now,
        }
    }

    /// Notes how far the stream has got; `true` once it has not moved for
    /// [`STALL`].
    fn observe(&mut self, progress: (u64, Duration), now: Instant) -> bool {
        // The engine looks far more often than `STALL`, so a gap that long
        // is time it did not run: the system slept or suspended the app,
        // and the device had no chance to play either. On Windows `Instant`
        // counts that time.
        let asleep = now.duration_since(self.seen) >= STALL;
        self.seen = now;
        if progress != self.progress || asleep {
            *self = Self::new(progress, now);
            return false;
        }
        now.duration_since(self.since) >= STALL
    }
}

/// The range a transport level moves over, as a fixed-point fraction of full
/// gain. It is shared by every rodio chunk so the ramp crosses chunk edges.
const SCALE: u32 = 1 << 24;

struct Envelope {
    level: AtomicU32,
    target: AtomicU32,
    step: u32,
}

impl Envelope {
    fn closed(sample_rate: u32) -> Arc<Self> {
        Self::at(sample_rate, 0)
    }

    fn rising(sample_rate: u32) -> Arc<Self> {
        let envelope = Self::closed(sample_rate);
        envelope.fade_in();
        envelope
    }

    fn at(sample_rate: u32, level: u32) -> Arc<Self> {
        Arc::new(Self {
            level: AtomicU32::new(level),
            target: AtomicU32::new(level),
            step: SCALE
                .div_ceil(fade_frames(sample_rate, TRANSPORT_FADE))
                .max(1),
        })
    }

    fn fade_in(&self) {
        self.target.store(SCALE, Ordering::Relaxed);
    }

    fn fade_out(&self) {
        self.target.store(0, Ordering::Relaxed);
    }

    fn close(&self) {
        self.target.store(0, Ordering::Relaxed);
        self.level.store(0, Ordering::Relaxed);
    }

    fn silent(&self) -> bool {
        self.level.load(Ordering::Relaxed) == 0
    }

    fn next_gain(&self) -> f32 {
        let level = self.level.load(Ordering::Relaxed);
        let target = self.target.load(Ordering::Relaxed);
        let next = match level.cmp(&target) {
            std::cmp::Ordering::Less => level.saturating_add(self.step).min(target),
            std::cmp::Ordering::Greater => level.saturating_sub(self.step).max(target),
            std::cmp::Ordering::Equal => level,
        };
        self.level.store(next, Ordering::Relaxed);
        level as f32 / SCALE as f32
    }
}

/// A linear gain ramp towards the volume last asked for, shared by every
/// chunk so that it crosses their edges, and by both channels of a frame.
///
/// The target is the engine's to set; the rest is only ever touched by the
/// one thread rodio's mixer runs on, so relaxed atomics are all it needs.
struct VolumeRamp {
    /// The volume asked for, as `f32` bits.
    target: AtomicU32,
    /// The gain the ramp is at, as `f32` bits.
    current: AtomicU32,
    /// The target the ramp is on its way to, so a new one is noticed.
    heading: AtomicU32,
    /// Frames left until it gets there.
    remaining: AtomicU32,
    /// Frames a whole ramp takes at the device's rate.
    frames: u32,
}

impl VolumeRamp {
    fn at(sample_rate: u32, gain: f32) -> Arc<Self> {
        let bits = gain.to_bits();
        Arc::new(Self {
            target: AtomicU32::new(bits),
            current: AtomicU32::new(bits),
            heading: AtomicU32::new(bits),
            remaining: AtomicU32::new(0),
            frames: fade_frames(sample_rate, VOLUME_RAMP),
        })
    }

    fn set(&self, gain: f32) {
        self.target.store(gain.to_bits(), Ordering::Relaxed);
    }

    /// This frame's gain. A new target starts a whole ramp from wherever
    /// the last one had got to.
    fn next_gain(&self) -> f32 {
        let target = self.target.load(Ordering::Relaxed);
        let mut remaining = self.remaining.load(Ordering::Relaxed);
        if self.heading.swap(target, Ordering::Relaxed) != target {
            remaining = self.frames;
        }
        let gain = f32::from_bits(self.current.load(Ordering::Relaxed));
        if remaining > 0 {
            let target = f32::from_bits(target);
            let next = if remaining == 1 {
                target
            } else {
                gain + (target - gain) / remaining as f32
            };
            self.current.store(next.to_bits(), Ordering::Relaxed);
            self.remaining.store(remaining - 1, Ordering::Relaxed);
        }
        gain
    }
}

fn fade_frames(sample_rate: u32, length: Duration) -> u32 {
    (u64::from(sample_rate) * length.as_millis() as u64 / 1_000).max(1) as u32
}

struct TransitionSource {
    inner: rodio::buffer::SamplesBuffer,
    transport: Arc<Envelope>,
    volume: Arc<VolumeRamp>,
    room: Arc<Room>,
    /// The track's, asked for before the chunk's first sample: a chunk of a
    /// track that was taken back has none.
    claim: Arc<Claim>,
    begun: bool,
    /// The chunk's length, counted out of `room` when rodio lets go of it.
    frames: u64,
    channel: usize,
    gain: f32,
}

impl TransitionSource {
    fn new(
        inner: rodio::buffer::SamplesBuffer,
        transport: Arc<Envelope>,
        volume: Arc<VolumeRamp>,
        room: Arc<Room>,
        claim: Arc<Claim>,
    ) -> Self {
        // Nothing has been taken from it yet, so this is its whole length.
        let frames = (inner.size_hint().0 / CHANNELS) as u64;
        Self {
            inner,
            transport,
            volume,
            room,
            claim,
            begun: false,
            frames,
            channel: 0,
            gain: 1.0,
        }
    }
}

impl Drop for TransitionSource {
    /// rodio drops a chunk once it has played it, or when the sink it was
    /// in is replaced, so either way it has left the queue.
    fn drop(&mut self) {
        self.room.consumed(self.frames);
    }
}

impl Iterator for TransitionSource {
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        if !self.begun {
            if !self.claim.play() {
                return None;
            }
            self.begun = true;
        }
        let sample = self.inner.next()?;
        if self.channel == 0 {
            self.gain = self.transport.next_gain() * self.volume.next_gain();
        }
        self.channel = (self.channel + 1) % CHANNELS;
        Some(sample * self.gain)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}

impl Source for TransitionSource {
    fn current_span_len(&self) -> Option<usize> {
        self.inner.current_span_len()
    }

    fn channels(&self) -> rodio::ChannelCount {
        self.inner.channels()
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        self.inner.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }
}

/// The interface's 0..=`u16::MAX` volume as a gain.
///
/// This is librespot's `Cubic(60 dB)` curve, the one the slider was drawn
/// against: half way is about -16 dB and three quarters about -7 dB, so the
/// useful range is spread across the slider instead of crowded into its top
/// quarter. Keeping the same curve keeps the same slider.
pub(crate) fn attenuation(volume: u16) -> f32 {
    // Not only an optimisation: the curve does not reach either end by
    // itself, and zero has to be silence.
    if volume == 0 {
        return 0.0;
    }
    if volume == u16::MAX {
        return 1.0;
    }
    // 10^(-60/60), the cubic voltage-to-decibel ratio at a 60 dB range.
    const MIN_NORM: f32 = 0.1;
    let normalized = f32::from(volume) / f32::from(u16::MAX);
    (normalized * (1.0 - MIN_NORM) + MIN_NORM).powi(3)
}

/// One chunk handed to the device, and where in its track it came from.
#[derive(Clone, Copy, Debug)]
struct Chunk {
    dur: Duration,
    token: Token,
    /// The position in the track of this chunk's first frame.
    from: Duration,
}

/// What has been fed to the device, and what of it is being heard.
///
/// rodio hands back two numbers: how many chunks are still queued, and how
/// far into the one it is playing it has got. Everything appended is
/// remembered until it has been played, so the chunk at the front of this
/// list is the one at the speaker — which is what makes this a position
/// that follows the device's own clock rather than the wall clock, and what
/// lets a gapless join be noticed when it is heard rather than when it is
/// decoded.
#[derive(Debug, Default)]
struct QueueClock {
    /// The chunks appended, oldest first, trimmed to what is still queued.
    chunks: VecDeque<Chunk>,
    /// The last chunk pushed, which is what is being heard once the queue
    /// has drained: everything in it has been played to the end.
    last: Option<Chunk>,
    /// The last answer, so a position never goes backwards over the race
    /// between reading the queue length and reading the position in it.
    heard: Option<Heard>,
}

impl QueueClock {
    fn push(&mut self, chunk: Chunk) {
        self.chunks.push_back(chunk);
        self.last = Some(chunk);
    }

    fn queued(&mut self, still_queued: usize) -> Duration {
        while self.chunks.len() > still_queued {
            self.chunks.pop_front();
        }
        self.chunks.iter().map(|chunk| chunk.dur).sum()
    }

    /// What is queued, less the part of the chunk at the speaker that has
    /// already been played.
    fn ahead(&mut self, still_queued: usize, into_current: Duration) -> Duration {
        let queued = self.queued(still_queued);
        let played = match self.chunks.front() {
            Some(chunk) => into_current.min(chunk.dur),
            None => Duration::ZERO,
        };
        queued.saturating_sub(played)
    }

    /// `into_current` is rodio's position within the chunk being played,
    /// which is what gives this better resolution than one chunk.
    fn heard(&mut self, still_queued: usize, into_current: Duration) -> Option<Heard> {
        self.queued(still_queued);
        let (chunk, into) = match self.chunks.front() {
            Some(chunk) => (*chunk, into_current.min(chunk.dur)),
            // Nothing queued: the last chunk appended has been played to
            // its end.
            None => {
                let last = self.last?;
                (last, last.dur)
            }
        };
        let position = chunk.from + into;
        let heard = match self.heard {
            // Only within one track. Across a join the position starts
            // again from the top of the next one, which is not a position
            // going backwards but a different track's position.
            Some(previous) if previous.token == chunk.token => Heard {
                token: chunk.token,
                position: position.max(previous.position),
            },
            _ => Heard {
                token: chunk.token,
                position,
            },
        };
        self.heard = Some(heard);
        Some(heard)
    }

    fn reset(&mut self) {
        self.chunks.clear();
        self.last = None;
        self.heard = None;
    }
}

fn open_device(
    preferred: Option<&str>,
    buffer_ms: u32,
    volume: f32,
    playing: bool,
) -> Result<Stream, OpenError> {
    let device = pick_device(preferred)?;
    let device_name = device.name().ok();
    let failed = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&failed);
    let on_error = move |error: cpal::StreamError| {
        log::error!("audio stream error: {error}");
        flag.store(true, Ordering::Relaxed);
    };
    let stream = open_stream(
        &device,
        on_error,
        buffer_ms,
        CHANNELS as u16,
        PREFERRED_RATE,
    )?;
    // Said once it has opened, because one that is away is tried many times.
    if let Some(name) = preferred.map(str::trim).filter(|name| !name.is_empty())
        && device_name.as_deref() != Some(name)
    {
        log::warn!("audio device {name:?} is not available; using the default");
    }
    log::info!(
        "audio output: {}",
        device_name.as_deref().unwrap_or("[unknown device]")
    );
    log::info!("the audio output runs at {} Hz", stream.sample_rate);
    Ok(Stream::new(stream, device_name, failed, volume, playing))
}

/// A device made of nothing, for tests to plug in, pull out and listen to.
#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use crate::sink::NoDevice;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Clone, Default)]
    pub(crate) struct Device(Rc<RefCell<State>>);

    #[derive(Default)]
    struct State {
        /// The rate it opens at; `None` while it is unplugged.
        rate: Option<u32>,
        tries: usize,
        /// The stream last opened on it.
        open: Option<Opened>,
    }

    struct Opened {
        device: NoDevice,
        /// What it has taken and not yet played.
        held: VecDeque<f32>,
        /// Its way of saying that it died.
        failed: Arc<AtomicBool>,
    }

    impl State {
        fn stream(&mut self) -> &mut Opened {
            self.open.as_mut().expect("a stream open on it")
        }

        fn frames(&self, length: Duration) -> usize {
            let rate = self.rate.expect("a device plugged in");
            (length.as_secs_f64() * f64::from(rate)) as usize
        }
    }

    impl Device {
        /// Has `output` play through this device, which runs at `rate`.
        pub(crate) fn under(output: &mut Output, rate: u32) -> Self {
            let device = Self::default();
            device.plug_in(rate);
            let state = Rc::clone(&device.0);
            output.opener = Box::new(move |_, _, volume, playing| {
                let mut state = state.borrow_mut();
                state.tries += 1;
                let rate = state.rate.ok_or(OpenError::NoDevice)?;
                let (stream, device) = DeviceStream::deviceless(CHANNELS as u16, rate);
                let failed = Arc::new(AtomicBool::new(false));
                state.open = Some(Opened {
                    device,
                    held: VecDeque::new(),
                    failed: Arc::clone(&failed),
                });
                Ok(Stream::new(stream, None, failed, volume, playing))
            });
            // Nothing for the system's default output to be compared with.
            output.device = Some("fake".into());
            device
        }

        pub(crate) fn plug_in(&self, rate: u32) {
            self.0.borrow_mut().rate = Some(rate);
        }

        /// Its stream dies, and no other opens until it is plugged in.
        pub(crate) fn unplug(&self) {
            let mut state = self.0.borrow_mut();
            state.rate = None;
            if let Some(open) = &state.open {
                open.failed.store(true, Ordering::Relaxed);
            }
        }

        /// From here on it takes its sound `length` before it plays it, as a
        /// device does. Without this it plays what it takes.
        pub(crate) fn hold(&self, length: Duration) {
            let mut state = self.0.borrow_mut();
            let samples = state.frames(length) * CHANNELS;
            state.stream().held = vec![0.0; samples].into();
        }

        /// Runs for `length`, and answers with what is heard. At rest that is
        /// nothing, and it keeps what it holds.
        pub(crate) fn play(&self, length: Duration) -> Vec<f32> {
            let mut state = self.0.borrow_mut();
            let frames = state.frames(length);
            let open = state.stream();
            if open.device.rests() {
                return vec![0.0; frames * CHANNELS];
            }
            open.held.extend(open.device.take(frames));
            open.held.drain(..frames * CHANNELS).collect()
        }

        pub(crate) fn rests(&self) -> bool {
            self.0.borrow_mut().stream().device.rests()
        }

        /// How many times it was asked to open.
        pub(crate) fn tries(&self) -> usize {
            self.0.borrow().tries
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn underruns_are_logged_when_they_grow_at_most_every_ten_seconds() {
        let start = Instant::now();
        let mut underruns = Underruns::default();
        assert_eq!(underruns.take_new(0, start), None);
        assert_eq!(underruns.take_new(2, start), Some(2));
        assert_eq!(underruns.take_new(2, start + Duration::from_secs(30)), None);
        // More within ten seconds of the last line wait for the next one.
        let soon = start + Duration::from_secs(31);
        assert_eq!(underruns.take_new(3, soon), Some(1));
        assert_eq!(underruns.take_new(5, soon + Duration::from_secs(9)), None);
        assert_eq!(
            underruns.take_new(6, soon + UNDERRUN_LOG_EVERY),
            Some(3),
            "the held gaps are counted in the next line"
        );
    }

    fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    fn heard(token: Token, position: Duration) -> Heard {
        Heard { token, position }
    }

    /// One track's chunks, back to back from the start of it.
    fn feed(clock: &mut QueueClock, token: Token, from: Duration, chunks: usize, each: Duration) {
        for chunk in 0..chunks {
            clock.push(Chunk {
                dur: each,
                token,
                from: from + each * chunk as u32,
            });
        }
    }

    /// The clock counts what the device has taken, not what the decoder has
    /// produced: five chunks appended and three still queued means two have
    /// been played.
    #[test]
    fn the_clock_counts_what_has_been_heard() {
        let mut clock = QueueClock::default();
        feed(&mut clock, 1, Duration::ZERO, 5, ms(100));
        assert_eq!(clock.heard(5, Duration::ZERO), Some(heard(1, ms(0))));
        assert_eq!(clock.heard(3, Duration::ZERO), Some(heard(1, ms(200))));
        assert_eq!(clock.queued(3), ms(300));
        // Part way into the chunk being played, which is what keeps the
        // position smooth between chunk boundaries.
        assert_eq!(clock.heard(3, ms(40)), Some(heard(1, ms(240))));
        assert_eq!(clock.heard(0, Duration::ZERO), Some(heard(1, ms(500))));
    }

    /// What is in front of the speaker is what is queued less what it has
    /// already played of the chunk it is on — the number the visualisers
    /// look back through, and the one place a whole chunk of error would
    /// be seen as the bars running ahead of the music.
    #[test]
    fn what_is_ahead_of_the_speaker_counts_the_chunk_it_is_in() {
        let mut clock = QueueClock::default();
        feed(&mut clock, 1, Duration::ZERO, 5, ms(100));
        assert_eq!(clock.ahead(5, Duration::ZERO), ms(500));
        assert_eq!(clock.ahead(5, ms(60)), ms(440));
        assert_eq!(clock.ahead(3, ms(60)), ms(240));
        // Past the end of its chunk, the same race `heard` guards against.
        assert_eq!(clock.ahead(3, ms(400)), ms(200));
        assert_eq!(clock.ahead(0, Duration::ZERO), Duration::ZERO);
    }

    /// Nothing has been appended, so there is nothing to say — as opposed
    /// to "the position is zero", which would make a seek report the top of
    /// the track until the first chunk after it landed.
    #[test]
    fn an_empty_clock_reports_nothing() {
        let mut clock = QueueClock::default();
        assert_eq!(clock.heard(0, Duration::ZERO), None);
    }

    /// A gapless join: the second track's sound is in the sink behind the
    /// first track's, and what is *heard* is whichever chunk the device has
    /// reached. That is how the interface learns about a new track when the
    /// speaker does rather than when the decoder does.
    #[test]
    fn a_join_is_heard_when_the_device_reaches_it() {
        let mut clock = QueueClock::default();
        feed(&mut clock, 1, ms(9_000), 2, ms(100));
        feed(&mut clock, 2, Duration::ZERO, 3, ms(100));
        // Still in the first track, near its end.
        assert_eq!(clock.heard(5, ms(50)), Some(heard(1, ms(9_050))));
        assert_eq!(clock.heard(4, Duration::ZERO), Some(heard(1, ms(9_100))));
        // The device has taken both of the first track's chunks: what is
        // playing is the second track, from the top.
        assert_eq!(clock.heard(3, ms(20)), Some(heard(2, ms(20))));
        assert_eq!(clock.heard(0, Duration::ZERO), Some(heard(2, ms(300))));
    }

    /// rodio's queue length and its position inside the current chunk are
    /// read one after the other, so a chunk can end between the two. The
    /// position must not jump backwards when that happens.
    #[test]
    fn a_position_never_goes_backwards() {
        let mut clock = QueueClock::default();
        feed(&mut clock, 1, Duration::ZERO, 2, ms(100));
        assert_eq!(clock.heard(1, ms(90)), Some(heard(1, ms(190))));
        // The stale reading: one fewer chunk queued, but a position from
        // the chunk before it.
        assert_eq!(clock.heard(1, ms(0)), Some(heard(1, ms(190))));
        clock.reset();
        assert_eq!(clock.heard(0, Duration::ZERO), None);
    }

    /// A position inside the current chunk that is longer than the chunk is
    /// the same race the other way around.
    #[test]
    fn a_position_past_the_end_of_its_chunk_is_held_to_it() {
        let mut clock = QueueClock::default();
        feed(&mut clock, 1, Duration::ZERO, 2, ms(100));
        assert_eq!(clock.heard(2, ms(400)), Some(heard(1, ms(100))));
    }

    /// The curve librespot's slider was drawn against: silent at the
    /// bottom, unity at the top, and about -16 dB half way up.
    #[test]
    fn the_volume_curve_matches_the_slider() {
        assert_eq!(attenuation(0), 0.0);
        assert_eq!(attenuation(u16::MAX), 1.0);
        let half = attenuation(u16::MAX / 2);
        let half_db = 20.0 * half.log10();
        assert!(
            (half_db + 16.0).abs() < 0.5,
            "half way up is {half_db} dB, not about -16 dB"
        );
        let three_quarters = 20.0 * attenuation(u16::MAX / 4 * 3).log10();
        assert!(
            (three_quarters + 7.0).abs() < 0.5,
            "three quarters up is {three_quarters} dB, not about -7 dB"
        );
        // And it only ever goes up.
        let mut last = 0.0;
        for step in 0..=64 {
            let gain = attenuation((u32::from(u16::MAX) * step / 64) as u16);
            assert!(gain >= last, "the curve dips at step {step}");
            last = gain;
        }
    }

    /// A paused player stops the device asking for sound once the fade has
    /// played out, and Play or a playing restart starts it again; filling
    /// the queue while paused leaves it resting. The second it has to play
    /// what it holds is cut short here. Needs an output, so a machine without
    /// audio has nothing to check.
    #[test]
    fn pause_rests_the_device_and_play_wakes_it() {
        let mut output = Output::new(
            None,
            crate::sink::DEFAULT_BUFFER_MS,
            0,
            Arc::new(|_| {}),
            Arc::new(|| {}),
        );
        let Ok(rate) = output.rate() else {
            return;
        };
        let running = |output: &Output| output.open.as_ref().map(|open| open.stream.running());
        let rests = |output: &mut Output| {
            let open = output.open.as_mut().expect("it is open");
            open.rest_at = open.rest_at.map(|_| 0);
            output.queued();
            running(output) == Some(false)
        };
        // Silence, so a test run plays nothing on the speakers.
        let silence = vec![0.0; rate as usize / 10 * CHANNELS];
        assert_eq!(running(&output), Some(false), "opened paused, it rests");

        output.play();
        output.append(&silence, 1, Duration::ZERO).unwrap();
        assert_eq!(running(&output), Some(true));

        output.pause();
        let deadline = Instant::now() + Duration::from_secs(3);
        while output.transitioning() && Instant::now() < deadline {
            std::thread::sleep(ms(20));
            output.queued();
        }
        assert_eq!(running(&output), Some(true), "it has that to play first");
        assert!(rests(&mut output), "paused, the device rests");
        output.pause();
        assert!(rests(&mut output), "pausing twice is harmless");

        output.append(&silence, 1, ms(100)).unwrap();
        assert_eq!(
            running(&output),
            Some(false),
            "filling the queue lets it rest"
        );

        output.play();
        assert_eq!(running(&output), Some(true), "Play wakes it");

        output.restart(false);
        assert!(rests(&mut output), "a paused seek rests it");
        output.restart(true);
        assert_eq!(running(&output), Some(true), "a playing one wakes it");
        output.pause();
    }

    /// rodio lets go of each chunk on the device's thread as it plays out,
    /// and that is what wakes an engine waiting for room. Needs an output,
    /// so a machine without audio has nothing to check.
    #[test]
    fn a_playing_device_wakes_the_wait_for_room() {
        let (sender, woken) = std::sync::mpsc::channel();
        let mut output = Output::new(
            None,
            crate::sink::DEFAULT_BUFFER_MS,
            0,
            Arc::new(|_| {}),
            Arc::new(move || {
                let _ = sender.send(());
            }),
        );
        let Ok(rate) = output.rate() else {
            return;
        };
        output.play();
        let silence = vec![0.0; rate as usize / 50 * CHANNELS];
        for chunk in 0..10 {
            output.append(&silence, 1, ms(20 * chunk)).unwrap();
        }
        assert!(output.wait_for_room(ms(20)));
        assert!(
            woken.recv_timeout(Duration::from_secs(2)).is_ok(),
            "20 ms played and nothing woke the wait"
        );
        output.stop_waiting();
        output.pause();
    }

    #[test]
    fn play_and_pause_envelopes_cross_the_full_range_on_the_sample_clock() {
        let frames = fade_frames(PREFERRED_RATE, TRANSPORT_FADE);
        let rising = Envelope::rising(PREFERRED_RATE);
        assert_eq!(rising.next_gain(), 0.0);
        for _ in 1..frames {
            rising.next_gain();
        }
        assert_eq!(rising.level.load(Ordering::Relaxed), SCALE);

        rising.fade_out();
        for _ in 0..frames {
            rising.next_gain();
        }
        assert!(rising.silent());
    }

    #[test]
    fn a_transport_ramp_applies_one_gain_to_both_stereo_channels() {
        let envelope = Envelope::rising(8);
        let source = rodio::buffer::SamplesBuffer::new(2, 8, vec![1.0; 8]);
        let samples: Vec<_> = TransitionSource::new(
            source,
            envelope,
            VolumeRamp::at(8, 1.0),
            Room::new(Arc::new(|| {})),
            Arc::default(),
        )
        .collect();
        assert_eq!(samples.len(), 8);
        for pair in samples.as_chunks::<2>().0 {
            assert_eq!(pair[0], pair[1]);
        }
        assert!(samples[0] < samples[2]);
    }

    #[test]
    fn volume_changes_take_thirty_ms_at_each_output_rate() {
        for rate in [44_100, 48_000, 96_000] {
            let frames = rate * 30 / 1_000;
            let ramp = VolumeRamp::at(rate, 0.0);
            for target in [1.0, 0.25, 0.0, 0.8] {
                ramp.set(target);
                let start = f32::from_bits(ramp.current.load(Ordering::Relaxed));
                for frame in 0..frames {
                    let gain = ramp.next_gain();
                    let expected = start + (target - start) * frame as f32 / frames as f32;
                    assert!((gain - expected).abs() < 0.0001, "{rate} Hz, frame {frame}");
                }
                assert_eq!(ramp.next_gain(), target);
            }
        }
    }

    #[test]
    fn retargeting_volume_continues_from_the_current_gain() {
        let ramp = VolumeRamp::at(48_000, 0.0);
        ramp.set(1.0);
        for _ in 0..480 {
            ramp.next_gain();
        }
        let current = f32::from_bits(ramp.current.load(Ordering::Relaxed));
        assert!(current > 0.0 && current < 1.0);
        ramp.set(0.0);
        assert_eq!(ramp.next_gain(), current);
        for _ in 1..1440 {
            ramp.next_gain();
        }
        assert_eq!(ramp.next_gain(), 0.0);
    }

    /// The ramp is one gain per frame, carried from one chunk into the
    /// next, so a change made mid-chunk does not start again at the edge.
    #[test]
    fn the_volume_ramp_is_stereo_linked_and_spans_chunks() {
        let transport = Envelope::at(48_000, SCALE);
        let volume = VolumeRamp::at(48_000, 1.0);
        let chunk = || rodio::buffer::SamplesBuffer::new(2, 48_000, vec![1.0; 2_000]);
        volume.set(0.0);
        let falling: Vec<f32> = (0..2)
            .flat_map(|_| {
                TransitionSource::new(
                    chunk(),
                    Arc::clone(&transport),
                    Arc::clone(&volume),
                    Room::new(Arc::new(|| {})),
                    Arc::default(),
                )
            })
            .collect();
        assert_eq!(falling[0], 1.0);
        assert_eq!(&falling[2880..], &[0.0; 1120]);
        assert!(falling.windows(2).all(|pair| pair[0] >= pair[1]));
        assert!(
            falling
                .as_chunks::<2>()
                .0
                .iter()
                .all(|pair| pair[0] == pair[1])
        );
    }

    fn counted_room() -> (Arc<Room>, Arc<AtomicU32>) {
        let woken = Arc::new(AtomicU32::new(0));
        let count = Arc::clone(&woken);
        let room = Room::new(Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        }));
        (room, woken)
    }

    /// A chunk of `frames` silent frames, counted into `room` the way
    /// [`Output::append`] counts one.
    fn chunk_in(room: &Arc<Room>, frames: usize) -> TransitionSource {
        room.appended(frames as u64);
        TransitionSource::new(
            rodio::buffer::SamplesBuffer::new(2, 8, vec![0.0; frames * CHANNELS]),
            Envelope::at(8, SCALE),
            VolumeRamp::at(8, 1.0),
            Arc::clone(room),
            Arc::default(),
        )
    }

    /// An engine waiting for room sleeps through the chunks that leave the
    /// queue above its level, and the one that reaches it wakes the engine,
    /// once. Looking every few milliseconds instead kept the audio thread
    /// awake two hundred times a second for as long as music played.
    #[test]
    fn a_waiting_engine_wakes_once_the_queue_has_drained_enough() {
        let (room, woken) = counted_room();
        let mut chunks: Vec<_> = (0..4).map(|_| chunk_in(&room, 10)).collect();
        assert!(room.arm(20));

        drop(chunks.remove(0));
        assert_eq!(woken.load(Ordering::SeqCst), 0, "30 left: still asleep");
        drop(chunks.remove(0));
        assert_eq!(woken.load(Ordering::SeqCst), 1, "20 left: woken");
        drop(chunks.remove(0));
        assert_eq!(woken.load(Ordering::SeqCst), 1, "and only once");

        // A chunk a restart throws away unplayed has left the queue too.
        assert!(room.arm(20));
        drop(chunks);
        assert_eq!(woken.load(Ordering::SeqCst), 2);
        assert_eq!(room.frames.load(Ordering::SeqCst), 0);
    }

    /// With nothing queued there is nothing to wait for, and the wait the
    /// engine gives up on leaves nothing armed behind it.
    #[test]
    fn there_is_no_room_to_wait_for_in_an_empty_queue() {
        let (room, woken) = counted_room();
        assert!(!room.arm(20));
        let chunk = chunk_in(&room, 100);
        assert!(room.arm(20));
        room.disarm();
        drop(chunk);
        assert_eq!(woken.load(Ordering::SeqCst), 0);
    }

    /// A stream whose clock keeps moving is never stuck however long it
    /// plays; one that does not move for `STALL` is, and the count starts
    /// over each time it moves.
    #[test]
    fn only_a_stream_that_stops_playing_counts_as_stuck() {
        let start = Instant::now();
        let mut stall = Stall::new((0, ms(0)), start);
        assert!(!stall.observe((0, ms(0)), start + STALL / 2));
        assert!(!stall.observe((0, ms(10)), start + STALL), "it moved");
        assert!(!stall.observe((441, ms(0)), start + STALL + STALL / 2));
        assert!(!stall.observe((441, ms(0)), start + STALL * 2));
        assert!(stall.observe((441, ms(0)), start + STALL * 2 + STALL / 2));
        assert!(
            !stall.observe((882, ms(0)), start + STALL * 3),
            "moving again"
        );
    }

    /// The time a sleeping system stood still is not the device's fault:
    /// waking up starts the count again, and only a stream that then does
    /// not move for `STALL` is stuck.
    #[test]
    fn a_system_that_slept_is_not_a_stuck_stream() {
        let start = Instant::now();
        let woke = start + Duration::from_secs(7);
        let mut stall = Stall::new((0, ms(0)), start);
        assert!(!stall.observe((0, ms(0)), start + ms(50)));
        assert!(!stall.observe((0, ms(0)), woke), "asleep, not stuck");
        assert!(!stall.observe((0, ms(0)), woke + STALL / 2));
        assert!(
            stall.observe((0, ms(0)), woke + STALL),
            "stuck after waking"
        );
    }

    /// An output playing half a second of track 7, from its first second
    /// on, through a device of the test's own, with 200 ms of it heard; and
    /// what it told the interface.
    fn playing() -> (Output, fake::Device, Arc<std::sync::Mutex<Vec<String>>>) {
        let told: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
        let errors = Arc::clone(&told);
        let mut output = Output::new(
            None,
            crate::sink::DEFAULT_BUFFER_MS,
            u16::MAX,
            Arc::new(move |message| errors.lock().unwrap().push(message)),
            Arc::new(|| {}),
        );
        let device = fake::Device::under(&mut output, 44_100);
        output.play();
        assert_eq!(output.rate(), Ok(44_100));
        for chunk in 0..5 {
            output
                .append(&[0.0; 4_410 * CHANNELS], 7, ms(1_000 + 100 * chunk))
                .unwrap();
        }
        device.play(ms(200));
        (output, device, told)
    }

    /// Upstream #1547: a device that will not open again at once keeps the
    /// music. It is tried ten times a second, nothing is reported, and once
    /// it is back it says where the speaker had got to.
    #[test]
    fn a_device_that_comes_back_in_time_keeps_its_place() {
        let (mut output, device, told) = playing();
        let start = Instant::now();
        assert_eq!(output.maintain_at(start), Ok(Maintained::Unchanged));
        let place = output.heard().expect("something was heard");
        assert_eq!(place.token, 7);
        // rodio plays a little silence before the first chunk, and says how
        // far it is only every few milliseconds.
        assert!(
            (ms(1_150)..=ms(1_200)).contains(&place.position),
            "{place:?}"
        );

        device.unplug();
        let opened = device.tries();
        for look in 0..190 {
            let now = start + ms(10 * look);
            assert_eq!(output.maintain_at(now), Ok(Maintained::Away), "{look}");
        }
        assert_eq!(device.tries() - opened, 19, "tried every 100 ms");
        assert!(output.away());
        assert_eq!(output.heard(), Some(place), "it stays where it was");
        assert_eq!(output.current_rate(), None);

        device.plug_in(48_000);
        assert_eq!(
            output.maintain_at(start + ms(1_900)),
            Ok(Maintained::Reopened(Some(place)))
        );
        assert!(!output.away());
        assert_eq!(output.current_rate(), Some(48_000));
        assert_eq!(output.heard(), None, "the new stream starts empty");
        assert_eq!(*told.lock().unwrap(), Vec::<String>::new());
    }

    /// One that stays away is an error after two seconds, reported once,
    /// and the next one to go away has two seconds of its own.
    #[test]
    fn a_device_that_stays_away_is_one_error() {
        let (mut output, device, told) = playing();
        let mut start = Instant::now();
        for errors in 1..=2 {
            device.unplug();
            assert_eq!(output.maintain_at(start), Ok(Maintained::Away));
            let last = start + REOPEN_GRACE - ms(1);
            assert_eq!(output.maintain_at(last), Ok(Maintained::Away));
            let message = OpenError::NoDevice.to_string();
            let over = start + REOPEN_GRACE + REOPEN_EVERY;
            assert_eq!(output.maintain_at(over), Err(message.clone()));
            assert_eq!(*told.lock().unwrap(), vec![message; errors]);
            assert_eq!(output.maintain_at(over), Ok(Maintained::Unchanged));

            device.plug_in(44_100);
            start += Duration::from_secs(60);
            assert_eq!(output.rate_at(start), Ok(44_100));
        }
    }

    /// Pause ends the wait and keeps the place, however long it lasts, and
    /// Play gives the device two whole seconds again.
    #[test]
    fn play_after_a_pause_waits_for_the_device_anew() {
        let (mut output, device, _) = playing();
        let place = output.heard();
        device.unplug();
        let start = Instant::now();
        assert_eq!(output.maintain_at(start), Ok(Maintained::Away));
        output.pause();
        output.play();
        let later = start + Duration::from_secs(60);
        assert_eq!(output.maintain_at(later), Ok(Maintained::Away));
        assert_eq!(
            output.maintain_at(later + REOPEN_GRACE - ms(1)),
            Ok(Maintained::Away)
        );
        assert_eq!(output.heard(), place);
        device.plug_in(44_100);
        assert_eq!(
            output.maintain_at(later + REOPEN_GRACE + REOPEN_EVERY),
            Ok(Maintained::Reopened(place))
        );
    }

    /// Next and a seek during the wait open their track at the rate the
    /// device had, without an error, and it does not come back to the place
    /// they left.
    #[test]
    fn a_jump_while_the_device_is_away_forgets_the_place() {
        let (mut output, device, told) = playing();
        device.unplug();
        let start = Instant::now();
        assert_eq!(output.rate_at(start), Ok(44_100), "its first refusal");
        assert_eq!(output.rate_at(start + ms(500)), Ok(44_100));
        output.restart(true);
        assert_eq!(output.heard(), None);
        device.plug_in(48_000);
        assert_eq!(
            output.maintain_at(start + ms(1_000)),
            Ok(Maintained::Reopened(None))
        );
        assert_eq!(*told.lock().unwrap(), Vec::<String>::new());

        // With no device to begin with there is nothing to wait for.
        let mut silent = Output::new(None, 100, 0, Arc::new(|_| {}), Arc::new(|| {}));
        fake::Device::under(&mut silent, 44_100).unplug();
        assert_eq!(silent.rate(), Err(OpenError::NoDevice.to_string()));
    }

    /// A track queued behind another is taken back whole, and the queue ends
    /// where the other does. Once the device has begun it, it plays on.
    #[test]
    fn a_track_is_taken_back_until_it_is_heard() {
        let next = [1.0; 4_410 * CHANNELS];
        for begun in [false, true] {
            let (mut output, device, _) = playing();
            for chunk in 0..2 {
                output.append(&next, 8, ms(100 * chunk)).unwrap();
            }
            if begun {
                device.play(ms(320));
            }
            assert_eq!(output.take_back(8), !begun);
            assert!(output.take_back(9), "nothing of it is queued");
            let heard = device.play(ms(320));
            assert_eq!(heard.contains(&1.0), begun);
            assert!(output.drained());
        }
    }

    /// A playing output whose device stopped asking for sound, with no
    /// error to say so, is opened again and says where the speaker had got
    /// to; a paused one is left alone. Needs an output, so a machine
    /// without audio has nothing to check.
    #[test]
    fn a_stream_that_stands_still_is_opened_again() {
        let mut output = Output::new(
            None,
            crate::sink::DEFAULT_BUFFER_MS,
            0,
            Arc::new(|_| {}),
            Arc::new(|| {}),
        );
        let Ok(rate) = output.rate() else {
            return;
        };
        output.play();
        let silence = vec![0.0; rate as usize / 10 * CHANNELS];
        for chunk in 0..5 {
            output.append(&silence, 7, ms(100 * chunk)).unwrap();
        }
        // The device stops asking while the sink still means to play.
        let open = output.open.as_mut().unwrap();
        open.stream.pause(&open.failed);
        std::thread::sleep(ms(100));
        let start = Instant::now();
        let look = |output: &mut Output, at: Duration| output.maintain_at(start + at).unwrap();
        assert_eq!(look(&mut output, ms(0)), Maintained::Unchanged);
        assert_eq!(look(&mut output, STALL / 2), Maintained::Unchanged);
        match look(&mut output, STALL) {
            Maintained::Reopened(Some(heard)) => {
                assert_eq!(heard.token, 7);
                assert!(heard.position < ms(500));
            }
            other => panic!("a stuck stream was not opened again: {other:?}"),
        }
        assert!(output.open.is_some());
        assert_eq!(output.heard(), None, "the new stream starts empty");

        // Paused, a still clock is what it should be.
        output.pause();
        output.restart(false);
        output.append(&silence, 8, ms(0)).unwrap();
        assert_eq!(look(&mut output, STALL * 2), Maintained::Unchanged);
        assert_eq!(look(&mut output, STALL * 3), Maintained::Unchanged);
    }

    /// A stream that reported an error, as cpal does when the device goes
    /// away or the system invalidates it, is opened again rather than
    /// stopping the music.
    #[test]
    fn a_failed_stream_is_opened_again() {
        let mut output = Output::new(
            None,
            crate::sink::DEFAULT_BUFFER_MS,
            0,
            Arc::new(|_| {}),
            Arc::new(|| {}),
        );
        let Ok(rate) = output.rate() else {
            return;
        };
        output.play();
        let silence = vec![0.0; rate as usize / 10 * CHANNELS];
        output.append(&silence, 3, ms(1_000)).unwrap();
        assert_eq!(output.maintain().unwrap(), Maintained::Unchanged);
        output
            .open
            .as_ref()
            .unwrap()
            .failed
            .store(true, Ordering::Relaxed);
        match output.maintain().unwrap() {
            Maintained::Reopened(Some(heard)) => {
                assert_eq!(heard.token, 3);
                assert!(heard.position >= ms(1_000));
            }
            other => panic!("a failed stream was not opened again: {other:?}"),
        }
        assert!(!output.open.as_ref().unwrap().failed());
        output.pause();
    }
}
