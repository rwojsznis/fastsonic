//! The audio thread: one loop that takes commands, decodes, and says where
//! the music is.
//!
//! It is one thread on purpose. Spirc used to own the queue, the context,
//! shuffle and repeat, and it lived on the other side of a network; now all
//! of it is here, in front of the decoder, and a command is answered in the
//! time it takes to decode one packet rather than a round trip to Sweden.
//! Nothing in this loop may block on the device or on the network for
//! longer than that: a wait belongs in the loop's own timeout, so a pause
//! is still a pause while a slow server is thinking.
//!
//! The queue itself is not here: it is [`super::queue`], which is pure
//! state and tested as such against `docs/_reference/queue.md`. This module
//! is what turns it into sound — it asks the queue what plays next, opens
//! it, and tells the interface what happened.
//!
//! Two tracks can be open at once (P3.4). Opening one costs three HTTP
//! requests before a note, so the next one is opened while this one is
//! still playing, and at the end of a track its sound goes into the same
//! sink behind it: nothing is heard at the join. That makes the track being
//! *decoded* and the track being *heard* two different things for the last
//! half second of every track, and the interface is told about the one
//! being heard — [`Worker::follow`] is where the difference is kept
//! honest, and it is why the queue does not move until the speaker does.

use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::api::subsonic::{Child, SubsonicClient, convert};

use super::cache::Cache;
use super::chain::{Chain, replay_gain};
use super::decode::{self, Decoder, Stream};
use super::output::{CHANNELS, Heard, Maintained, Output, PREFERRED_RATE, TARGET_QUEUE, Token};
use super::queue::{Additions, Entry, Queue, QueueSnapshot, Rewound, local_track};
use super::source::Http;
use super::state::{
    EngineEvent, Format, LoadSpec, LocalState, LocalTrack, Notify, Playback, PlayerCommand,
    RepeatMode, SleepTimer,
};
use super::{EngineConfig, Message};

/// How long the loop sleeps when there is nothing to decode.
const IDLE_TICK: Duration = Duration::from_millis(200);
/// How long it sleeps while a fade plays out, or while a visualiser is
/// looking at the tap: the lead it reads is only as fresh as this loop.
const BUSY_TICK: Duration = Duration::from_millis(5);
/// How much of a full queue the device plays before the loop is woken to
/// top it up. A chunk is a packet, 20 ms of Opus to 93 ms of FLAC, so
/// waking for every packet, or looking every few milliseconds, would keep
/// the thread awake for nothing; this wakes it a few dozen times a second.
const REFILL: Duration = Duration::from_millis(20);
/// The longest the loop waits for room before it looks again: a device
/// that has failed finishes no chunk to wake it, and the position report
/// and a join being heard are not to wait longer than this either.
const QUEUE_WAIT: Duration = Duration::from_millis(50);
/// How often a playing position is corrected. The interface interpolates
/// between two of these, so this is about drift, not about smoothness.
const POSITION_REPORT: Duration = Duration::from_millis(500);
/// How far down the queue the engine asks the server to describe songs it
/// only knows the id of. Enough for the queue panel to be songs rather than
/// blanks; not the whole of a thousand-track playlist.
const QUEUE_LOOKAHEAD: usize = 40;
/// How long to leave a failed description alone before asking again.
const DESCRIBE_RETRY: Duration = Duration::from_secs(30);
/// How long before the end of a track the next one is opened. Three HTTP
/// requests fit into this comfortably on a home connection, and a track
/// shorter than it is prefetched as soon as it starts.
const PREFETCH_LEAD: Duration = Duration::from_secs(15);
/// How long to leave a track that would not open ahead of time alone. It
/// will be tried again at the join, where the interface can say so.
const PREFETCH_RETRY: Duration = Duration::from_secs(10);
/// Silence behind a song that nothing follows. The limiter keeps the last
/// few milliseconds back until more comes, and this is what brings them out.
const PADDING: Duration = Duration::from_millis(50);
/// How long a song whose audio stopped arriving waits before it is opened
/// again, for each try in [`UNPROVEN_WINDOW`] after which no sound came
/// back. The first try is at once: the stall itself was the wait. A network
/// still coming up gets a moment, and one that is gone is given up soon.
const RECOVERY_GAP: Duration = Duration::from_secs(2);
/// Tries after which no sound came back that end the recovery, and the
/// span they are counted over.
const UNPROVEN_TRIES: usize = 3;
const UNPROVEN_WINDOW: Duration = Duration::from_secs(10 * 60);
/// Tries in all that end the recovery, whether they worked or not, and the
/// span they are counted over: a connection that keeps dying is a fault to
/// show, not something to paper over for ever.
const RECOVERY_TRIES: usize = 6;
const RECOVERY_WINDOW: Duration = Duration::from_secs(30 * 60);

/// A song whose audio stopped arriving, held where it got to until it is
/// opened again.
#[derive(Clone, Copy, Debug)]
struct Hold {
    position_ms: u32,
    /// Whether it plays once it is open. Pause during the hold keeps it
    /// paused, and it is not opened again until Play.
    play: bool,
    /// When to open it again.
    at: Instant,
}

/// The songs opened again after their audio stopped arriving, over the last
/// [`RECOVERY_WINDOW`], and whether sound came back after each.
#[derive(Debug, Default)]
struct Recoveries {
    tries: VecDeque<(Instant, bool)>,
}

impl Recoveries {
    /// How long to wait before the next try, or `None` when there have
    /// been too many and the stall is an error.
    fn next(&mut self, now: Instant) -> Option<Duration> {
        while self
            .tries
            .front()
            .is_some_and(|(at, _)| now.duration_since(*at) >= RECOVERY_WINDOW)
        {
            self.tries.pop_front();
        }
        let unproven = self
            .tries
            .iter()
            .filter(|(at, worked)| !worked && now.duration_since(*at) < UNPROVEN_WINDOW)
            .count();
        if self.tries.len() >= RECOVERY_TRIES || unproven >= UNPROVEN_TRIES {
            return None;
        }
        Some(RECOVERY_GAP * unproven as u32)
    }

    fn tried(&mut self, now: Instant) {
        self.tries.push_back((now, false));
    }

    /// Sound played after the last try: that one worked. Only that counts,
    /// because a server that answers and then sends nothing again would
    /// otherwise be retried for ever.
    fn worked(&mut self) {
        if let Some((_, worked)) = self.tries.back_mut() {
            *worked = true;
        }
    }
}

/// A track that is open: the decoder, and where its sound is in the sink.
struct Open {
    decoder: Decoder,
    /// The tag on everything of this track handed to the device, so that
    /// the clock can say when its sound starts and stops.
    token: Token,
    track: LocalTrack,
    /// The position in the track of the next sample to be fed. It is also
    /// what says how much of the track is left to decode, which is when to
    /// open the next one.
    fed: Duration,
    /// The decoder has no more packets; what is queued is the end of the
    /// track.
    drained: bool,
    /// Silence is queued behind that end, for a stop there: see
    /// [`Worker::pad`].
    padded: bool,
    /// The track's ReplayGain, or one when it has none or the setting is
    /// off. It belongs to the track rather than to the chain because two
    /// tracks are open at a join and each is played at its own.
    gain: f32,
    /// What the queue does when this track becomes the one being heard.
    /// `None` for a track a command started, whose queue move happened
    /// when the command did.
    seam: Option<Seam>,
}

/// What the queue does at a join.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seam {
    /// The ordinary one: the queue moves on to the next row.
    Advance,
    /// Repeat one: the same row plays again and the queue stays where it
    /// is.
    Again,
}

/// The track after this one, being opened or open, before it is needed.
enum Prefetch {
    /// Being opened, off this thread. There is only ever one, and which
    /// track it is does not matter: what comes back is checked against
    /// what plays next then rather than now.
    Opening,
    /// Open, waiting for the join.
    Ready(Box<Ready>),
    /// It would not open ahead of time. Left alone for a while rather than
    /// asked for again every tick.
    Failed(String, Instant),
}

/// The next track, open and not yet heard.
pub(super) struct Ready {
    id: String,
    song: Child,
    decoder: Decoder,
    /// What the queue will do when this track starts, decided when it was
    /// asked for and checked again at the join.
    seam: Seam,
}

/// The answer to a prefetch, from the runtime back to the audio thread.
pub(crate) struct Opened {
    song: Child,
    decoder: Decoder,
}

/// What the interface reads and is told: the two snapshots it can take
/// without waiting, and the channel changes are pushed down.
pub(super) struct Shared {
    pub(super) notify: Notify,
    pub(super) state: Arc<Mutex<LocalState>>,
    pub(super) queue: Arc<Mutex<QueueSnapshot>>,
}

pub(super) struct Worker {
    client: Arc<SubsonicClient>,
    runtime: tokio::runtime::Handle,
    http: Http,
    commands: Receiver<Message>,
    /// The other end of `commands`, for the answers to the descriptions
    /// asked for in the background: this thread must not wait on the
    /// network for a row of the queue panel.
    replies: Sender<Message>,
    notify: Notify,
    shared: Arc<Mutex<LocalState>>,
    shared_queue: Arc<Mutex<QueueSnapshot>>,
    state: LocalState,
    output: Output,
    /// The equalizer, the visualiser tap and the limiter, between the
    /// decoder and the device.
    chain: Chain,
    /// Whether tracks play at their ReplayGain. From Settings, and a change
    /// to it replaces the engine the way a change of output device does.
    normalisation: bool,
    /// Where the bytes of a stream are kept so that playing a track again
    /// asks the server for nothing. `None` with the cache turned off.
    cache: Option<Arc<Cache>>,
    /// The tracks whose sound is in the sink, in the order they are heard:
    /// the one playing, and — for the last half second of a track — the one
    /// joined onto the end of it. Never more than two.
    open: VecDeque<Open>,
    /// The next tag to hand out. It only has to be different from the last
    /// one; nothing counts with it.
    tokens: Token,
    queue: Queue,
    /// Albums, playlists and artists on their way into "Playing next".
    additions: Additions,
    /// The track after the one being decoded, opened before it is needed.
    prefetch: Option<Prefetch>,
    /// Whether a description has been asked for and not yet answered.
    describing: bool,
    /// When the last description failed, so a server that is down is not
    /// asked again every tick.
    described_failed: Option<Instant>,
    reported: Instant,
    /// The song whose audio stopped arriving, waiting to be opened again.
    hold: Option<Hold>,
    recoveries: Recoveries,
}

/// Whether the loop keeps going.
enum Flow {
    Go,
    Stop,
}

/// What one turn of the decoder produced.
enum Step {
    /// A chunk this long went to the device.
    Fed(Duration),
    End,
    /// The track's audio stopped arriving.
    Stalled(anyhow::Error),
    Failed(String),
}

impl Worker {
    pub(super) fn new(
        config: &EngineConfig,
        client: Arc<SubsonicClient>,
        runtime: tokio::runtime::Handle,
        http: Http,
        commands: Receiver<Message>,
        replies: Sender<Message>,
        shared: Shared,
    ) -> Self {
        let Shared {
            notify,
            state: shared,
            queue: shared_queue,
        } = shared;
        let state = shared.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let error_state = Arc::clone(&shared);
        let error_notify = Arc::clone(&notify);
        // The device reports its failures from wherever it notices them,
        // which is not always this thread.
        let on_error = Arc::new(move |message: String| {
            let snapshot = {
                let mut current = error_state.lock().unwrap_or_else(|p| p.into_inner());
                current.error = Some(message);
                current.clone()
            };
            error_notify(EngineEvent::State(snapshot));
        });
        let room = replies.clone();
        let on_room = Arc::new(move || {
            let _ = room.send(Message::Room);
        });
        Self {
            client,
            runtime,
            http,
            commands,
            replies,
            notify,
            shared,
            shared_queue,
            output: Output::new(
                config.audio_device.clone(),
                config.buffer_ms,
                state.volume,
                on_error,
                on_room,
            ),
            // The equalizer, the tap and the limiter, between the decoder
            // and the device. Built at the rate the device is most likely
            // to run at and moved to its real one when it opens.
            chain: Chain::new(
                Arc::clone(&config.eq),
                Arc::clone(&config.tap),
                PREFERRED_RATE,
            ),
            normalisation: config.normalisation,
            cache: config.cache.clone(),
            state,
            open: VecDeque::new(),
            tokens: 0,
            queue: Queue::default(),
            additions: Additions::default(),
            prefetch: None,
            describing: false,
            described_failed: None,
            reported: Instant::now(),
            hold: None,
            recoveries: Recoveries::default(),
        }
    }

    pub(super) fn run(mut self) {
        loop {
            if matches!(self.take_commands(), Flow::Stop) {
                break;
            }
            self.follow();
            self.sleep_when_due(Instant::now());
            self.maintain();
            self.pick_up();
            // The equalizer's filters and the limiter are designed for the
            // device's rate, and the device is allowed to change under
            // them: the system default can move to a 48 kHz output while a
            // 44.1 kHz track is playing.
            if let Some(rate) = self.output.current_rate() {
                self.chain.set_rate(rate);
            }
            let worked = self.pump();
            // How far in front of the speaker everything upstream is. The
            // visualisers look back through it, so it is read every time
            // round rather than only when something is appended: it shrinks
            // as the sound plays out.
            self.chain.set_lead(self.output.ahead());
            self.report();
            if worked {
                continue;
            }
            self.prefetch();
            self.describe_one();
            let wait = self.wait();
            let received = self.commands.recv_timeout(wait);
            self.output.stop_waiting();
            match received {
                Ok(message) => {
                    if matches!(self.message(message), Flow::Stop) {
                        break;
                    }
                }
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        self.output.pause();
    }

    /// Keeps the device playing under a playing track. Connecting
    /// headphones, a new default output, a device that went away or a
    /// stream that stopped asking for sound: the output moves to the one
    /// to use now and the music carries on. Only a device that stays away
    /// stops it.
    fn maintain(&mut self) {
        if self.state.playback != Playback::Playing {
            return;
        }
        match self.output.maintain() {
            Ok(Maintained::Unchanged) => {}
            Ok(Maintained::Away) => self.stand_still(),
            Ok(Maintained::Reopened(heard)) => self.carry_on(heard),
            Err(message) => self.fail(message),
        }
    }

    /// The device went away under a playing track and is not back yet. The
    /// position stays where the speaker got to, rather than running on in
    /// the silence and jumping back.
    fn stand_still(&mut self) {
        if self.state.position_at.is_none() {
            return;
        }
        self.state.position_ms = self.position();
        self.state.position_at = None;
        self.publish();
    }

    /// The device was opened again under a playing track, and the sound
    /// queued for the old one went with it. The track carries on from where
    /// the speaker had got to, decoded afresh at the new device's rate, so
    /// nothing is skipped and nothing plays at the wrong speed.
    fn carry_on(&mut self, heard: Option<Heard>) {
        let Some(rate) = self.output.current_rate() else {
            return;
        };
        self.chain.set_rate(rate);
        if let Some(Prefetch::Ready(ready)) = &mut self.prefetch {
            ready.decoder.set_out_rate(rate);
        }
        // A track joined behind this one is sound from after the jump back,
        // as with a seek; the ordinary join opens it again.
        self.open.truncate(1);
        let Some(current) = self.open.front() else {
            return;
        };
        // With nothing heard since the last restart nothing was queued
        // either, and the decoder is where the speaker is.
        let at = heard.map(|heard| {
            if heard.token == current.token {
                heard.position
            } else {
                Duration::from_millis(u64::from(self.state.position_ms))
            }
        });
        // A reader at the end of its stream cannot always seek back out of
        // it; see `seek`.
        if current.drained {
            let at = at.unwrap_or(current.fed);
            let at = at.as_millis().min(u128::from(u32::MAX)) as u32;
            self.start(true, at);
            return;
        }
        self.restart(true);
        let current = self.open.front_mut().expect("a track is open");
        current.decoder.set_out_rate(rate);
        match at.map(|at| current.decoder.seek(at)) {
            None => {}
            Some(Ok(landed)) => {
                current.fed = landed;
                current.drained = false;
            }
            // Played on from where the decoder is, which skips what was
            // queued but beats stopping.
            Some(Err(error)) => log::warn!("cannot go back to where the speaker was: {error}"),
        }
        self.state.position_ms = current.fed.as_millis().min(u128::from(u32::MAX)) as u32;
        self.state.position_at = Some(Instant::now());
        self.publish();
    }

    /// How long the loop may sleep when there is nothing to decode. A
    /// command wakes it whatever this says.
    ///
    /// Playing with the queue full, it sleeps until the device has played
    /// [`REFILL`] of it, woken by the chunk that gets there, and tops the
    /// queue up in one go. The exceptions want the loop's short tick: a
    /// Pause playing out its fade, and a visualiser on screen, whose idea
    /// of what the speaker is playing is the lead this loop keeps fresh.
    fn wait(&self) -> Duration {
        if self.output.transitioning() {
            return BUSY_TICK;
        }
        if self.state.playback != Playback::Playing {
            return IDLE_TICK;
        }
        if self.output.away() {
            return QUEUE_WAIT;
        }
        if self.chain.watched() || !self.output.wait_for_room(REFILL) {
            return BUSY_TICK;
        }
        QUEUE_WAIT
    }

    /// Everything waiting, before any decoding: a command must not sit
    /// behind half a second of audio.
    fn take_commands(&mut self) -> Flow {
        loop {
            match self.commands.try_recv() {
                Ok(message) => {
                    if matches!(self.message(message), Flow::Stop) {
                        return Flow::Stop;
                    }
                }
                Err(TryRecvError::Disconnected) => return Flow::Stop,
                Err(TryRecvError::Empty) => return Flow::Go,
            }
        }
    }

    fn message(&mut self, message: Message) -> Flow {
        match message {
            Message::Command(command) => self.handle(command),
            Message::Described(id, song) => self.described(id, song),
            Message::Prefetched(id, opened) => self.prefetched(id, opened),
            Message::Expanded(ticket, songs) => self.expanded(ticket, songs),
            // Only here to end the wait; the loop does the rest.
            Message::Room => {}
            Message::Shutdown => return Flow::Stop,
        }
        Flow::Go
    }

    /// Asks the server about one song the queue only knows the id of, so
    /// that the rows the interface draws are songs rather than blanks.
    ///
    /// The asking happens on the runtime, not here: half a second of sound
    /// is all that stands between this thread and a gap, and a queue panel
    /// is not worth risking it for. One question at a time, and a failure
    /// is left alone for a while rather than repeated every tick.
    fn describe_one(&mut self) {
        if self.describing
            || self
                .described_failed
                .is_some_and(|at| at.elapsed() < DESCRIBE_RETRY)
        {
            return;
        }
        let Some(id) = self.queue.unknown(QUEUE_LOOKAHEAD) else {
            return;
        };
        self.describing = true;
        let client = Arc::clone(&self.client);
        let replies = self.replies.clone();
        self.runtime.spawn(async move {
            let song = client.get_song(&id).await.ok();
            let _ = replies.send(Message::Described(id, Box::new(song)));
        });
    }

    fn described(&mut self, id: String, song: Box<Option<Child>>) {
        self.describing = false;
        match *song {
            Some(song) => {
                self.described_failed = None;
                self.queue.learn(&song);
                self.publish_queue();
            }
            None => {
                log::warn!("the server would not describe {id}");
                self.described_failed = Some(Instant::now());
            }
        }
    }

    /// One packet's worth of work. `false` means there was nothing to do,
    /// and the loop may wait.
    fn pump(&mut self) -> bool {
        if self.state.playback != Playback::Playing || self.open.is_empty() {
            return false;
        }
        // A device that is away has played nothing out: what is decoded
        // now would be skipped, and a song at its end is not over.
        if self.output.away() {
            return false;
        }
        if self.open.back().is_some_and(|open| open.drained) {
            if self.state.sleep == Some(SleepTimer::SongEnd) {
                return self.play_out();
            }
            // The end of the track being decoded. If the next one is
            // already open its sound goes into the same sink behind this
            // one, and there is nothing to hear at the join.
            if self.open.len() < 2 && self.hand_over() {
                return true;
            }
            if self.pad_the_last_song() {
                return true;
            }
            if self.output.drained() {
                // Nothing was ready in time, so this is the ordinary path:
                // open the next track now, which is a wait on the network
                // with an empty sink — the silence P3.4 exists to avoid,
                // measured here rather than guessed at.
                let ran_out = Instant::now();
                self.advance(false);
                if self.state.playback == Playback::Playing {
                    log::info!(
                        "the join cost {} ms of silence: nothing was open in time",
                        ran_out.elapsed().as_millis()
                    );
                }
                return true;
            }
            return false;
        }
        if self.output.queued() >= TARGET_QUEUE {
            return false;
        }
        let (token, from) = {
            let open = self.open.back().expect("a track is open");
            (open.token, open.fed)
        };
        let volume = self.state.volume;
        let gain = self.open.back().expect("a track is open").gain;
        let step = {
            let open = self.open.back_mut().expect("a track is open");
            match open.decoder.next() {
                // Through the equalizer, the tap, the track's ReplayGain
                // and the limiter on the way to the device (P3.8, P3.7),
                // which is what makes the equalizer window and the
                // visualisers mean anything.
                Ok(Some(chunk)) => {
                    let shaped = self.chain.process(chunk, volume, gain);
                    match self.output.append(shaped, token, from) {
                        Ok(played) => Step::Fed(played),
                        Err(message) => Step::Failed(message),
                    }
                }
                Ok(None) => Step::End,
                Err(error) if decode::stalled(&error) => Step::Stalled(error),
                Err(error) => Step::Failed(error.to_string()),
            }
        };
        match step {
            Step::Fed(played) => {
                if let Some(open) = self.open.back_mut() {
                    open.fed += played;
                }
                self.recoveries.worked();
                true
            }
            Step::Stalled(error) => {
                self.stalled(error);
                true
            }
            Step::End => {
                if let Some(open) = self.open.back_mut() {
                    open.drained = true;
                }
                true
            }
            Step::Failed(message) => {
                self.fail(message);
                true
            }
        }
    }

    /// The end of the song a sleep timer waits for. Nothing is joined behind
    /// it, so what is queued is the last of it. Once that has been heard the
    /// queue moves on, and the next song opens as it does for a Next pressed
    /// while paused: at its start, until Play.
    fn play_out(&mut self) -> bool {
        if self.pad() {
            return true;
        }
        if !self.output.drained() {
            return false;
        }
        log::info!("the sleep timer stopped playback at the end of the song");
        self.state.sleep = None;
        self.state.playback = Playback::Paused;
        self.advance(false);
        true
    }

    /// [`Worker::pad`] for the song a list ends with. `next_up` answers for
    /// the one being heard, so a song joined behind it waits its turn.
    fn pad_the_last_song(&mut self) -> bool {
        self.open.len() < 2 && self.next_up().is_none() && self.pad()
    }

    /// Queues [`PADDING`] behind the end of the track being decoded, once.
    /// Playback that stops there would otherwise lose the last of the music.
    /// `false` if there is nothing to do.
    fn pad(&mut self) -> bool {
        let Some(open) = self.open.back_mut().filter(|open| !open.padded) else {
            return false;
        };
        open.padded = true;
        let Some(rate) = self.output.current_rate() else {
            return true;
        };
        let frames = (PADDING.as_secs_f64() * f64::from(rate)) as usize;
        let silence = vec![0.0; frames * CHANNELS];
        let shaped = self.chain.process(&silence, self.state.volume, open.gain);
        // Counted from before the end, so that no position is past it.
        let from = open.fed.saturating_sub(PADDING);
        if let Err(message) = self.output.append(shaped, open.token, from) {
            self.fail(message);
        }
        true
    }

    /// The audio of the track being decoded stopped arriving: its
    /// connection died without closing, or broke. The song is held where
    /// its sound got to, and opened again from there on a new connection —
    /// nothing is skipped, and the next song is not started in its place.
    fn stalled(&mut self, error: anyhow::Error) {
        // The read gave up after seconds of nothing, and the sound in the
        // sink has played out meanwhile: a join made before the stall may
        // have been heard.
        self.follow();
        if self.open.len() > 1 {
            // Nothing of the track joined behind has been heard. The join
            // is undone, and the ordinary one opens it again once the track
            // in front has played out.
            self.open.pop_back();
            return;
        }
        let Some(open) = self.open.front() else {
            return;
        };
        let position_ms = open.fed.as_millis().min(u128::from(u32::MAX)) as u32;
        self.hold(&error, true, position_ms);
    }

    /// Holds the song the queue is on at `position_ms` until it is opened
    /// again, shown as loading, or paused if it was. After too many tries
    /// that brought no sound back, the stall is the error it is.
    fn hold(&mut self, error: &anyhow::Error, play: bool, position_ms: u32) {
        let now = Instant::now();
        let Some(wait) = self.recoveries.next(now) else {
            log::warn!("the audio stopped arriving too often to try again");
            return self.fail(error.to_string());
        };
        log::warn!(
            "{error:#}; opening the song again at {position_ms} ms in {} ms",
            wait.as_millis()
        );
        self.open.clear();
        self.restart(false);
        self.hold = Some(Hold {
            position_ms,
            play,
            at: now + wait,
        });
        self.state.playback = if play {
            Playback::Loading
        } else {
            Playback::Paused
        };
        self.state.position_ms = position_ms;
        self.state.position_at = None;
        self.publish();
    }

    /// Opens a held song again, once its wait is over and it is to play.
    fn pick_up(&mut self) {
        let Some(hold) = self.hold else {
            return;
        };
        let now = Instant::now();
        if !hold.play || now < hold.at {
            return;
        }
        self.recoveries.tried(now);
        self.open_current(true, hold.position_ms, true);
    }

    /// What to play a song at, which is its ReplayGain when the setting is
    /// on and the server has the numbers (P3.7).
    ///
    /// Album gain while an album is playing and track gain otherwise: a
    /// record keeps its own quiet track quiet, and a shuffle across a
    /// library evens every song out. Which of the two is a question about
    /// the context, not about the song, so it is asked here rather than in
    /// the chain.
    fn gain_for(&self, song: &Child) -> f32 {
        if !self.normalisation {
            return 1.0;
        }
        let album = self
            .queue
            .snapshot()
            .context_uri
            .as_deref()
            .and_then(convert::parse_uri)
            .is_some_and(|(kind, _)| kind == convert::Kind::Album);
        let gain = replay_gain(song, album);
        if gain != 1.0 {
            log::info!(
                "playing {} at {:+.2} dB ({} gain)",
                song.title,
                20.0 * f64::from(gain).log10(),
                if album { "album" } else { "track" }
            );
        }
        gain
    }

    /// Throws away what is queued, at the device and in the chain alike: a
    /// seek, a new track, or the end of the list. What the tap holds would
    /// never have been heard, and what the equalizer and the limiter hold
    /// belongs to the sound before the jump.
    fn restart(&mut self, playing: bool) {
        self.output.restart(playing);
        self.chain.reset();
    }

    /// Where the device has actually got to, and the join it has crossed.
    ///
    /// A join is crossed here rather than where the decoder passes it: the
    /// interface learns about a new track when the speaker reaches it, and
    /// so does the queue. Anything else would move the player bar and the
    /// queue panel half a second before the music.
    fn follow(&mut self) {
        // Only a second open track can make what is heard differ from what
        // is being decoded, and asking the device costs two locks.
        if self.open.len() < 2 {
            return;
        }
        let Some(heard) = self.output.heard() else {
            return;
        };
        while self.open.len() > 1 && self.open[0].token != heard.token {
            self.open.pop_front();
            self.crossed(heard);
        }
    }

    /// The join, once it is heard: the queue moves, and the interface is
    /// told what is playing now.
    fn crossed(&mut self, heard: Heard) {
        let Some(open) = self.open.front_mut() else {
            return;
        };
        let seam = open.seam.take();
        let track = open.track.clone();
        if seam == Some(Seam::Advance) {
            self.queue.advance(self.state.repeat);
            self.publish_queue();
        }
        log::info!("{} started without a gap", track.title);
        self.note_replay(&track);
        self.state.track = Some(track);
        self.state.position_ms = heard.position.as_millis().min(u128::from(u32::MAX)) as u32;
        self.state.position_at = (self.state.playback == Playback::Playing).then(Instant::now);
        self.publish();
    }

    /// Joins the prefetched track onto the end of the one that has just
    /// finished decoding, in the same sink. `false` if there is nothing
    /// ready to join, or if the queue changed while it was being opened and
    /// it is the wrong track now.
    fn hand_over(&mut self) -> bool {
        let wanted = self.next_up();
        let ready = match &self.prefetch {
            Some(Prefetch::Ready(ready)) => ready,
            _ => return false,
        };
        if wanted.as_ref().map(|(id, seam)| (id.as_str(), *seam))
            != Some((ready.id.as_str(), ready.seam))
        {
            // What plays next changed while this was being opened. The
            // ordinary path will open the right track.
            log::debug!("the track opened ahead of time is not the one playing next any more");
            self.prefetch = None;
            return false;
        }
        let Some(Prefetch::Ready(ready)) = self.prefetch.take() else {
            return false;
        };
        let Ready {
            song,
            mut decoder,
            seam,
            ..
        } = *ready;
        if let Some(rate) = self.output.current_rate() {
            decoder.set_out_rate(rate);
        }
        let token = self.token();
        let gain = self.gain_for(&song);
        self.open.push_back(Open {
            decoder,
            token,
            track: local_track(&song),
            fed: Duration::ZERO,
            drained: false,
            padded: false,
            gain,
            // The queue moves when this is heard, not now.
            seam: Some(seam),
        });
        true
    }

    /// Opens the track that plays after this one, while this one is still
    /// playing.
    ///
    /// The opening happens on the runtime: three HTTP requests before a
    /// note (see `migration/02-audio-engine.md`) is far more than the half
    /// second of sound this thread has in hand.
    fn prefetch(&mut self) {
        // With two tracks open the join has already been made, and the one
        // after it is not decided until the queue has moved.
        if self.state.playback != Playback::Playing || self.open.len() > 1 {
            return;
        }
        let Some(open) = self.open.back() else {
            return;
        };
        let left =
            Duration::from_millis(u64::from(open.track.duration_ms)).saturating_sub(open.fed);
        if left > PREFETCH_LEAD && !open.drained {
            return;
        }
        let Some((id, seam)) = self.next_up() else {
            return;
        };
        match &self.prefetch {
            // One at a time. If the answer turns out to be the wrong
            // track, it is dropped when it arrives.
            Some(Prefetch::Opening) => return,
            Some(Prefetch::Ready(ready)) if ready.id == id && ready.seam == seam => return,
            Some(Prefetch::Failed(failed, at))
                if *failed == id && at.elapsed() < PREFETCH_RETRY =>
            {
                return;
            }
            _ => {}
        }
        // The device is open — something is playing. Asking it for its
        // rate must not open it again either: a device that moved is
        // `maintain`'s to open again, keeping the speaker's place.
        let Some(rate) = self.output.current_rate() else {
            return;
        };
        // Whatever the server has already said about it, so that opening a
        // track ahead of time is not also a metadata request.
        let known = match seam {
            Seam::Again => self.queue.current(),
            Seam::Advance => self.queue.peek_next(self.state.repeat),
        }
        .and_then(|entry| entry.song.clone());
        self.prefetch = Some(Prefetch::Opening);
        let client = Arc::clone(&self.client);
        let http = self.http.clone();
        let replies = self.replies.clone();
        let cache = self.cache.clone();
        self.runtime.spawn(async move {
            let opened = match open_ahead(&client, http, cache, known, &id, rate).await {
                Ok(opened) => Some(opened),
                Err(error) => {
                    log::warn!("cannot open {id} ahead of time: {error}");
                    None
                }
            };
            let _ = replies.send(Message::Prefetched(id, Box::new(opened)));
        });
    }

    fn prefetched(&mut self, id: String, opened: Box<Option<Opened>>) {
        let Some(Opened { song, mut decoder }) = *opened else {
            self.prefetch = Some(Prefetch::Failed(id, Instant::now()));
            return;
        };
        // The queue may have moved on while it was being opened.
        let Some((wanted, seam)) = self.next_up().filter(|(wanted, _)| *wanted == id) else {
            log::debug!("{id} was opened ahead of time and is no longer what plays next");
            self.prefetch = None;
            return;
        };
        // A track queued by hand arrives as an id, and opening it is also
        // the answer to what it is — worth telling the queue panel about,
        // and only then.
        let learned = self
            .queue
            .peek_next(self.state.repeat)
            .is_some_and(|entry| entry.song.is_none());
        self.queue.learn(&song);
        if learned {
            self.publish_queue();
        }
        // Opened for the device as it was when it was asked for.
        if let Some(rate) = self.output.current_rate() {
            decoder.set_out_rate(rate);
        }
        self.prefetch = Some(Prefetch::Ready(Box::new(Ready {
            id: wanted,
            song,
            decoder,
            seam,
        })));
    }

    /// What plays after the track being decoded, and what the queue does
    /// when it starts.
    ///
    /// Only ever asked with one track open, which is the state where the
    /// track being decoded is also the queue's current one — with two open
    /// the join has been made and the queue has not caught up yet.
    fn next_up(&self) -> Option<(String, Seam)> {
        if self.state.repeat == RepeatMode::Track {
            return self
                .queue
                .current()
                .map(|entry| (entry.id.clone(), Seam::Again));
        }
        self.queue
            .peek_next(self.state.repeat)
            .map(|entry| (entry.id.clone(), Seam::Advance))
    }

    /// A tag for a track's sound, different from the last one.
    fn token(&mut self) -> Token {
        self.tokens = self.tokens.wrapping_add(1);
        self.tokens
    }

    /// Corrects the position the interface is interpolating from.
    fn report(&mut self) {
        if self.state.playback != Playback::Playing || self.open.is_empty() || self.output.away() {
            return;
        }
        if self.reported.elapsed() < POSITION_REPORT {
            return;
        }
        let position = self.position();
        self.state.position_ms = position;
        self.state.position_at = Some(Instant::now());
        self.publish();
    }

    /// Where the music is: what the device has taken of the track the
    /// interface believes is playing.
    ///
    /// A position from the track *after* it — the sound of a join that
    /// [`Worker::follow`] has not caught up with yet — is not reported,
    /// because it would be read as the current track's.
    fn position(&mut self) -> u32 {
        let playing = self.open.front().map(|open| open.token);
        match self.output.heard() {
            Some(heard) if Some(heard.token) == playing => {
                heard.position.as_millis().min(u128::from(u32::MAX)) as u32
            }
            _ => self.state.position_ms,
        }
    }

    fn handle(&mut self, command: PlayerCommand) {
        match command {
            PlayerCommand::Toggle => self.toggle(),
            PlayerCommand::Next => self.advance(true),
            PlayerCommand::Previous => self.previous(),
            // Rule 7: Clear empties your part of the queue and leaves
            // the album's rows alone.
            PlayerCommand::ClearQueue => {
                self.additions.clear();
                self.queue.clear_queued();
                self.publish_queue();
            }
            PlayerCommand::AddToQueue(uri) => self.add_to_queue(&uri),
            PlayerCommand::MoveQueued { from, to, uri } => {
                if let Some(id) = convert::id_of(&uri, convert::Kind::Track)
                    && self.queue.move_queued(from, to, id)
                {
                    self.publish_queue();
                }
            }
            PlayerCommand::InsertQueued { uris, at } => {
                let entries: Vec<Entry> = uris
                    .iter()
                    .filter_map(|uri| convert::id_of(uri, convert::Kind::Track))
                    .map(Entry::new)
                    .collect();
                if !entries.is_empty() {
                    self.queue.insert_queued(at, entries);
                    self.publish_queue();
                }
            }
            PlayerCommand::RemoveQueued(rows) => {
                let rows: Vec<(usize, &str)> = rows
                    .iter()
                    .filter_map(|(row, uri)| {
                        convert::id_of(uri, convert::Kind::Track).map(|id| (*row, id))
                    })
                    .collect();
                if self.queue.remove_queued(&rows) {
                    self.publish_queue();
                }
            }
            PlayerCommand::PlayQueued(row) => self.play_queued(row),
            PlayerCommand::Seek(position_ms) => self.seek(position_ms),
            // Local playback makes these the same thing: there is no
            // Connect round trip for the preview to avoid.
            PlayerCommand::Volume(volume) | PlayerCommand::VolumePreview(volume) => {
                self.output.set_volume(volume);
                self.state.volume = volume;
                self.publish();
            }
            PlayerCommand::Shuffle(shuffle) => {
                self.queue.set_shuffle(shuffle);
                self.state.shuffle = shuffle;
                self.publish();
                self.publish_queue();
            }
            PlayerCommand::Repeat(repeat) => {
                self.state.repeat = repeat;
                self.publish();
            }
            PlayerCommand::Sleep(timer) => self.set_sleep(timer),
            PlayerCommand::Load(spec) => self.load(spec),
            // Connect's "play here instead". There is nowhere else.
            PlayerCommand::Activate => {}
        }
    }

    /// Rule 2. A song goes to the end of "Playing next" at once; an album,
    /// a playlist or an artist goes there as its songs, read on the runtime
    /// so that the sound never waits on the server for them.
    fn add_to_queue(&mut self, uri: &str) {
        let Some((kind, id)) = convert::parse_uri(uri) else {
            return;
        };
        if kind == convert::Kind::Track {
            if let Some(entries) = self.additions.known(vec![Entry::new(id)]) {
                entries.into_iter().for_each(|entry| self.queue.add(entry));
                self.publish_queue();
            }
            return;
        }
        let ticket = self.additions.reserve();
        let client = Arc::clone(&self.client);
        let replies = self.replies.clone();
        let id = id.to_string();
        self.runtime.spawn(async move {
            let songs = songs_of(&client, kind, &id).await;
            let _ = replies.send(Message::Expanded(ticket, songs));
        });
    }

    fn expanded(&mut self, ticket: u64, songs: Result<Vec<Child>, String>) {
        self.additions.answer(
            ticket,
            songs.map(|songs| songs.into_iter().map(Entry::known).collect()),
        );
        let mut added = false;
        for answer in self.additions.take_ready() {
            match answer {
                Ok(entries) => {
                    added |= !entries.is_empty();
                    entries.into_iter().for_each(|entry| self.queue.add(entry));
                }
                Err(message) => {
                    log::warn!("cannot queue: {message}");
                    // Said once; cleared so the same failure is said again.
                    self.state.error = Some(format!("Couldn't add to the queue: {message}"));
                    self.publish();
                    self.state.error = None;
                    self.publish();
                }
            }
        }
        if added {
            self.publish_queue();
        }
    }

    /// Another play of the track that was playing — Repeat one, or the same
    /// song twice in a row — carries identical metadata, so media controls
    /// see no change and count on past its end. It is told as a seek back
    /// to the start instead.
    fn note_replay(&mut self, next: &LocalTrack) {
        if replays(self.state.track.as_ref(), next) {
            self.state.seek_sequence = self.state.seek_sequence.wrapping_add(1);
        }
        self.state.track_sequence = self.state.track_sequence.wrapping_add(1);
    }

    /// Changes the repeat mode, telling the interface only of a change.
    fn set_repeat(&mut self, repeat: RepeatMode) {
        if self.state.repeat != repeat {
            self.state.repeat = repeat;
            self.publish();
        }
    }

    /// Sets the sleep timer, or cancels it with `None`.
    fn set_sleep(&mut self, timer: Option<SleepTimer>) {
        // Without a song there is no end of one to wait for.
        let song = self.queue.current().is_some();
        self.state.sleep = timer.filter(|timer| song || *timer != SleepTimer::SongEnd);
        if self.state.sleep == Some(SleepTimer::SongEnd) {
            self.undo_join();
        }
        self.publish();
    }

    /// Takes the next song back from behind the one being heard, where a
    /// join has put it for the last half second, so that playback can stop
    /// between the two. Once the device has begun it, it is the song being
    /// heard, and [`Worker::follow`] says so next.
    fn undo_join(&mut self) {
        self.follow();
        if self.open.len() > 1 && self.output.take_back(self.open[1].token) {
            self.open.truncate(1);
            // It holds the sound of the song taken back.
            self.chain.reset();
        }
    }

    /// Pauses what is playing once a countdown is over. A player that is
    /// paused or stopped by then stays so, and the timer just ends.
    fn sleep_when_due(&mut self, now: Instant) {
        if !matches!(self.state.sleep, Some(SleepTimer::At(at)) if at <= now) {
            return;
        }
        self.state.sleep = None;
        match self.state.playback {
            // Loading is a song held after a stall, which Pause keeps so.
            Playback::Playing | Playback::Loading => {
                log::info!("the sleep timer paused playback");
                self.toggle();
            }
            Playback::Paused | Playback::Stopped => self.publish(),
        }
    }

    /// Another song was chosen by hand, so the end a sleep timer waits for
    /// does not come. A countdown goes on.
    fn forget_song_end(&mut self) {
        if self.state.sleep == Some(SleepTimer::SongEnd) {
            self.state.sleep = None;
        }
    }

    fn toggle(&mut self) {
        if let Some(hold) = &mut self.hold {
            hold.play = !hold.play;
            self.state.playback = if hold.play {
                Playback::Loading
            } else {
                Playback::Paused
            };
            self.publish();
            return;
        }
        match self.state.playback {
            Playback::Playing => {
                self.output.pause();
                self.state.position_ms = self.position();
                self.state.position_at = None;
                self.state.playback = Playback::Paused;
                self.publish();
            }
            Playback::Paused => {
                self.output.play();
                self.state.position_ms = self.position();
                self.state.position_at = Some(Instant::now());
                self.state.playback = Playback::Playing;
                self.publish();
            }
            Playback::Stopped => self.restart_after_stop(),
            Playback::Loading => {}
        }
    }

    fn seek(&mut self, position_ms: u32) {
        // A held song is opened again where the seek asked for.
        if let Some(hold) = &mut self.hold {
            hold.position_ms = position_ms;
            self.state.position_ms = position_ms;
            self.state.seek_sequence = self.state.seek_sequence.wrapping_add(1);
            self.publish();
            return;
        }
        // The track the interface is asking about is the one being heard,
        // which is the front of the list. Anything joined onto the end of
        // it is sound from after the jump and goes with the rest.
        self.open.truncate(1);
        let Some(current) = self.open.front() else {
            return;
        };
        // A reader that has read to the end of its stream cannot always
        // seek back out of it — symphonia's MP4 reader answers "no atom
        // pending read" — and the end of a track is exactly where repeat
        // one asks for a seek. So the track is opened again instead.
        // `start` tells media controls about the jump, as a replay.
        if current.drained {
            let play = self.state.playback != Playback::Paused;
            self.start(play, position_ms);
            return;
        }
        let playing = self.state.playback == Playback::Playing;
        let target = Duration::from_millis(u64::from(position_ms));
        // The sink is emptied first: what is queued is the audio from
        // before the jump, and it would be heard after it.
        self.restart(playing);
        let landed = match self
            .open
            .front_mut()
            .expect("a track is open")
            .decoder
            .seek(target)
        {
            Ok(landed) => landed,
            Err(error) => return self.fail(error.to_string()),
        };
        if let Some(current) = self.open.front_mut() {
            current.fed = landed;
            current.drained = false;
        }
        self.state.position_ms = landed.as_millis() as u32;
        self.state.position_at = playing.then(Instant::now);
        self.state.seek_sequence = self.state.seek_sequence.wrapping_add(1);
        self.publish();
    }

    /// The track after this one, either because this one ended or because
    /// Next was pressed. Repeat one applies only to the first case: asking
    /// for the next track and getting the same one again is not what the
    /// button says, and pressing it ends Repeat One.
    fn advance(&mut self, manual: bool) {
        if self.queue.is_empty() {
            return;
        }
        if manual {
            self.set_repeat(chosen_by_hand(self.state.repeat));
            self.forget_song_end();
        }
        if !manual && self.state.repeat == RepeatMode::Track && self.queue.current().is_some() {
            self.seek(0);
            return;
        }
        let play = self.state.playback != Playback::Paused;
        if self.queue.advance(self.state.repeat) {
            // Rule 4: the row goes now, not once the track has opened.
            self.publish_queue();
            self.start(play, 0);
        } else {
            self.finish();
        }
    }

    fn previous(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        let position = Duration::from_millis(u64::from(self.position()));
        let (rewound, repeat) = step_back(&mut self.queue, self.state.repeat, position);
        self.set_repeat(repeat);
        match rewound {
            Rewound::Moved => {
                self.forget_song_end();
                self.publish_queue();
                self.start(self.state.playback != Playback::Paused, 0);
            }
            Rewound::Restart => self.seek(0),
        }
    }

    /// Rule 5: playing a row of the queue skips down to it.
    fn play_queued(&mut self, row: usize) {
        if !self.queue.skip_to(row) {
            return;
        }
        self.set_repeat(chosen_by_hand(self.state.repeat));
        self.forget_song_end();
        let play = self.state.playback != Playback::Paused;
        self.publish_queue();
        self.start(play, 0);
    }

    /// Play, after playback stopped. A row the queue is still on is the one
    /// that failed, so it is tried again; otherwise the list starts from
    /// the top, because a list that has run out is wound back rather than
    /// emptied.
    fn restart_after_stop(&mut self) {
        if self.queue.current().is_some() {
            self.start(true, 0);
        } else if self.queue.advance(self.state.repeat) {
            self.publish_queue();
            self.start(true, 0);
        }
    }

    /// The end of the list, with nothing to repeat. The list stays, wound
    /// back to its start: pressing play after an album has run out plays
    /// the album, which is what the button appears to promise.
    fn finish(&mut self) {
        self.hold = None;
        self.open.clear();
        self.queue.rewind();
        self.restart(false);
        self.state.playback = Playback::Stopped;
        self.state.position_ms = 0;
        self.state.position_at = None;
        self.publish();
        self.publish_queue();
    }

    fn load(&mut self, spec: LoadSpec) {
        // Before the server is asked for the songs, so the repeat button
        // answers the play at once.
        self.set_repeat(
            spec.repeat
                .unwrap_or_else(|| chosen_by_hand(self.state.repeat)),
        );
        // A restore is no other song: it is how Play tries one that failed
        // again.
        if !spec.is_restore() {
            self.forget_song_end();
        }
        let entries = match self.expand(&spec) {
            Ok(entries) => entries,
            Err(message) => return self.fail(message),
        };
        let (context_uri, entries, start) = starting_point(&spec, entries);
        if entries.is_empty() {
            return self.fail("There is nothing to play here.".into());
        }
        // Before the load, so that a shuffled play is shuffled from its
        // first track rather than from its second.
        if let Some(shuffle) = spec.shuffle {
            self.queue.set_shuffle(shuffle);
            self.state.shuffle = shuffle;
        }
        // Rule 6: the songs queued by hand survive a new album.
        self.queue.load(context_uri, entries, start);
        // Rule 9: a restore carries the queue with it — the songs owed to
        // "Playing next", and the one that was playing over the top of the
        // album, which leaves the album where the offset put it.
        for uri in &spec.queued {
            if let Some(id) = convert::id_of(uri, convert::Kind::Track) {
                self.queue.add(Entry::new(id));
            }
        }
        if let Some(id) = spec
            .current
            .as_deref()
            .and_then(|uri| convert::id_of(uri, convert::Kind::Track))
        {
            self.queue.play_queued_now(Entry::new(id));
        }
        self.publish_queue();
        self.start(spec.play, spec.position_ms);
    }

    /// What a load asked for, as a list of song ids — with whatever the
    /// server already told us about each one, so that playing an album is
    /// one request rather than one per track.
    fn expand(&self, spec: &LoadSpec) -> Result<Vec<Entry>, String> {
        if !spec.uris.is_empty() {
            return Ok(spec
                .uris
                .iter()
                .filter_map(|uri| convert::id_of(uri, convert::Kind::Track))
                .map(Entry::new)
                .collect());
        }
        let Some(context) = spec.context_uri.as_deref() else {
            return Err("There is nothing to play here.".into());
        };
        let (kind, id) = convert::parse_uri(context)
            .ok_or_else(|| format!("{context} is not something this app can play."))?;
        let songs = self.runtime.block_on(songs_of(&self.client, kind, id))?;
        Ok(songs.into_iter().map(Entry::known).collect())
    }

    /// Opens the track the queue is on and starts it.
    ///
    /// This is the path every command takes, and the one a join falls back
    /// to when nothing was ready in time: it empties the sink and waits for
    /// the track to open, which is the gap P3.4 exists to avoid. A track
    /// that was already opened ahead of time is used instead of being
    /// opened again, which is what makes pressing Next quick as well.
    fn start(&mut self, play: bool, position_ms: u32) {
        self.open_current(play, position_ms, false);
    }

    /// [`Worker::start`], or with `again` the same play of a song held
    /// after its audio stopped arriving: that is not another play, for
    /// listening time and media controls alike.
    fn open_current(&mut self, play: bool, position_ms: u32, again: bool) {
        self.hold = None;
        self.open.clear();
        self.state.playback = Playback::Loading;
        self.state.position_ms = position_ms;
        self.state.position_at = None;
        self.state.error = None;
        self.publish();

        let song = match self.song() {
            Ok(song) => song,
            Err(message) => return self.fail(message),
        };
        let track = local_track(&song);
        if !again {
            self.note_replay(&track);
        }
        self.state.track = Some(track);
        self.publish();

        // Opening the device first: its rate is what the track decodes to.
        let rate = match self.output.rate() {
            Ok(rate) => rate,
            Err(message) => return self.fail(message),
        };
        // The chain follows the same rate; the loop reads it back from the
        // device every time round, so this is only about the first chunk
        // after the device is opened.
        self.chain.set_rate(rate);
        self.restart(play);
        let mut decoder = match self.take_ready(&song.id, position_ms) {
            Some(mut decoder) => {
                decoder.set_out_rate(rate);
                decoder
            }
            None => {
                let url = match self.client.stream_url(&song.id) {
                    Ok(url) => url,
                    Err(error) => return self.fail(error.to_string()),
                };
                match Decoder::open(
                    self.http.clone(),
                    stream_of(&song, url, self.cache.clone()),
                    rate,
                ) {
                    Ok(decoder) => decoder,
                    // Not unavailable: its audio did not arrive, and it is
                    // held where it was to start until it does.
                    Err(error) if decode::stalled(&error) => {
                        return self.hold(&error, play, position_ms);
                    }
                    Err(error) => return self.fail(error.to_string()),
                }
            }
        };
        let mut from = Duration::ZERO;
        if position_ms > 0 {
            match decoder.seek(Duration::from_millis(u64::from(position_ms))) {
                Ok(landed) => from = landed,
                Err(error) if decode::stalled(&error) => {
                    return self.hold(&error, play, position_ms);
                }
                Err(error) => log::warn!("cannot start {} part way in: {error}", song.id),
            }
        }
        log::info!(
            "playing {} as {} ({} request(s) to open it)",
            song.title,
            decoder.codec(),
            decoder.requests()
        );
        let token = self.token();
        let gain = self.gain_for(&song);
        self.open.push_back(Open {
            decoder,
            token,
            track: local_track(&song),
            fed: from,
            drained: false,
            padded: false,
            gain,
            // Whatever the queue does, it has done already: a command is
            // what brought us here.
            seam: None,
        });
        self.state.playback = if play {
            Playback::Playing
        } else {
            Playback::Paused
        };
        self.state.position_ms = from.as_millis() as u32;
        self.state.position_at = play.then(Instant::now);
        self.publish();
    }

    /// The decoder for this track if it was opened ahead of time, and only
    /// from the top: a prefetched track has not been decoded from, so it is
    /// at its first packet and nothing else.
    fn take_ready(&mut self, id: &str, position_ms: u32) -> Option<Decoder> {
        if position_ms > 0 {
            return None;
        }
        let Some(Prefetch::Ready(ready)) = &self.prefetch else {
            return None;
        };
        if ready.id != id {
            return None;
        }
        let Some(Prefetch::Ready(ready)) = self.prefetch.take() else {
            return None;
        };
        Some(ready.decoder)
    }

    /// The server's record of the track being played, asked for once. This
    /// one is worth waiting for: nothing can play without it.
    fn song(&mut self) -> Result<Child, String> {
        let entry = self
            .queue
            .current()
            .ok_or_else(|| "There is nothing to play here.".to_string())?;
        if let Some(song) = &entry.song {
            return Ok(song.clone());
        }
        let id = entry.id.clone();
        let song = self
            .runtime
            .block_on(self.client.get_song(&id))
            .map_err(|error| error.to_string())?;
        self.queue.learn_current(song.clone());
        Ok(song)
    }

    /// Playback stops, and the interface says why.
    fn fail(&mut self, message: String) {
        log::error!("{message}");
        self.hold = None;
        self.open.clear();
        self.restart(false);
        self.state.playback = Playback::Stopped;
        self.state.position_at = None;
        self.state.error = Some(message);
        self.publish();
    }

    fn publish(&mut self) {
        self.state.format = self.format();
        *self.shared.lock().unwrap_or_else(|p| p.into_inner()) = self.state.clone();
        (self.notify)(EngineEvent::State(self.state.clone()));
        self.reported = Instant::now();
    }

    /// The format of the song being heard, which is the front of `open`
    /// and never a song joined behind it. The same song opening again
    /// keeps the one it had; another song has none until it is open.
    fn format(&self) -> Option<Format> {
        if self.state.playback == Playback::Stopped {
            return None;
        }
        let track = self.state.track.as_ref()?;
        match self.open.front() {
            Some(open) => Some(open.decoder.format(&open.track.uri)),
            None => self
                .state
                .format
                .clone()
                .filter(|format| format.uri == track.uri),
        }
    }

    /// The queue, pushed separately from the state: it is a list rather
    /// than a line, and most of what happens to playback leaves it alone.
    fn publish_queue(&mut self) {
        let snapshot = self.queue.snapshot();
        *self.shared_queue.lock().unwrap_or_else(|p| p.into_inner()) = snapshot.clone();
        (self.notify)(EngineEvent::Queue(snapshot));
    }
}

/// The songs a context stands for, in its own order: what playing it plays,
/// and what queueing it adds.
async fn songs_of(
    client: &SubsonicClient,
    kind: convert::Kind,
    id: &str,
) -> Result<Vec<Child>, String> {
    let text = |error: crate::api::subsonic::ApiError| error.to_string();
    Ok(match kind {
        convert::Kind::Album => client.get_album(id).await.map_err(text)?.song,
        convert::Kind::Playlist => client.get_playlist(id).await.map_err(text)?.entry,
        convert::Kind::Track => vec![client.get_song(id).await.map_err(text)?],
        convert::Kind::Artist => artist_songs(client, id).await?,
        // The Liked Songs page. One request answers the whole list, which is
        // why it is a context rather than a list of URIs.
        convert::Kind::Collection => client.starred().await.map_err(text)?.song,
        convert::Kind::ArtistLiked => client.starred_by(id).await.map_err(text)?,
    })
}

/// Playing an artist: their popular songs if the server can rank them, and
/// otherwise their records, oldest first.
///
/// `getTopSongs` is Last.fm-backed, so on the ordinary self-hosted server
/// with no key it answers with nothing — which is not an error, just an
/// artist page that has no Popular section. The albums are what makes the
/// Play button on that page mean something anyway.
async fn artist_songs(client: &SubsonicClient, id: &str) -> Result<Vec<Child>, String> {
    let artist = client
        .get_artist(id)
        .await
        .map_err(|error| error.to_string())?;
    let top = client
        .top_songs(&artist.name, 100)
        .await
        .unwrap_or_default();
    if !top.is_empty() {
        return Ok(top);
    }
    let mut albums = artist.album.clone();
    albums.sort_by_key(|album| (album.year, album.name.clone()));
    let mut songs = Vec::new();
    for album in &albums {
        match client.get_album(&album.id).await {
            Ok(album) => songs.extend(album.song),
            Err(error) => log::warn!("cannot read {}: {error}", album.name),
        }
    }
    if songs.is_empty() {
        return Err(format!("{} has nothing to play.", artist.name));
    }
    Ok(songs)
}

/// Opens a track away from the audio thread, for the join it is going to
/// be needed at.
///
/// The metadata call is asynchronous and the stream is not: the reader is a
/// blocking one, and `spawn_blocking` is where a blocking read belongs so
/// that it does not sit on one of the runtime's workers.
async fn open_ahead(
    client: &SubsonicClient,
    http: Http,
    cache: Option<Arc<Cache>>,
    known: Option<Child>,
    id: &str,
    rate: u32,
) -> anyhow::Result<Opened> {
    let song = match known {
        Some(song) => song,
        None => client.get_song(id).await?,
    };
    let url = client.stream_url(&song.id)?;
    tokio::task::spawn_blocking(move || {
        let decoder = Decoder::open(http, stream_of(&song, url, cache), rate)?;
        Ok(Opened { song, decoder })
    })
    .await?
}

/// One track for the decoder to open: the server's description of it, and
/// where its bytes may be kept.
fn stream_of(song: &Child, url: String, cache: Option<Arc<Cache>>) -> Stream {
    Stream {
        url,
        id: song.id.clone(),
        // A negative size is a server saying something impossible; the
        // cache then has nothing to check its copy against and says so
        // rather than believing it.
        size: song.size.and_then(|size| u64::try_from(size).ok()),
        suffix: song.suffix.clone(),
        mime: song.content_type.clone(),
        kbps: positive(song.bit_rate),
        bit_depth: positive(song.bit_depth),
        cache,
    }
}

/// A number the server gave, when it is one: servers send 0 for unknown.
fn positive(value: Option<i32>) -> Option<u32> {
    value
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| *value > 0)
}

/// What a load plays, under which name, and from which row. A restore
/// resumes the song its offset names; a context that no longer holds it,
/// a playlist edited on the server since, would start its first song at
/// the saved position, so the song plays on its own instead (rule 9).
fn starting_point(spec: &LoadSpec, entries: Vec<Entry>) -> (Option<String>, Vec<Entry>, usize) {
    if spec.is_restore()
        && spec.current.is_none()
        && let Some(uri) = spec.offset_uri.as_deref()
        && let Some(id) = convert::id_of(uri, convert::Kind::Track)
        && !entries.iter().any(|entry| entry.id == id)
    {
        return (Some(uri.to_owned()), vec![Entry::new(id)], 0);
    }
    let start = start_index(&entries, spec.offset_uri.as_deref(), spec.offset_index);
    (spec.context_uri.clone(), entries, start)
}

/// Where a load starts: the track it named, else the index it named, else
/// the beginning. Given both, the index picks which copy of a song the list
/// holds more than once, as long as that row still holds the song.
fn start_index(entries: &[Entry], offset_uri: Option<&str>, offset_index: Option<u32>) -> usize {
    if let Some(id) = offset_uri.and_then(|uri| convert::id_of(uri, convert::Kind::Track)) {
        let chosen = offset_index
            .map(|index| index as usize)
            .filter(|index| entries.get(*index).is_some_and(|entry| entry.id == id));
        if let Some(found) = chosen.or_else(|| entries.iter().position(|entry| entry.id == id)) {
            return found;
        }
    }
    offset_index
        .map(|index| index as usize)
        .filter(|index| *index < entries.len())
        .unwrap_or(0)
}

fn replays(previous: Option<&LocalTrack>, next: &LocalTrack) -> bool {
    previous.is_some_and(|previous| previous.uri == next.uri)
}

/// The repeat mode once the listener has chosen another song: Next, a
/// Previous that steps back, a row of the queue, or something else to
/// play. Repeat One turns into repeating the whole list, as Spotify's own
/// apps do; Off and Repeat All stay as they are.
fn chosen_by_hand(repeat: RepeatMode) -> RepeatMode {
    match repeat {
        RepeatMode::Track => RepeatMode::Context,
        other => other,
    }
}

/// Previous from `position`, and the repeat mode after it. Stepping back
/// is choosing another song, so it steps back as Repeat All would and
/// ends Repeat One; restarting the song keeps it.
fn step_back(queue: &mut Queue, repeat: RepeatMode, position: Duration) -> (Rewound, RepeatMode) {
    match queue.previous(chosen_by_hand(repeat), position) {
        Rewound::Moved => (Rewound::Moved, chosen_by_hand(repeat)),
        Rewound::Restart => (Rewound::Restart, repeat),
    }
}

#[cfg(test)]
mod tests {
    use super::super::output::fake;
    use super::*;

    fn entries(ids: &[&str]) -> Vec<Entry> {
        ids.iter().map(|id| Entry::new(*id)).collect()
    }

    #[test]
    fn the_same_track_starting_again_is_a_replay() {
        let track = |uri: &str| LocalTrack {
            uri: uri.into(),
            ..LocalTrack::default()
        };
        assert!(replays(
            Some(&track("sonic:track:a")),
            &track("sonic:track:a")
        ));
        assert!(!replays(
            Some(&track("sonic:track:a")),
            &track("sonic:track:b")
        ));
        assert!(!replays(None, &track("sonic:track:a")));
    }

    /// Choosing another song ends Repeat One and repeats the whole list;
    /// the other modes are left alone.
    #[test]
    fn choosing_another_song_ends_repeat_one() {
        assert_eq!(chosen_by_hand(RepeatMode::Track), RepeatMode::Context);
        assert_eq!(chosen_by_hand(RepeatMode::Context), RepeatMode::Context);
        assert_eq!(chosen_by_hand(RepeatMode::Off), RepeatMode::Off);
    }

    /// Previous near the start of a song steps back and ends Repeat One;
    /// later on it restarts the song, which keeps repeating.
    #[test]
    fn a_previous_that_steps_back_ends_repeat_one() {
        let early = Duration::from_secs(1);
        let late = Duration::from_secs(10);
        let mut queue = Queue::default();
        queue.load(None, entries(&["a", "b", "c"]), 1);
        assert_eq!(queue.current().map(|entry| entry.id.as_str()), Some("b"));

        let restarted = step_back(&mut queue, RepeatMode::Track, late);
        assert_eq!(restarted, (Rewound::Restart, RepeatMode::Track));
        assert_eq!(queue.current().map(|entry| entry.id.as_str()), Some("b"));

        let stepped = step_back(&mut queue, RepeatMode::Track, early);
        assert_eq!(stepped, (Rewound::Moved, RepeatMode::Context));
        assert_eq!(queue.current().map(|entry| entry.id.as_str()), Some("a"));

        // From the first song it steps round to the last, as Repeat All
        // does, rather than restarting.
        let wrapped = step_back(&mut queue, RepeatMode::Track, early);
        assert_eq!(wrapped, (Rewound::Moved, RepeatMode::Context));
        assert_eq!(queue.current().map(|entry| entry.id.as_str()), Some("c"));

        let off = step_back(&mut queue, RepeatMode::Off, early);
        assert_eq!(off, (Rewound::Moved, RepeatMode::Off));
    }

    #[test]
    fn a_load_starts_where_it_was_asked_to() {
        let list = entries(&["a", "b", "c"]);
        assert_eq!(start_index(&list, Some("sonic:track:c"), None), 2);
        assert_eq!(start_index(&list, None, Some(1)), 1);
        // A track that is not in the list, and an index past its end, both
        // fall back to the beginning rather than to nothing.
        assert_eq!(start_index(&list, Some("sonic:track:z"), None), 0);
        assert_eq!(start_index(&list, None, Some(9)), 0);
        assert_eq!(start_index(&list, None, None), 0);
    }

    /// Upstream #856: a resumed song its playlist no longer holds plays on
    /// its own at the saved position, not the playlist's first song. Any
    /// other load, and a restore with a queued song over the album, keeps
    /// the context and its fallback to the first row.
    #[test]
    fn a_restore_the_context_no_longer_holds_plays_the_song_alone() {
        let ids = |entries: &[Entry]| -> Vec<String> {
            entries.iter().map(|entry| entry.id.clone()).collect()
        };
        let restore = LoadSpec {
            context_uri: Some("sonic:playlist:p".into()),
            offset_uri: Some("sonic:track:gone".into()),
            repeat: Some(RepeatMode::Off),
            ..LoadSpec::default()
        };
        let (context, list, start) = starting_point(&restore, entries(&["a", "b"]));
        assert_eq!(context.as_deref(), Some("sonic:track:gone"));
        assert_eq!((ids(&list), start), (vec!["gone".to_string()], 0));

        let (context, list, start) = starting_point(&restore, Vec::new());
        assert_eq!(context.as_deref(), Some("sonic:track:gone"));
        assert_eq!((ids(&list), start), (vec!["gone".to_string()], 0));

        let held = LoadSpec {
            offset_uri: Some("sonic:track:b".into()),
            ..restore.clone()
        };
        let (context, list, start) = starting_point(&held, entries(&["a", "b"]));
        assert_eq!(context.as_deref(), Some("sonic:playlist:p"));
        assert_eq!((list.len(), start), (2, 1));

        let chosen = LoadSpec {
            repeat: None,
            ..restore.clone()
        };
        let (context, _, start) = starting_point(&chosen, entries(&["a", "b"]));
        assert_eq!((context.as_deref(), start), (Some("sonic:playlist:p"), 0));

        let over_the_album = LoadSpec {
            current: Some("sonic:track:q".into()),
            ..restore
        };
        let (context, _, start) = starting_point(&over_the_album, entries(&["a", "b"]));
        assert_eq!((context.as_deref(), start), (Some("sonic:playlist:p"), 0));
    }

    #[test]
    fn a_load_naming_a_song_and_its_row_starts_that_copy() {
        let list = entries(&["a", "b", "c", "b"]);
        assert_eq!(start_index(&list, Some("sonic:track:b"), Some(3)), 3);
        assert_eq!(start_index(&list, Some("sonic:track:b"), Some(1)), 1);
        // A row that no longer holds the song, as after an edit elsewhere,
        // falls back to the song's first copy.
        assert_eq!(start_index(&list, Some("sonic:track:b"), Some(2)), 1);
        assert_eq!(start_index(&list, Some("sonic:track:b"), Some(9)), 1);
    }

    /// The first try is at once, because the stall was the wait; each try
    /// after which no sound came back waits longer, and the third ends it.
    #[test]
    fn tries_that_bring_no_sound_back_wait_longer_and_then_give_up() {
        let start = Instant::now();
        let mut recoveries = Recoveries::default();
        assert_eq!(recoveries.next(start), Some(Duration::ZERO));
        recoveries.tried(start);
        assert_eq!(recoveries.next(start), Some(RECOVERY_GAP));
        recoveries.tried(start + RECOVERY_GAP);
        assert_eq!(recoveries.next(start), Some(RECOVERY_GAP * 2));
        recoveries.tried(start + RECOVERY_GAP * 3);
        assert_eq!(recoveries.next(start + RECOVERY_GAP * 3), None);
        // Ten minutes on, a network that failed then is asked again.
        assert_eq!(
            recoveries.next(start + UNPROVEN_WINDOW + RECOVERY_GAP * 3),
            Some(Duration::ZERO)
        );
    }

    /// A try counts as working once sound plays, and then it costs no
    /// wait. Six in half an hour end it anyway: a connection that dies
    /// every few minutes is a fault worth showing.
    #[test]
    fn tries_that_worked_still_count_towards_the_half_hour() {
        let start = Instant::now();
        let minute = Duration::from_secs(60);
        let mut recoveries = Recoveries::default();
        for tried in 0..RECOVERY_TRIES as u32 {
            let now = start + minute * tried;
            assert_eq!(recoveries.next(now), Some(Duration::ZERO), "try {tried}");
            recoveries.tried(now);
            recoveries.worked();
        }
        assert_eq!(recoveries.next(start + minute * 6), None);
        // The first has aged out of the half hour.
        assert_eq!(
            recoveries.next(start + RECOVERY_WINDOW),
            Some(Duration::ZERO)
        );
    }

    /// A worker with no device open and nothing playing, enough to hold a
    /// song and take commands about it.
    fn idle_worker() -> (Worker, tokio::runtime::Runtime) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a runtime");
        let client = Arc::new(SubsonicClient::new(
            crate::http_client_builder().build().expect("a client"),
            Arc::new(crate::api::activity::NetActivity::default()),
            20,
        ));
        let (replies, commands) = std::sync::mpsc::channel();
        let worker = Worker::new(
            &EngineConfig::default(),
            client,
            runtime.handle().clone(),
            super::super::source::tests::http(),
            commands,
            replies,
            Shared {
                notify: Arc::new(|_| {}),
                state: Arc::default(),
                queue: Arc::default(),
            },
        );
        (worker, runtime)
    }

    /// Pause during a stall shows at once and holds: the song is not
    /// opened again until Play, and a seek moves where it will open.
    #[test]
    fn a_pause_during_a_stall_keeps_the_song_paused() {
        let (mut worker, _runtime) = idle_worker();
        worker.hold(&anyhow::anyhow!("the audio stream stopped"), true, 61_000);
        assert_eq!(worker.state.playback, Playback::Loading);
        assert_eq!(worker.state.position_ms, 61_000);
        assert_eq!(worker.state.error, None, "not unavailable, held");

        worker.handle(PlayerCommand::Toggle);
        assert_eq!(worker.state.playback, Playback::Paused);
        worker.pick_up();
        assert!(worker.hold.is_some_and(|hold| !hold.play), "not opened");
        assert_eq!(worker.state.playback, Playback::Paused);

        worker.handle(PlayerCommand::Seek(30_000));
        assert_eq!(worker.hold.map(|hold| hold.position_ms), Some(30_000));
        assert_eq!(worker.state.position_ms, 30_000);

        worker.handle(PlayerCommand::Toggle);
        assert_eq!(worker.state.playback, Playback::Loading);
        assert!(worker.hold.is_some_and(|hold| hold.play));
    }

    /// Past the budget, a stall is what it was before: playback stops and
    /// says why.
    #[test]
    fn a_stall_after_too_many_tries_stops_with_its_error() {
        let (mut worker, _runtime) = idle_worker();
        let now = Instant::now();
        for _ in 0..UNPROVEN_TRIES {
            worker.recoveries.tried(now);
        }
        worker.hold(&anyhow::anyhow!("the audio stream stopped"), true, 61_000);
        assert!(worker.hold.is_none());
        assert_eq!(worker.state.playback, Playback::Stopped);
        assert_eq!(
            worker.state.error.as_deref(),
            Some("the audio stream stopped")
        );
    }

    /// A song open in `worker` at `rate`, with the device at 48 kHz.
    fn opened(worker: &mut Worker, id: &str, rate: u32) -> Open {
        Open {
            decoder: super::super::decode::format_tests::served(rate, 48_000, None),
            token: worker.token(),
            track: LocalTrack {
                uri: format!("sonic:track:{id}"),
                ..LocalTrack::default()
            },
            fed: Duration::ZERO,
            drained: false,
            padded: false,
            gain: 1.0,
            seam: None,
        }
    }

    /// The levels the songs of these tests sound at.
    const A: f32 = 0.25;
    const B: f32 = 0.5;

    fn song(id: &str) -> Child {
        Child {
            id: id.into(),
            ..Child::default()
        }
    }

    /// The song `id`, `ms` milliseconds of `level`, opened ahead of time.
    fn ready(id: &str, ms: u32, level: f32, seam: Seam) -> Option<Prefetch> {
        let level = (level * 32_768.0) as i16;
        Some(Prefetch::Ready(Box::new(Ready {
            id: id.into(),
            song: song(id),
            decoder: super::super::decode::format_tests::steady(ms, level),
            seam,
        })))
    }

    /// A worker about to play the first of `songs` at full volume, `ms`
    /// milliseconds of it, through a device of the test's own. Everything
    /// is at 44.1 kHz.
    fn starting(songs: &[&str], ms: u32) -> (Worker, fake::Device, tokio::runtime::Runtime) {
        let (mut worker, runtime) = idle_worker();
        let device = fake::Device::under(&mut worker.output, 44_100);
        worker.handle(PlayerCommand::Volume(u16::MAX));
        let list = songs.iter().map(|id| Entry::known(song(id))).collect();
        worker.queue.load(None, list, 0);
        worker.prefetch = ready(songs[0], ms, A, Seam::Advance);
        worker.start(true, 0);
        (worker, device, runtime)
    }

    /// The same with two songs, 200 ms of the first heard and all that fits
    /// queued. The second is open for the join.
    fn playing(ms: u32) -> (Worker, fake::Device, tokio::runtime::Runtime) {
        let (mut worker, device, runtime) = starting(&["a", "b"], ms);
        while worker.pump() {}
        device.play(Duration::from_millis(200));
        worker.prefetch = ready("b", 1_000, B, Seam::Advance);
        (worker, device, runtime)
    }

    /// What is playing, where, and whether the position moves.
    fn playing_at(worker: &Worker) -> (Playback, &str, u32, bool) {
        let state = &worker.state;
        assert_eq!(state.error, None);
        let track = state.track.as_ref().expect("a track");
        (
            state.playback,
            &track.uri,
            state.position_ms,
            state.position_at.is_some(),
        )
    }

    /// The device is back for the next Play, which is when it is tried
    /// again without waiting for the next try to be due.
    fn plug_back_in(worker: &mut Worker, device: &fake::Device, rate: u32) {
        worker.handle(PlayerCommand::Toggle);
        device.plug_in(rate);
        worker.handle(PlayerCommand::Toggle);
        worker.maintain();
    }

    /// A song whose device goes away stays where the speaker got to: still
    /// playing, with nothing decoded past it, and Pause and Play leave it
    /// there. The device coming back at another rate plays on from there.
    #[test]
    fn a_song_stands_still_while_its_device_is_away() {
        let (mut worker, device, _runtime) = playing(2_000);
        let fed = worker.open[0].fed;
        device.unplug();
        worker.maintain();
        let place = worker.state.position_ms;
        assert!((150..=200).contains(&place), "{place} ms");
        let still = (Playback::Playing, "sonic:track:a", place, false);
        assert_eq!(playing_at(&worker), still);

        assert!(!worker.pump());
        assert_eq!(worker.open[0].fed, fed, "nothing is decoded past it");
        worker.reported -= POSITION_REPORT;
        worker.report();
        assert_eq!(playing_at(&worker), still);
        assert_eq!(worker.wait(), QUEUE_WAIT);

        worker.handle(PlayerCommand::Toggle);
        let paused = (Playback::Paused, "sonic:track:a", place, false);
        assert_eq!(playing_at(&worker), paused);
        worker.handle(PlayerCommand::Toggle);
        worker.maintain();
        assert_eq!(playing_at(&worker), still);

        plug_back_in(&mut worker, &device, 48_000);
        let (playback, _, back, moves) = playing_at(&worker);
        assert_eq!((playback, moves), (Playback::Playing, true));
        // A seek lands on the packet the place is in.
        assert!((place - 30..=place).contains(&back), "{back} ms");
        assert_eq!(worker.open[0].fed.as_millis(), u128::from(back));
        let format = worker.format().expect("a song is open");
        assert_eq!(format.output_rate, Some(48_000));
        assert!(worker.pump(), "it decodes on from there");
    }

    /// A song decoded to its end is over once that has been heard, which a
    /// device that is away does not do.
    #[test]
    fn a_song_does_not_end_while_its_device_is_away() {
        let (mut worker, device, _runtime) = playing(400);
        worker.prefetch = None;
        assert!(worker.open[0].drained);
        device.unplug();
        worker.maintain();
        assert!(!worker.pump());
        let (playback, track, place, moves) = playing_at(&worker);
        assert_eq!((playback, track), (Playback::Playing, "sonic:track:a"));
        assert!((150..=200).contains(&place) && !moves, "{place} ms");
    }

    /// Next and a seek while the device is away are answered at once, and
    /// are what plays when it is back.
    #[test]
    fn a_jump_while_the_device_is_away_is_where_it_plays_on() {
        let (mut worker, device, _runtime) = playing(2_000);
        device.unplug();
        worker.maintain();
        worker.handle(PlayerCommand::Seek(1_500));
        worker.maintain();
        let (playback, track, landed, moves) = playing_at(&worker);
        assert_eq!((playback, track), (Playback::Playing, "sonic:track:a"));
        assert!((1_470..=1_500).contains(&landed) && !moves, "{landed} ms");
        plug_back_in(&mut worker, &device, 44_100);
        let here = (Playback::Playing, "sonic:track:a", landed, true);
        assert_eq!(playing_at(&worker), here);

        device.unplug();
        worker.maintain();
        worker.handle(PlayerCommand::Next);
        worker.maintain();
        let next = (Playback::Playing, "sonic:track:b", 0, false);
        assert_eq!(playing_at(&worker), next);
        let requests = worker.open[0].decoder.requests();
        plug_back_in(&mut worker, &device, 44_100);
        let next = (Playback::Playing, "sonic:track:b", 0, true);
        assert_eq!(playing_at(&worker), next);
        let asked = worker.open[0].decoder.requests();
        assert_eq!(asked, requests, "it starts where it was opened");
        assert!(worker.pump());
    }

    const SONG_END: PlayerCommand = PlayerCommand::Sleep(Some(SleepTimer::SongEnd));

    /// Runs the engine and its device, ten milliseconds at a time, until
    /// playback is no longer `playback`, and answers with what was heard, a
    /// sample for each frame.
    fn listen_while(worker: &mut Worker, device: &fake::Device, playback: Playback) -> Vec<f32> {
        let mut heard = Vec::new();
        for _ in 0..1_000 {
            worker.follow();
            worker.maintain();
            while worker.pump() {}
            if worker.state.playback != playback {
                return heard;
            }
            let played = device.play(Duration::from_millis(10));
            heard.extend(played.into_iter().step_by(CHANNELS));
        }
        panic!("ten seconds on, it still is: {:?}", worker.state);
    }

    /// The same for `ms` milliseconds, whatever playback does meanwhile.
    fn listen_for(worker: &mut Worker, device: &fake::Device, ms: u64) -> Vec<f32> {
        let mut heard = Vec::new();
        for _ in 0..ms / 10 {
            worker.follow();
            worker.maintain();
            while worker.pump() {}
            worker.output.ahead();
            let played = device.play(Duration::from_millis(10));
            heard.extend(played.into_iter().step_by(CHANNELS));
        }
        heard
    }

    /// How many frames of what was heard are not silence.
    fn sounding(heard: &[f32]) -> usize {
        heard.iter().filter(|sample| **sample != 0.0).count()
    }

    /// How long a device holds sound before it plays it: what a sound server
    /// makes of the usual 100 ms.
    const HELD: Duration = Duration::from_millis(150);

    /// Half a second after the sound ended the device still runs, for all it
    /// knows not to have played yet. Another, and it rests.
    fn assert_comes_to_rest(worker: &mut Worker, device: &fake::Device) {
        assert!(!device.rests());
        assert_eq!(sounding(&listen_for(worker, device, 600)), 0);
        assert!(device.rests());
    }

    /// Plays the song `b` for 300 ms, alone in its list and at its own level.
    /// It is all that is heard: its start fades in from silence, with nothing
    /// before it that the device had kept.
    fn assert_plays_nothing_but_the_next_song(worker: &mut Worker, device: &fake::Device) {
        worker.queue.load(None, vec![Entry::known(song("b"))], 0);
        worker.prefetch = ready("b", 300, B, Seam::Advance);
        worker.start(true, 0);
        let mut heard = listen_while(worker, device, Playback::Playing);
        heard.extend(listen_for(worker, device, 500));
        let faded_in = heard.iter().position(|sample| *sample > B - 0.001);
        assert!(heard[..faded_in.expect("it plays")].is_sorted());
        assert_eq!(sounding(&heard), 44_100 * 3 / 10, "every frame of it");
    }

    /// How many frames at `level` there are in what was heard: one song's,
    /// without the silence, the other song and a fade.
    fn frames(heard: &[f32], level: f32) -> usize {
        let near = |sample: &&f32| (**sample - level).abs() < 0.001;
        heard.iter().filter(near).count()
    }

    /// What waits for Play: `track`, at its start, with the timer done.
    fn assert_waits_on(worker: &Worker, track: &str) {
        assert_eq!(playing_at(worker), (Playback::Paused, track, 0, false));
        assert_eq!(worker.state.sleep, None);
        assert_eq!(worker.open.len(), 1);
        assert_eq!(worker.open[0].fed, Duration::ZERO, "none of it is decoded");
        let current = worker.queue.snapshot().current.expect("a song");
        assert_eq!(current.uri, track, "its row has left the queue");
    }

    /// The end of a list is heard when it comes, down to what the limiter
    /// holds back and what is still in the device when playback stops. The
    /// device rests after that, and what plays next begins with none of it.
    #[test]
    fn a_list_is_heard_to_its_end_and_not_after_it() {
        let (mut worker, device, _runtime) = starting(&["a"], 600);
        device.hold(HELD);
        let mut heard = listen_while(&mut worker, &device, Playback::Playing);
        assert_eq!(worker.state.playback, Playback::Stopped);
        heard.extend(listen_for(&mut worker, &device, 500));
        assert_eq!(sounding(&heard), 44_100 * 6 / 10, "every frame of it");
        assert_comes_to_rest(&mut worker, &device);
        assert_plays_nothing_but_the_next_song(&mut worker, &device);
    }

    /// Two songs join at the frame where one ends, whatever the limiter and
    /// the device hold then, and even if the second is opened only once the
    /// first is decoded: a list's last song alone has silence behind it.
    #[test]
    fn a_song_that_another_follows_has_no_silence_behind_it() {
        let (mut worker, device, _runtime) = starting(&["a", "b"], 400);
        device.hold(HELD);
        while worker.pump() {}
        assert!(worker.open[0].drained);
        worker.prefetch = ready("b", 400, B, Seam::Advance);
        let mut heard = listen_while(&mut worker, &device, Playback::Playing);
        heard.extend(listen_for(&mut worker, &device, 500));
        let songs: Vec<_> = (heard.iter())
            .skip_while(|sample| **sample == 0.0)
            .take_while(|sample| **sample != 0.0)
            .copied()
            .collect();
        assert_eq!(songs.len(), 2 * 44_100 * 4 / 10, "both in one piece");
        assert_eq!(sounding(&heard), songs.len(), "and nothing after them");
    }

    /// Pause is heard as the fade it is, once the device gets to it, and not
    /// as a cut with the fade left over for the next Play.
    #[test]
    fn a_pause_fades_out_and_leaves_nothing_in_the_device() {
        let (mut worker, device, _runtime) = starting(&["a"], 2_000);
        device.hold(HELD);
        let mut heard = listen_for(&mut worker, &device, 500);
        worker.handle(PlayerCommand::Toggle);
        heard.extend(listen_for(&mut worker, &device, 500));
        assert_eq!(heard.last(), Some(&0.0), "it is quiet by now");
        // Falling from full level in 50 ms is a ten-thousandth a frame.
        let steps = heard.windows(2).map(|pair| (pair[1] - pair[0]).abs());
        let step = steps.skip(44_100 / 2).fold(0.0, f32::max);
        assert!(step < 0.001, "a cut of {step}");
        assert_comes_to_rest(&mut worker, &device);
        assert_plays_nothing_but_the_next_song(&mut worker, &device);
    }

    /// Play soon after a Pause finds the device still going, and it is not to
    /// rest under the music then.
    #[test]
    fn a_play_soon_after_a_pause_keeps_the_device_going() {
        let (mut worker, device, _runtime) = starting(&["a"], 3_000);
        listen_for(&mut worker, &device, 500);
        worker.handle(PlayerCommand::Toggle);
        listen_for(&mut worker, &device, 500);
        assert!(!device.rests());
        worker.handle(PlayerCommand::Toggle);
        let heard = listen_for(&mut worker, &device, 1_000);
        assert!(!device.rests());
        assert!(frames(&heard, A) > 44_100 * 9 / 10, "the song goes on");
    }

    /// The end of a song as a sleep timer: all of the song is heard, down to
    /// what the limiter and the device hold back, and nothing of the next.
    /// That one then waits at its start, and Play carries on with it.
    #[test]
    fn a_sleep_timer_stops_between_two_songs() {
        let (mut worker, device, _runtime) = starting(&["a", "b"], 600);
        device.hold(HELD);
        worker.prefetch = ready("b", 1_000, B, Seam::Advance);
        worker.handle(SONG_END);
        assert_eq!(worker.state.sleep, Some(SleepTimer::SongEnd));
        let mut heard = listen_while(&mut worker, &device, Playback::Playing);
        assert_waits_on(&worker, "sonic:track:b");
        heard.extend(listen_for(&mut worker, &device, 500));
        assert_eq!(sounding(&heard), 44_100 * 6 / 10, "every frame of the song");
        assert!(heard.iter().all(|sample| *sample < A + 0.001), "no other");
        assert_comes_to_rest(&mut worker, &device);
        assert_waits_on(&worker, "sonic:track:b");

        worker.handle(PlayerCommand::Toggle);
        let mut heard = listen_while(&mut worker, &device, Playback::Playing);
        assert_eq!(worker.state.playback, Playback::Stopped);
        heard.extend(listen_for(&mut worker, &device, 500));
        assert!(frames(&heard, B) > 44_100 * 9 / 10, "the next song plays");
    }

    /// For the last half second of a song the next one is in the sink behind
    /// it. A timer set then takes it back, and it still stops between them:
    /// the song plays on without a gap or a repeat, but for the hundredth of
    /// a second that the limiter had put into the song taken back.
    #[test]
    fn a_sleep_timer_set_after_the_join_stops_there_too() {
        let (mut worker, device, _runtime) = starting(&["a", "b"], 400);
        worker.prefetch = ready("b", 1_000, B, Seam::Advance);
        while worker.pump() {}
        let mut heard = device.play(Duration::from_millis(200));
        heard = heard.into_iter().step_by(CHANNELS).collect();
        while worker.pump() {}
        assert_eq!(worker.open.len(), 2, "the next song is joined");
        assert!(worker.open[1].fed > Duration::ZERO, "and queued");
        worker.handle(SONG_END);
        // Opened ahead of time again, as the loop does.
        worker.prefetch = ready("b", 1_000, B, Seam::Advance);
        heard.extend(listen_while(&mut worker, &device, Playback::Playing));
        assert!(heard.iter().all(|sample| *sample < A + 0.001));
        let song: Vec<_> = (heard.iter())
            .skip_while(|sample| **sample == 0.0)
            .take_while(|sample| **sample != 0.0)
            .collect();
        let sounding = heard.iter().filter(|sample| **sample != 0.0).count();
        assert_eq!(song.len(), sounding, "in one piece");
        let lost = 44_100 * 4 / 10 - sounding;
        assert!(lost < 44_100 / 100, "{lost} frames lost");
        assert_waits_on(&worker, "sonic:track:b");
    }

    /// Cancelled again before the song is over, the next one follows after
    /// all, from its start and only once.
    #[test]
    fn a_cancelled_stop_lets_the_next_song_follow() {
        let (mut worker, device, _runtime) = playing(400);
        while worker.pump() {}
        worker.handle(SONG_END);
        worker.handle(PlayerCommand::Sleep(None));
        worker.prefetch = ready("b", 1_000, B, Seam::Advance);
        let heard = listen_while(&mut worker, &device, Playback::Playing);
        assert_eq!(frames(&heard, B), 44_100, "all of the next song");
        assert_eq!(worker.state.playback, Playback::Stopped);
    }

    /// Set once the next song has begun, it is that song's end it waits for.
    #[test]
    fn a_sleep_timer_waits_for_the_song_being_heard() {
        let (mut worker, device, _runtime) = playing(400);
        while worker.pump() {}
        device.play(Duration::from_millis(300));
        worker.handle(SONG_END);
        let track = worker.state.track.as_ref().expect("a song");
        assert_eq!(track.uri, "sonic:track:b");
        assert_eq!(worker.state.sleep, Some(SleepTimer::SongEnd));
        let heard = listen_while(&mut worker, &device, Playback::Playing);
        assert!(frames(&heard, B) > 44_100 * 8 / 10, "it plays to its end");
        assert_eq!(worker.state.playback, Playback::Stopped);
        assert_eq!(worker.state.sleep, None);
    }

    /// The end of a list with nothing repeating is the end it always is, and
    /// under Repeat One the song waits at its own start.
    #[test]
    fn a_sleep_timer_at_the_end_of_a_list_or_of_a_repeated_song() {
        let (mut worker, device, _runtime) = starting(&["a"], 300);
        worker.handle(SONG_END);
        let heard = listen_while(&mut worker, &device, Playback::Playing);
        assert!(frames(&heard, A) > 44_100 * 2 / 10);
        assert_eq!(worker.state.playback, Playback::Stopped);
        assert_eq!(worker.state.sleep, None);
        assert_eq!(worker.queue.current(), None, "wound back");

        let (mut worker, device, _runtime) = starting(&["a", "b"], 300);
        worker.handle(PlayerCommand::Repeat(RepeatMode::Track));
        worker.prefetch = ready("a", 300, A, Seam::Again);
        worker.handle(SONG_END);
        let started = worker.state.track_sequence;
        listen_while(&mut worker, &device, Playback::Playing);
        assert_waits_on(&worker, "sonic:track:a");
        assert_eq!(worker.state.track_sequence, started + 1, "another play");
        assert_eq!(worker.state.repeat, RepeatMode::Track);
    }

    /// Pause, a seek, a Previous that restarts the song and a Play after it
    /// failed leave the end to wait for where it is. Another song chosen by
    /// hand does not, and without a song there is none. A countdown goes on
    /// through it all.
    #[test]
    fn choosing_another_song_cancels_a_stop_at_the_end_of_this_one() {
        let load = |uri: &str, repeat| {
            PlayerCommand::Load(LoadSpec {
                uris: vec![uri.into()],
                play: true,
                repeat,
                ..LoadSpec::default()
            })
        };
        let countdown = SleepTimer::At(Instant::now() + Duration::from_secs(300));
        for (command, keeps) in [
            (PlayerCommand::Toggle, true),
            (PlayerCommand::Seek(1_000), true),
            (PlayerCommand::Previous, true),
            (PlayerCommand::Shuffle(true), true),
            (load("sonic:track:a", Some(RepeatMode::Off)), true),
            (PlayerCommand::Next, false),
            (PlayerCommand::PlayQueued(0), false),
            (load("sonic:track:c", None), false),
        ] {
            for timer in [SleepTimer::SongEnd, countdown] {
                let (mut worker, _device, _runtime) = playing(2_000);
                worker.handle(PlayerCommand::Sleep(Some(timer)));
                worker.handle(command.clone());
                let kept = keeps || timer == countdown;
                let shown = worker.shared.lock().unwrap().sleep;
                assert_eq!(shown, kept.then_some(timer), "{command:?}");
            }
        }

        // Previous early in the second song goes back to the first.
        let (mut worker, _device, _runtime) = playing(2_000);
        worker.handle(PlayerCommand::Next);
        worker.handle(SONG_END);
        worker.handle(PlayerCommand::Previous);
        let current = worker.queue.current().map(|entry| entry.id.as_str());
        assert_eq!((current, worker.state.sleep), (Some("a"), None));

        let (mut idle, _runtime) = idle_worker();
        idle.handle(SONG_END);
        assert_eq!(idle.state.sleep, None);
    }

    /// A countdown pauses what is playing where it has got to, once.
    #[test]
    fn a_countdown_pauses_what_is_playing() {
        let (mut worker, _device, _runtime) = playing(2_000);
        let now = Instant::now();
        let end = now + Duration::from_secs(300);
        worker.handle(PlayerCommand::Sleep(Some(SleepTimer::At(end))));
        worker.sleep_when_due(end - Duration::from_millis(1));
        assert_eq!(worker.state.playback, Playback::Playing);
        assert_eq!(worker.state.sleep, Some(SleepTimer::At(end)));

        worker.sleep_when_due(end);
        let (playback, track, place, moves) = playing_at(&worker);
        assert_eq!((playback, track), (Playback::Paused, "sonic:track:a"));
        assert!((150..=200).contains(&place) && !moves, "{place} ms");
        assert_eq!(worker.shared.lock().unwrap().sleep, None);

        worker.handle(PlayerCommand::Toggle);
        worker.sleep_when_due(end + Duration::from_secs(300));
        assert_eq!(worker.state.playback, Playback::Playing);
    }

    /// A countdown that ends while nothing plays just ends: a paused player
    /// is not started, nor a list that is over. A song held after a stall
    /// was to play on, so that one is paused like any other.
    #[test]
    fn a_countdown_that_ends_in_silence_starts_nothing() {
        let end = Instant::now();
        let due = PlayerCommand::Sleep(Some(SleepTimer::At(end)));
        let ends = |worker: &mut Worker| {
            worker.handle(due.clone());
            worker.sleep_when_due(end);
            assert_eq!(worker.shared.lock().unwrap().sleep, None);
            worker.state.playback
        };
        let (mut worker, _device, _runtime) = playing(2_000);
        worker.handle(PlayerCommand::Toggle);
        assert_eq!(ends(&mut worker), Playback::Paused);
        worker.finish();
        assert_eq!(ends(&mut worker), Playback::Stopped);

        worker.hold(&anyhow::anyhow!("the audio stream stopped"), true, 61_000);
        assert_eq!(ends(&mut worker), Playback::Paused);
        assert!(worker.hold.is_some_and(|hold| !hold.play), "it stays held");
    }

    /// The loop itself ends a countdown, with nothing else to wake it.
    #[test]
    fn the_engine_ends_a_countdown_by_itself() {
        let (mut worker, _device, _runtime) = playing(2_000);
        let paused: Arc<Mutex<Vec<LocalState>>> = Arc::default();
        let seen = Arc::clone(&paused);
        let stop = worker.replies.clone();
        worker.notify = Arc::new(move |event| {
            if let EngineEvent::State(state) = event
                && state.playback == Playback::Paused
            {
                seen.lock().unwrap().push(state);
                let _ = stop.send(Message::Shutdown);
            }
        });
        // Ends the loop of an engine that never pauses.
        let give_up = worker.replies.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(10));
            let _ = give_up.send(Message::Shutdown);
        });
        let end = Instant::now() + Duration::from_millis(100);
        let timer = PlayerCommand::Sleep(Some(SleepTimer::At(end)));
        worker.replies.send(Message::Command(timer)).unwrap();
        worker.run();
        assert!(Instant::now() >= end);
        let paused = paused.lock().unwrap();
        assert_eq!(paused.len(), 1);
        assert_eq!(paused[0].sleep, None);
    }

    /// The song and the rate of the format the interface is shown.
    fn shown(worker: &Worker) -> Option<(String, Option<u32>)> {
        let shared = worker.shared.lock().unwrap().format.clone();
        assert_eq!(shared, worker.state.format, "what the interface reads");
        shared.map(|format| (format.uri, format.sample_rate))
    }

    /// The format is the song being heard's: a song joined behind it shows
    /// nothing of its own until the join is heard, and another song shows
    /// none until it has opened. The same song opening again keeps its
    /// own, and nothing is shown once playback stops.
    #[test]
    fn the_format_follows_the_song_being_heard() {
        let (mut worker, _runtime) = idle_worker();
        let a = opened(&mut worker, "a", 44_100);
        worker.state.playback = Playback::Playing;
        worker.state.track = Some(a.track.clone());
        worker.open.push_back(a);
        worker.publish();
        let a = Some(("sonic:track:a".to_string(), Some(44_100)));
        assert_eq!(shown(&worker), a);

        let b = opened(&mut worker, "b", 48_000);
        let token = b.token;
        worker.open.push_back(b);
        worker.publish();
        assert_eq!(shown(&worker), a, "the next song is not heard yet");

        worker.open.pop_front();
        worker.crossed(Heard {
            token,
            position: Duration::ZERO,
        });
        let b = Some(("sonic:track:b".to_string(), Some(48_000)));
        assert_eq!(shown(&worker), b);

        // Opening the same song again, as after its audio stopped
        // arriving, keeps it; another song has none until it is open.
        worker.open.clear();
        worker.state.playback = Playback::Loading;
        worker.publish();
        assert_eq!(shown(&worker), b);
        worker.state.track = Some(LocalTrack {
            uri: "sonic:track:c".into(),
            ..LocalTrack::default()
        });
        worker.publish();
        assert_eq!(shown(&worker), None);

        let c = opened(&mut worker, "c", 44_100);
        worker.open.push_back(c);
        worker.state.playback = Playback::Paused;
        worker.publish();
        assert_eq!(
            shown(&worker),
            Some(("sonic:track:c".to_string(), Some(44_100)))
        );
        worker.fail("the audio stopped decoding".into());
        assert_eq!(shown(&worker), None);
    }
}
