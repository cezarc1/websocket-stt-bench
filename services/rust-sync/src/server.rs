use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::hash::{BuildHasherDefault, Hasher};
use std::io;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use mio::net::TcpListener;
use mio::{Events, Interest, Poll, Token};

use crate::audio::Spares;
use crate::config::Config;
use crate::inference::{self, Done, InferHandle};
use crate::session::{Conn, Outcome, Tick, ws_token};

pub(crate) const LISTENER: Token = Token(0);
/// Connection ids start at 2 so they never collide with the `LISTENER`/`RESULT` tokens.
pub(crate) const RESULT: Token = Token(1);
const FIRST_CONN_ID: usize = 2;
/// About 100 frames: more than a client sends between two reads unless the server is stalled.
const SCRATCH_BYTES: usize = 64 * 1024;
const IDLE_CAP: Duration = Duration::from_secs(1);

enum Source {
    Listener,
    Result,
    Ws(usize),
}

fn decode(token: Token) -> Source {
    match token {
        LISTENER => Source::Listener,
        RESULT => Source::Result,
        other => Source::Ws(other.0),
    }
}

type Timers = BinaryHeap<Reverse<(Instant, usize)>>;

#[derive(Default)]
struct IdHasher(u64);

impl Hasher for IdHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = self.0.rotate_left(8) ^ u64::from(b);
        }
    }
    fn write_usize(&mut self, i: usize) {
        self.0 = i as u64;
    }
}

type ConnMap = HashMap<usize, Conn, BuildHasherDefault<IdHasher>>;

pub(crate) struct Server {
    poll: Poll,
    listener: TcpListener,
    infer: InferHandle,
    done_rx: Receiver<Done>,
    config: Config,
    conns: ConnMap,
    timers: Timers,
    spares: Spares,
    /// Every connection reads through this, so the bytes stay in cache until they are unmasked.
    scratch: Box<[u8]>,
    next_id: usize,
}

impl Server {
    pub(crate) fn new(
        poll: Poll,
        listener: TcpListener,
        infer: InferHandle,
        done_rx: Receiver<Done>,
        config: Config,
    ) -> Self {
        Self {
            poll,
            listener,
            infer,
            done_rx,
            config,
            conns: ConnMap::default(),
            timers: BinaryHeap::new(),
            spares: Spares::default(),
            scratch: vec![0; SCRATCH_BYTES].into_boxed_slice(),
            next_id: FIRST_CONN_ID,
        }
    }

    pub(crate) fn run(&mut self) -> io::Result<()> {
        let mut events = Events::with_capacity(4096);

        loop {
            let timeout = match self.timers.peek() {
                Some(Reverse((t, _))) => t.saturating_duration_since(Instant::now()).min(IDLE_CAP),
                None => IDLE_CAP,
            };
            self.poll.poll(&mut events, Some(timeout))?;
            let now = Instant::now();
            let mut closing: Vec<usize> = Vec::new();

            for event in events.iter() {
                match decode(event.token()) {
                    Source::Listener => self.accept(),
                    Source::Result => self.drain_results(&mut closing),
                    Source::Ws(id) => {
                        if let Some(conn) = self.conns.get_mut(&id) {
                            let peer_closed = event.is_read_closed() || event.is_error();
                            let outcome = conn.on_ready(
                                self.poll.registry(),
                                event.is_readable() || peer_closed,
                                peer_closed,
                                event.is_writable(),
                                &mut self.scratch,
                            );
                            if matches!(outcome, Outcome::Close) {
                                closing.push(id);
                            }
                        }
                    }
                }
            }

            self.fire_timers(now, &mut closing);

            for id in closing {
                if let Some(mut conn) = self.conns.remove(&id) {
                    if conn.has_pending() {
                        self.infer.abort(id);
                    }
                    conn.deregister(self.poll.registry());
                }
            }
            self.infer.wake();
        }
    }

    fn drain_results(&mut self, closing: &mut Vec<usize>) {
        while let Ok(done) = self.done_rx.try_recv() {
            let Done {
                owner,
                tag,
                result,
                audio,
            } = done;
            self.spares.give(audio);
            if let Some(conn) = self.conns.get_mut(&owner)
                && matches!(
                    conn.on_done(self.poll.registry(), tag, result, &self.config),
                    Outcome::Close
                )
            {
                closing.push(owner);
            }
        }
    }

    fn fire_timers(&mut self, now: Instant, closing: &mut Vec<usize>) {
        while let Some(&Reverse((t, id))) = self.timers.peek() {
            if t > now {
                break;
            }
            self.timers.pop();
            let Some(conn) = self.conns.get_mut(&id) else {
                continue;
            };
            match conn.on_timer(now, &self.config) {
                Tick::Keep => self.timers.push(Reverse((conn.deadline(), id))),
                Tick::Flush(batch) => {
                    let tag = batch.tag();
                    let audio = conn.begin_pending(batch, now, self.spares.take());
                    self.infer.submit(id, tag, audio, self.config.cpu_passes);
                    self.timers.push(Reverse((conn.deadline(), id)));
                }
                Tick::Timeout(elapsed_ms) => {
                    let close = matches!(
                        conn.deliver(
                            self.poll.registry(),
                            Err(inference::timeout_error(elapsed_ms)),
                            &self.config,
                        ),
                        Outcome::Close
                    );
                    self.infer.abort(id);
                    if close {
                        closing.push(id);
                    } else {
                        self.timers.push(Reverse((conn.deadline(), id)));
                    }
                }
            }
        }
    }

    fn accept(&mut self) {
        loop {
            match self.listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nodelay(true);
                    let id = self.next_id;
                    self.next_id += 1;
                    if self
                        .poll
                        .registry()
                        .register(&mut stream, ws_token(id), Interest::READABLE)
                        .is_err()
                    {
                        continue;
                    }
                    let conn = Conn::new(id, stream, &self.config);
                    self.timers.push(Reverse((conn.deadline(), id)));
                    self.conns.insert(id, conn);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    }
}
