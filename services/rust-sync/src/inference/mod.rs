mod error;
mod pool;
mod response;
mod slot;

use std::io;
use std::net::SocketAddr;
use std::sync::mpsc::{Receiver, Sender};

use mio::{Poll, Waker};

use crate::audio::AudioBuf;
use crate::config::Config;
use crate::protocol::InferResponse;

pub(crate) use error::{InferError, timeout_error};

pub(crate) enum Cmd {
    /// A batch is ready; run one inference for `owner`.
    Submit {
        owner: usize,
        /// Echoed in [`Done`] so a result landing after a local timeout is discarded.
        tag: u64,
        audio: AudioBuf,
        cpu_passes: u32,
    },
    Abort {
        owner: usize,
    },
}

pub(crate) struct Done {
    pub(crate) owner: usize,
    pub(crate) tag: u64,
    pub(crate) result: Result<InferResponse, InferError>,
    /// The batch's buffer, handed back for reuse.
    pub(crate) audio: AudioBuf,
}

/// Commands queue without waking thread B; the loop calls [`InferHandle::wake`] once per pass.
pub(crate) struct InferHandle {
    tx: Sender<Cmd>,
    b_waker: Waker,
    queued: bool,
}

impl InferHandle {
    pub(crate) fn submit(&mut self, owner: usize, tag: u64, audio: AudioBuf, cpu_passes: u32) {
        let _ = self.tx.send(Cmd::Submit {
            owner,
            tag,
            audio,
            cpu_passes,
        });
        self.queued = true;
    }

    pub(crate) fn abort(&mut self, owner: usize) {
        let _ = self.tx.send(Cmd::Abort { owner });
        self.queued = true;
    }

    pub(crate) fn wake(&mut self) {
        if std::mem::take(&mut self.queued) {
            let _ = self.b_waker.wake();
        }
    }
}

pub(crate) fn spawn(
    addr: SocketAddr,
    size: usize,
    config: Config,
    a_waker: Waker,
) -> io::Result<(InferHandle, Receiver<Done>)> {
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<Cmd>();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<Done>();

    slot::check_head_fits(&config);
    let poll = Poll::new()?;
    let b_waker = Waker::new(poll.registry(), pool::B_WAKE)?;

    std::thread::Builder::new()
        .name("stt-inference".to_owned())
        .spawn(move || pool::run(poll, addr, size, config, cmd_rx, done_tx, a_waker))?;

    Ok((
        InferHandle {
            tx: cmd_tx,
            b_waker,
            queued: false,
        },
        done_rx,
    ))
}
