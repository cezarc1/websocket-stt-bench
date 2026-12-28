//! Two-thread mio gateway: a WebSocket epoll loop (thread A) and a dedicated inference loop (thread B).

mod audio;
mod config;
mod framing;
mod http;
mod inference;
mod protocol;
mod server;
mod session;
mod socket;
mod wire;

use std::io;
use std::net::{SocketAddr, TcpListener as StdListener, ToSocketAddrs};

use mio::net::TcpListener;
use mio::{Interest, Poll, Waker};
use socket2::{Domain, Socket, Type};

use crate::config::{Config, LISTEN_BACKLOG};
use crate::server::{LISTENER, RESULT, Server};

fn main() -> io::Result<()> {
    let config = Config::from_env();
    let inference_addr = resolve(&config);
    let mut listener = bind_listener(config.port)?;

    eprintln!(
        "{{\"runtime\":\"rust-sync\",\"model\":\"evented two-thread (ws-loop + inference-loop, no async runtime)\",\"port\":{},\"inference\":\"{}\",\"inference_clients\":{},\"flush_interval_ms\":{}}}",
        config.port,
        inference_addr,
        config.inference_clients,
        config.flush_interval.as_millis()
    );

    let poll = Poll::new()?;
    poll.registry()
        .register(&mut listener, LISTENER, Interest::READABLE)?;
    let a_waker = Waker::new(poll.registry(), RESULT)?;
    let (infer, done_rx) = inference::spawn(
        inference_addr,
        config.inference_clients,
        config.clone(),
        a_waker,
    )?;

    Server::new(poll, listener, infer, done_rx, config).run()
}

fn resolve(config: &Config) -> SocketAddr {
    (config.inference_host.as_str(), config.inference_port)
        .to_socket_addrs()
        .ok()
        .and_then(|mut it| it.next())
        .unwrap_or_else(|| panic!("cannot resolve {}", config.inference_host))
}

fn bind_listener(port: u16) -> io::Result<TcpListener> {
    let addr: SocketAddr = ([0, 0, 0, 0], port).into();
    let socket = Socket::new(Domain::IPV4, Type::STREAM, None)?;
    socket.set_reuse_address(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&addr.into())?;
    socket.listen(LISTEN_BACKLOG)?;
    Ok(TcpListener::from_std(StdListener::from(socket)))
}
