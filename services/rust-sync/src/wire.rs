use std::io::{self, Read, Write};

use crate::socket::Socket;

/// The socket as `tungstenite` sees it: it reads only the bytes it is fed and writes to the socket.
pub struct Wire {
    socket: Socket,
    fed: Vec<u8>,
    read: usize,
}

impl Wire {
    pub fn new(socket: Socket) -> Self {
        Self {
            socket,
            fed: Vec::new(),
            read: 0,
        }
    }

    pub fn socket(&mut self) -> &mut Socket {
        &mut self.socket
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.fed.extend_from_slice(bytes);
    }
}

impl Read for Wire {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut left = &self.fed[self.read..];
        if left.is_empty() {
            self.fed.clear();
            self.read = 0;
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let n = left.read(buf)?;
        self.read += n;
        Ok(n)
    }
}

impl Write for Wire {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.socket.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.socket.flush()
    }
}
