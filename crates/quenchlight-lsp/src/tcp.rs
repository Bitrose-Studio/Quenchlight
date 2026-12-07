//! A TCP connection to a language server that is opened in the background.
//!
//! Godot's GDScript server runs inside the Godot editor and listens on a TCP
//! port. A freshly started editor takes seconds before it accepts
//! connections, and the session must not block its caller (the UI thread)
//! that long. [`connect`] returns a reader and a writer at once; a background
//! thread keeps trying to connect, and the first read or write waits until it
//! has. If the connection cannot be made in time, reads and writes fail, the
//! session's reader thread ends, and the session treats it as a crash.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

enum State {
    Connecting,
    Connected(TcpStream),
    Failed(String),
}

struct Shared {
    state: Mutex<State>,
    ready: Condvar,
}

impl Shared {
    /// A stream for this end once connected, or the reason it never will be.
    fn wait(&self) -> io::Result<TcpStream> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            match &*state {
                State::Connecting => {
                    state = self.ready.wait(state).unwrap_or_else(|e| e.into_inner());
                }
                State::Connected(stream) => return stream.try_clone(),
                State::Failed(reason) => {
                    return Err(io::Error::new(io::ErrorKind::NotConnected, reason.clone()));
                }
            }
        }
    }
}

/// The reading half. Blocks on the first read until connected.
pub struct TcpReader {
    shared: Arc<Shared>,
    stream: Option<TcpStream>,
}

/// The writing half. Blocks on the first write until connected.
pub struct TcpWriter {
    shared: Arc<Shared>,
    stream: Option<TcpStream>,
}

impl std::fmt::Debug for TcpReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TcpReader")
            .field("connected", &self.stream.is_some())
            .finish()
    }
}

impl std::fmt::Debug for TcpWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TcpWriter")
            .field("connected", &self.stream.is_some())
            .finish()
    }
}

impl Read for TcpReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.stream.is_none() {
            self.stream = Some(self.shared.wait()?);
        }
        match &mut self.stream {
            Some(stream) => stream.read(buf),
            None => Err(io::ErrorKind::NotConnected.into()),
        }
    }
}

impl Write for TcpWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.stream.is_none() {
            self.stream = Some(self.shared.wait()?);
        }
        match &mut self.stream {
            Some(stream) => stream.write(buf),
            None => Err(io::ErrorKind::NotConnected.into()),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.stream {
            Some(stream) => stream.flush(),
            None => Ok(()),
        }
    }
}

impl Drop for TcpWriter {
    fn drop(&mut self) {
        // Closing the connection ends the reader too.
        if let Some(stream) = &self.stream {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    }
}

/// Start connecting to `address`, retrying until `timeout` has passed or
/// `give_up` returns true (the server process exited).
pub fn connect(
    address: SocketAddr,
    timeout: Duration,
    give_up: impl Fn() -> bool + Send + 'static,
) -> (TcpReader, TcpWriter) {
    let shared = Arc::new(Shared {
        state: Mutex::new(State::Connecting),
        ready: Condvar::new(),
    });
    let thread_shared = shared.clone();
    let spawned = std::thread::Builder::new()
        .name(format!("lsp-connect-{}", address.port()))
        .spawn(move || {
            let deadline = Instant::now() + timeout;
            let started = Instant::now();
            let result = loop {
                match TcpStream::connect_timeout(&address, Duration::from_millis(500)) {
                    Ok(stream) => break Ok(stream),
                    Err(error) => {
                        if give_up() {
                            break Err(format!("server exited before accepting {address}"));
                        }
                        if Instant::now() >= deadline {
                            break Err(format!("could not connect to {address}: {error}"));
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
            };
            let state = match result {
                Ok(stream) => {
                    let _ = stream.set_nodelay(true);
                    tracing::info!(
                        target: "quenchlight::lsp",
                        "connected to {address} after {:.0} ms",
                        started.elapsed().as_secs_f64() * 1000.0
                    );
                    State::Connected(stream)
                }
                Err(reason) => {
                    tracing::warn!(target: "quenchlight::lsp", "{reason}");
                    State::Failed(reason)
                }
            };
            *thread_shared
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = state;
            thread_shared.ready.notify_all();
        });
    if let Err(error) = spawned {
        *shared.state.lock().unwrap_or_else(|e| e.into_inner()) =
            State::Failed(format!("no connect thread: {error}"));
    }
    (
        TcpReader {
            shared: shared.clone(),
            stream: None,
        },
        TcpWriter {
            shared,
            stream: None,
        },
    )
}

/// A port on the loopback interface that is free right now. Another program
/// could take it before the server binds it; the connect then fails and the
/// session restarts the server with a new port.
pub fn free_port() -> io::Result<u16> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    Ok(listener.local_addr()?.port())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    #[test]
    fn waits_for_a_late_listener() {
        let port = free_port().expect("port");
        let address: SocketAddr = ([127, 0, 0, 1], port).into();
        let (reader, mut writer) = connect(address, Duration::from_secs(10), || false);
        // The server starts listening only after a delay.
        let server = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            let listener = TcpListener::bind(address).expect("bind");
            let (stream, _) = listener.accept().expect("accept");
            let mut line = String::new();
            BufReader::new(stream.try_clone().expect("clone"))
                .read_line(&mut line)
                .expect("read");
            (&stream)
                .write_all(line.to_uppercase().as_bytes())
                .expect("write");
        });
        writer.write_all(b"hello\n").expect("write");
        writer.flush().expect("flush");
        let mut line = String::new();
        BufReader::new(reader).read_line(&mut line).expect("read");
        assert_eq!(line, "HELLO\n");
        server.join().expect("server");
    }

    #[test]
    fn gives_up_when_told() {
        let port = free_port().expect("port");
        let address: SocketAddr = ([127, 0, 0, 1], port).into();
        let (mut reader, _writer) = connect(address, Duration::from_secs(60), || true);
        let mut buf = [0; 4];
        let error = reader.read(&mut buf).expect_err("should fail");
        assert_eq!(error.kind(), io::ErrorKind::NotConnected);
    }
}
