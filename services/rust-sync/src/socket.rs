use std::io::{self, Read, Write};

use mio::net::TcpStream;

/// A client socket whose reads skip glibc's `recv` wrapper. The wrapper is a thread cancellation
/// point, so in a process with two threads each call first runs a locked compare-and-swap. Rust
/// never cancels threads. The system call and its results are the same.
pub struct Socket(pub TcpStream);

impl Read for Socket {
    #[cfg(target_os = "linux")]
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        use std::os::fd::AsRawFd;
        // SAFETY: the pointer and length describe `buf`, which is borrowed mutably for the whole
        // call, and the two null pointers say that the peer's address is not wanted.
        let n = unsafe {
            libc::syscall(
                libc::SYS_recvfrom,
                self.0.as_raw_fd(),
                buf.as_mut_ptr(),
                buf.len(),
                0,
                std::ptr::null_mut::<libc::sockaddr>(),
                std::ptr::null_mut::<libc::socklen_t>(),
            )
        };
        // Failure is -1 with the reason in `errno`, as with `recv`.
        usize::try_from(n).map_err(|_| io::Error::last_os_error())
    }

    #[cfg(not(target_os = "linux"))]
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Write for Socket {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

#[cfg(test)]
mod tests {
    use std::net::{TcpListener, TcpStream as StdStream};
    use std::time::Duration;

    use super::*;

    fn pair() -> (Socket, StdStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let peer = StdStream::connect(listener.local_addr().unwrap()).unwrap();
        let (ours, _) = listener.accept().unwrap();
        ours.set_nonblocking(true).unwrap();
        (Socket(TcpStream::from_std(ours)), peer)
    }

    fn read_soon(socket: &mut Socket, buf: &mut [u8]) -> io::Result<usize> {
        for _ in 0..400 {
            match socket.read(buf) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                result => return result,
            }
        }
        panic!("nothing arrived");
    }

    #[test]
    fn data_would_block_and_end_of_stream_are_told_apart() {
        let (mut socket, mut peer) = pair();
        let mut buf = [0u8; 8];
        let empty = socket.read(&mut buf).unwrap_err();
        assert_eq!(empty.kind(), io::ErrorKind::WouldBlock);
        peer.write_all(b"0123456789").unwrap();
        assert_eq!(read_soon(&mut socket, &mut buf[..4]).unwrap(), 4);
        assert_eq!(&buf, b"0123\0\0\0\0");
        drop(peer);
        assert_eq!(read_soon(&mut socket, &mut buf).unwrap(), 6);
        assert_eq!(read_soon(&mut socket, &mut buf).unwrap(), 0);
    }

    #[test]
    fn a_reset_connection_is_reported_as_one() {
        let (mut socket, peer) = pair();
        socket.write_all(b"never read").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        // Closing with unread input makes the peer send a reset.
        drop(peer);
        let error = read_soon(&mut socket, &mut [0u8; 8]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::ConnectionReset);
    }
}
