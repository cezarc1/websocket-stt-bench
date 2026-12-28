use std::net::SocketAddr;
use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;

use mio::{Events, Interest, Poll, Registry, Token, Waker};

use crate::audio::AudioBuf;
use crate::config::Config;
use crate::protocol::InferResponse;

use super::error::reset_error;
use super::slot::{Slot, State, Step};
use super::{Cmd, Done, InferError};

pub(super) const B_WAKE: Token = Token(0);

/// Pool sockets use `Token(slot + 1)`; `Token(0)` is the cross-thread wake.
fn pool_token(slot: usize) -> Token {
    Token(slot + 1)
}

fn pool_slot(token: Token) -> usize {
    token.0 - 1
}

struct InferencePool {
    addr: SocketAddr,
    slots: Vec<Slot>,
    free: Vec<usize>,
}

impl InferencePool {
    fn new(addr: SocketAddr, size: usize) -> Self {
        let mut slots = Vec::with_capacity(size);
        let mut free = Vec::with_capacity(size);
        for i in 0..size {
            slots.push(Slot::new());
            free.push(size - 1 - i);
        }
        Self { addr, slots, free }
    }

    fn has_inflight(&self) -> bool {
        self.free.len() != self.slots.len()
    }

    fn submit(
        &mut self,
        owner: usize,
        tag: u64,
        audio: AudioBuf,
        cpu_passes: u32,
        config: &Config,
        reg: &Registry,
    ) -> Option<Done> {
        let Some(idx) = self.free.pop() else {
            return Some(Done {
                owner,
                tag,
                result: Err(reset_error()),
                audio,
            });
        };
        let slot = &mut self.slots[idx];
        slot.owner = Some(owner);
        slot.tag = tag;
        slot.build(config, audio, cpu_passes);
        if slot.sock.is_some() {
            slot.state = State::Sending { off: 0 };
            return self.on_event(idx, true, reg);
        }
        if slot.dial(self.addr).is_err() {
            return self.finish(idx, reg, Err(reset_error()));
        }
        slot.ensure_registered(reg, pool_token(idx), Interest::WRITABLE);
        None
    }

    fn on_event(&mut self, idx: usize, writable: bool, reg: &Registry) -> Option<Done> {
        let slot = &mut self.slots[idx];
        match slot.drive(writable) {
            Step::Pending { want_writable } => {
                let interest = if want_writable {
                    Interest::WRITABLE
                } else {
                    Interest::READABLE
                };
                slot.ensure_registered(reg, pool_token(idx), interest);
                None
            }
            Step::Redial => {
                if slot.dial(self.addr).is_err() {
                    return self.finish(idx, reg, Err(reset_error()));
                }
                slot.ensure_registered(reg, pool_token(idx), Interest::WRITABLE);
                None
            }
            Step::Done(result) => self.finish(idx, reg, result),
        }
    }

    fn finish(
        &mut self,
        idx: usize,
        reg: &Registry,
        result: Result<InferResponse, InferError>,
    ) -> Option<Done> {
        let slot = &mut self.slots[idx];
        let done = slot.owner.take().map(|owner| Done {
            owner,
            tag: slot.tag,
            result,
            audio: slot.take_audio(),
        });
        self.recycle(idx, reg);
        done
    }

    fn abort_owner(&mut self, owner: usize, reg: &Registry) {
        let Some(idx) = self.slots.iter().position(|s| s.owner == Some(owner)) else {
            return;
        };
        let slot = &mut self.slots[idx];
        slot.owner = None;
        slot.sock = None;
        slot.state = State::Disconnected;
        drop(slot.take_audio());
        self.recycle(idx, reg);
    }

    fn recycle(&mut self, idx: usize, reg: &Registry) {
        let slot = &mut self.slots[idx];
        slot.owner = None;
        if slot.sock.is_some() {
            slot.ensure_registered(reg, pool_token(idx), Interest::READABLE);
        } else {
            slot.deregister(reg);
        }
        self.free.push(idx);
    }
}

/// Thread B. A panic in either loop is fatal; there is no cross-thread supervision.
#[expect(
    clippy::needless_pass_by_value,
    reason = "worker thread body: called once and owns these for the thread's lifetime"
)]
pub(super) fn run(
    mut poll: Poll,
    addr: SocketAddr,
    size: usize,
    config: Config,
    cmd_rx: Receiver<Cmd>,
    done_tx: Sender<Done>,
    a_waker: Waker,
) {
    let mut events = Events::with_capacity(4096);
    let mut pool = InferencePool::new(addr, size);

    loop {
        if poll
            .poll(&mut events, compute_poll_timeout(pool.has_inflight()))
            .is_err()
        {
            continue;
        }

        let mut produced = false;

        for event in events.iter() {
            if event.token() == B_WAKE {
                continue;
            }
            if let Some(done) = pool.on_event(
                pool_slot(event.token()),
                event.is_writable(),
                poll.registry(),
            ) && done_tx.send(done).is_ok()
            {
                produced = true;
            }
        }

        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd {
                Cmd::Submit {
                    owner,
                    tag,
                    audio,
                    cpu_passes,
                } => {
                    if let Some(done) =
                        pool.submit(owner, tag, audio, cpu_passes, &config, poll.registry())
                        && done_tx.send(done).is_ok()
                    {
                        produced = true;
                    }
                }
                Cmd::Abort { owner } => pool.abort_owner(owner, poll.registry()),
            }
        }

        if produced {
            let _ = a_waker.wake();
        }
    }
}

/// Park ceiling for thread B: 10 ms while a request is in flight, 1000 ms idle; bounds how long a missed wakeup can stall a state machine.
fn compute_poll_timeout(has_inflight: bool) -> Option<Duration> {
    Some(Duration::from_millis(if has_inflight { 10 } else { 1000 }))
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    use super::*;

    fn config() -> Config {
        Config {
            port: 0,
            inference_host: "127.0.0.1".to_owned(),
            inference_port: 0,
            inference_path: "/infer".to_owned(),
            inference_clients: 1,
            cpu_passes: 4,
            model_delay_ms: 75,
            flush_interval: Duration::from_millis(1000),
            flush_phase_jitter: Duration::ZERO,
        }
    }

    const BODY: &str = r#"{"rms":0.5,"zero_crossings":3,"checksum":9,"samples":320,"transcript":"now","audio_bytes":640}"#;

    fn read_request(server: &mut std::net::TcpStream, body_len: usize) {
        let mut got = Vec::new();
        let mut byte = [0u8; 1];
        while !got.ends_with(b"\r\n\r\n") {
            server.read_exact(&mut byte).unwrap();
            got.push(byte[0]);
        }
        let mut body = vec![0u8; body_len];
        server.read_exact(&mut body).unwrap();
        let reply = format!(
            "HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{BODY}",
            BODY.len()
        );
        server.write_all(reply.as_bytes()).unwrap();
    }

    fn poll_done(poll: &mut Poll, pool: &mut InferencePool) -> Done {
        let mut events = Events::with_capacity(16);
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            poll.poll(&mut events, Some(Duration::from_millis(10)))
                .unwrap();
            for event in &events {
                if let Some(done) = pool.on_event(
                    pool_slot(event.token()),
                    event.is_writable(),
                    poll.registry(),
                ) {
                    return done;
                }
            }
        }
        panic!("no result");
    }

    #[test]
    fn reused_connection_writes_at_submit_and_sees_the_response_edge() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut poll = Poll::new().unwrap();
        let mut pool = InferencePool::new(listener.local_addr().unwrap(), 1);
        let c = config();
        let audio = || {
            let mut buf = AudioBuf::new();
            buf.push(&[3u8; 640]);
            buf
        };

        assert!(pool.submit(1, 1, audio(), 4, &c, poll.registry()).is_none());
        let server_thread = std::thread::spawn(move || {
            let (mut server, _) = listener.accept().unwrap();
            read_request(&mut server, 640);
            read_request(&mut server, 640);
        });
        let Done {
            owner, tag, result, ..
        } = poll_done(&mut poll, &mut pool);
        assert_eq!((owner, tag), (1, 1));
        assert_eq!(result.ok().unwrap().checksum, 9);

        assert!(pool.submit(2, 7, audio(), 4, &c, poll.registry()).is_none());
        let Done {
            owner, tag, result, ..
        } = poll_done(&mut poll, &mut pool);
        assert_eq!((owner, tag), (2, 7));
        assert_eq!(result.ok().unwrap().transcript, "now");
        server_thread.join().unwrap();
    }

    /// The first connection takes part of a request that is larger than the socket buffers, then
    /// resets. The retry must send the same request again from its first byte.
    #[test]
    fn a_reset_mid_request_resends_the_whole_request_once() {
        const PCM_BYTES: usize = 8 * 1024 * 1024;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut poll = Poll::new().unwrap();
        let mut pool = InferencePool::new(listener.local_addr().unwrap(), 1);
        let pcm: Vec<u8> = (0..PCM_BYTES).map(|i| (i % 251) as u8).collect();
        let expected = pcm.clone();
        let server = std::thread::spawn(move || {
            let (mut first, _) = listener.accept().unwrap();
            let mut some = vec![0u8; 100_000];
            first.read_exact(&mut some).unwrap();
            drop(first);

            let (mut second, _) = listener.accept().unwrap();
            let head = format!(
                "POST /infer HTTP/1.1\r\nHost: 127.0.0.1\r\nx-cpu-passes: 4\r\nContent-Length: {PCM_BYTES}\r\nConnection: keep-alive\r\n\r\n"
            );
            let mut got = vec![0u8; head.len() + PCM_BYTES];
            second.read_exact(&mut got).unwrap();
            assert_eq!(&got[..head.len()], head.as_bytes());
            assert!(got[head.len()..] == expected, "resent audio differs");
            assert!(some[..] == got[..some.len()], "first try differs");
            let reply = format!(
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{BODY}",
                BODY.len()
            );
            second.write_all(reply.as_bytes()).unwrap();
            second
        });

        let mut audio = AudioBuf::new();
        audio.push(&pcm);
        assert!(
            pool.submit(1, 1, audio, 4, &config(), poll.registry())
                .is_none()
        );
        let done = poll_done(&mut poll, &mut pool);
        assert_eq!(done.result.ok().unwrap().checksum, 9);
        assert!(done.audio.pcm() == pcm, "buffer came back changed");
        assert!(!pool.has_inflight());
        server.join().unwrap();
    }

    #[test]
    fn a_full_pool_and_an_abort_both_release_the_batch() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let poll = Poll::new().unwrap();
        let mut pool = InferencePool::new(listener.local_addr().unwrap(), 1);
        let submit = |pool: &mut InferencePool, owner| {
            let mut audio = AudioBuf::new();
            audio.push(&[owner as u8; 640]);
            pool.submit(owner, 1, audio, 4, &config(), poll.registry())
        };
        assert!(submit(&mut pool, 1).is_none());
        let refused = submit(&mut pool, 2).expect("no free slot");
        assert!(refused.owner == 2 && refused.result.is_err());
        assert_eq!(refused.audio.pcm(), [2u8; 640]);
        pool.abort_owner(1, poll.registry());
        assert!(!pool.has_inflight());
        assert!(submit(&mut pool, 3).is_none());
    }
}
