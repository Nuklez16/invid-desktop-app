//! Linux control IPC experiment. One blocking client on a dedicated worker.
//! No credentials, capabilities or media cross this boundary.
use rustix::{net::sockopt::socket_peercred, process::geteuid};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, Permissions},
    io::{self, ErrorKind, Read, Write},
    os::unix::{
        fs::{MetadataExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const LIMIT: usize = 4096;
const TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Serialize, Deserialize, Debug, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Message {
    pub version: u16,
    pub id: u64,
    pub body: Body,
}

#[derive(Serialize, Deserialize, Debug, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub enum Body {
    Ping,
    Pong,
}

impl Message {
    pub fn ping(id: u64) -> Self {
        Self {
            version: 1,
            id,
            body: Body::Ping,
        }
    }
    pub fn reply(&self) -> io::Result<Self> {
        if self.version != 1 || self.body != Body::Ping {
            return Err(ErrorKind::InvalidData.into());
        }
        Ok(Self {
            body: Body::Pong,
            ..*self
        })
    }
}

pub struct Listener {
    socket: UnixListener,
    directory: tempfile::TempDir,
}
fn private_dir(path: &Path) -> io::Result<()> {
    let m = fs::symlink_metadata(path)?;
    if !path.is_absolute() || !m.is_dir() || m.uid() != geteuid().as_raw() || m.mode() & 0o077 != 0
    {
        return Err(ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

impl Listener {
    /// Use the user's private runtime directory. A fresh directory per launch
    /// avoids unlinking an existing endpoint during crash recovery.
    pub fn bind(runtime: &Path) -> io::Result<Self> {
        private_dir(runtime)?;
        let directory = tempfile::Builder::new()
            .prefix("invid-")
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in(runtime)?;
        let path = directory.path().join("control");
        let socket = UnixListener::bind(&path)?;
        fs::set_permissions(path, Permissions::from_mode(0o600))?;
        Ok(Self { socket, directory })
    }
    pub fn path(&self) -> PathBuf {
        self.directory.path().join("control")
    }
    pub fn accept(&self) -> io::Result<Session> {
        Session::verify(self.socket.accept()?.0)
    }
}

pub struct Session(UnixStream);
impl Session {
    pub fn connect(path: &Path) -> io::Result<Self> {
        private_dir(path.parent().ok_or(ErrorKind::InvalidInput)?)?;
        Self::verify(UnixStream::connect(path)?)
    }
    fn verify(stream: UnixStream) -> io::Result<Self> {
        if socket_peercred(&stream)?.uid != geteuid() {
            return Err(ErrorKind::PermissionDenied.into());
        }
        stream.set_write_timeout(Some(TIMEOUT))?;
        Ok(Self(stream))
    }
    pub fn send(&mut self, message: &Message) -> io::Result<()> {
        let mut frame = [0u8; LIMIT + 4];
        let mut payload = &mut frame[4..];
        serde_json::to_writer(&mut payload, message)?;
        let len = LIMIT - payload.len();
        frame[..4].copy_from_slice(&(len as u32).to_be_bytes());
        self.0.write_all(&frame[..4 + len])
    }
    fn read_until(&mut self, mut bytes: &mut [u8], deadline: Instant) -> io::Result<()> {
        while !bytes.is_empty() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(ErrorKind::TimedOut.into());
            }
            self.0.set_read_timeout(Some(remaining))?;
            let n = self.0.read(bytes)?;
            if n == 0 {
                return Err(ErrorKind::UnexpectedEof.into());
            }
            bytes = &mut bytes[n..];
        }
        Ok(())
    }
    /// Discard the session on any parse or I/O error. Never resynchronise a corrupt frame.
    pub fn receive(&mut self) -> io::Result<Message> {
        let deadline = Instant::now() + TIMEOUT;
        let mut header = [0; 4];
        self.read_until(&mut header, deadline)?;
        let len = u32::from_be_bytes(header) as usize;
        if !(1..=LIMIT).contains(&len) {
            return Err(ErrorKind::InvalidData.into());
        }
        let mut frame = [0; LIMIT];
        self.read_until(&mut frame[..len], deadline)?;
        let msg: Message = serde_json::from_slice(&frame[..len])?;
        if msg.version != 1 {
            return Err(ErrorKind::InvalidData.into());
        }
        Ok(msg)
    }
    pub fn ping(&mut self, id: u64) -> io::Result<()> {
        let request = Message::ping(id);
        self.send(&request)?;
        if self.receive()? != request.reply()? {
            return Err(ErrorKind::InvalidData.into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_socket_reconnect_and_cleanup() {
        let root = tempfile::tempdir().unwrap();
        fs::set_permissions(root.path(), Permissions::from_mode(0o755)).unwrap();
        assert!(Listener::bind(root.path()).is_err());
        fs::set_permissions(root.path(), Permissions::from_mode(0o700)).unwrap();
        let listener = Listener::bind(root.path()).unwrap();
        let path = listener.path();
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        for id in 1..=2 {
            let mut client = Session::connect(&path).unwrap();
            let mut core = listener.accept().unwrap();
            client.send(&Message::ping(id)).unwrap();
            let reply = core.receive().unwrap().reply().unwrap();
            core.send(&reply).unwrap();
            assert_eq!(client.receive().unwrap(), reply);
        }
        drop(listener);
        assert!(!path.exists());
    }
    #[test]
    fn oversized_truncated_and_unknown_version() {
        for bytes in [
            vec![255; 4],
            vec![0, 0, 0, 0],
            vec![0, 0, 0, 5, 1],
            vec![0, 0, 0, 1, b'{'],
        ] {
            let (mut a, b) = UnixStream::pair().unwrap();
            a.write_all(&bytes).unwrap();
            drop(a);
            assert!(Session::verify(b).unwrap().receive().is_err());
        }
        let (a, b) = UnixStream::pair().unwrap();
        Session::verify(a)
            .unwrap()
            .send(&Message {
                version: 2,
                ..Message::ping(1)
            })
            .unwrap();
        assert!(Session::verify(b).unwrap().receive().is_err());
    }
}
