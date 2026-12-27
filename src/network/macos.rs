//! Darwin reports smoothed TCP round trips in milliseconds and exposes
//! 64-bit link counters through the routing information base.
use super::TcpInfo;
use crate::traffic::Interfaces;
use nix::libc;
use socket2::Socket;
use std::{ffi::CStr, os::fd::AsRawFd, ptr};

pub(super) fn tcp_info(socket: &Socket) -> Option<TcpInfo> {
    let mut len = size_of::<libc::tcp_connection_info>() as libc::socklen_t;
    // SAFETY: the kernel receives the exact size of this integer-only record.
    unsafe {
        let mut info: libc::tcp_connection_info = std::mem::zeroed();
        let rc = libc::getsockopt(
            socket.as_raw_fd(),
            libc::IPPROTO_TCP,
            libc::TCP_CONNECTION_INFO,
            (&raw mut info).cast(),
            &mut len,
        );
        // Darwin TCPS_ESTABLISHED.
        (rc == 0 && info.tcpi_state == 4).then_some(TcpInfo {
            bytes: [info.tcpi_rxbytes, info.tcpi_txbytes],
            rtt: info.tcpi_srtt.saturating_mul(1000),
        })
    }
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
