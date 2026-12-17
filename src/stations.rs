//! Editing the station list from the settings pages. The list is mpd's stored
//! playlist `stations.m3u` (`#EXTINF` lines carry the names); the queue the
//! knob steps through is loaded from it. Every edit is written to the file and
//! made on the queue the same way, so the station on air keeps playing.
use crate::mpd::{get, Connection};
use std::io;
use std::path::{Path, PathBuf};

pub const MAX: usize = 100;
const NAME_MAX: usize = 60;
const URL_MAX: usize = 300;

fn file() -> PathBuf {
    let dir =
        std::env::var_os("PI_RADIO_PLAYLISTS").unwrap_or_else(|| "/var/lib/mpd/playlists".into());
    Path::new(&dir).join("stations.m3u")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Station {
    pub name: String,
    pub url: String,
}

pub fn parse_m3u(text: &str) -> Vec<Station> {
    let mut out = Vec::new();
    let mut name: Option<String> = None;
    for l in text.lines().map(str::trim) {
        if let Some(info) = l.strip_prefix("#EXTINF:") {
            name = info.split_once(',').map(|(_, n)| n.trim().to_string());
        } else if l.is_empty() || l.starts_with('#') {
            continue;
        } else {
            out.push(Station {
                name: name
                    .take()
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| l.to_string()),
                url: l.to_string(),
            });
        }
    }
    out
}

pub fn to_m3u(list: &[Station]) -> String {
    let mut s = String::from("#EXTM3U\n");
    for st in list {
        s.push_str(&format!("#EXTINF:-1,{}\n{}\n", st.name, st.url));
    }
    s
}

pub fn load() -> io::Result<Vec<Station>> {
    Ok(parse_m3u(&std::fs::read_to_string(file())?))
}

fn save(list: &[Station]) -> io::Result<()> {
    let p = file();
    let tmp = p.with_extension("m3u.tmp");
    std::fs::write(&tmp, to_m3u(list))?;
    std::fs::rename(tmp, p)
}

/// Clean up what came from the form; `None` if it cannot be a station.
pub fn checked(name: &str, url: &str) -> Option<Station> {
    let name: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .chars()
        .take(NAME_MAX)
        .collect();
    let url = url.trim();
    let ok_url = (url.starts_with("http://") || url.starts_with("https://"))
        && url.len() <= URL_MAX
        && !url.chars().any(|c| c.is_whitespace() || c.is_control());
    (!name.is_empty() && ok_url).then(|| Station {
        name,
        url: url.to_string(),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edit {
    Up(usize),
    Down(usize),
    Delete(usize),
}

/// Apply `edit` to `list`; false if it does not fit (out of range, last one).
fn apply(list: &mut Vec<Station>, edit: Edit) -> bool {
    let n = list.len();
    match edit {
        Edit::Up(i) if i > 0 && i < n => list.swap(i - 1, i),
        Edit::Down(i) if i + 1 < n => list.swap(i, i + 1),
        Edit::Delete(i) if i < n && n > 1 => {
            list.remove(i);
        }
        _ => return false,
    }
    true
}

fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The queue matches the file before an edit: edit both. If it does not
/// (someone changed the queue by hand), reload the queue from the file.
fn sync_queue(c: &mut Connection, before: &[Station], queue_cmd: &str) -> io::Result<()> {
    let len = get(&c.cmd("status")?, "playlistlength").and_then(|v| v.parse::<usize>().ok());
    if len == Some(before.len()) {
        c.cmd(queue_cmd)?;
        return Ok(());
    }
    let playing = get(&c.cmd("status")?, "state") == Some("play");
    let url = get(&c.cmd("currentsong")?, "file").map(str::to_string);
    c.cmd("clear")?;
    c.cmd("load stations")?;
    if playing {
        let after = load()?;
        let pos = url
            .and_then(|u| after.iter().position(|s| s.url == u))
            .unwrap_or(0);
        c.cmd(&format!("play {pos}"))?;
    }
    Ok(())
}

pub fn add(st: Station) -> io::Result<bool> {
    let mut list = load()?;
    if list.len() >= MAX || list.iter().any(|s| s.url == st.url) {
        return Ok(false);
    }
    let before = list.clone();
    let cmd = format!("add {}", quote(&st.url));
    list.push(st);
    save(&list)?;
    sync_queue(&mut Connection::open()?, &before, &cmd)?;
    Ok(true)
}

pub fn edit(e: Edit) -> io::Result<bool> {
    let mut list = load()?;
    let before = list.clone();
    if !apply(&mut list, e) {
        return Ok(false);
    }
    save(&list)?;
    let cmd = match e {
        Edit::Up(i) => format!("move {i} {}", i - 1),
        Edit::Down(i) => format!("move {i} {}", i + 1),
        Edit::Delete(i) => format!("delete {i}"),
    };
    sync_queue(&mut Connection::open()?, &before, &cmd)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(n: &str) -> Station {
        Station {
            name: n.into(),
            url: format!("http://{n}"),
        }
    }

    #[test]
    fn m3u_round_trip() {
        let text = "#EXTM3U\n#EXTINF:-1,Radio ROKS\nhttp://a/b\n\n# note\nhttp://no-name\n";
        let list = parse_m3u(text);
        assert_eq!(list[0].name, "Radio ROKS");
        assert_eq!(list[1].name, "http://no-name");
        assert_eq!(parse_m3u(&to_m3u(&list)), list);
    }

    #[test]
    fn checks_input() {
        assert_eq!(checked(" A\nB ", " http://x/y ").unwrap().name, "A B");
        assert!(checked("", "http://x").is_none());
        assert!(checked("A", "ftp://x").is_none());
        assert!(checked("A", "http://x y").is_none());
        assert_eq!(
            checked(&"я".repeat(99), "https://x")
                .unwrap()
                .name
                .chars()
                .count(),
            NAME_MAX
        );
    }

    #[test]
    fn edits() {
        let mut l = vec![st("a"), st("b"), st("c")];
        assert!(apply(&mut l, Edit::Up(2)));
        assert!(!apply(&mut l, Edit::Up(0)));
        assert!(!apply(&mut l, Edit::Down(2)));
        assert!(apply(&mut l, Edit::Delete(0)));
        assert_eq!(l, [st("c"), st("b")]);
        assert!(apply(&mut l, Edit::Delete(0)));
        assert!(!apply(&mut l, Edit::Delete(0)), "keeps the last one");
    }

    #[test]
    fn quotes_for_mpd() {
        assert_eq!(quote(r#"http://a/"b"\c"#), r#""http://a/\"b\"\\c""#);
    }
}
