//! What the radio needs from a music player. `mpd::MpdPlayer` implements it
//! for real; tests use a fake.
use std::io;

/// Player state the UI and the controller logic care about.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub playing: bool,
    /// 0..=100, or `None` when the player has no mixer.
    pub volume: Option<u8>,
    /// Queue position of the current station.
    pub pos: Option<usize>,
    /// Stream title (ICY metadata), usually "Artist - Track".
    pub title: String,
    /// Stream name announced by the server (`icy-name`).
    pub name: String,
    pub error: Option<String>,
}

pub trait Player {
    fn status(&mut self) -> io::Result<Status>;
    /// Station names, in queue order.
    fn stations(&mut self) -> io::Result<Vec<String>>;
    /// Play the station at `pos`, or resume the current one.
    fn play(&mut self, pos: Option<usize>) -> io::Result<()>;
    fn stop(&mut self) -> io::Result<()>;
    fn set_volume(&mut self, volume: u8) -> io::Result<()>;
}
