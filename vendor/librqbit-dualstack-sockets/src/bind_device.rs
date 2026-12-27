#[cfg(test)]
pub(crate) mod tests;

use crate::Error;
use std::{ffi::CString, num::NonZeroU32, str::FromStr};

#[derive(Debug, Clone)]
pub struct BindDevice {
    #[allow(unused)]
    index: NonZeroU32,
    #[allow(unused)]
    name: CString,
}

impl BindDevice {
    #[cfg(not(windows))]
    pub fn new_from_name(name: &str) -> crate::Result<Self> {
        let name = CString::new(name).map_err(|_| Error::BindDeviceInvalid)?;

        let index = unsafe { libc::if_nametoindex(name.as_ptr()) };
        let index = NonZeroU32::new(index)
            .ok_or_else(|| Error::BindDeviceInvalidError(std::io::Error::last_os_error()))?;
        Ok(Self { index, name })
    }

    #[cfg(windows)]
    pub fn new_from_name(name: &str) -> crate::Result<Self> {
        use windows_sys::Win32::NetworkManagement::IpHelper::{
            ConvertInterfaceAliasToLuid, ConvertInterfaceLuidToIndex,
        };
        // Minnow stores adapter aliases. Indices can change after a reboot.
        let alias: Vec<_> = name.encode_utf16().chain([0]).collect();
        let name = CString::new(name).map_err(|_| Error::BindDeviceInvalid)?;
        let mut luid = Default::default();
        let mut index = 0;
        // SAFETY: alias is NUL terminated, outputs are writable and correctly typed.
        unsafe {
            if ConvertInterfaceAliasToLuid(alias.as_ptr(), &mut luid) != 0
                || ConvertInterfaceLuidToIndex(&luid, &mut index) != 0
            {
                return Err(Error::BindDeviceInvalid);
            }
        }
        let index = NonZeroU32::new(index).ok_or(Error::BindDeviceInvalid)?;
        Ok(Self { index, name })
    }

    pub fn index(&self) -> NonZeroU32 {
        self.index
    }

    pub fn name(&self) -> &str {
        // We constructed from a string so this can't fail
        unsafe { std::str::from_utf8_unchecked(self.name.to_bytes()) }
    }

    #[cfg(target_os = "macos")]
    pub fn bind_sref(&self, sref: &socket2::Socket, is_v6: bool) -> crate::Result<()> {
        if is_v6 {
            sref.bind_device_by_index_v6(Some(self.index))
                .map_err(Error::BindDeviceSetDeviceError)
        } else {
            sref.bind_device_by_index_v4(Some(self.index))
                .map_err(Error::BindDeviceSetDeviceError)
        }
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    pub fn bind_sref(&self, sref: &socket2::Socket, _is_v6: bool) -> crate::Result<()> {
        let name = self.name.as_bytes_with_nul();
        sref.bind_device(Some(name))
            .map_err(Error::BindDeviceSetDeviceError)
    }

    #[cfg(windows)]
    pub fn bind_sref(&self, socket: &socket2::Socket, is_v6: bool) -> crate::Result<()> {
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Networking::WinSock::{
            IP_UNICAST_IF, IPPROTO_IP, IPPROTO_IPV6, IPV6_UNICAST_IF, SOCKET, WSAGetLastError,
            setsockopt,
        };
        // Winsock takes the IPv4 index in network order and IPv6 in host order.
        let (level, option, index) = if is_v6 {
            (IPPROTO_IPV6, IPV6_UNICAST_IF, self.index.get())
        } else {
            (IPPROTO_IP, IP_UNICAST_IF, self.index.get().to_be())
        };
        // SAFETY: the socket and DWORD outlive this synchronous call.
        unsafe {
            if setsockopt(
                socket.as_raw_socket() as SOCKET,
                level,
                option,
                (&raw const index).cast(),
                4,
            ) != 0
            {
                return Err(Error::BindDeviceSetDeviceError(
                    std::io::Error::from_raw_os_error(WSAGetLastError()),
                ));
            }
        }
        Ok(())
    }
}

impl FromStr for BindDevice {
    type Err = crate::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new_from_name(s)
    }
}
