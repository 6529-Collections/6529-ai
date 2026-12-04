//! The guest's way to the internet access proxy in a VM without a network
//! device: the agent listens on the proxy's address, on the loopback
//! device, and carries each connection to the host over vsock, where the
//! host hands it to the proxy as this session's. The work is generic over
//! the host connection, so it runs in tests over TCP on any OS.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

/// One end of a connection that the forwarder copies to and from.
pub trait Pipe: Read + Write + Send + Sized + 'static {
    fn try_clone(&self) -> io::Result<Self>;
    /// Tells the far end that no more bytes come, keeping the read side.
    fn shutdown_write(&self);
}

impl Pipe for TcpStream {
    fn try_clone(&self) -> io::Result<Self> {
        TcpStream::try_clone(self)
    }
    fn shutdown_write(&self) {
        let _ = self.shutdown(Shutdown::Write);
    }
}

/// Copies both ways until each side has said it is done, then returns.
pub fn splice<A: Pipe, B: Pipe>(a: A, b: B) -> io::Result<()> {
    let (mut a_read, mut b_write) = (a.try_clone()?, b.try_clone()?);
    let up = thread::spawn(move || {
        let _ = io::copy(&mut a_read, &mut b_write);
        b_write.shutdown_write();
    });
    let (mut b_read, mut a_write) = (b, a);
    let _ = io::copy(&mut b_read, &mut a_write);
    a_write.shutdown_write();
    let _ = up.join();
    Ok(())
}

/// Accepts connections on `listener` for good, and splices each to a new
/// connection that `connect` opens to the host. A connection the host
/// doesn't take is closed, as one to a proxy that isn't listening would be.
pub fn serve<C, H>(listener: TcpListener, connect: C) -> !
where
    C: Fn() -> io::Result<H> + Send + Sync + 'static,
    H: Pipe,
{
    let connect = Arc::new(connect);
    loop {
        match listener.accept() {
            Ok((client, _)) => {
                let connect = connect.clone();
                thread::spawn(move || {
                    let _ = client.set_nodelay(true);
                    match connect() {
                        Ok(host) => {
                            let _ = splice(client, host);
                        }
                        Err(_) => {
                            let _ = client.shutdown(Shutdown::Both);
                        }
                    }
                });
            }
            Err(_) => thread::sleep(Duration::from_millis(50)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in for the host's side: it answers each connection with
    /// what it read, upper-cased, once the guest's side is done sending.
    fn upper_host() -> std::net::SocketAddr {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        thread::spawn(move || {
            for conn in l.incoming() {
                let mut conn = conn.unwrap();
                thread::spawn(move || {
                    let mut got = Vec::new();
                    conn.read_to_end(&mut got).unwrap();
                    conn.write_all(&got.to_ascii_uppercase()).unwrap();
                });
            }
        });
        addr
    }

    #[test]
    fn each_connection_reaches_the_host_and_back() {
        let host = upper_host();
        let guest = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = guest.local_addr().unwrap();
        thread::spawn(move || serve(guest, move || TcpStream::connect(host)));
        for word in ["connect example.com:443", "get / http/1.1"] {
            let mut c = TcpStream::connect(at).unwrap();
            c.write_all(word.as_bytes()).unwrap();
            c.shutdown(Shutdown::Write).unwrap();
            let mut back = String::new();
            c.read_to_string(&mut back).unwrap();
            assert_eq!(back, word.to_uppercase());
        }
    }

    #[test]
    fn a_host_that_refuses_closes_the_connection() {
        let guest = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = guest.local_addr().unwrap();
        thread::spawn(move || {
            serve(guest, || -> io::Result<TcpStream> { Err(io::Error::from(io::ErrorKind::ConnectionRefused)) })
        });
        let mut c = TcpStream::connect(at).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut buf = [0u8; 8];
        // A clean end or a reset; either way nothing comes back.
        assert!(matches!(c.read(&mut buf), Ok(0) | Err(_)));
    }
}
