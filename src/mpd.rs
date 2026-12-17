//! Minimal blocking client for the mpd text protocol
//! Shared with pi-bot, which carries a copy: keep the two in sync.
//! (<https://mpd.readthedocs.io/en/latest/protocol.html>).
use crate::player::{Player, Status};
use log::{debug, warn};
use std::io::{self, BufRead, BufReader, Write};
use std::net::TcpStream;
use std::os::unix::net::UnixStream;
use std::time::Duration;

const SOCKET: &str = "/run/mpd/socket";
const TCP: &str = "127.0.0.1:6600";
/// Stored playlist the queue is loaded from; its `#EXTINF` titles are the
/// station names.
const STATIONS: &str = "stations";

trait Stream: io::Read + io::Write + Send {}
impl<T: io::Read + io::Write + Send> Stream for T {}

pub type Pairs = Vec<(String, String)>;

/// One protocol connection.
pub struct Connection {
    rd: BufReader<Box<dyn Stream>>,
}

impl Connection {
    /// Connect to the local mpd: its Unix socket, else 127.0.0.1:6600.
    pub fn open() -> io::Result<Self> {
        Self::open_at(None)
    }

    /// Connect to `addr` (a socket path starting with `/`, or `host:port`),
    /// or to the local mpd when `None`.
    pub fn open_at(addr: Option<&str>) -> io::Result<Self> {
        let unix = |p: &str| UnixStream::connect(p).map(|s| Box::new(s) as Box<dyn Stream>);
        let tcp = |a: &str| -> io::Result<Box<dyn Stream>> {
            let t = TcpStream::connect(a)?;
            t.set_nodelay(true)?;
            Ok(Box::new(t))
        };
        let s = match addr {
            Some(a) if a.starts_with('/') => unix(a)?,
            Some(a) => tcp(a)?,
            None => unix(SOCKET).or_else(|e| {
                debug!("{SOCKET}: {e}, trying {TCP}");
                tcp(TCP)
            })?,
        };
        let mut c = Connection {
            rd: BufReader::new(s),
        };
        let mut greeting = String::new();
        c.rd.read_line(&mut greeting)?;
        if !greeting.starts_with("OK MPD") {
            return Err(io::Error::other(format!(
                "unexpected greeting: {greeting:?}"
            )));
        }
        Ok(c)
    }

    /// Open, retrying with backoff until mpd is up.
    pub fn open_retry() -> Self {
        let mut wait = Duration::from_millis(200);
        loop {
            match Self::open() {
                Ok(c) => return c,
                Err(e) => {
                    warn!("mpd: {e}; retry in {wait:?}");
                    std::thread::sleep(wait);
                    wait = (wait * 2).min(Duration::from_secs(5));
                }
            }
        }
    }

    /// Send one command and collect its `key: value` lines.
    /// An `ACK` reply becomes an error of kind `Other`.
    pub fn cmd(&mut self, line: &str) -> io::Result<Pairs> {
        let w = self.rd.get_mut();
        w.write_all(line.as_bytes())?;
        w.write_all(b"\n")?;
        w.flush()?;
        let mut out = Vec::new();
        loop {
            let mut l = String::new();
            if self.rd.read_line(&mut l)? == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "mpd closed the connection",
                ));
            }
            let l = l.trim_end_matches('\n');
            if l == "OK" {
                return Ok(out);
            }
            if l.starts_with("ACK") {
                return Err(io::Error::other(l.to_string()));
            }
            if let Some((k, v)) = l.split_once(": ") {
                out.push((k.to_string(), v.to_string()));
            }
        }
    }

    /// Block until one of `subsystems` changes.
    pub fn idle(&mut self, subsystems: &str) -> io::Result<Pairs> {
        self.cmd(&format!("idle {subsystems}"))
    }
}

pub fn get<'a>(p: &'a Pairs, key: &str) -> Option<&'a str> {
    p.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

pub fn parse_status(status: &Pairs, current: &Pairs) -> Status {
    Status {
        playing: get(status, "state") == Some("play"),
        volume: get(status, "volume")
            .and_then(|v| v.parse::<i32>().ok())
            .filter(|v| *v >= 0)
            .map(|v| v.min(100) as u8),
        pos: get(status, "song").and_then(|v| v.parse().ok()),
        title: get(current, "Title").unwrap_or_default().to_string(),
        name: get(current, "Name").unwrap_or_default().to_string(),
        error: get(status, "error").map(str::to_string),
    }
}

/// Names from a `listplaylistinfo` reply: the `#EXTINF` title, else the URL.
pub fn parse_stations(p: &Pairs) -> Vec<String> {
    let mut names = Vec::new();
    let mut cur: Option<String> = None;
    for (k, v) in p {
        match k.as_str() {
            "file" => {
                names.extend(cur.take());
                cur = Some(v.clone());
            }
            "Title" => cur = Some(v.clone()),
            _ => {}
        }
    }
    names.extend(cur);
    names
}

/// [`Player`] over mpd that reconnects when the connection drops.
pub struct MpdPlayer {
    conn: Connection,
}

impl MpdPlayer {
    /// Connect, waiting until mpd is up.
    pub fn connect() -> Self {
        MpdPlayer {
            conn: Connection::open_retry(),
        }
    }

    /// Connect once; fail if mpd is not reachable.
    pub fn try_connect() -> io::Result<Self> {
        Self::try_connect_at(None)
    }

    /// Connect once to `addr` (see [`Connection::open_at`]).
    pub fn try_connect_at(addr: Option<&str>) -> io::Result<Self> {
        Connection::open_at(addr).map(|conn| MpdPlayer { conn })
    }

    /// Run `f`; on an I/O error (not a protocol ACK) reconnect and retry once.
    fn with_retry<T>(&mut self, f: impl Fn(&mut Connection) -> io::Result<T>) -> io::Result<T> {
        match f(&mut self.conn) {
            Err(e) if e.kind() != io::ErrorKind::Other => {
                warn!("mpd: {e}; reconnecting");
                self.conn = Connection::open_retry();
                f(&mut self.conn)
            }
            r => r,
        }
    }

    fn run(&mut self, cmd: &str) -> io::Result<()> {
        self.with_retry(|c| c.cmd(cmd)).map(drop)
    }
}

impl Player for MpdPlayer {
    fn status(&mut self) -> io::Result<Status> {
        self.with_retry(|c| Ok(parse_status(&c.cmd("status")?, &c.cmd("currentsong")?)))
    }

    fn stations(&mut self) -> io::Result<Vec<String>> {
        self.with_retry(|c| {
            c.cmd(&format!("listplaylistinfo {STATIONS}"))
                .map(|p| parse_stations(&p))
        })
    }

    fn play(&mut self, pos: Option<usize>) -> io::Result<()> {
        match pos {
            Some(p) => self.run(&format!("play {p}")),
            None => self.run("play"),
        }
    }

    fn stop(&mut self) -> io::Result<()> {
        // stop, not pause: resuming a paused stream plays stale buffered audio
        self.run("stop")
    }

    fn set_volume(&mut self, volume: u8) -> io::Result<()> {
        self.run(&format!("setvol {}", volume.min(100)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(v: &[(&str, &str)]) -> Pairs {
        v.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn status_from_reply() {
        let st = pairs(&[("volume", "40"), ("state", "play"), ("song", "2")]);
        let cur = pairs(&[("file", "http://x"), ("Title", "A - B"), ("Name", "Radio")]);
        let s = parse_status(&st, &cur);
        assert!(s.playing);
        assert_eq!(s.volume, Some(40));
        assert_eq!(s.pos, Some(2));
        assert_eq!(s.title, "A - B");
        assert_eq!(s.name, "Radio");
    }

    #[test]
    fn no_mixer_means_no_volume() {
        let s = parse_status(&pairs(&[("volume", "-1"), ("state", "stop")]), &vec![]);
        assert_eq!(s.volume, None);
        assert!(!s.playing);
    }

    #[test]
    fn station_names_fall_back_to_url() {
        let p = pairs(&[
            ("file", "http://a"),
            ("Title", "A"),
            ("file", "http://b"),
            ("file", "http://c"),
            ("Title", "C"),
        ]);
        assert_eq!(parse_stations(&p), vec!["A", "http://b", "C"]);
    }
}
