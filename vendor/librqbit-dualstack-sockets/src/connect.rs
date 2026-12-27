use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

use socket2::SockRef;

use crate::{Error, bind_device::BindDevice};

// Minnow change to 0.7.0: let the application choose a device per outgoing
// peer without relaying the byte stream.
pub type Connector = dyn Fn(SocketAddr) -> futures::future::BoxFuture<'static, crate::Result<tokio::net::TcpStream>>
    + Send
    + Sync;
pub static BOUND_CONNECTOR: std::sync::OnceLock<Box<Connector>> = std::sync::OnceLock::new();

// Minnow only opts in for system-routed peers. The kernel path manager
// can otherwise add subflows outside an explicit device binding.
#[cfg(target_os = "linux")]
mod multipath {
    use std::sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    };
    use tokio::net::TcpStream;

    static ENABLED: AtomicBool = AtomicBool::new(false);
    type Observer = dyn Fn(&TcpStream) + Send + Sync;
    pub static MULTIPATH_OBSERVER: OnceLock<Box<Observer>> = OnceLock::new();

    pub fn set_multipath(enabled: bool) {
        ENABLED.store(enabled, Ordering::Relaxed);
    }

    pub(crate) fn enabled() -> bool {
        ENABLED.load(Ordering::Relaxed)
    }

    pub(crate) fn observe(stream: &TcpStream) {
        if let Some(observe) = MULTIPATH_OBSERVER.get() {
            observe(stream);
        }
    }
}
#[cfg(target_os = "linux")]
pub use multipath::*;

#[derive(Clone, Copy, Debug, Default)]
pub struct ConnectOpts<'a> {
    pub source_port: Option<u16>,
    pub bind_device: Option<&'a BindDevice>,
}

pub async fn tcp_connect<'a>(
    addr: SocketAddr,
    opts: ConnectOpts<'a>,
) -> crate::Result<tokio::net::TcpStream> {
    if opts.bind_device.is_some()
        && opts.source_port.is_none()
        && let Some(connect) = BOUND_CONNECTOR.get()
    {
        return connect(addr).await;
    }
    #[cfg(target_os = "linux")]
    if opts.bind_device.is_none() && opts.source_port.is_none() && enabled() {
        use socket2::{Domain, Protocol, Socket, Type};
        use tokio::{
            net::TcpSocket,
            time::{Duration, timeout},
        };

        // Linux transparently negotiates ordinary TCP with legacy peers.
        // Bound the SYN wait for middleboxes that discard MP_CAPABLE.
        let dial = async {
            let socket = Socket::new(
                Domain::for_address(addr),
                Type::STREAM,
                Some(Protocol::MPTCP),
            )?;
            socket.set_nonblocking(true)?;
            TcpSocket::from_std_stream(socket.into())
                .connect(addr)
                .await
        };
        let stream = match timeout(Duration::from_millis(1500), dial).await {
            Ok(Ok(stream)) => stream,
            Ok(Err(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NetworkUnreachable
                        | std::io::ErrorKind::HostUnreachable
                        | std::io::ErrorKind::ConnectionRefused
                ) =>
            {
                return Err(Error::Connect(e));
            }
            _ => tcp_connect_direct(addr, opts).await?,
        };
        observe(&stream);
        return Ok(stream);
    }
    tcp_connect_direct(addr, opts).await
}

pub async fn tcp_connect_direct(
    addr: SocketAddr,
    opts: ConnectOpts<'_>,
) -> crate::Result<tokio::net::TcpStream> {
    let (sock, bind_addr) = if addr.is_ipv6() {
        (
            tokio::net::TcpSocket::new_v6().map_err(Error::SocketNew)?,
            SocketAddr::from((Ipv6Addr::UNSPECIFIED, opts.source_port.unwrap_or(0))),
        )
    } else {
        (
            tokio::net::TcpSocket::new_v4().map_err(Error::SocketNew)?,
            SocketAddr::from((Ipv4Addr::UNSPECIFIED, opts.source_port.unwrap_or(0))),
        )
    };
    let sref = SockRef::from(&sock);

    if let Some(bd) = opts.bind_device {
        bd.bind_sref(&sref, addr.is_ipv6())?;
    }

    if bind_addr.port() > 0 {
        #[cfg(not(windows))]
        sref.set_reuse_port(true).map_err(Error::ReusePort)?;
        sref.set_reuse_address(true).map_err(Error::ReuseAddress)?;
        sref.bind(&bind_addr.into()).map_err(Error::Bind)?;
    }

    sock.connect(addr).await.map_err(Error::Connect)
}
