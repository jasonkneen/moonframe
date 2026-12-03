//! NAT-PMP (RFC 6886) to a VPN's gateway: ask it to forward a public port
//! to us, for TCP and UDP, and keep asking before the lease runs out.
//! ProtonVPN answers at 10.2.0.1 with a 60-second lease; the port it
//! gives can change when a lease lapses.

use std::{
    net::{Ipv4Addr, SocketAddrV4, UdpSocket},
    time::Duration,
};

const PORT: u16 = 5351;
/// What we ask for; ProtonVPN caps it at 60 seconds anyway.
pub(crate) const LIFETIME: u32 = 60;

/// A mapping request: version 0, opcode 1 (UDP) or 2 (TCP), the internal
/// port, the suggested external port and the lifetime in seconds.
pub(crate) fn request(tcp: bool, internal: u16, external: u16, lifetime: u32) -> [u8; 12] {
    let mut packet = [0u8; 12];
    packet[1] = if tcp {
        2
    } else {
        1
    };
    packet[4..6].copy_from_slice(&internal.to_be_bytes());
    packet[6..8].copy_from_slice(&external.to_be_bytes());
    packet[8..12].copy_from_slice(&lifetime.to_be_bytes());
    packet
}

/// A mapping answer: the external port and the lease, or why not.
pub(crate) fn answer(packet: &[u8], tcp: bool) -> Result<(u16, u32), String> {
    if packet.len() < 16 {
        return Err("a short answer from the gateway".to_owned());
    }
    let opcode = if tcp {
        130
    } else {
        129
    };
    if packet[0] != 0 || packet[1] != opcode {
        return Err("an answer that is not a NAT-PMP mapping".to_owned());
    }
    let result = u16::from_be_bytes([packet[2], packet[3]]);
    if result != 0 {
        let why = match result {
            1 => "it does not speak this NAT-PMP version",
            2 => "it refused (port forwarding is off for this connection)",
            3 => "it has a network failure",
            4 => "it is out of ports",
            5 => "it does not support that",
            _ => "it refused",
        };
        return Err(format!("the gateway answered {result}: {why}"));
    }
    let external = u16::from_be_bytes([packet[10], packet[11]]);
    let lifetime = u32::from_be_bytes([packet[12], packet[13], packet[14], packet[15]]);
    Ok((external, lifetime))
}

/// Ask `gateway` for a port forwarded to `port` (0: any), from the VPN
/// address `from`, for UDP then TCP. Returns the public port.
pub(crate) fn map(gateway: Ipv4Addr, from: Ipv4Addr, port: u16) -> Result<u16, String> {
    // Bound to the VPN's own address, so the question goes into the tunnel.
    let socket = UdpSocket::bind(SocketAddrV4::new(from, 0))
        .map_err(|error| format!("cannot open a socket on {from}: {error}"))?;
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .map_err(|error| error.to_string())?;
    let target = SocketAddrV4::new(gateway, PORT);
    let mut public = port;
    for tcp in [false, true] {
        let mut last = Err(format!("no answer from {gateway}"));
        // RFC 6886: try again after 250 ms, then twice as long.
        for wait in [250u64, 500, 1000] {
            socket
                .send_to(&request(tcp, public, public, LIFETIME), target)
                .map_err(|error| format!("cannot reach {gateway}: {error}"))?;
            let mut buffer = [0u8; 16];
            socket
                .set_read_timeout(Some(Duration::from_millis(wait)))
                .map_err(|error| error.to_string())?;
            match socket.recv_from(&mut buffer) {
                Ok((size, _)) => {
                    last = answer(&buffer[..size], tcp).map(|(external, _)| external);
                    break;
                },
                Err(_) => continue,
            }
        }
        public = last?;
    }
    Ok(public)
}

/// The usual gateway for a VPN address: the same network, ending in 1
/// (10.2.0.2 gives 10.2.0.1).
pub(crate) fn guess_gateway(address: Ipv4Addr) -> Ipv4Addr {
    let [a, b, c, _] = address.octets();
    Ipv4Addr::new(a, b, c, 1)
}
