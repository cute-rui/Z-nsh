//! Establish a byte stream before SSH or explicit FTPS negotiates its own
//! authenticated channel. A proxy failure must never retry on a direct route.
use std::{
    io::{self, Read, Write},
    net::{IpAddr, TcpStream, ToSocketAddrs},
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(20);
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Proxy handshake failed")
}

pub(super) fn dial(route: &str, host: &str, port: u16) -> io::Result<TcpStream> {
    let start = Instant::now();
    let (kind, dest) = if route.is_empty() {
        ("", (host, port))
    } else {
        super::route::proxy(route).map_err(|_| invalid())?;
        let (kind, server) = route.split_once("://").ok_or_else(invalid)?;
        let (name, p) = server.rsplit_once(':').ok_or_else(invalid)?;
        (kind, (name, p.parse().map_err(|_| invalid())?))
    };
    let mut stream = dest
        .to_socket_addrs()?
        .find_map(|a| TcpStream::connect_timeout(&a, WAIT.checked_sub(start.elapsed())?).ok())
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotConnected))?;
    stream.set_read_timeout(Some(WAIT))?;
    stream.set_write_timeout(Some(WAIT))?;
    match kind {
        "http" => http(&mut stream, host, port, start)?,
        "socks5" => socks(&mut stream, host, port)?,
        "" => {}
        _ => return Err(invalid()),
    }
    Ok(stream)
}

fn http(s: &mut TcpStream, host: &str, port: u16, start: Instant) -> io::Result<()> {
    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    write!(
        s,
        "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n\r\n"
    )?;
    // SSH/FTP can send a greeting in the same packet. Do not read past
    // the final CRLF or discard any part of that greeting.
    let mut header = Vec::new();
    while header.len() < 8192 && start.elapsed() < WAIT {
        let mut byte = [0];
        s.read_exact(&mut byte)?;
        header.push(byte[0]);
        if header.ends_with(b"\r\n\r\n") {
            let line = header.split(|b| *b == b'\r').next().ok_or_else(invalid)?;
            let mut words = line.split(|b| *b == b' ');
            if words
                .next()
                .is_some_and(|v| v == b"HTTP/1.1" || v == b"HTTP/1.0")
                && words.next() == Some(b"200")
            {
                return Ok(());
            }
            break;
        }
    }
    Err(invalid())
}

fn socks(s: &mut TcpStream, host: &str, port: u16) -> io::Result<()> {
    s.write_all(&[5, 1, 0])?;
    let mut method = [0; 2];
    s.read_exact(&mut method)?;
    if method != [5, 0] {
        return Err(invalid());
    }
    let mut request = vec![5, 1, 0];
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            request.push(1);
            request.extend(ip.octets());
        }
        Ok(IpAddr::V6(ip)) => {
            request.push(4);
            request.extend(ip.octets());
        }
        Err(_) => {
            request.extend([3, host.len().try_into().map_err(|_| invalid())?]);
            request.extend(host.as_bytes());
        }
    }
    request.extend(port.to_be_bytes());
    s.write_all(&request)?;
    let mut reply = [0; 4];
    s.read_exact(&mut reply)?;
    if reply[..3] != [5, 0, 0] {
        return Err(invalid());
    }
    let len = match reply[3] {
        1 => 4,
        4 => 16,
        3 => {
            let mut len = [0];
            s.read_exact(&mut len)?;
            len[0] as usize
        }
        _ => return Err(invalid()),
    };
    s.read_exact(&mut [0; 257][..len + 2])
}
