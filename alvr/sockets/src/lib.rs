mod backend;
mod control_socket;
mod stream_socket;

use alvr_common::{anyhow::Result, info, warn};
use alvr_session::{DscpTos, SocketBufferSize};
use socket2::Socket;
use std::{
    io,
    net::{IpAddr, Ipv4Addr},
    time::Duration,
};

pub use control_socket::*;
pub use stream_socket::*;

pub const LOCAL_IP: IpAddr = IpAddr::V4(Ipv4Addr::UNSPECIFIED);
pub const CONTROL_PORT: u16 = 9943;
pub const HANDSHAKE_PACKET_SIZE_BYTES: usize = 56; // this may change in future protocols
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_millis(500);
pub const KEEPALIVE_TIMEOUT: Duration = Duration::from_secs(2);

pub const MDNS_SERVICE_TYPE: &str = "_alvr._tcp.local.";
pub const MDNS_PROTOCOL_KEY: &str = "protocol";
pub const MDNS_DEVICE_ID_KEY: &str = "device_id";

pub const WIRED_CLIENT_HOSTNAME: &str = "client.wired";

// Finite fallback sizes for SocketBufferSize::Maximum. Some platforms (e.g. macOS) reject
// sizes above their limit (kern.ipc.maxsockbuf) with EINVAL instead of clamping, which would
// leave the buffer at the small default. Retry with halved sizes until one is accepted.
const MAXIMUM_BUFFER_SIZE_ATTEMPTS: &[usize] = &[
    8 * 1024 * 1024,
    4 * 1024 * 1024,
    2 * 1024 * 1024,
    1024 * 1024,
    512 * 1024,
    256 * 1024,
    128 * 1024,
];

fn set_buffer_size(
    direction: &str,
    buffer_bytes: SocketBufferSize,
    set_size: impl Fn(usize) -> io::Result<()>,
    get_size: impl Fn() -> io::Result<usize>,
) -> Result<()> {
    let attempts: &[usize] = match buffer_bytes {
        SocketBufferSize::Default => return Ok(()),
        SocketBufferSize::Maximum => MAXIMUM_BUFFER_SIZE_ATTEMPTS,
        SocketBufferSize::Custom(size) => &[size as usize],
    };

    for &size in attempts {
        match set_size(size) {
            Ok(()) => {
                // Note: the actual size may differ from the requested one (e.g. doubled on Linux)
                info!(
                    "Set socket {direction} buffer succeeded: requested: {size}B, actual: {}B",
                    get_size()?
                );
                return Ok(());
            }
            Err(e) => {
                warn!("Error setting socket {direction} buffer to {size}B: {e}");
            }
        }
    }

    warn!(
        "Failed to set socket {direction} buffer, still at {}B",
        get_size()?
    );

    Ok(())
}

fn set_socket_buffers(
    socket: &socket2::Socket,
    send_buffer_bytes: SocketBufferSize,
    recv_buffer_bytes: SocketBufferSize,
) -> Result<()> {
    info!(
        "Initial socket buffer size: send: {}B, recv: {}B",
        socket.send_buffer_size()?,
        socket.recv_buffer_size()?
    );

    set_buffer_size(
        "send",
        send_buffer_bytes,
        |size| socket.set_send_buffer_size(size),
        || socket.send_buffer_size(),
    )?;

    set_buffer_size(
        "recv",
        recv_buffer_bytes,
        |size| socket.set_recv_buffer_size(size),
        || socket.recv_buffer_size(),
    )?;

    Ok(())
}

fn set_dscp(socket: &Socket, dscp: Option<DscpTos>) {
    // https://en.wikipedia.org/wiki/Differentiated_services
    if let Some(dscp) = dscp {
        let tos = match dscp {
            DscpTos::BestEffort => 0,
            DscpTos::ClassSelector(precedence) => precedence << 3,
            DscpTos::AssuredForwarding {
                class,
                drop_probability,
            } => (class << 3) | drop_probability as u8,
            DscpTos::ExpeditedForwarding => 0b101110,
        };

        socket.set_tos((tos << 2) as u32).ok();
    }
}
