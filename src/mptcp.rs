//! Observe peer sockets once per tick. Linux schedules packets and retransmits
//! across subflows. Nothing here holds a stream open or handles payload data.
use nix::libc;
use std::{
    collections::HashMap,
    mem::{offset_of, size_of},
    os::fd::{AsRawFd, RawFd},
};
use tokio::net::TcpStream;

use crate::network::MultipathStats as Stats;

#[derive(Default)]
pub struct Monitor(HashMap<RawFd, u64>);

impl Monitor {
    pub fn track(&mut self, stream: &TcpStream) {
        let fd = stream.as_raw_fd();
        if let Some(id) = cookie(fd) {
            self.0.insert(fd, id);
        }
    }

    pub fn sample(&mut self) -> Stats {
        let mut stats = Stats::default();
        let mut active = 0;
        let mut delayed = 0;
        self.0.retain(|&fd, id| {
            // rqbit owns the descriptor. It can close or reuse it between
            // samples. Check the socket identity before publishing any data.
            if cookie(fd) != Some(*id) {
                return false;
            }
            if let Some(peer) = inspect(fd) {
                if peer.multipath {
                    stats.multipath += 1;
                    stats.max_paths = stats.max_paths.max(peer.paths);
                } else {
                    stats.tcp += 1;
                }
                if peer.paths > 0 {
                    active += 1;
                    delayed += usize::from(peer.delayed);
                }
            }
            true
        });
        stats.delayed = delayed * 2 > active;
        stats
    }
}

fn option(fd: RawFd, level: i32, name: i32, data: &mut [u8]) -> Option<usize> {
    let mut len = data.len() as libc::socklen_t;
    // SAFETY: these read-only options receive a writable buffer of exactly
    // len bytes. A stale fd produces an OS error, never a borrowed Rust fd.
    let result = unsafe { libc::getsockopt(fd, level, name, data.as_mut_ptr().cast(), &mut len) };
    (result == 0).then_some(len as usize)
}

fn cookie(fd: RawFd) -> Option<u64> {
    let mut id = [0; 8];
    option(fd, libc::SOL_SOCKET, libc::SO_COOKIE, &mut id)?;
    Some(u64::from_ne_bytes(id))
}

// Linux UAPI <linux/mptcp.h>. A negotiated socket returns a 16-byte
// mptcp_subflow_data header followed by variable-length TCP_INFO records.
const SOL_MPTCP: i32 = 284;
const MPTCP_TCPINFO: i32 = 2;
const HEADER: usize = 16;
const RECORD: usize = offset_of!(libc::tcp_info, tcpi_min_rtt) + size_of::<u32>();

fn word(data: &[u8], offset: usize) -> u32 {
    u32::from_ne_bytes(data[offset..offset + 4].try_into().unwrap())
}

fn delayed(info: &[u8]) -> bool {
    let baseline = word(info, offset_of!(libc::tcp_info, tcpi_min_rtt));
    let rtt = word(info, offset_of!(libc::tcp_info, tcpi_rtt));
    baseline > 0 && rtt.saturating_sub(baseline) > 20_000
}

struct Peer {
    multipath: bool,
    paths: usize,
    delayed: bool,
}

fn active(info: &[u8]) -> bool {
    // A lost path can stay ESTABLISHED for minutes. Count only subflows
    // with payload and a recent inbound packet or acknowledgement.
    let received = word(info, offset_of!(libc::tcp_info, tcpi_last_data_recv));
    let ack = word(info, offset_of!(libc::tcp_info, tcpi_last_ack_recv));
    let bytes = |i| u64::from_ne_bytes(info[i..i + 8].try_into().unwrap());
    received.min(ack) < 2000
        && (bytes(offset_of!(libc::tcp_info, tcpi_bytes_received)) > 0
            || bytes(offset_of!(libc::tcp_info, tcpi_bytes_acked)) > 1)
}

fn inspect(fd: RawFd) -> Option<Peer> {
    let mut data = [0; HEADER + 8 * RECORD];
    data[..4].copy_from_slice(&(HEADER as u32).to_ne_bytes());
    data[12..16].copy_from_slice(&(RECORD as u32).to_ne_bytes());
    let Some(len) = option(fd, SOL_MPTCP, MPTCP_TCPINFO, &mut data) else {
        // Linux returns EOPNOTSUPP after negotiating down to TCP.
        let len = option(fd, libc::IPPROTO_TCP, libc::TCP_INFO, &mut data[..RECORD])?;
        return (len >= RECORD && data[0] == 1).then(|| Peer {
            multipath: false,
            paths: usize::from(active(&data)),
            delayed: delayed(&data),
        });
    };
    subflows(data.get(..len)?)
}

fn subflows(data: &[u8]) -> Option<Peer> {
    let stride = word(data.get(..HEADER)?, 12) as usize;
    if stride < RECORD {
        return None;
    }
    let mut peer = Peer {
        multipath: true,
        paths: 0,
        delayed: true,
    };
    for flow in data[HEADER..].chunks_exact(stride) {
        if flow[0] == 1 && active(flow) {
            peer.paths += 1;
            // Let Linux shift traffic to a healthy path before backing off.
            peer.delayed &= delayed(flow);
        }
    }
    Some(peer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_healthy_path_keeps_the_peer_at_full_speed_until_it_goes_idle() {
        let mut data = [0; HEADER + 2 * RECORD];
        data[12..16].copy_from_slice(&(RECORD as u32).to_ne_bytes());
        let set = |flow: &mut [u8], offset: usize, value: u32| {
            flow[offset..offset + 4].copy_from_slice(&value.to_ne_bytes());
        };
        for flow in data[HEADER..].chunks_exact_mut(RECORD) {
            flow[0] = 1;
            set(flow, offset_of!(libc::tcp_info, tcpi_bytes_received), 8192);
            set(flow, offset_of!(libc::tcp_info, tcpi_min_rtt), 1_000);
            set(flow, offset_of!(libc::tcp_info, tcpi_rtt), 2_000);
        }
        set(
            &mut data[HEADER..],
            offset_of!(libc::tcp_info, tcpi_rtt),
            45_000,
        );
        let peer = subflows(&data).unwrap();
        assert_eq!(peer.paths, 2);
        assert!(!peer.delayed);
        let second = &mut data[HEADER + RECORD..];
        set(
            second,
            offset_of!(libc::tcp_info, tcpi_last_data_recv),
            2_500,
        );
        set(
            second,
            offset_of!(libc::tcp_info, tcpi_last_ack_recv),
            2_500,
        );
        let peer = subflows(&data).unwrap();
        assert_eq!(peer.paths, 1);
        assert!(peer.delayed);
        assert!(subflows(&data[..12]).is_none());
        assert!(subflows(&[0; HEADER]).is_none());
    }
}
