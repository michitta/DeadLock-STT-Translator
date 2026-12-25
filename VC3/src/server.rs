use crate::{bridge::Bridge, hotkeys::game_in_foreground, tls::ServerTls};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const ADDRESS: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 17869);
const TIMEOUT: Duration = Duration::from_millis(1200);
const MAX_HEADER: usize = 8192;

pub type SharedBridge = Arc<Mutex<Bridge>>;

pub struct Server {
    stopping: Arc<AtomicBool>,
}

impl Server {
    pub fn start(directory: &Path, bridge: SharedBridge) -> Result<Self> {
        let secret = read_secret(directory)
            .context("Не найден ключ для связи с игрой. Повторите установку.")?;
        let listener = TcpListener::bind(ADDRESS)
            .context("Порт 17869 занят. Закройте вторую копию приложения.")?;
        let tls = ServerTls::setup()?;
        let stopping = Arc::new(AtomicBool::new(false));
        let shutdown = stopping.clone();
        thread::Builder::new()
            .name("panorama-https".into())
            .spawn(move || {
                for connection in listener.incoming() {
                    if shutdown.load(Ordering::Relaxed) {
                        break;
                    }
                    if let Ok(stream) = connection {
                        let _ = serve(stream, &tls, &bridge, &secret);
                    }
                }
            })?;
        Ok(Self { stopping })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect_timeout(&ADDRESS.into(), Duration::from_millis(50));
    }
}

fn read_secret(directory: &Path) -> Result<String> {
    let contents = fs::read_to_string(directory.join("Pair/key.txt"))?;
    let secret = contents.trim_start_matches('\u{feff}').trim();
    ensure!(
        secret.len() == 64
            && secret
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()),
        "Недопустимый формат ключа."
    );
    Ok(secret.to_owned())
}

fn read_request(mut reader: impl Read, deadline: Instant) -> Option<String> {
    let mut bytes = [0; MAX_HEADER];
    let mut length: usize = 0;
    while length < bytes.len() {
        let start = length.saturating_sub(3);
        let count = reader.read(&mut bytes[length..]).ok()?;
        if count == 0 || Instant::now() > deadline {
            return None;
        }
        length += count;
        if let Some(end) = bytes[start..length]
            .windows(4)
            .position(|part| part == b"\r\n\r\n")
        {
            return (start + end + 4 == length)
                .then(|| String::from_utf8(bytes[..length].to_vec()).ok())
                .flatten();
        }
    }
    None
}

fn serve(stream: TcpStream, tls: &ServerTls, bridge: &SharedBridge, secret: &str) -> Result<()> {
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    let deadline = Instant::now() + TIMEOUT;
    let mut connection = tls.accept(stream)?;
    if let Some(request) = read_request(&mut connection, deadline) {
        let foreground = game_in_foreground();
        let reply = bridge.lock().unwrap().respond(&request, secret, foreground);
        if let Some(reply) = reply {
            connection.write_all(reply.as_bytes())?;
            connection.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_fragmented_headers_and_rejects_trailing_data() {
        let deadline = Instant::now() + TIMEOUT;
        let request = "GET / HTTP/1.1\r\nHost: localhost\r\n\r\n";
        for split in 1..request.len() {
            let (left, right) = request.as_bytes().split_at(split);
            assert_eq!(
                read_request(left.chain(right), deadline).as_deref(),
                Some(request)
            );
        }
        assert!(read_request(request.trim().as_bytes(), deadline).is_none());
        assert!(read_request(format!("{request}{request}").as_bytes(), deadline).is_none());
        assert!(read_request(&[b'a'; MAX_HEADER][..], deadline).is_none());
        assert!(read_request(request.as_bytes(), Instant::now() - TIMEOUT).is_none());
    }

    #[test]
    fn template_is_not_a_valid_installation() -> Result<()> {
        let root = tempfile::tempdir()?;
        fs::create_dir(root.path().join("Pair"))?;
        let key = root.path().join("Pair/key.txt");
        for invalid in [
            "X".repeat(64),
            "a".repeat(63),
            "A".repeat(64),
            "g".repeat(64),
        ] {
            fs::write(&key, invalid)?;
            assert!(read_secret(root.path()).is_err());
        }
        fs::write(key, format!("{}\n", "af".repeat(32)))?;
        assert_eq!(read_secret(root.path())?, "af".repeat(32));
        Ok(())
    }
}
