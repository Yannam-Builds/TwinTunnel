//! Sockets that can only leave through one network adapter.
//!
//! Windows: IP_UNICAST_IF (the same option net-merge and Plexo use). Linux: SO_BINDTODEVICE.
//! Android: android_setsocknetwork with the network handle the app's Kotlin side reports.
//! A pinned socket ignores the routing table's default route, which is what keeps a tunnel on
//! its own adapter and stops it from looping into the whole-PC virtual adapter.

#[cfg(target_os = "linux")]
use anyhow::Context;
use anyhow::Result;
use socket2::{Domain, Protocol, Socket, Type};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use tokio::net::{TcpStream, UdpSocket};

/// An adapter as the OS names it, plus what a socket needs to be pinned to it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Pin {
    pub index: u32,
    pub name: String,
}

#[cfg(windows)]
fn apply(sock: &Socket, pin: &Pin) -> Result<()> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{setsockopt, IPPROTO_IP, SOCKET};
    const IP_UNICAST_IF: i32 = 31;
    // The IPv4 variant takes the index in network byte order.
    let value: u32 = pin.index.to_be();
    let rc = unsafe {
        setsockopt(
            sock.as_raw_socket() as SOCKET,
            IPPROTO_IP,
            IP_UNICAST_IF,
            &value as *const u32 as *const u8,
            4,
        )
    };
    if rc != 0 {
        anyhow::bail!("could not pin socket to {}: {}", pin.name, std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn apply(sock: &Socket, pin: &Pin) -> Result<()> {
    sock.bind_device(Some(pin.name.as_bytes()))
        .with_context(|| format!("could not pin socket to {}", pin.name))
}

/// Android: the app may not use SO_BINDTODEVICE. It asks the OS for each network (Wi-Fi, mobile
/// data) and gets a handle for it; `android_setsocknetwork` ties a socket to that network.
#[cfg(target_os = "android")]
fn apply(sock: &Socket, pin: &Pin) -> Result<()> {
    use std::os::fd::AsRawFd;
    #[link(name = "android")]
    unsafe extern "C" {
        fn android_setsocknetwork(network: u64, fd: i32) -> i32;
    }
    let handle = crate::adapters::handle_of(&pin.name).ok_or_else(|| anyhow::anyhow!("{} isn't connected", pin.name))?;
    // SAFETY: a valid socket descriptor and a handle the OS gave us.
    if unsafe { android_setsocknetwork(handle, sock.as_raw_fd()) } != 0 {
        anyhow::bail!("could not pin socket to {}: {}", pin.name, std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(any(windows, target_os = "linux", target_os = "android")))]
fn apply(_sock: &Socket, _pin: &Pin) -> Result<()> {
    Ok(())
}

/// A UDP socket pinned to the adapter (for a tunnel's encrypted packets).
pub fn udp(pin: &Pin) -> Result<UdpSocket> {
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    apply(&sock, pin)?;
    sock.set_nonblocking(true)?;
    // Large buffers: a tunnel at full speed is one UDP socket carrying everything.
    let _ = sock.set_recv_buffer_size(4 << 20);
    let _ = sock.set_send_buffer_size(4 << 20);
    sock.bind(&SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0)).into())?;
    Ok(UdpSocket::from_std(sock.into())?)
}

/// A TCP connection that leaves through the adapter directly (direct links, health checks).
pub async fn tcp(pin: &Pin, local: Option<Ipv4Addr>, addr: SocketAddr) -> Result<TcpStream> {
    let domain = if addr.is_ipv4() { Domain::IPV4 } else { Domain::IPV6 };
    let sock = Socket::new(domain, Type::STREAM, Some(Protocol::TCP))?;
    if addr.is_ipv4() {
        apply(&sock, pin)?;
        if let Some(ip) = local {
            sock.bind(&SocketAddr::V4(SocketAddrV4::new(ip, 0)).into())?;
        }
    }
    sock.set_nonblocking(true)?;
    sock.set_tcp_nodelay(true)?;
    let std: std::net::TcpStream = sock.into();
    let ts = tokio::net::TcpSocket::from_std_stream(std);
    Ok(ts.connect(addr).await?)
}

/// A UDP socket that leaves through the adapter directly (direct links' SOCKS UDP).
pub fn udp_direct(pin: &Pin, local: Option<Ipv4Addr>) -> Result<UdpSocket> {
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    apply(&sock, pin)?;
    sock.set_nonblocking(true)?;
    let ip = local.unwrap_or(Ipv4Addr::UNSPECIFIED);
    sock.bind(&SocketAddr::V4(SocketAddrV4::new(ip, 0)).into())?;
    Ok(UdpSocket::from_std(sock.into())?)
}

/// Lets the OS fragment our datagrams again (quinn-udp turns "don't fragment" on). A tunnel
/// packet sized for a 1500-byte path must still get through a link with a smaller MTU.
pub fn allow_fragments(sock: &UdpSocket) {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::fd::AsRawFd;
        let v: libc::c_int = libc::IP_PMTUDISC_DONT;
        // SAFETY: a valid socket and a plain int option.
        unsafe {
            libc::setsockopt(sock.as_raw_fd(), libc::IPPROTO_IP, libc::IP_MTU_DISCOVER, &v as *const _ as *const libc::c_void, std::mem::size_of_val(&v) as libc::socklen_t);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Networking::WinSock::{setsockopt, IPPROTO_IP, IP_DONTFRAGMENT, SOCKET};
        let v: u32 = 0;
        // SAFETY: a valid socket and a plain DWORD option.
        unsafe {
            setsockopt(sock.as_raw_socket() as SOCKET, IPPROTO_IP, IP_DONTFRAGMENT, &v as *const u32 as *const u8, 4);
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "android", windows)))]
    let _ = sock;
}
