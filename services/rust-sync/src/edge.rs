use std::io::{self, Read, Write};

/// Under edge-triggered epoll a short read means the socket was drained, so the follow-up
/// read that would only return `EAGAIN` is answered here; `rearm` on the next readiness event.
/// Not when the peer closed: the short read may consume the FIN and no further edge follows.
pub struct ShortReadStream<S> {
    inner: S,
    drained: bool,
    latch: bool,
}

impl<S> ShortReadStream<S> {
    pub fn new(inner: S) -> Self {
        Self {
            inner,
            drained: false,
            latch: true,
        }
    }

    pub fn rearm(&mut self, peer_closed: bool) {
        self.drained = false;
        self.latch = !peer_closed;
    }

    pub fn get_mut(&mut self) -> &mut S {
        &mut self.inner
    }
}

impl<S: Read> Read for ShortReadStream<S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.drained {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let result = self.inner.read(buf);
        if !self.latch {
            return result;
        }
        match &result {
            Ok(n) if *n > 0 && *n < buf.len() => self.drained = true,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => self.drained = true,
            _ => {}
        }
        result
    }
}

impl<S: Write> Write for ShortReadStream<S> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;

    struct Chunks {
        chunks: VecDeque<Vec<u8>>,
        calls: usize,
    }

    impl Read for Chunks {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.calls += 1;
            let Some(mut chunk) = self.chunks.pop_front() else {
                return Err(io::ErrorKind::WouldBlock.into());
            };
            let n = chunk.len().min(buf.len());
            if n < chunk.len() {
                self.chunks.push_front(chunk.split_off(n));
            }
            buf[..n].copy_from_slice(&chunk[..n]);
            Ok(n)
        }
    }

    #[test]
    fn short_read_skips_the_next_syscall_until_rearmed() {
        let mut s = ShortReadStream::new(Chunks {
            chunks: VecDeque::from([vec![1; 3], vec![2; 3]]),
            calls: 0,
        });
        let mut buf = [0u8; 8];
        assert_eq!(s.read(&mut buf).unwrap(), 3);
        assert_eq!(
            s.read(&mut buf).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert_eq!(s.get_mut().calls, 1);
        s.rearm(false);
        assert_eq!(s.read(&mut buf).unwrap(), 3);
        assert_eq!(buf[0], 2);
    }

    #[test]
    fn peer_closed_pass_reads_through_to_eof() {
        let mut s = ShortReadStream::new(Chunks {
            chunks: VecDeque::from([vec![1; 3], Vec::new()]),
            calls: 0,
        });
        s.rearm(true);
        let mut buf = [0u8; 8];
        assert_eq!(s.read(&mut buf).unwrap(), 3);
        assert_eq!(s.read(&mut buf).unwrap(), 0);
    }

    #[test]
    fn full_read_keeps_reading() {
        let mut s = ShortReadStream::new(Chunks {
            chunks: VecDeque::from([vec![1; 10]]),
            calls: 0,
        });
        let mut buf = [0u8; 4];
        assert_eq!(s.read(&mut buf).unwrap(), 4);
        assert_eq!(s.read(&mut buf).unwrap(), 4);
        assert_eq!(s.read(&mut buf).unwrap(), 2);
        assert!(s.read(&mut buf).is_err());
        assert_eq!(s.get_mut().calls, 3);
    }
}
