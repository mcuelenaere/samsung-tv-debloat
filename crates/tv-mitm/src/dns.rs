//! One DNS question: a host's IPv4 addresses, asked of the TV's name servers
//! directly. The TV's resolver reads `/etc/hosts` first, where a redirected
//! name ([`crate::redirect`]) points at us.
//!
//! ponytail: IPv4 over UDP only, no truncation retry; enough for one CDN name.

use std::io;
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const TIMEOUT: Duration = Duration::from_secs(3);
const HEADER: usize = 12;

/// `nameserver` lines of a resolv.conf.
pub fn servers(resolv_conf: &str) -> Vec<IpAddr> {
    resolv_conf
        .lines()
        .filter_map(|line| line.trim().strip_prefix("nameserver"))
        .filter_map(|address| address.trim().parse().ok())
        .collect()
}

pub fn query(id: u16, host: &str) -> Vec<u8> {
    let mut out = id.to_be_bytes().to_vec();
    out.extend([1, 0, 0, 1, 0, 0, 0, 0, 0, 0]); // recursion desired, 1 question
    for label in host.split('.') {
        out.push(label.len() as u8);
        out.extend(label.as_bytes());
    }
    out.extend([0, 0, 1, 0, 1]); // root, type A, class IN
    out
}

fn u16_at(packet: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*packet.get(at)?, *packet.get(at + 1)?]))
}

/// The offset after the name at `at` (its pointer is not followed).
fn after_name(packet: &[u8], mut at: usize) -> Option<usize> {
    loop {
        match *packet.get(at)? {
            0 => return Some(at + 1),
            length if length & 0xc0 == 0xc0 => return Some(at + 2),
            length => at += 1 + length as usize,
        }
    }
}

/// The A records in the answer to `query`; `None` if it is not one. CNAMEs
/// are skipped: a recursive server lists their target's addresses too.
pub fn answer(query: &[u8], packet: &[u8]) -> Option<Vec<Ipv4Addr>> {
    let ok = packet.get(..2)? == &query[..2]
        && packet.get(2)? & 0x80 != 0
        && packet.get(3)? & 0x0f == 0
        && packet
            .get(HEADER..query.len())?
            .eq_ignore_ascii_case(&query[HEADER..]);
    if !ok {
        return None;
    }
    let mut at = query.len();
    let mut addresses = Vec::new();
    for _ in 0..u16_at(packet, 6)? {
        at = after_name(packet, at)?;
        let (kind, length) = (u16_at(packet, at)?, u16_at(packet, at + 8)? as usize);
        let data = packet.get(at + 10..at + 10 + length)?;
        if let (1, &[a, b, c, d]) = (kind, data) {
            addresses.push(Ipv4Addr::new(a, b, c, d));
        }
        at += 10 + length;
    }
    Some(addresses)
}

/// `host`'s addresses from the first of `servers` that has any.
pub fn lookup(servers: &[IpAddr], host: &str) -> io::Result<Vec<Ipv4Addr>> {
    let mut last = io::Error::new(io::ErrorKind::NotFound, "no name server");
    for server in servers {
        match ask(*server, host) {
            Ok(addresses) if !addresses.is_empty() => return Ok(addresses),
            Ok(_) => last = io::Error::new(io::ErrorKind::NotFound, "no address"),
            Err(error) => last = error,
        }
    }
    Err(io::Error::new(
        last.kind(),
        format!("look up {host}: {last}"),
    ))
}

fn ask(server: IpAddr, host: &str) -> io::Result<Vec<Ipv4Addr>> {
    let local = if server.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    let socket = UdpSocket::bind(local)?;
    // Only `server`'s own packets are received.
    socket.connect((server, 53))?;
    socket.set_read_timeout(Some(TIMEOUT))?;
    // The random source port and TLS to the real host protect this lookup;
    // the id only has to tell answers apart.
    let id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |now| now.subsec_micros() as u16);
    let query = query(id, host);
    socket.send(&query)?;
    let mut packet = [0_u8; 1500];
    let length = socket.recv(&mut packet)?;
    answer(&query, &packet[..length])
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad DNS answer"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_name_servers() {
        assert_eq!(
            servers("# x\nnameserver 172.17.2.1\nsearch home\nnameserver ::1\nnameserver x\n"),
            [
                "172.17.2.1".parse::<IpAddr>().unwrap(),
                "::1".parse().unwrap()
            ]
        );
    }

    #[test]
    fn reads_addresses_behind_a_cname() {
        let query = query(7, "samsung.vtmgo.be");
        let mut packet = query.clone();
        packet[2] = 0x81;
        packet[3] = 0x80;
        packet[7] = 3;
        // CNAME (an uncompressed name), then two A records.
        packet.extend([0xc0, 12, 0, 5, 0, 1, 0, 0, 0, 9, 0, 4, 2, b'a', b'b', 0]);
        packet.extend([0xc0, 34, 0, 1, 0, 1, 0, 0, 0, 9, 0, 4, 2, 21, 239, 10]);
        packet.extend([
            2, b'a', b'b', 0, 0, 1, 0, 1, 0, 0, 0, 9, 0, 4, 2, 21, 239, 11,
        ]);
        assert_eq!(
            answer(&query, &packet).unwrap(),
            [Ipv4Addr::new(2, 21, 239, 10), Ipv4Addr::new(2, 21, 239, 11)]
        );
        // Any cut is refused, never a panic.
        for length in 0..packet.len() {
            assert_eq!(answer(&query, &packet[..length]), None, "{length}");
        }
        packet[0] = 9; // another question's answer
        assert_eq!(answer(&query, &packet), None);
    }
}
