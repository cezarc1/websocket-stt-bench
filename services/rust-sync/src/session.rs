use std::io::{ErrorKind as IoErrorKind, Read};
use std::time::Instant;

use mio::net::TcpStream;
use mio::{Interest, Registry, Token};
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::protocol::{CloseFrame, Role, WebSocketConfig};
use tungstenite::{Message, WebSocket};

use crate::audio::AudioBuf;
use crate::config::{
    Config, FRAME_BYTES, INFERENCE_TIMEOUT, REASON_BAD_FRAME_SIZE, REASON_NEED_START,
    REASON_TEXT_AFTER_START,
};
use crate::framing::{Framer, Piece};
use crate::http::{self, Route};
use crate::inference::InferError;
use crate::protocol::{ERROR_TYPE, ErrorMessage, InferResponse, PARTIAL_TYPE, PartialMessage};
use crate::socket::Socket;
use crate::wire::Wire;

pub enum Outcome {
    Keep,
    Close,
}

pub enum Tick {
    Keep,
    Flush(Batch),
    Timeout(f64),
}

/// `tungstenite` only reads the start message and control frames; it grows this for a larger one.
const READ_BUFFER_BYTES: usize = 256;

type Ws = WebSocket<Wire>;

pub fn ws_token(id: usize) -> Token {
    Token(id)
}

/// The frames buffered since the last flush. Sequence numbers have no gaps, so the ends are enough.
struct Span {
    oldest_seq: u64,
    oldest_at: Instant,
    newest_at: Instant,
}

pub struct Batch {
    oldest_seq: u64,
    newest_seq: u64,
    oldest_at: Instant,
    newest_at: Instant,
    frames: u64,
    audio_bytes: u64,
    flush_lateness_ms: f64,
}

impl Batch {
    pub fn tag(&self) -> u64 {
        self.oldest_seq
    }
}

struct Pending {
    batch: Batch,
    started: Instant,
}

pub struct Conn {
    id: usize,
    pre: Option<TcpStream>,
    hs_buf: Vec<u8>,
    ws: Option<Ws>,
    started: bool,
    ws_writable: bool,
    pending: Option<Pending>,
    audio: AudioBuf,
    span: Option<Span>,
    framer: Framer,
    /// A header or audio frame cut off by the end of the last read; under 648 bytes.
    carry: Vec<u8>,
    json: Vec<u8>,
    seq: u64,
    next_flush: Instant,
}

impl Conn {
    pub fn new(id: usize, stream: TcpStream, config: &Config) -> Self {
        use rand::RngExt;
        let jitter_ms = config.flush_phase_jitter.as_millis() as u64;
        let phase = if jitter_ms == 0 {
            std::time::Duration::ZERO
        } else {
            std::time::Duration::from_millis(rand::rng().random_range(0..=jitter_ms))
        };
        Self {
            id,
            pre: Some(stream),
            hs_buf: Vec::with_capacity(1024),
            ws: None,
            started: false,
            ws_writable: false,
            pending: None,
            audio: AudioBuf::new(),
            span: None,
            framer: Framer::default(),
            carry: Vec::new(),
            json: Vec::with_capacity(512),
            seq: 0,
            next_flush: Instant::now() + config.flush_interval + phase,
        }
    }

    pub fn deadline(&self) -> Instant {
        match &self.pending {
            Some(p) => (p.started + INFERENCE_TIMEOUT).min(self.next_flush),
            None => self.next_flush,
        }
    }

    /// mio is edge-triggered: a readable+writable event must still drain the read side or a client Close is missed.
    pub fn on_ready(
        &mut self,
        reg: &Registry,
        readable: bool,
        peer_closed: bool,
        writable: bool,
        scratch: &mut [u8],
    ) -> Outcome {
        if readable {
            self.on_readable(reg, peer_closed, scratch)
        } else if writable {
            self.on_writable(reg)
        } else {
            Outcome::Keep
        }
    }

    /// `scratch` is shared by all connections and holds nothing between calls.
    pub fn on_readable(
        &mut self,
        reg: &Registry,
        peer_closed: bool,
        scratch: &mut [u8],
    ) -> Outcome {
        let mut touched_ws = false;
        loop {
            let Some(ws) = self.ws.as_mut() else {
                return self.handshake(reg);
            };
            let carried = self.carry.len();
            scratch[..carried].copy_from_slice(&self.carry);
            let room = &mut scratch[carried..];
            let room_bytes = room.len();
            let n = match ws.get_mut().socket().read(room) {
                Ok(0) => return Outcome::Close,
                Ok(n) => n,
                Err(e) if e.kind() == IoErrorKind::WouldBlock => break,
                Err(e) if e.kind() == IoErrorKind::Interrupted => continue,
                Err(_) => return Outcome::Close,
            };
            self.carry.clear();
            let received_at = Instant::now();
            let mut bytes = &mut scratch[..carried + n];
            while let Some(piece) = self.framer.next_piece(&mut bytes, self.started) {
                match piece {
                    Piece::Audio(pcm) => self.push_audio(pcm, received_at),
                    Piece::Other(raw) => {
                        touched_ws = true;
                        if let Some(outcome) = self.on_other(raw, received_at) {
                            return outcome;
                        }
                    }
                }
            }
            self.carry.extend_from_slice(bytes);
            // Under edge-triggered epoll a short read means the socket was drained, so the read that
            // would only return `EAGAIN` is skipped. Not when the peer closed: this read may have
            // consumed the FIN and no further edge follows.
            if n < room_bytes && !peer_closed {
                break;
            }
        }
        if touched_ws || self.ws_writable {
            return self.flush_ws(reg);
        }
        Outcome::Keep
    }

    fn push_audio(&mut self, pcm: &[u8], received_at: Instant) {
        self.seq += 1;
        self.audio.push(pcm);
        let span = self.span.get_or_insert(Span {
            oldest_seq: self.seq,
            oldest_at: received_at,
            newest_at: received_at,
        });
        span.newest_at = received_at;
    }

    /// Runs `tungstenite` over bytes that are not a plain audio frame. `Some` ends the connection.
    fn on_other(&mut self, raw: &[u8], received_at: Instant) -> Option<Outcome> {
        self.ws.as_mut().expect("open").get_mut().feed(raw);
        loop {
            let msg = match self.ws.as_mut().expect("open").read() {
                Ok(m) => m,
                Err(tungstenite::Error::Io(e)) if e.kind() == IoErrorKind::WouldBlock => {
                    return None;
                }
                Err(_) => return Some(Outcome::Close),
            };
            match msg {
                Message::Text(t) if !self.started => {
                    if serde_json::from_str::<crate::protocol::StartMessage>(&t).is_ok() {
                        self.started = true;
                    } else {
                        return Some(self.close(CloseCode::Protocol, REASON_NEED_START));
                    }
                }
                Message::Binary(p) if self.started && p.len() == FRAME_BYTES => {
                    self.push_audio(&p, received_at);
                }
                Message::Binary(_) if !self.started => {
                    return Some(self.close(CloseCode::Protocol, REASON_NEED_START));
                }
                Message::Binary(_) => {
                    return Some(self.close(CloseCode::Unsupported, REASON_BAD_FRAME_SIZE));
                }
                Message::Text(_) => {
                    return Some(self.close(CloseCode::Protocol, REASON_TEXT_AFTER_START));
                }
                Message::Close(_) => {
                    let ws = self.ws.as_mut().expect("open");
                    let _ = ws.close(None);
                    let _ = ws.flush();
                    return Some(Outcome::Close);
                }
                Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {}
            }
        }
    }

    pub fn on_writable(&mut self, reg: &Registry) -> Outcome {
        self.flush_ws(reg)
    }

    pub fn on_timer(&mut self, now: Instant, config: &Config) -> Tick {
        if let Some(p) = &self.pending
            && now >= p.started + INFERENCE_TIMEOUT
        {
            return Tick::Timeout(now.saturating_duration_since(p.started).as_secs_f64() * 1000.0);
        }
        if now < self.next_flush {
            return Tick::Keep;
        }
        let lateness = now.saturating_duration_since(self.next_flush).as_secs_f64() * 1000.0;
        self.next_flush += config.flush_interval;
        // One inference in flight per connection.
        if self.pending.is_some() {
            return Tick::Keep;
        }
        let Some(span) = self.span.take() else {
            return Tick::Keep;
        };
        Tick::Flush(Batch {
            oldest_seq: span.oldest_seq,
            newest_seq: self.seq,
            oldest_at: span.oldest_at,
            newest_at: span.newest_at,
            frames: self.seq - span.oldest_seq + 1,
            audio_bytes: self.audio.pcm().len() as u64,
            flush_lateness_ms: lateness,
        })
    }

    /// Hands the batch's audio to the caller; `next` collects the frames that follow it.
    pub fn begin_pending(&mut self, batch: Batch, started: Instant, next: AudioBuf) -> AudioBuf {
        self.pending = Some(Pending { batch, started });
        std::mem::replace(&mut self.audio, next)
    }

    pub fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// A non-matching tag is a late result from a timed-out batch and is dropped.
    pub fn on_done(
        &mut self,
        reg: &Registry,
        tag: u64,
        result: Result<InferResponse, InferError>,
        c: &Config,
    ) -> Outcome {
        match &self.pending {
            Some(p) if p.batch.tag() == tag => self.deliver(reg, result, c),
            _ => Outcome::Keep,
        }
    }

    pub fn deliver(
        &mut self,
        reg: &Registry,
        result: Result<InferResponse, InferError>,
        c: &Config,
    ) -> Outcome {
        let Some(p) = self.pending.take() else {
            return Outcome::Keep;
        };
        let b = p.batch;
        self.json.clear();
        let ok = match result {
            Ok(infer) => encode_partial(&mut self.json, &b, infer, c),
            Err(e) => encode_error(&mut self.json, &b, e, Instant::now()),
        };
        if ok.is_err() {
            return Outcome::Keep;
        }
        // Never drop a partial: a missing one corrupts the loadgen latency curve.
        let text = std::str::from_utf8(&self.json).expect("serde_json emits utf-8");
        if let Some(ws) = self.ws.as_mut() {
            let _ = ws.write(Message::Text(text.into()));
        }
        self.flush_ws(reg)
    }

    pub fn deregister(&mut self, reg: &Registry) {
        if let Some(s) = self.pre.as_mut() {
            let _ = reg.deregister(s);
        }
        if let Some(ws) = self.ws.as_mut() {
            let _ = reg.deregister(&mut ws.get_mut().socket().0);
        }
    }

    fn handshake(&mut self, reg: &Registry) -> Outcome {
        let stream = self.pre.as_mut().expect("pre");
        match http::feed(stream, &mut self.hs_buf) {
            Ok(Route::NeedMore) => Outcome::Keep,
            Ok(Route::Handled) | Err(_) => Outcome::Close,
            Ok(Route::WebSocket) => {
                let mut stream = self.pre.take().expect("pre");
                let _ = reg.reregister(&mut stream, ws_token(self.id), Interest::READABLE);
                let config = WebSocketConfig::default().read_buffer_size(READ_BUFFER_BYTES);
                self.ws = Some(WebSocket::from_raw_socket(
                    Wire::new(Socket(stream)),
                    Role::Server,
                    Some(config),
                ));
                Outcome::Keep
            }
        }
    }

    fn flush_ws(&mut self, reg: &Registry) -> Outcome {
        let Some(ws) = self.ws.as_mut() else {
            return Outcome::Keep;
        };
        match ws.flush() {
            Ok(()) => {
                if self.ws_writable {
                    self.ws_writable = false;
                    let _ = reg.reregister(
                        &mut ws.get_mut().socket().0,
                        ws_token(self.id),
                        Interest::READABLE,
                    );
                }
                Outcome::Keep
            }
            Err(tungstenite::Error::Io(e)) if e.kind() == IoErrorKind::WouldBlock => {
                if !self.ws_writable {
                    self.ws_writable = true;
                    let _ = reg.reregister(
                        &mut ws.get_mut().socket().0,
                        ws_token(self.id),
                        Interest::READABLE | Interest::WRITABLE,
                    );
                }
                Outcome::Keep
            }
            Err(_) => Outcome::Close,
        }
    }

    fn close(&mut self, code: CloseCode, reason: &str) -> Outcome {
        if let Some(ws) = self.ws.as_mut() {
            let _ = ws.close(Some(CloseFrame {
                code,
                reason: reason.into(),
            }));
            let _ = ws.flush();
        }
        Outcome::Close
    }
}

fn encode_partial(
    buf: &mut Vec<u8>,
    b: &Batch,
    infer: InferResponse,
    c: &Config,
) -> serde_json::Result<()> {
    serde_json::to_writer(
        buf,
        &PartialMessage {
            type_tag: PARTIAL_TYPE,
            oldest_frame_seq: b.oldest_seq,
            newest_frame_seq: b.newest_seq,
            frames: b.frames,
            rms: infer.rms,
            zero_crossings: infer.zero_crossings,
            checksum: infer.checksum,
            samples: infer.samples,
            transcript: infer.transcript,
            audio_bytes: infer.audio_bytes,
            cpu_passes: c.cpu_passes,
            model_delay_ms: c.model_delay_ms,
            flush_lateness_ms: b.flush_lateness_ms,
            inflight_model_jobs: 0,
        },
    )
}

fn encode_error(
    buf: &mut Vec<u8>,
    b: &Batch,
    e: InferError,
    now: Instant,
) -> serde_json::Result<()> {
    serde_json::to_writer(
        buf,
        &ErrorMessage {
            type_tag: ERROR_TYPE,
            stage: e.stage,
            kind: e.kind,
            message: e.message,
            oldest_frame_seq: b.oldest_seq,
            newest_frame_seq: b.newest_seq,
            frames: b.frames,
            audio_bytes: b.audio_bytes,
            oldest_age_ms: ms(now, b.oldest_at),
            newest_age_ms: ms(now, b.newest_at),
            flush_lateness_ms: b.flush_lateness_ms,
            inference_elapsed_ms: Some(e.elapsed_ms),
            inflight_gateway_batches: 1,
            gateway_buffer_frames: 0,
            inference_status: e.status,
            retryable: e.retryable,
        },
    )
}

fn ms(now: Instant, earlier: Instant) -> f64 {
    now.saturating_duration_since(earlier).as_secs_f64() * 1000.0
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream as StdStream};
    use std::time::Duration;

    use mio::Poll;

    use super::*;

    fn config() -> Config {
        Config {
            port: 0,
            inference_host: "127.0.0.1".to_owned(),
            inference_port: 9,
            inference_path: "/infer".to_owned(),
            inference_clients: 1,
            cpu_passes: 4,
            model_delay_ms: 75,
            flush_interval: Duration::from_millis(1000),
            flush_phase_jitter: Duration::ZERO,
        }
    }

    fn conn_pair(poll: &Poll) -> (Conn, StdStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = StdStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        server.set_nonblocking(true).unwrap();
        let mut stream = TcpStream::from_std(server);
        poll.registry()
            .register(&mut stream, ws_token(7), Interest::READABLE)
            .unwrap();
        (Conn::new(7, stream, &config()), client)
    }

    fn push_frames(conn: &mut Conn, n: usize) {
        for _ in 0..n {
            conn.push_audio(&[0u8; FRAME_BYTES], Instant::now());
        }
    }

    fn flush_now(conn: &mut Conn, now: Instant) -> Batch {
        conn.next_flush = now;
        match conn.on_timer(now, &config()) {
            Tick::Flush(batch) => batch,
            _ => panic!("expected a flush"),
        }
    }

    fn infer_ok() -> Result<InferResponse, InferError> {
        Ok(InferResponse {
            rms: 0.0,
            zero_crossings: 0,
            checksum: 0,
            samples: 0,
            transcript: "now".to_owned(),
            audio_bytes: 0,
        })
    }

    #[test]
    fn late_result_of_timed_out_batch_is_dropped() {
        let poll = Poll::new().unwrap();
        let (mut conn, _client) = conn_pair(&poll);
        let reg = poll.registry();
        let c = config();
        let now = Instant::now();

        push_frames(&mut conn, 3);
        let first = flush_now(&mut conn, now);
        let first_tag = first.tag();
        conn.begin_pending(
            first,
            now.checked_sub(INFERENCE_TIMEOUT).unwrap(),
            AudioBuf::new(),
        );
        let Tick::Timeout(elapsed) = conn.on_timer(now, &c) else {
            panic!("expected timeout");
        };
        conn.deliver(reg, Err(crate::inference::timeout_error(elapsed)), &c);
        assert!(!conn.has_pending());

        push_frames(&mut conn, 2);
        let second = flush_now(&mut conn, now);
        let second_tag = second.tag();
        assert_eq!((first_tag, second_tag), (1, 4));
        conn.begin_pending(second, now, AudioBuf::new());

        conn.on_done(reg, first_tag, infer_ok(), &c);
        assert!(conn.has_pending(), "stale result consumed the new batch");
        conn.on_done(reg, second_tag, infer_ok(), &c);
        assert!(!conn.has_pending());
    }

    fn upgrade(conn: &mut Conn, client: &mut StdStream, reg: &Registry) {
        client
            .write_all(
                b"GET /ws/stt HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
                  Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
            )
            .unwrap();
        for _ in 0..200 {
            if conn.ws.is_some() {
                break;
            }
            assert!(matches!(
                conn.on_ready(reg, true, false, false, &mut [0u8; 4096]),
                Outcome::Keep
            ));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(conn.ws.is_some(), "handshake did not complete");
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            client.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
        }
    }

    fn masked_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
        let mask = [0x12, 0x34, 0x56, 0x78];
        let mut out = vec![0x80 | opcode];
        if payload.len() < 126 {
            out.push(0x80 | payload.len() as u8);
        } else {
            out.push(0x80 | 126);
            out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        }
        out.extend_from_slice(&mask);
        out.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        out
    }

    fn pump_until(conn: &mut Conn, reg: &Registry, done: impl Fn(&Conn) -> bool) {
        for _ in 0..200 {
            assert!(matches!(
                conn.on_ready(reg, true, false, false, &mut [0u8; 4096]),
                Outcome::Keep
            ));
            if done(conn) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("condition not reached");
    }

    #[test]
    fn frames_split_across_reads_or_sharing_one_read_are_buffered() {
        let poll = Poll::new().unwrap();
        let (mut conn, mut client) = conn_pair(&poll);
        let reg = poll.registry();
        upgrade(&mut conn, &mut client, reg);
        client
            .write_all(&masked_frame(0x1, br#"{"type":"start"}"#))
            .unwrap();
        pump_until(&mut conn, reg, |c| c.started);

        let frame = masked_frame(0x2, &[7u8; FRAME_BYTES]);
        client.write_all(&frame[..300]).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        assert!(matches!(
            conn.on_ready(reg, true, false, false, &mut [0u8; 4096]),
            Outcome::Keep
        ));
        assert_eq!(conn.seq, 0);
        client.write_all(&frame[300..]).unwrap();
        pump_until(&mut conn, reg, |c| c.seq == 1);

        let mut two = frame.clone();
        two.extend_from_slice(&frame);
        client.write_all(&two).unwrap();
        pump_until(&mut conn, reg, |c| c.seq == 3);
        assert_eq!(conn.audio.pcm().len(), 3 * FRAME_BYTES);
        assert!(conn.audio.pcm().iter().all(|b| *b == 7));

        client
            .write_all(&masked_frame(0x2, &[0u8; FRAME_BYTES - 1]))
            .unwrap();
        let mut closed = false;
        for _ in 0..200 {
            if matches!(
                conn.on_ready(reg, true, false, false, &mut [0u8; 4096]),
                Outcome::Close
            ) {
                closed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(closed, "wrong-size frame did not close");
        let mut close_head = [0u8; 4];
        client.read_exact(&mut close_head).unwrap();
        assert_eq!(close_head, [0x88, 2 + 27, 0x03, 0xEB]);
    }

    /// One event carrying readable + read-closed and nothing after it, as edge-triggered epoll
    /// delivers when data and FIN are queued before the loop reads.
    fn closes_on_single_peer_closed_event(payload: &[u8]) {
        let poll = Poll::new().unwrap();
        let (mut conn, mut client) = conn_pair(&poll);
        let reg = poll.registry();
        upgrade(&mut conn, &mut client, reg);
        client.write_all(payload).unwrap();
        client.shutdown(std::net::Shutdown::Write).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        assert!(matches!(
            conn.on_ready(reg, true, true, false, &mut [0u8; 4096]),
            Outcome::Close
        ));
    }

    #[test]
    fn start_then_tcp_close_is_seen_in_one_event() {
        closes_on_single_peer_closed_event(&masked_frame(0x1, br#"{"type":"start"}"#));
    }

    #[test]
    fn whole_frames_then_tcp_close_is_seen_in_one_event() {
        let mut bytes = masked_frame(0x1, br#"{"type":"start"}"#);
        bytes.extend(masked_frame(0x2, &[1u8; FRAME_BYTES]));
        bytes.extend(masked_frame(0x2, &[1u8; FRAME_BYTES]));
        closes_on_single_peer_closed_event(&bytes);
    }

    #[test]
    fn partial_frame_then_tcp_close_is_seen_in_one_event() {
        let mut bytes = masked_frame(0x1, br#"{"type":"start"}"#);
        bytes.extend(&masked_frame(0x2, &[1u8; FRAME_BYTES])[..100]);
        closes_on_single_peer_closed_event(&bytes);
    }

    #[test]
    fn readable_and_writable_event_still_reads_close() {
        let poll = Poll::new().unwrap();
        let (mut conn, mut client) = conn_pair(&poll);
        let reg = poll.registry();
        upgrade(&mut conn, &mut client, reg);

        let mut ws = WebSocket::from_raw_socket(client, Role::Client, None);
        ws.send(Message::Text(r#"{"type":"start"}"#.into()))
            .unwrap();
        ws.close(None).unwrap();

        let mut closed = false;
        for _ in 0..200 {
            if matches!(
                conn.on_ready(reg, true, false, true, &mut [0u8; 4096]),
                Outcome::Close
            ) {
                closed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(conn.started, "start message was not read");
        assert!(closed, "client Close was not processed");
    }

    /// Stands in for a socket: `tungstenite` reads the script and its replies are recorded.
    struct Script {
        input: std::io::Cursor<Vec<u8>>,
        replies: Vec<u8>,
    }

    impl Read for Script {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.input.read(buf)
        }
    }

    impl Write for Script {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.replies.write(buf)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// The contract with `tungstenite` reading every byte: the audio accepted and the replies sent.
    fn reference(input: Vec<u8>) -> (Vec<u8>, Vec<u8>) {
        let script = Script {
            input: std::io::Cursor::new(input),
            replies: Vec::new(),
        };
        let mut ws = WebSocket::from_raw_socket(script, Role::Server, None);
        let (mut started, mut audio) = (false, Vec::new());
        let refused = loop {
            match ws.read() {
                Ok(Message::Text(t)) if !started && t.as_str() == r#"{"type":"start"}"# => {
                    started = true;
                }
                Ok(Message::Text(_)) if started => {
                    break Some((CloseCode::Protocol, REASON_TEXT_AFTER_START));
                }
                Ok(Message::Text(_)) => break Some((CloseCode::Protocol, REASON_NEED_START)),
                Ok(Message::Binary(_)) if !started => {
                    break Some((CloseCode::Protocol, REASON_NEED_START));
                }
                Ok(Message::Binary(p)) if p.len() == FRAME_BYTES => audio.extend_from_slice(&p),
                Ok(Message::Binary(_)) => {
                    break Some((CloseCode::Unsupported, REASON_BAD_FRAME_SIZE));
                }
                Ok(Message::Close(_)) => {
                    let _ = ws.close(None);
                    break None;
                }
                Ok(_) => {}
                Err(_) => break None,
            }
        };
        if let Some((code, reason)) = refused {
            let reason = reason.into();
            let _ = ws.close(Some(CloseFrame { code, reason }));
        }
        let _ = ws.flush();
        (audio, ws.get_ref().replies.clone())
    }

    fn random_frame(rng: &mut impl rand::Rng) -> Vec<u8> {
        use rand::RngExt;
        let mut payload = vec![0u8; FRAME_BYTES];
        rng.fill_bytes(&mut payload);
        let short = rng.random_range(0..125);
        match rng.random_range(0..100) {
            0..70 => masked_frame(0x2, &payload),
            70..80 => masked_frame(0x9, &payload[..short]),
            80..84 => masked_frame(0xA, &payload[..short]),
            // An audio-sized message in two fragments, with a ping between them.
            84..90 => {
                let mut out = masked_frame(0x2, &payload[..300]);
                out[0] &= !0x80;
                out.extend(masked_frame(0x9, b"mid"));
                out.extend(masked_frame(0x0, &payload[300..]));
                out
            }
            // 640 bytes with the length in the 8-byte form.
            90..94 => {
                let frame = masked_frame(0x2, &payload);
                let mut out = vec![0x82, 0x80 | 127];
                out.extend_from_slice(&(FRAME_BYTES as u64).to_be_bytes());
                out.extend_from_slice(&frame[4..]);
                out
            }
            94 => masked_frame(0x2, &payload[..short]),
            95 => masked_frame(0x2, &[1u8; 5000]),
            96 => masked_frame(0x1, b"late text"),
            97 => masked_frame(0x8, &1000u16.to_be_bytes()),
            // A fragment left open, so the audio frame behind it is a protocol error.
            98 => {
                let mut out = masked_frame(0x2, &payload);
                out[0] &= !0x80;
                out
            }
            // Audio with a reserved bit set, or without a mask.
            _ => {
                let mut out = masked_frame(0x2, &payload);
                if rng.random() {
                    out[0] |= 0x40;
                } else {
                    out[1] &= !0x80;
                    out.drain(4..8);
                }
                out
            }
        }
    }

    /// Audio frames skip `tungstenite`; this checks that nobody can tell, whatever surrounds them
    /// and wherever the reads split the stream.
    #[test]
    fn any_frame_sequence_is_handled_as_tungstenite_alone_would() {
        use rand::{RngExt, SeedableRng};
        let poll = Poll::new().unwrap();
        for seed in 0..200 {
            let mut rng = rand::rngs::StdRng::seed_from_u64(seed);
            let mut input = Vec::new();
            if rng.random_range(0..20) != 0 {
                input.extend(masked_frame(0x1, br#"{"type":"start"}"#));
            }
            for _ in 0..rng.random_range(1..40) {
                input.extend(random_frame(&mut rng));
            }
            if rng.random_range(0..4) == 0 {
                input.truncate(rng.random_range(1..=input.len()));
            }

            let (mut conn, mut client) = conn_pair(&poll);
            upgrade(&mut conn, &mut client, poll.registry());
            client.write_all(&input).unwrap();
            client.shutdown(std::net::Shutdown::Write).unwrap();
            let mut scratch = vec![0; rng.random_range(700..3000)];
            let mut closed = false;
            for _ in 0..400 {
                if matches!(
                    conn.on_ready(poll.registry(), true, true, false, &mut scratch),
                    Outcome::Close
                ) {
                    closed = true;
                    break;
                }
                assert!(conn.carry.len() < 648, "seed {seed}");
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(closed, "seed {seed}");

            let (audio, replies) = reference(input);
            assert!(conn.audio.pcm() == audio, "seed {seed}: audio differs");
            assert_eq!(conn.seq as usize * FRAME_BYTES, audio.len(), "seed {seed}");
            drop(conn);
            let mut got = Vec::new();
            // Closing with input unread resets the connection, so what arrived may be cut short.
            let whole = client.read_to_end(&mut got).is_ok();
            assert!(
                if whole {
                    got == replies
                } else {
                    replies.starts_with(&got)
                },
                "seed {seed}: replies differ"
            );
        }
    }
}
