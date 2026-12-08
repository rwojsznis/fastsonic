//! A `stream.view` response read as if it were a file on disk.
//!
//! D12: the stream is the file, unmodified, so the server serves it with
//! `Accept-Ranges: bytes` and a real `Content-Length`, and seeking is an
//! HTTP `Range` request rather than anything the server has to do. The
//! decoder above this seeks whenever it likes; each seek drops the body
//! being read and the next read reopens the stream at the new offset, which
//! is what makes a seek one request instead of a download of everything in
//! between.
//!
//! Grown from the P3.1 spike (`examples/stream_probe.rs`), with one thing
//! added: a server that answers a `Range` request with the whole file is
//! caught rather than believed.
//!
//! This is the stream itself. [`super::cache`] sits in front of it and
//! reads through it in blocks, so a track played before is read from disk
//! and this module is never asked at all.
//!
//! A connection can die without closing, when the computer moves to
//! another network or a VPN comes up: nothing more arrives and nothing says
//! so. The engine's client gives up on a wait for bytes after its stall
//! time, and a stream whose connection failed is opened again, where it got
//! to, on a new connection rather than one kept from before ([`Http`]).

use std::io::{self, Read, Seek, SeekFrom};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use reqwest::blocking::{Client, ClientBuilder};
use reqwest::header::{ACCEPT_RANGES, CONTENT_LENGTH, CONTENT_RANGE, ETAG, LAST_MODIFIED, RANGE};
use symphonia::core::io::MediaSource;

use crate::api::subsonic::{auth, headers};

/// How much of a range-ignoring server's answer is skipped over before
/// giving up on the seek. A tenth of a typical album track.
const MAX_SKIPPED: u64 = 4 * 1024 * 1024;

/// How long an idle connection is kept for the next request. After a
/// connection fails under a stream none of the kept ones is used for this
/// long, which outlives every one kept from before the failure.
const KEPT: Duration = Duration::from_secs(90);

/// The engine's ways to the server: one client whose connections are kept
/// and used again, which saves a handshake on most requests, and one that
/// opens a new connection for every request. The second is for after a
/// connection failed: the kept ones were made on the same network and are
/// likely dead too, and a request on one would wait as long again.
#[derive(Clone)]
pub(crate) struct Http {
    kept: Client,
    fresh: Client,
    /// When a connection last failed under a stream.
    lost: Arc<Mutex<Option<Instant>>>,
}

impl Http {
    /// Both clients from the same settings; `build` is called once for
    /// each.
    pub(crate) fn new(build: impl Fn() -> ClientBuilder) -> reqwest::Result<Self> {
        Ok(Self {
            kept: build().pool_idle_timeout(KEPT).build()?,
            fresh: build().pool_max_idle_per_host(0).build()?,
            lost: Arc::default(),
        })
    }

    fn client(&self) -> &Client {
        let lost = *self.lost.lock().unwrap_or_else(|p| p.into_inner());
        if lost.is_some_and(|at| at.elapsed() < KEPT) {
            &self.fresh
        } else {
            &self.kept
        }
    }

    fn lose(&self) {
        *self.lost.lock().unwrap_or_else(|p| p.into_inner()) = Some(Instant::now());
    }
}

/// What the HTTP side of one track did. Readable after symphonia has taken
/// ownership of the reader, which is why it is shared rather than returned.
#[derive(Debug, Default)]
pub struct Stats {
    gets: AtomicU32,
    stalled: AtomicBool,
}

impl Stats {
    /// How many requests this track has cost so far. Three before a note
    /// plays is what an uncached track costs — symphonia probes for
    /// trailing metadata — and none is what a track played before costs,
    /// which is what [`super::cache`] is for.
    pub fn gets(&self) -> u32 {
        self.gets.load(Ordering::Relaxed)
    }

    /// Whether the connection failed under the stream, by a wait for bytes
    /// running out or by breaking, since the stream last delivered any.
    /// What tells a song whose audio stopped arriving from a file that is
    /// not what it says.
    pub fn stalled(&self) -> bool {
        self.stalled.load(Ordering::Relaxed)
    }
}

pub struct HttpSource {
    http: Http,
    url: String,
    /// The whole file's length, learned from the first response.
    len: Option<u64>,
    /// Whether the server offered byte ranges.
    ranges: bool,
    /// The `ETag` or `Last-Modified` of the file, from the first answer,
    /// so that [`super::cache`] can tell a file that has been replaced
    /// from the one it kept. `None` from a server that offers neither.
    validator: Option<String>,
    pos: u64,
    /// The response being read, or `None` after a seek. Behind a `Mutex`
    /// only because a `MediaSource` must be `Sync`.
    body: Mutex<Option<reqwest::blocking::Response>>,
    stats: Arc<Stats>,
}

impl HttpSource {
    /// Opens the stream at once rather than on the first read: symphonia
    /// asks whether the source is seekable before it reads a byte, and the
    /// answer is the `Content-Length` of the first response.
    pub fn new(http: Http, url: String, stats: Arc<Stats>) -> io::Result<Self> {
        let mut source = Self::lazy(http, url, stats);
        source.open()?;
        Ok(source)
    }

    /// The same stream, not opened yet.
    ///
    /// For [`super::cache::CachedSource`], which may not need it at all: a
    /// track whose blocks are all on disk is played without one request,
    /// and that includes the request this type otherwise makes to learn
    /// how long the file is.
    pub fn lazy(http: Http, url: String, stats: Arc<Stats>) -> Self {
        Self {
            http,
            url,
            len: None,
            ranges: false,
            validator: None,
            pos: 0,
            body: Mutex::new(None),
            stats,
        }
    }

    /// Opens the stream if it is not open, at wherever the reader is.
    /// Idempotent, and the one way to make the server answer without
    /// reading a byte of the answer.
    pub fn prime(&mut self) -> io::Result<()> {
        if self
            .body
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_none()
        {
            self.open()?;
        }
        Ok(())
    }

    /// The whole file's length, once the server has said. `None` before
    /// the first answer, and from a server that will not say.
    pub fn len(&self) -> Option<u64> {
        self.len
    }

    /// What the server says would change if the file did.
    pub fn validator(&self) -> Option<&str> {
        self.validator.as_deref()
    }

    /// Asks for the file from `pos`. The first request carries no `Range`,
    /// so it looks like what ordinary playback sends.
    fn open(&mut self) -> io::Result<()> {
        let mut request = self.http.client().get(&self.url);
        if self.pos > 0 {
            request = request.header(RANGE, format!("bytes={}-", self.pos));
        }
        log::debug!("GET from byte {}", self.pos);
        let response = request.send().map_err(|error| {
            self.lost();
            io::Error::other(auth::without_credentials(error))
        })?;
        // The engine's client stops at a redirect off the server, and the
        // redirect's own body is no song.
        if let Some(message) = headers::gate(response.status(), response.headers()) {
            return Err(io::Error::other(message));
        }
        let response = response
            .error_for_status()
            .map_err(|error| io::Error::other(auth::without_credentials(error)))?;
        self.stats.gets.fetch_add(1, Ordering::Relaxed);

        let headers = response.headers();
        self.ranges = headers
            .get(ACCEPT_RANGES)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.eq_ignore_ascii_case("bytes"));
        if self.validator.is_none() {
            self.validator = headers
                .get(ETAG)
                .or_else(|| headers.get(LAST_MODIFIED))
                .and_then(|value| value.to_str().ok())
                .map(str::to_string);
        }
        if self.len.is_none() {
            // On the first request `Content-Length` is the file; on a range
            // request it is only the tail, so the whole length comes from
            // `Content-Range` instead.
            self.len = if self.pos == 0 {
                headers
                    .get(CONTENT_LENGTH)
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| value.parse::<u64>().ok())
            } else {
                headers
                    .get(CONTENT_RANGE)
                    .and_then(|value| value.to_str().ok())
                    .and_then(content_range_total)
            };
        }

        let mut response = response;
        // A server that ignores `Range` answers 200 with the whole file, and
        // believing it would play the track from the beginning at every
        // seek. Read forward to where the seek asked for instead, and only
        // as far as that is cheaper than being wrong.
        if self.pos > 0 && response.status() == reqwest::StatusCode::OK {
            if self.pos > MAX_SKIPPED {
                return Err(io::Error::other(
                    "the server ignored the byte range and the seek is too far in to read up to",
                ));
            }
            log::warn!(
                "the server ignored a byte range; reading forward to byte {}",
                self.pos
            );
            if let Err(error) = io::copy(&mut response.by_ref().take(self.pos), &mut io::sink()) {
                self.lost();
                return Err(error);
            }
        }
        *self
            .body
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(response);
        Ok(())
    }

    /// The connection failed under the stream. The next read asks for the
    /// rest again, from where this one got to, on a new connection.
    fn lost(&mut self) {
        *self
            .body
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        self.stats.stalled.store(true, Ordering::Relaxed);
        self.http.lose();
    }
}

/// The total length out of a `Content-Range: bytes 100-199/12345` header.
/// A server that does not know the total says `*`, and then nothing here
/// knows it either.
fn content_range_total(value: &str) -> Option<u64> {
    value.rsplit('/').next()?.trim().parse().ok()
}

impl Read for HttpSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self
            .body
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_none()
        {
            self.open()?;
        }
        let read = match self
            .body
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
        {
            Some(body) => body.read(buf),
            None => Ok(0),
        };
        let read = match read {
            Ok(read) => read,
            Err(error) => {
                self.lost();
                return Err(error);
            }
        };
        if read > 0 {
            self.stats.stalled.store(false, Ordering::Relaxed);
        }
        self.pos += read as u64;
        Ok(read)
    }
}

impl Seek for HttpSource {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let target = match from {
            SeekFrom::Start(offset) => offset,
            SeekFrom::Current(delta) => self.pos.saturating_add_signed(delta),
            SeekFrom::End(delta) => self
                .len
                .ok_or_else(|| io::Error::other("the server did not say how long the file is"))?
                .saturating_add_signed(delta),
        };
        if target != self.pos {
            // Dropping the response is what makes the seek cost one request.
            *self
                .body
                .get_mut()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
            self.pos = target;
        }
        Ok(self.pos)
    }
}

impl MediaSource for HttpSource {
    /// Only with a length: symphonia seeks from the end, and a stream that
    /// cannot say how long it is cannot answer that.
    fn is_seekable(&self) -> bool {
        self.len.is_some()
    }

    fn byte_len(&self) -> Option<u64> {
        self.len
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn the_whole_length_comes_out_of_a_content_range() {
        assert_eq!(content_range_total("bytes 100-199/12345"), Some(12_345));
        assert_eq!(content_range_total("bytes 0-0/1"), Some(1));
        // A server that will not say. Nothing knows the length then, and
        // `is_seekable` answers no rather than guessing.
        assert_eq!(content_range_total("bytes 100-199/*"), None);
        assert_eq!(content_range_total(""), None);
    }

    /// The engine's client stops at a gate's redirect; what it stopped at
    /// is the reason the song does not play, not something to decode.
    #[test]
    fn a_gate_in_front_of_the_stream_is_an_error_that_names_it() {
        use crate::api::subsonic::headers::{
            redirect_policy,
            tests::{Listener, reply},
        };
        let server = Listener::new("127.0.0.1", |_| {
            reply(
                "302 Found",
                "Location: https://team.cloudflareaccess.com/cdn-cgi/access/login/x\r\n",
                "<html>sign in</html>",
            )
        });
        let http = Http::new(|| crate::blocking_http_client_builder().redirect(redirect_policy()))
            .unwrap();
        let url = format!("{}/rest/stream.view?id=1", server.base);
        let stats = Arc::new(Stats::default());
        let error = HttpSource::new(http, url, Arc::clone(&stats))
            .err()
            .expect("a sign-in page is no stream");
        assert!(error.to_string().contains("Cloudflare Access"), "{error}");
        assert!(!stats.stalled(), "an answer is not a dead connection");
    }

    /// The engine's client, with a stall short enough for a test.
    pub(crate) const STALL: Duration = Duration::from_millis(500);

    pub(crate) fn http() -> Http {
        Http::new(|| crate::blocking_http_client_builder().timeout(STALL)).expect("a client")
    }

    /// How a [`Server`] fails.
    #[derive(Clone, Copy)]
    pub(crate) enum Silence {
        /// The answer to this request, counted from the first, stops at
        /// this byte of the file with its connection left open: a dead
        /// route.
        At { request: usize, byte: usize },
        /// The first connection answers its first request and never the
        /// next: a kept connection that died while it waited.
        Kept,
        /// Every answer arrives a little at a time, with pauses shorter
        /// than [`STALL`] between: a slow network.
        Trickle,
        /// Every answer arrives whole: a network that works.
        Never,
    }

    /// Enough of a music server for a stream to be cut off: byte ranges,
    /// connections kept for the next request, and the silence asked for.
    pub(crate) struct Server {
        pub(crate) url: String,
        /// The connection and the first byte of every request, in order.
        asked: Arc<Mutex<Vec<(usize, u64)>>>,
    }

    impl Server {
        pub(crate) fn new(body: Vec<u8>, silence: Silence) -> Self {
            use std::net::TcpListener;

            let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
            let url = format!("http://{}/rest/stream.view", listener.local_addr().unwrap());
            let asked: Arc<Mutex<Vec<(usize, u64)>>> = Arc::default();
            let seen = Arc::clone(&asked);
            let body = Arc::new(body);
            std::thread::spawn(move || {
                for (connection, stream) in listener.incoming().enumerate() {
                    let Ok(stream) = stream else { break };
                    let (body, seen) = (Arc::clone(&body), Arc::clone(&seen));
                    std::thread::spawn(move || serve(stream, connection, &body, silence, &seen));
                }
            });
            Self { url, asked }
        }

        pub(crate) fn asked(&self) -> Vec<(usize, u64)> {
            self.asked.lock().unwrap().clone()
        }
    }

    fn serve(
        mut stream: std::net::TcpStream,
        connection: usize,
        body: &[u8],
        silence: Silence,
        seen: &Mutex<Vec<(usize, u64)>>,
    ) {
        use std::io::Write;

        // Until the client lets the connection go, which is how a silent
        // one is held open without a thread left behind.
        let hold =
            |stream: &mut std::net::TcpStream| while stream.read(&mut [0; 1]).unwrap_or(0) > 0 {};
        for answered in 0.. {
            let mut head = Vec::new();
            let mut byte = [0_u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                match stream.read(&mut byte) {
                    Ok(1) => head.push(byte[0]),
                    _ => return,
                }
            }
            let head = String::from_utf8_lossy(&head).to_lowercase();
            let from = head
                .lines()
                .find_map(|line| line.strip_prefix("range: bytes="))
                .and_then(|range| range.split('-').next()?.parse::<usize>().ok())
                .unwrap_or(0);
            let index = {
                let mut seen = seen.lock().unwrap();
                seen.push((connection, from as u64));
                seen.len() - 1
            };
            if matches!(silence, Silence::Kept) && connection == 0 && answered > 0 {
                return hold(&mut stream);
            }
            let part = &body[from.min(body.len())..];
            let mut answer = if from > 0 {
                format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{}/{}\r\n",
                    body.len() - 1,
                    body.len()
                )
            } else {
                "HTTP/1.1 200 OK\r\n".to_string()
            };
            answer.push_str(&format!(
                "Accept-Ranges: bytes\r\nContent-Length: {}\r\n\r\n",
                part.len()
            ));
            if stream.write_all(answer.as_bytes()).is_err() {
                return;
            }
            let sent = match silence {
                Silence::At { request, byte } if request == index && byte >= from => {
                    let _ = stream.write_all(&part[..byte - from]);
                    return hold(&mut stream);
                }
                Silence::Trickle => part.chunks(1024).try_for_each(|chunk| {
                    std::thread::sleep(STALL / 4);
                    stream.write_all(chunk)
                }),
                _ => stream.write_all(part),
            };
            if sent.is_err() {
                return;
            }
        }
    }

    pub(crate) fn tones(len: usize) -> Vec<u8> {
        (0..len).map(|index| (index % 251) as u8).collect()
    }

    /// The song after a dead route: the wait gives up at the stall, not
    /// after reqwest's thirty seconds, and the next read asks for the rest
    /// from the very byte the audio got to, on a new connection.
    #[test]
    fn a_stream_that_goes_silent_is_asked_for_again_where_it_got_to() {
        let body = tones(300_000);
        let server = Server::new(
            body.clone(),
            Silence::At {
                request: 0,
                byte: 100_000,
            },
        );
        let stats = Arc::new(Stats::default());
        let mut source = HttpSource::new(http(), server.url.clone(), Arc::clone(&stats)).unwrap();

        let mut read = Vec::new();
        let mut buf = [0_u8; 8192];
        let mut stalls = 0;
        loop {
            let asked = Instant::now();
            match source.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => read.extend_from_slice(&buf[..n]),
                Err(error) => {
                    stalls += 1;
                    assert!(stalls == 1, "it recovered: {error}");
                    assert!(asked.elapsed() < STALL * 10, "gave up at the stall");
                    assert!(stats.stalled());
                    assert_eq!(read.len(), 100_000);
                }
            }
        }
        assert_eq!(stalls, 1);
        assert_eq!(read, body, "nothing skipped, nothing twice");
        assert!(!stats.stalled(), "the audio is arriving again");
        assert_eq!(server.asked(), [(0, 0), (1, 100_000)]);
    }

    /// A slow network still delivers, and that is not a stall however
    /// long the whole file takes.
    #[test]
    fn a_slow_stream_is_not_a_stalled_one() {
        let body = tones(8 * 1024);
        let server = Server::new(body.clone(), Silence::Trickle);
        let stats = Arc::new(Stats::default());
        let mut source = HttpSource::new(http(), server.url.clone(), Arc::clone(&stats)).unwrap();
        let started = Instant::now();
        let mut read = Vec::new();
        source.read_to_end(&mut read).expect("no stall");
        assert!(started.elapsed() > STALL, "it was slower than the stall");
        assert_eq!(read, body);
        assert!(!stats.stalled());
        assert_eq!(server.asked(), [(0, 0)]);
    }

    /// The song after the one cut off: a kept connection made on the old
    /// network takes the request and never answers. That costs one stall;
    /// the song is then asked for on a new connection, and so is every
    /// request for as long as a kept connection could be from before.
    #[test]
    fn after_a_lost_connection_the_kept_ones_are_not_used() {
        let body = tones(20_000);
        let server = Server::new(body.clone(), Silence::Kept);
        let http = http();

        let mut first = HttpSource::new(http.clone(), server.url.clone(), Arc::default()).unwrap();
        let mut read = Vec::new();
        first.read_to_end(&mut read).unwrap();
        drop(first);
        // The finished connection goes back to the pool on the client's
        // own thread.
        std::thread::sleep(Duration::from_millis(250));

        let stats = Arc::new(Stats::default());
        let asked = Instant::now();
        let next = HttpSource::new(http.clone(), server.url.clone(), Arc::clone(&stats));
        assert!(next.is_err(), "the kept connection is dead");
        assert!(asked.elapsed() < STALL * 10, "gave up at the stall");
        assert!(stats.stalled());

        for _ in 0..2 {
            let mut again = HttpSource::new(http.clone(), server.url.clone(), Arc::default())
                .expect("a new connection");
            let mut read = Vec::new();
            again.read_to_end(&mut read).unwrap();
            assert_eq!(read, body);
        }
        assert_eq!(server.asked(), [(0, 0), (0, 0), (1, 0), (2, 0)]);
    }
}
