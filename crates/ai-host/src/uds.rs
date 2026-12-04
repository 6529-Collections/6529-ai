//! AF_UNIX sockets on Windows, where OpenVMM's vsock relay listens and
//! connects. Rust's standard library and tokio have Unix sockets on Unix
//! only. socket2 makes them on Windows, which has them since Windows 10
//! version 1803, through a safe API. tokio then drives each connected
//! socket as it drives a TCP one: both go through the same Winsock calls.
//! Such a stream has no peer address, so nothing here asks for one.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use socket2::{Domain, SockAddr, Socket, Type};

/// The longest socket path Windows takes: `sun_path` holds 108 bytes,
/// the terminating zero included.
pub const MAX_PATH_BYTES: usize = 107;

/// Connects to the socket at `path`. A local connect completes at once or
/// fails at once, so it runs on a blocking thread and never waits on a
/// peer.
pub async fn connect(path: &Path) -> io::Result<tokio::net::TcpStream> {
    let target = path.to_path_buf();
    let socket = tokio::task::spawn_blocking(move || -> io::Result<Socket> {
        let s = Socket::new(Domain::UNIX, Type::STREAM, None)?;
        s.connect(&SockAddr::unix(&target)?)
            .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", target.display())))?;
        s.set_nonblocking(true)?;
        Ok(s)
    })
    .await
    .map_err(io::Error::other)??;
    tokio::net::TcpStream::from_std(socket.into())
}

/// A socket this process listens on. Each connection goes to the callback,
/// as a stream on the tokio runtime that bound the listener. Dropping it
/// stops the listening and removes the socket file.
pub struct Listener {
    path: PathBuf,
    stop: Arc<AtomicBool>,
}

impl Listener {
    /// Binds `path`, which must not exist, and accepts on a thread of its
    /// own. Must be called on a tokio runtime.
    pub fn bind<F>(path: &Path, each: F) -> io::Result<Listener>
    where
        F: Fn(tokio::net::TcpStream) + Send + 'static,
    {
        let socket = Socket::new(Domain::UNIX, Type::STREAM, None)?;
        socket
            .bind(&SockAddr::unix(path)?)
            .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))?;
        socket.listen(64)?;
        let handle = tokio::runtime::Handle::current();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        std::thread::spawn(move || loop {
            let accepted = socket.accept();
            if stopped.load(Ordering::SeqCst) {
                return;
            }
            let Ok((conn, _)) = accepted else {
                // A failed accept leaves the socket listening; a pause
                // keeps a persistent failure from spinning.
                std::thread::sleep(std::time::Duration::from_millis(50));
                continue;
            };
            if conn.set_nonblocking(true).is_err() {
                continue;
            }
            let _runtime = handle.enter();
            if let Ok(stream) = tokio::net::TcpStream::from_std(conn.into()) {
                each(stream);
            }
        });
        Ok(Listener { path: path.to_path_buf(), stop })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // A connection of its own wakes the thread from accept, and it
        // ends; the socket closes with it.
        if let Ok(s) = Socket::new(Domain::UNIX, Type::STREAM, None) {
            if let Ok(addr) = SockAddr::unix(&self.path) {
                let _ = s.connect(&addr);
            }
        }
        let _ = std::fs::remove_file(&self.path);
    }
}
