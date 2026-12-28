use std::io::{self, Read, Write};
use std::net::SocketAddr;
use std::time::Instant;

use mio::net::TcpStream;
use mio::{Interest, Registry, Token};

use crate::audio::AudioBuf;
use crate::config::Config;
use crate::protocol::{ErrorKind, InferResponse};

use super::error::{InferError, kind_retryable, transport_error};
use super::response::parse_response;

pub(super) enum State {
    Disconnected,
    Connecting,
    Idle,
    Sending { off: usize },
    Receiving,
}

pub(super) struct Slot {
    pub(super) sock: Option<TcpStream>,
    pub(super) state: State,
    pub(super) owner: Option<usize>,
    pub(super) tag: u64,
    /// Kept until the response is in, because a retry sends it again.
    req: Option<AudioBuf>,
    head: Vec<u8>,
    resp: Vec<u8>,
    started: Instant,
    retried: bool,
    dialed: bool,
    interest: Option<Interest>,
}

impl Slot {
    pub(super) fn new() -> Self {
        Self {
            sock: None,
            state: State::Disconnected,
            owner: None,
            tag: 0,
            req: None,
            head: Vec::new(),
            resp: Vec::with_capacity(512),
            started: Instant::now(),
            retried: false,
            dialed: false,
            interest: None,
        }
    }

    pub(super) fn ensure_registered(&mut self, reg: &Registry, token: Token, interest: Interest) {
        let fresh = std::mem::take(&mut self.dialed);
        let Some(sock) = self.sock.as_mut() else {
            self.interest = None;
            return;
        };
        if fresh || self.interest.is_none() {
            let _ = reg.register(sock, token, interest);
        } else if self.interest != Some(interest) {
            let _ = reg.reregister(sock, token, interest);
        }
        self.interest = Some(interest);
    }

    pub(super) fn deregister(&mut self, reg: &Registry) {
        if let Some(sock) = self.sock.as_mut() {
            let _ = reg.deregister(sock);
        }
        self.interest = None;
    }

    pub(super) fn build(&mut self, config: &Config, mut audio: AudioBuf, cpu_passes: u32) {
        self.started = Instant::now();
        self.retried = false;
        self.resp.clear();
        self.head.clear();
        write_head(&mut self.head, config, cpu_passes, audio.pcm().len());
        audio.set_head(&self.head);
        self.req = Some(audio);
    }

    pub(super) fn take_audio(&mut self) -> AudioBuf {
        self.req.take().expect("request")
    }

    pub(super) fn dial(&mut self, addr: SocketAddr) -> io::Result<()> {
        let s = TcpStream::connect(addr)?;
        let _ = s.set_nodelay(true);
        self.sock = Some(s);
        self.state = State::Connecting;
        self.dialed = true;
        Ok(())
    }

    pub(super) fn drive(&mut self, writable: bool) -> Step {
        match self.run(writable) {
            Ok(step) => step,
            Err(e) => self.retry_or_fail(&e),
        }
    }

    fn run(&mut self, writable: bool) -> io::Result<Step> {
        loop {
            match self.state {
                State::Connecting => {
                    let s = self.sock.as_mut().expect("sock");
                    if let Some(err) = s.take_error()? {
                        return Err(err);
                    }
                    if s.peer_addr().is_err() {
                        return Ok(Step::Pending {
                            want_writable: true,
                        });
                    }
                    self.state = State::Sending { off: 0 };
                }
                State::Sending { mut off } => {
                    let s = self.sock.as_mut().expect("sock");
                    let req = self.req.as_ref().expect("request").request();
                    while off < req.len() {
                        match s.write(&req[off..]) {
                            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                            Ok(n) => off += n,
                            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                                self.state = State::Sending { off };
                                return Ok(Step::Pending {
                                    want_writable: true,
                                });
                            }
                            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                            Err(e) => return Err(e),
                        }
                    }
                    // The response is ~86 ms away; its readable edge drives the next step.
                    self.state = State::Receiving;
                    return Ok(Step::Pending {
                        want_writable: false,
                    });
                }
                State::Receiving => {
                    let mut chunk = [0u8; 4096];
                    loop {
                        let s = self.sock.as_mut().expect("sock");
                        match s.read(&mut chunk) {
                            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                            Ok(n) => {
                                self.resp.extend_from_slice(&chunk[..n]);
                                let step = self.finish();
                                if !matches!(step, Step::Pending { .. }) {
                                    return Ok(step);
                                }
                            }
                            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                                return Ok(Step::Pending {
                                    want_writable: false,
                                });
                            }
                            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                            Err(e) => return Err(e),
                        }
                    }
                }
                State::Idle => {
                    if !writable {
                        let s = self.sock.as_mut().expect("sock");
                        let mut probe = [0u8; 1];
                        if matches!(s.read(&mut probe), Ok(0)) {
                            self.sock = None;
                            self.state = State::Disconnected;
                        }
                    }
                    return Ok(Step::Pending {
                        want_writable: false,
                    });
                }
                State::Disconnected => {
                    return Ok(Step::Pending {
                        want_writable: false,
                    });
                }
            }
        }
    }

    fn finish(&mut self) -> Step {
        match parse_response(&self.resp) {
            Some(result) => {
                self.state = State::Idle;
                let started = self.started;
                Step::Done(result.map_err(|(stage, kind, msg, status)| InferError {
                    stage,
                    kind,
                    message: msg,
                    status,
                    retryable: kind_retryable(kind),
                    elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
                }))
            }
            None => Step::Pending {
                want_writable: false,
            },
        }
    }

    fn retry_or_fail(&mut self, e: &io::Error) -> Step {
        if !self.retried && self.sock.is_some() {
            self.retried = true;
            // Drop the half-received response so the resend parses from its own first byte.
            self.resp.clear();
            self.state = State::Sending { off: 0 };
            self.sock = None;
            return Step::Redial;
        }
        self.sock = None;
        self.state = State::Disconnected;
        Step::Done(Err(transport_error(
            ErrorKind::ConnectionReset,
            e.to_string(),
            self.started.elapsed().as_secs_f64() * 1000.0,
        )))
    }
}

fn write_head(out: &mut Vec<u8>, config: &Config, cpu_passes: u32, content_length: usize) {
    let _ = write!(
        out,
        "POST {} HTTP/1.1\r\nHost: {}\r\nx-cpu-passes: {}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n",
        config.inference_path, config.inference_host, cpu_passes, content_length
    );
}

/// The head's length depends only on the configuration, so a bad one stops the server at startup.
pub(super) fn check_head_fits(config: &Config) {
    let mut longest = Vec::new();
    write_head(&mut longest, config, u32::MAX, usize::MAX);
    assert!(AudioBuf::head_fits(&longest), "INFERENCE_URL is too long");
}

pub(super) enum Step {
    Pending { want_writable: bool },
    Redial,
    Done(Result<InferResponse, InferError>),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redial_discards_half_received_response() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut slot = Slot::new();
        slot.sock = Some(TcpStream::connect(listener.local_addr().unwrap()).unwrap());
        slot.resp
            .extend_from_slice(b"HTTP/1.1 200 OK\r\nContent-Length: 90\r\n\r\n{\"rms\":");
        let step = slot.retry_or_fail(&io::ErrorKind::ConnectionReset.into());
        assert!(matches!(step, Step::Redial));
        assert!(slot.resp.is_empty());
        assert!(slot.sock.is_none());
    }

    #[test]
    fn receiving_completes_on_content_length_across_reads() {
        use std::io::Write as _;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut slot = Slot::new();
        slot.sock = Some(TcpStream::connect(listener.local_addr().unwrap()).unwrap());
        let (mut server, _) = listener.accept().unwrap();
        slot.state = State::Receiving;
        let body = r#"{"rms":0.5,"zero_crossings":3,"checksum":9,"samples":320,"transcript":"now","audio_bytes":640}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        );
        let (head, tail) = resp.as_bytes().split_at(40);
        server.write_all(head).unwrap();
        let mut done = None;
        for _ in 0..200 {
            match slot.drive(false) {
                Step::Pending { want_writable } => assert!(!want_writable),
                Step::Done(r) => {
                    done = Some(r);
                    break;
                }
                Step::Redial => panic!("unexpected redial"),
            }
            if slot.resp.len() == head.len() && !tail.is_empty() {
                server.write_all(tail).unwrap();
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let infer = done.expect("response never completed").ok().unwrap();
        assert_eq!(infer.checksum, 9);
        assert!(matches!(slot.state, State::Idle));
    }
}
