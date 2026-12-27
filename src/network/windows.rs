//! Native interface aliases, cumulative counters and per-peer Winsock telemetry.
use super::{Families, TcpInfo};
use crate::traffic::Interfaces;
use anyhow::{Context, Result};
use network_interface::{NetworkInterface, NetworkInterfaceConfig};
use socket2::Socket;
use std::{collections::BTreeMap, net::IpAddr, os::windows::io::AsRawSocket, ptr};
use windows_sys::Win32::{
    NetworkManagement::{
        IpHelper::{FreeMibTable, GetIfTable2, IF_TYPE_SOFTWARE_LOOPBACK},
        Ndis::IfOperStatusUp,
    },
    Networking::WinSock::{SIO_TCP_INFO, SOCKET, TCP_INFO_v0, TCPSTATE_ESTABLISHED, WSAIoctl},
};

pub(super) fn interfaces() -> Result<BTreeMap<String, Families>> {
    let online = counters().context("Cannot read Windows network adapters")?;
    let mut map = BTreeMap::new();
    for nic in NetworkInterface::show()? {
        if nic.internal || !online.contains_key(&nic.name) {
            continue;
        }
        let mut family = Families::default();
        for addr in nic.addr {
            match addr.ip() {
                IpAddr::V4(ip) => {
                    family.v4 |= !ip.is_link_local() && !ip.is_loopback() && !ip.is_unspecified()
                }
                IpAddr::V6(ip) => {
                    family.v6 |=
                        !ip.is_unicast_link_local() && !ip.is_loopback() && !ip.is_unspecified()
                }
            }
        }
        if family.v4 || family.v6 {
            map.insert(nic.name, family);
        }
    }
    Ok(map)
}

pub fn counters() -> Option<Interfaces> {
    let mut table = ptr::null_mut();
    // SAFETY: GetIfTable2 allocates NumEntries rows, freed once below.
    // No alias or other reference into that allocation escapes.
    unsafe {
        if GetIfTable2(&mut table) != 0 || table.is_null() {
            return None;
        }
        let mut result = Interfaces::new();
        let rows =
            std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
        for row in rows {
            if row.Type == IF_TYPE_SOFTWARE_LOOPBACK || row.OperStatus != IfOperStatusUp {
                continue;
            }
            let end = row
                .Alias
                .iter()
                .position(|&x| x == 0)
                .unwrap_or(row.Alias.len());
            if let Ok(name) = String::from_utf16(&row.Alias[..end]) {
                result.insert(name, [row.InOctets, row.OutOctets]);
            }
        }
        FreeMibTable(table.cast());
        Some(result)
    }
}

pub(super) fn tcp_info(socket: &Socket) -> Option<TcpInfo> {
    let version = 0u32;
    let mut info = TCP_INFO_v0::default();
    let mut written = 0;
    // SAFETY: a synchronous SIO_TCP_INFO call writes the requested v0 record.
    let rc = unsafe {
        WSAIoctl(
            socket.as_raw_socket() as SOCKET,
            SIO_TCP_INFO,
            (&raw const version).cast(),
            size_of::<u32>() as u32,
            (&raw mut info).cast(),
            size_of::<TCP_INFO_v0>() as u32,
            &mut written,
            ptr::null_mut(),
            None,
        )
    };
    (rc == 0 && info.State == TCPSTATE_ESTABLISHED).then_some(TcpInfo {
        bytes: [info.BytesIn, info.BytesOut],
        rtt: info.RttUs,
        min_rtt: info.MinRttUs,
    })
}
