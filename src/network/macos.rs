//! Darwin reports smoothed TCP round trips in milliseconds and exposes
//! 64-bit link counters through the routing information base.
use super::TcpInfo;
use crate::traffic::Interfaces;
use nix::libc;
use socket2::Socket;
use std::{ffi::CStr, os::fd::AsRawFd, ptr};

// Darwin <netinet/tcp.h>. libc 0.2.192 represents the individual TFO bits
// as separate u32 fields, shifting every byte counter. The ABI uses one u32.
#[derive(Default)]
#[repr(C)]
struct ConnectionInfo {
    state: u8,
    scales_and_padding: [u8; 3],
    options_through_rttcur: [u32; 10],
    srtt: u32,
    rttvar: u32,
    tfo_flags: u32,
    tx_packets: u64,
    tx_bytes: u64,
    retransmitted_bytes: u64,
    rx_packets: u64,
    rx_bytes: u64,
    out_of_order_bytes: u64,
    retransmitted_packets: u64,
}

const _: () = assert!(size_of::<ConnectionInfo>() == 112);

pub(super) fn tcp_info(socket: &Socket) -> Option<TcpInfo> {
    let mut info = ConnectionInfo::default();
    let mut len = size_of::<ConnectionInfo>() as libc::socklen_t;
    // SAFETY: the kernel receives the exact size of this integer-only record.
    let rc = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::IPPROTO_TCP,
            libc::TCP_CONNECTION_INFO,
            (&raw mut info).cast(),
            &mut len,
        )
    };
    // Darwin TCPS_ESTABLISHED.
    (rc == 0 && len >= 96 && info.state == 4).then_some(TcpInfo {
        bytes: [info.rx_bytes, info.tx_bytes],
        rtt: info.srtt.saturating_mul(1000),
    })
}

pub fn counters() -> Option<Interfaces> {
    let mut mib = [libc::CTL_NET, libc::PF_ROUTE, 0, 0, libc::NET_RT_IFLIST2, 0];
    let mut len = 0;
    let mut buffer;
    // SAFETY: query the required size, then supply exactly that capacity.
    // If the interface list grows in between, skip this sample.
    unsafe {
        if libc::sysctl(
            mib.as_mut_ptr(),
            6,
            ptr::null_mut(),
            &mut len,
            ptr::null_mut(),
            0,
        ) != 0
        {
            return None;
        }
        buffer = vec![0u8; len];
        if libc::sysctl(
            mib.as_mut_ptr(),
            6,
            buffer.as_mut_ptr().cast(),
            &mut len,
            ptr::null_mut(),
            0,
        ) != 0
        {
            return None;
        }
    }
    let mut bytes = buffer.get(..len)?;
    let mut result = Interfaces::new();
    while bytes.len() >= 4 {
        let size = u16::from_ne_bytes([bytes[0], bytes[1]]) as usize;
        if size < 4 || size > bytes.len() {
            return None;
        }
        let (message, rest) = bytes.split_at(size);
        bytes = rest;
        if message[3] != libc::RTM_IFINFO2 as u8 || size < size_of::<libc::if_msghdr2>() {
            continue;
        }
        // SAFETY: the full fixed-size header fits. Its alignment may differ
        // from that of the byte buffer. if_indextoname writes at most IFNAMSIZ.
        unsafe {
            let h = message.as_ptr().cast::<libc::if_msghdr2>().read_unaligned();
            let mut name = [0; libc::IFNAMSIZ];
            if h.ifm_flags & libc::IFF_LOOPBACK != 0
                || libc::if_indextoname(h.ifm_index.into(), name.as_mut_ptr()).is_null()
            {
                continue;
            }
            let key = CStr::from_ptr(name.as_ptr()).to_string_lossy().into_owned();
            result.insert(key, [h.ifm_data.ifi_ibytes, h.ifm_data.ifi_obytes]);
        }
    }
    Some(result)
}
