//! Link selection is per outbound peer. All links share rqbit's piece picker,
//! rate limits and storage. Only Linux-managed routing may use Multipath TCP.
#[cfg(target_os = "linux")]
use crate::mptcp;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;
use anyhow::{Result, ensure};
use librqbit_dualstack_sockets::{self as sockets, BindDevice, ConnectOpts};
#[cfg(target_os = "macos")]
pub use macos::counters;
#[cfg(target_os = "macos")]
use macos::tcp_info;
#[cfg(target_os = "linux")]
use nix::{
    getsockopt_impl, setsockopt_impl, sockopt_impl,
    sys::socket::{getsockopt, setsockopt},
};
#[cfg(unix)]
use nix::{ifaddrs::getifaddrs, libc, net::if_::InterfaceFlags};
use serde::{Deserialize, Serialize};
use socket2::{SockRef, Socket};
use std::{
    collections::BTreeMap,
    io,
    net::{Shutdown, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::net::TcpStream;
#[cfg(windows)]
pub use windows::counters;
#[cfg(windows)]
use windows::{interfaces, tcp_info};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Role {
    Use,
    Backup,
}

// An empty selection preserves the original system routing policy.
pub type Policy = BTreeMap<String, Role>;

// Keep existing links.json interface maps readable. An explicit mode keeps
// kernel-managed subflows separate from Off, Use and Backup restrictions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Routing {
    Multipath,
    #[serde(untagged)]
    Links(Policy),
}

impl Routing {
    pub fn selection(&self) -> &Policy {
        static EMPTY: Policy = Policy::new();
        match self {
            Self::Links(links) => links,
            Self::Multipath => &EMPTY,
        }
    }

    pub fn manual(&self) -> bool {
        !self.selection().is_empty()
    }
}

#[cfg(windows)]
const NAME_LIMIT: usize = 256 * 4;
#[cfg(unix)]
const NAME_LIMIT: usize = libc::IFNAMSIZ - 1;

pub fn validate(policy: &Policy) -> Result<()> {
    ensure!(
        policy.is_empty() || policy.values().any(|r| *r == Role::Use),
        "Select a primary connection for your backups"
    );
    ensure!(
        policy.keys().all(|name| !name.is_empty()
            && name.len() <= NAME_LIMIT
            && !name.chars().any(char::is_control)),
        "Invalid connection name"
    );
    Ok(())
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Link {
    pub name: String,
    pub online: bool,
    pub role: Option<Role>,
    pub enabled: bool,
    pub peers: usize,
    pub rate: [u64; 2],
    pub delay_ms: u32,
    pub managing_delay: bool,
}

#[derive(Default, Clone, Copy)]
struct Families {
    v4: bool,
    v6: bool,
}

#[cfg(unix)]
fn interfaces() -> Result<BTreeMap<String, Families>> {
    let mut map = BTreeMap::<String, Families>::new();
    for item in getifaddrs()? {
        let name = item.interface_name;
        if item.flags.contains(InterfaceFlags::IFF_LOOPBACK)
            || ["veth", "docker", "br-", "virbr"]
                .iter()
                .any(|p| name.starts_with(p))
        {
            continue;
        }
        let Some(addr) = item.address else { continue };
        let v4 = addr
            .as_sockaddr_in()
            .is_some_and(|a| !a.ip().is_link_local() && !a.ip().is_loopback());
        let v6 = addr
            .as_sockaddr_in6()
            .is_some_and(|a| !a.ip().is_unicast_link_local() && !a.ip().is_loopback());
        if v4 || v6 {
            let family = map.entry(name).or_default();
            if item
                .flags
                .contains(InterfaceFlags::IFF_RUNNING | InterfaceFlags::IFF_UP)
            {
                family.v4 |= v4;
                family.v6 |= v6;
            }
        }
    }
    Ok(map)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MultipathStats {
    pub multipath: usize,
    pub tcp: usize,
    pub max_paths: usize,
    pub delayed: bool,
}

struct TcpInfo {
    bytes: [u64; 2],
    rtt: u32,
    #[cfg(not(target_os = "macos"))]
    min_rtt: u32,
}

// Sample and tune the peer through a duplicated descriptor, outside the
// packet path. Dropping rqbit's OwnedWriteHalf sends FIN, so prune non-live sockets.
struct Peer {
    socket: Socket,
    bytes: [u64; 2],
    #[cfg(target_os = "linux")]
    window: Window,
    #[cfg(target_os = "macos")]
    min_rtt: u32,
}

#[cfg(target_os = "linux")]
sockopt_impl!(
    WindowClamp,
    Both,
    libc::IPPROTO_TCP,
    libc::TCP_WINDOW_CLAMP,
    libc::c_int
);

#[cfg(target_os = "linux")]
#[derive(Default)]
struct Window {
    original: Option<i32>,
    pressure: u8,
    peak: f64,
    limit: i32,
}

#[cfg(target_os = "linux")]
impl Window {
    fn tune(&mut self, socket: &Socket, rate: f64, baseline: u32, extra: u32, balanced: bool) {
        if !balanced {
            if let Some(value) = self.original
                && setsockopt(socket, WindowClamp, &value).is_err()
            {
                return; // Retry restoring the original window on the next sample.
            }
            *self = Self::default();
            return;
        }
        self.peak = rate.max(self.peak * 0.99);
        if rate < 16384. || baseline == u32::MAX || baseline == 0 {
            return;
        }
        self.pressure = if extra > 20 {
            (self.pressure + 1).min(3)
        } else {
            self.pressure.saturating_sub(1)
        };
        // Limit how many bytes each sender can have in flight.
        // Keep a baseline bandwidth-delay product plus a little headroom.
        let next = if self.pressure >= 2 {
            (self.peak * (baseline as f64 / 1e6 + 0.009)).max(4096.) as i32
        } else if self.limit > 0 && extra < 8 {
            self.limit.saturating_add(self.limit / 8)
        } else {
            return;
        };
        if self.original.is_none() {
            self.original = getsockopt(socket, WindowClamp).ok().filter(|n| *n > 0);
        }
        if let Some(n) = self.original {
            let target = next.min(n);
            if self.limit.abs_diff(target) > (self.limit / 10) as u32
                && setsockopt(socket, WindowClamp, &target).is_ok()
            {
                self.limit = target;
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn tcp_info(socket: &Socket) -> Option<TcpInfo> {
    use std::os::fd::AsRawFd;
    let mut len = std::mem::size_of::<libc::tcp_info>() as libc::socklen_t;
    // SAFETY: tcp_info contains integer fields only. The zeroed tail is valid
    // on older kernels, and getsockopt receives exactly the buffer's capacity.
    unsafe {
        let mut info: libc::tcp_info = std::mem::zeroed();
        let rc = libc::getsockopt(
            socket.as_raw_fd(),
            libc::IPPROTO_TCP,
            libc::TCP_INFO,
            (&raw mut info).cast(),
            &mut len,
        );
        (rc == 0 && info.tcpi_state == 1).then_some(TcpInfo {
            bytes: [info.tcpi_bytes_received, info.tcpi_bytes_acked],
            rtt: info.tcpi_rtt,
            min_rtt: info.tcpi_min_rtt,
        })
    }
}

#[derive(Default)]
struct Path {
    link: Link,
    family: Families,
    peers: Vec<Peer>,
    pending: usize,
    throughput: f64,
}

impl Path {
    fn sample(&mut self, seconds: f64, _balanced: bool) {
        let mut delay = Vec::new();
        let mut delta = [0u64; 2];
        self.peers.retain_mut(|p| {
            if !self.link.enabled {
                let _ = p.socket.shutdown(Shutdown::Both);
                return false;
            }
            let Some(info) = tcp_info(&p.socket) else {
                return false;
            };
            let bytes = info.bytes;
            #[cfg(target_os = "macos")]
            if info.rtt > 0 {
                p.min_rtt = p.min_rtt.min(info.rtt);
            }
            #[cfg(target_os = "macos")]
            let baseline = p.min_rtt;
            #[cfg(not(target_os = "macos"))]
            let baseline = info.min_rtt;
            let extra = info.rtt.saturating_sub(baseline) / 1000;
            #[cfg(target_os = "linux")]
            p.window.tune(
                &p.socket,
                bytes[0].saturating_sub(p.bytes[0]) as f64 / seconds,
                baseline,
                extra,
                _balanced,
            );
            if bytes != p.bytes && baseline > 0 && baseline != u32::MAX {
                delay.push(extra);
            }
            for i in 0..2 {
                delta[i] += bytes[i].saturating_sub(p.bytes[i]);
            }
            p.bytes = bytes;
            true
        });
        self.link.peers = self.peers.len();
        #[cfg(target_os = "linux")]
        {
            self.link.managing_delay = self.peers.iter().any(|p| {
                p.window.limit > 0 && p.window.original.is_some_and(|max| p.window.limit < max)
            });
        }
        delay.sort_unstable();
        self.link.delay_ms = delay.get(delay.len() / 2).copied().unwrap_or(0);
        self.link.rate = delta.map(|n| (n as f64 / seconds) as u64);
        let rate = self.link.rate[0].max(self.link.rate[1]) as f64;
        self.throughput = if self.peers.is_empty() {
            0.
        } else {
            self.throughput * 0.7 + rate * 0.3
        };
    }

    fn score(&self) -> f64 {
        // Give every new path a peer before weighting by delivered rate.
        // Bound the bias so one unusually fast seeder cannot starve a link.
        let weight = (1. + self.throughput / 1_000_000.).sqrt().min(4.);
        let penalty = if self.link.delay_ms > 20 { 2. } else { 1. };
        (self.peers.len() + self.pending) as f64 * penalty / weight
    }
}

#[derive(Default)]
struct Pool {
    #[cfg(target_os = "linux")]
    monitor: mptcp::Monitor,
    paths: BTreeMap<String, Path>,
    last: Option<Instant>,
    generation: u64,
}

impl Pool {
    fn refresh(&mut self, policy: &Policy, mut available: BTreeMap<String, Families>) {
        for name in policy.keys() {
            available.entry(name.clone()).or_default();
        }
        let primary = available
            .iter()
            .any(|(name, f)| policy.get(name) == Some(&Role::Use) && (f.v4 || f.v6));
        self.paths.retain(|name, _| available.contains_key(name));
        for (name, family) in available {
            let path = self.paths.entry(name.clone()).or_default();
            path.family = family;
            let link = &mut path.link;
            link.name = name;
            link.online = family.v4 || family.v6;
            link.role = policy.get(&link.name).copied();
            link.enabled = link.online
                && match link.role {
                    Some(Role::Use) => true,
                    Some(Role::Backup) => !primary,
                    None => false,
                };
            if !link.enabled {
                path.sample(1., false);
            }
        }
    }

    fn pick(&mut self, v6: bool, tried: &[String]) -> Option<String> {
        let (name, path) = self
            .paths
            .iter_mut()
            .filter(|(name, p)| {
                p.link.enabled
                    && !tried.contains(name)
                    && if v6 { p.family.v6 } else { p.family.v4 }
            })
            .min_by(|(_, a), (_, b)| a.score().total_cmp(&b.score()))?;
        path.pending += 1;
        Some(name.clone())
    }
}

#[derive(Clone, Default)]
pub struct Network(Arc<Mutex<Pool>>);

// The engine cancels outstanding dial futures on pause and timeout.
struct Attempt {
    network: Network,
    name: String,
    generation: u64,
}
impl Drop for Attempt {
    fn drop(&mut self) {
        let mut pool = self.network.0.lock().unwrap();
        if pool.generation == self.generation
            && let Some(path) = pool.paths.get_mut(&self.name)
        {
            path.pending = path.pending.saturating_sub(1);
        }
    }
}

impl Network {
    pub fn install(&self) {
        let network = self.clone();
        let set = sockets::BOUND_CONNECTOR.set(Box::new(move |addr| {
            let network = network.clone();
            Box::pin(async move { network.connect(addr).await })
        }));
        assert!(set.is_ok(), "Only one peer router per Minnow process");
        #[cfg(target_os = "linux")]
        {
            let network = self.clone();
            let set = sockets::MULTIPATH_OBSERVER.set(Box::new(move |stream| {
                network.0.lock().unwrap().monitor.track(stream);
            }));
            assert!(set.is_ok(), "Only one peer observer per Minnow process");
        }
    }

    #[cfg(target_os = "linux")]
    pub fn multipath_stats(&self) -> MultipathStats {
        self.0.lock().unwrap().monitor.sample()
    }

    pub fn refresh(&self, policy: &Policy) -> Result<()> {
        let available = interfaces()?;
        self.0.lock().unwrap().refresh(policy, available);
        Ok(())
    }

    pub fn clear_selection(&self) {
        self.0.lock().unwrap().paths.clear();
    }

    pub fn reset(&self) {
        let mut pool = self.0.lock().unwrap();
        pool.generation += 1;
        #[cfg(target_os = "linux")]
        {
            pool.monitor = mptcp::Monitor::default();
        }
        pool.last = None;
        for path in pool.paths.values_mut() {
            path.pending = 0;
            path.peers.clear();
            path.sample(1., false);
        }
    }

    pub fn links(&self) -> Vec<Link> {
        self.0
            .lock()
            .unwrap()
            .paths
            .values()
            .map(|p| p.link.clone())
            .collect()
    }

    pub fn sample(&self, balanced: bool) {
        let now = Instant::now();
        let mut pool = self.0.lock().unwrap();
        let dt = pool
            .last
            .replace(now)
            .map_or(1., |t| now.duration_since(t).as_secs_f64().max(0.1));
        for path in pool.paths.values_mut().filter(|p| p.link.enabled) {
            path.sample(dt, balanced);
        }
    }

    async fn connect(&self, addr: SocketAddr) -> sockets::Result<TcpStream> {
        let mut tried = Vec::new();
        let mut error = sockets::Error::Connect(io::ErrorKind::NetworkUnreachable.into());
        let generation = self.0.lock().unwrap().generation;
        loop {
            let attempt = {
                let mut pool = self.0.lock().unwrap();
                if generation != pool.generation {
                    return Err(error);
                }
                let Some(name) = pool.pick(addr.is_ipv6(), &tried) else {
                    return Err(error);
                };
                Attempt {
                    network: self.clone(),
                    name,
                    generation,
                }
            };
            tried.push(attempt.name.clone());
            let device = match BindDevice::new_from_name(&attempt.name) {
                Ok(device) => device,
                Err(e) => {
                    error = e;
                    continue;
                }
            };
            let opts = ConnectOpts {
                bind_device: Some(&device),
                source_port: None,
            };
            let dial = sockets::tcp_connect_direct(addr, opts);
            match tokio::time::timeout(Duration::from_secs(3), dial).await {
                Ok(Ok(stream)) => {
                    let reference = SockRef::from(&stream);
                    #[cfg(target_os = "linux")]
                    let _ = reference.set_tcp_user_timeout(Some(Duration::from_secs(15)));
                    let socket = reference.try_clone().map_err(sockets::Error::SocketNew)?;
                    let mut pool = self.0.lock().unwrap();
                    if pool.generation != generation {
                        return Err(error);
                    }
                    if let Some(path) = pool.paths.get_mut(&attempt.name)
                        && path.link.enabled
                    {
                        path.peers.push(Peer {
                            socket,
                            bytes: [0; 2],
                            #[cfg(target_os = "linux")]
                            window: Window::default(),
                            #[cfg(target_os = "macos")]
                            min_rtt: u32::MAX,
                        });
                        return Ok(stream);
                    }
                }
                Ok(Err(e)) => error = e,
                Err(_) => error = sockets::Error::Connect(io::ErrorKind::TimedOut.into()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn online(names: &[&str]) -> BTreeMap<String, Families> {
        names
            .iter()
            .map(|s| {
                (
                    s.to_string(),
                    Families {
                        v4: true,
                        v6: false,
                    },
                )
            })
            .collect()
    }

    #[test]
    fn saved_routes_preserve_interface_restrictions() {
        let saved = r#"{"eth0":"Backup","tun0":"Use"}"#;
        let route: Routing = serde_json::from_str(saved).unwrap();
        assert!(route.manual());
        assert_eq!(route.selection()["tun0"], Role::Use);
        assert_eq!(serde_json::to_string(&route).unwrap(), saved);
        for choice in [Routing::Multipath, Routing::Links(Policy::new())] {
            let json = serde_json::to_string(&choice).unwrap();
            assert_eq!(serde_json::from_str::<Routing>(&json).unwrap(), choice);
            assert!(!choice.manual());
        }
        assert!(serde_json::from_str::<Routing>(r#"{"eth0":"Invalid"}"#).is_err());
    }

    #[tokio::test]
    async fn native_peer_binding_uses_the_loopback_adapter() -> Result<()> {
        // Exercise each platform's actual adapter lookup and socket options
        // without contacting a public peer or changing any system routes.
        #[cfg(target_os = "linux")]
        let name = "lo";
        #[cfg(target_os = "macos")]
        let name = "lo0";
        #[cfg(windows)]
        let name = {
            use network_interface::{NetworkInterface, NetworkInterfaceConfig};
            &NetworkInterface::show()?
                .into_iter()
                .find(|nic| nic.addr.iter().any(|a| a.ip().is_loopback()))
                .expect("Windows loopback adapter")
                .name
        };
        let device = BindDevice::new_from_name(name)?;
        let opts = ConnectOpts {
            bind_device: Some(&device),
            source_port: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let peer = sockets::tcp_connect_direct(listener.local_addr()?, opts).await?;
        assert!(peer.local_addr()?.ip().is_loopback());
        let _ = interfaces()?;
        #[cfg(not(target_os = "linux"))]
        assert!(counters().is_some());
        Ok(())
    }

    #[test]
    fn concurrent_dials_spread_and_respect_family_and_policy() {
        let mut pool = Pool::default();
        let routes = Policy::from([
            ("a".into(), Role::Use),
            ("b".into(), Role::Use),
            ("c".into(), Role::Backup),
        ]);
        pool.refresh(&routes, online(&["a", "b", "c", "ignored"]));
        assert_eq!(pool.pick(false, &[]).as_deref(), Some("a"));
        assert_eq!(pool.pick(false, &[]).as_deref(), Some("b"));
        assert_eq!(pool.pick(true, &[]), None);
        assert_eq!(pool.pick(false, &["a".into(), "b".into()]), None);
        pool.paths.get_mut("a").unwrap().link.delay_ms = 45;
        assert_eq!(pool.pick(false, &[]).as_deref(), Some("b"));
        pool.paths.get_mut("a").unwrap().throughput = 12_000_000.;
        assert_eq!(pool.pick(false, &[]).as_deref(), Some("a"));
    }

    #[test]
    fn backup_only_while_all_primaries_are_down() {
        let mut pool = Pool::default();
        let policy = Policy::from([("main".into(), Role::Use), ("usb".into(), Role::Backup)]);
        for (names, expected) in [
            (&["main", "usb"][..], Some("main")),
            (&["usb"][..], Some("usb")),
            (&["other"][..], None),
            (&["main", "usb"][..], Some("main")),
        ] {
            pool.refresh(&policy, online(names));
            assert_eq!(pool.pick(false, &[]).as_deref(), expected);
        }
        assert!(validate(&Policy::from([("usb".into(), Role::Backup)])).is_err());
        assert!(validate(&Policy::from([("".into(), Role::Use)])).is_err());
    }

    #[test]
    fn cancellation_releases_only_the_original_reservation() {
        let network = Network::default();
        let policy = Policy::from([("main".into(), Role::Use)]);
        network
            .0
            .lock()
            .unwrap()
            .refresh(&policy, online(&["main"]));
        let reserve = || {
            let mut p = network.0.lock().unwrap();
            Attempt {
                name: p.pick(false, &[]).unwrap(),
                generation: p.generation,
                network: network.clone(),
            }
        };
        let first = reserve();
        network.reset();
        let next = reserve();
        drop(first);
        assert_eq!(network.0.lock().unwrap().paths["main"].pending, 1);
        drop(next);
        assert_eq!(network.0.lock().unwrap().paths["main"].pending, 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn receive_window_responds_to_sustained_delay_and_restores_on_maximum() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let _client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let socket = Socket::from(listener.accept().unwrap().0);
        let original = getsockopt(&socket, WindowClamp).unwrap();
        let mut window = Window::default();
        window.tune(&socket, 300_000., 1000, 45, true);
        assert_eq!(getsockopt(&socket, WindowClamp).unwrap(), original);
        window.tune(&socket, 300_000., 1000, 45, true);
        let reduced = getsockopt(&socket, WindowClamp).unwrap();
        assert!(reduced < original);
        window.tune(&socket, 300_000., 1000, 2, true);
        assert!(getsockopt(&socket, WindowClamp).unwrap() > reduced);
        window.tune(&socket, 0., 0, 0, false);
        assert_eq!(getsockopt(&socket, WindowClamp).unwrap(), original);
    }

    #[test]
    fn a_dropped_write_half_releases_the_socket_monitor() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut tx = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let mut rx = listener.accept().unwrap().0;
        let mut path = Path::default();
        path.link.enabled = true;
        path.peers.push(Peer {
            socket: SockRef::from(&rx).try_clone().unwrap(),
            bytes: [0, 0],
            #[cfg(target_os = "linux")]
            window: Window::default(),
            #[cfg(target_os = "macos")]
            min_rtt: u32::MAX,
        });
        tx.write_all(&[5; 1024]).unwrap();
        rx.read_exact(&mut [0; 1024]).unwrap();
        path.sample(1., false);
        assert_eq!(path.link.rate[0], 1024);
        rx.shutdown(Shutdown::Write).unwrap();
        path.sample(1., false);
        assert!(path.peers.is_empty());
    }
}
