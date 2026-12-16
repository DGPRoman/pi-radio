//! Minimal blocking client for the mpd text protocol.
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::net::TcpStream;
use std::time::Duration;

const SOCKET: &str = "/run/mpd/socket";
const TCP: &str = "127.0.0.1:6600";

trait Stream: io::Read + io::Write + Send {}
impl<T: io::Read + io::Write + Send> Stream for T {}

pub struct Mpd {
    rd: BufReader<Box<dyn Stream>>,
}

pub type Pairs = Vec<(String, String)>;

impl Mpd {
    pub fn connect() -> io::Result<Self> {
        let s: Box<dyn Stream> = match UnixStream::connect(SOCKET) {
            Ok(s) => Box::new(s),
            Err(_) => {
                let t = TcpStream::connect(TCP)?;
                t.set_nodelay(true)?;
                Box::new(t)
            }
        };
        let mut m = Mpd { rd: BufReader::new(s) };
        let mut greet = String::new();
        m.rd.read_line(&mut greet)?;
        if !greet.starts_with("OK MPD") {
            return Err(io::Error::new(io::ErrorKind::Other, format!("bad greeting: {greet}")));
        }
        Ok(m)
    }

    /// Send one command, return its key/value lines. `ACK` becomes an error.
    pub fn cmd(&mut self, line: &str) -> io::Result<Pairs> {
        let w = self.rd.get_mut();
        w.write_all(line.as_bytes())?;
        w.write_all(b"\n")?;
        w.flush()?;
        let mut out = Vec::new();
        loop {
            let mut l = String::new();
            if self.rd.read_line(&mut l)? == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "mpd closed"));
            }
            let l = l.trim_end_matches('\n');
            if l == "OK" {
                return Ok(out);
            }
            if l.starts_with("ACK") {
                return Err(io::Error::new(io::ErrorKind::Other, l.to_string()));
            }
            if let Some((k, v)) = l.split_once(": ") {
                out.push((k.to_string(), v.to_string()));
            }
        }
    }

    /// Block until one of the subsystems changes (mpd `idle`).
    pub fn idle(&mut self, subsystems: &str) -> io::Result<Pairs> {
        self.cmd(&format!("idle {subsystems}"))
    }
}

pub fn get<'a>(p: &'a Pairs, key: &str) -> Option<&'a str> {
    p.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

/// Connect, retrying until mpd is up.
pub fn connect_retry() -> Mpd {
    let mut wait = Duration::from_millis(200);
    loop {
        match Mpd::connect() {
            Ok(m) => return m,
            Err(e) => {
                eprintln!("mpd: {e}, retry in {wait:?}");
                std::thread::sleep(wait);
                wait = (wait * 2).min(Duration::from_secs(5));
            }
        }
    }
}

/// Status snapshot the UI needs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub playing: bool,
    pub volume: i32,
    pub pos: Option<usize>,
    pub title: String,
    pub name: String,
    pub error: Option<String>,
}

impl Mpd {
    pub fn status(&mut self) -> io::Result<Status> {
        let st = self.cmd("status")?;
        let cur = self.cmd("currentsong")?;
        Ok(Status {
            playing: get(&st, "state") == Some("play"),
            volume: get(&st, "volume").and_then(|v| v.parse().ok()).unwrap_or(-1),
            pos: get(&st, "song").and_then(|v| v.parse().ok()),
            title: get(&cur, "Title").unwrap_or("").to_string(),
            name: get(&cur, "Name").unwrap_or("").to_string(),
            error: get(&st, "error").map(str::to_string),
        })
    }

    /// Station names from the queue's source playlist (`#EXTINF` titles).
    pub fn stations(&mut self) -> io::Result<Vec<String>> {
        let p = self.cmd("listplaylistinfo stations")?;
        let mut names = Vec::new();
        let mut cur: Option<String> = None;
        for (k, v) in p {
            match k.as_str() {
                "file" => {
                    if let Some(n) = cur.take() { names.push(n); }
                    cur = Some(v);
                }
                "Title" => cur = Some(v),
                _ => {}
            }
        }
        if let Some(n) = cur { names.push(n); }
        Ok(names)
    }
}
