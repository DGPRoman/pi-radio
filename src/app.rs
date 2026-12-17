//! Controller logic: knobs in, player commands and a view out. No hardware
//! and no clock of its own (time is passed in), so it is unit-tested.
use crate::input::Input;
use crate::player::{Player, Status};
use log::{info, warn};
use std::time::{Duration, Instant};

/// After the last turn of the station knob, start the highlighted station.
pub const BROWSE_TIMEOUT: Duration = Duration::from_millis(2500);
/// Volume change per encoder detent, in percent.
pub const VOLUME_STEP: i32 = 2;
const RETRY_MIN: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(30);
/// Playing this long counts as recovered: the backoff starts over.
const HEALTHY_AFTER: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    NowPlaying,
    Browse { cursor: usize, since: Instant },
}

/// What the screen shows.
#[derive(Debug, PartialEq, Eq)]
pub enum View<'a> {
    NowPlaying {
        station: &'a str,
        title: &'a str,
        playing: bool,
        volume: Option<u8>,
        note: Option<&'static str>,
    },
    Browse {
        stations: &'a [String],
        cursor: usize,
        current: Option<usize>,
    },
}

pub struct App<P: Player> {
    player: P,
    status: Status,
    stations: Vec<String>,
    mode: Mode,
    /// The listener pressed stop: do not restart playback on our own.
    user_stopped: bool,
    retry_at: Option<Instant>,
    retry_wait: Duration,
    playing_since: Option<Instant>,
}

impl<P: Player> App<P> {
    pub fn new(mut player: P) -> Self {
        let stations = player.stations().unwrap_or_else(|e| {
            warn!("stations playlist: {e}");
            Vec::new()
        });
        info!("{} stations", stations.len());
        let mut app = App {
            player,
            status: Status::default(),
            stations,
            mode: Mode::NowPlaying,
            user_stopped: false,
            retry_at: None,
            retry_wait: RETRY_MIN,
            playing_since: None,
        };
        app.refresh();
        app
    }

    /// Re-read the player state (call when the player reports a change).
    pub fn refresh(&mut self) {
        match self.player.status() {
            Ok(s) => {
                if s.playing {
                    // started from anywhere (knob, bot, mpc): keep it playing again
                    self.user_stopped = false;
                }
                self.status = s;
            }
            Err(e) => warn!("status: {e}"),
        }
    }

    fn check(&self, what: &str, r: std::io::Result<()>) {
        if let Err(e) = r {
            warn!("{what}: {e}");
        }
    }

    pub fn on_input(&mut self, input: Input, now: Instant) {
        match input {
            Input::Volume(d) => {
                let v = (i32::from(self.status.volume.unwrap_or(0)) + d * VOLUME_STEP).clamp(0, 100)
                    as u8;
                let r = self.player.set_volume(v);
                self.check("volume", r);
            }
            Input::Station(d) => {
                let n = self.stations.len();
                if n == 0 {
                    return;
                }
                let from = match self.mode {
                    Mode::Browse { cursor, .. } => cursor,
                    Mode::NowPlaying => self.status.pos.unwrap_or(0),
                };
                let cursor = (from as i64 + i64::from(d)).rem_euclid(n as i64) as usize;
                self.mode = Mode::Browse { cursor, since: now };
            }
            Input::Select => match self.mode {
                Mode::Browse { cursor, .. } => self.play(cursor),
                Mode::NowPlaying if !self.stations.is_empty() => {
                    self.mode = Mode::Browse {
                        cursor: self.status.pos.unwrap_or(0),
                        since: now,
                    };
                }
                Mode::NowPlaying => {}
            },
            Input::PlayPause => {
                if self.status.playing {
                    self.user_stopped = true;
                    let r = self.player.stop();
                    self.check("stop", r);
                } else {
                    self.user_stopped = false;
                    let r = self.player.play(None);
                    self.check("play", r);
                }
            }
            Input::SelectLong => {}
        }
        self.refresh();
    }

    fn play(&mut self, pos: usize) {
        self.mode = Mode::NowPlaying;
        self.user_stopped = false;
        if Some(pos) != self.status.pos || !self.status.playing {
            let r = self.player.play(Some(pos));
            self.check("play", r);
        }
    }

    /// Periodic work: finish browsing, and restart a failed stream with
    /// backoff. Only a stop with a player error counts as failed: a stop from
    /// the knob, the bot or `mpc` is left alone.
    pub fn tick(&mut self, now: Instant) {
        if let Mode::Browse { cursor, since } = self.mode {
            if now.duration_since(since) >= BROWSE_TIMEOUT {
                self.play(cursor);
                self.refresh();
            }
        }
        // A failing stream flips to "play" for a moment on every retry, so only
        // a stretch of real playback resets the backoff.
        if self.status.playing {
            let since = *self.playing_since.get_or_insert(now);
            if now.duration_since(since) >= HEALTHY_AFTER {
                self.retry_wait = RETRY_MIN;
            }
        } else {
            self.playing_since = None;
        }
        let failed = !self.status.playing && self.status.error.is_some();
        if !failed || self.user_stopped || self.stations.is_empty() {
            self.retry_at = None;
            return;
        }
        match self.retry_at {
            None => self.retry_at = Some(now + self.retry_wait),
            Some(t) if now >= t => {
                info!(
                    "stream failed ({}); restarting, next wait {:?}",
                    self.status.error.as_deref().unwrap_or("?"),
                    self.retry_wait * 2
                );
                let r = self.player.play(None);
                self.check("restart", r);
                self.retry_wait = (self.retry_wait * 2).min(RETRY_MAX);
                self.retry_at = Some(now + self.retry_wait);
                self.refresh();
            }
            Some(_) => {}
        }
    }

    pub fn view(&self) -> View<'_> {
        match self.mode {
            Mode::Browse { cursor, .. } => View::Browse {
                stations: &self.stations,
                cursor,
                current: self.status.pos,
            },
            Mode::NowPlaying => {
                let s = &self.status;
                let station = s
                    .pos
                    .and_then(|p| self.stations.get(p))
                    .map(String::as_str)
                    .filter(|n| !n.contains("://"))
                    .or((!s.name.is_empty()).then_some(s.name.as_str()))
                    .unwrap_or("pi-radio");
                let note = if s.playing {
                    None
                } else if s.error.is_some() && !self.user_stopped {
                    Some("reconnecting...")
                } else {
                    Some("stopped")
                };
                View::NowPlaying {
                    station,
                    title: &s.title,
                    playing: s.playing,
                    volume: s.volume,
                    note,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    #[derive(Default)]
    struct Fake {
        playing: bool,
        pos: usize,
        volume: u8,
        error: Option<String>,
        log: Vec<String>,
    }

    impl Player for Fake {
        fn status(&mut self) -> io::Result<Status> {
            Ok(Status {
                playing: self.playing,
                pos: Some(self.pos),
                volume: Some(self.volume),
                error: self.error.clone(),
                ..Default::default()
            })
        }
        fn stations(&mut self) -> io::Result<Vec<String>> {
            Ok(vec!["A".into(), "B".into(), "C".into()])
        }
        fn play(&mut self, pos: Option<usize>) -> io::Result<()> {
            self.log.push(format!("play {pos:?}"));
            if let Some(p) = pos {
                self.pos = p;
            }
            self.playing = true;
            Ok(())
        }
        fn stop(&mut self) -> io::Result<()> {
            self.log.push("stop".into());
            self.playing = false;
            Ok(())
        }
        fn set_volume(&mut self, v: u8) -> io::Result<()> {
            self.volume = v;
            Ok(())
        }
    }

    fn app(playing: bool) -> App<Fake> {
        App::new(Fake {
            playing,
            volume: 50,
            ..Default::default()
        })
    }

    #[test]
    fn volume_clamps() {
        let mut a = app(true);
        let t = Instant::now();
        a.on_input(Input::Volume(100), t);
        assert_eq!(a.status.volume, Some(100));
        a.on_input(Input::Volume(-100), t);
        assert_eq!(a.status.volume, Some(0));
    }

    #[test]
    fn browse_wraps_and_starts_after_timeout() {
        let mut a = app(true);
        let t = Instant::now();
        a.on_input(Input::Station(-1), t);
        assert!(matches!(a.view(), View::Browse { cursor: 2, .. }));
        a.tick(t + BROWSE_TIMEOUT / 2);
        assert!(a.player.log.is_empty());
        a.tick(t + BROWSE_TIMEOUT);
        assert_eq!(a.player.log, ["play Some(2)"]);
        assert!(matches!(a.view(), View::NowPlaying { station: "C", .. }));
    }

    #[test]
    fn press_while_browsing_starts_now() {
        let mut a = app(true);
        let t = Instant::now();
        a.on_input(Input::Station(1), t);
        a.on_input(Input::Select, t);
        assert_eq!(a.player.log, ["play Some(1)"]);
    }

    #[test]
    fn browsing_back_to_current_station_does_not_restart_it() {
        let mut a = app(true);
        let t = Instant::now();
        a.on_input(Input::Station(1), t);
        a.on_input(Input::Station(-1), t);
        a.tick(t + BROWSE_TIMEOUT);
        assert!(a.player.log.is_empty());
    }

    #[test]
    fn user_stop_is_respected() {
        let mut a = app(true);
        let t = Instant::now();
        a.on_input(Input::PlayPause, t);
        for s in 1..100 {
            a.tick(t + Duration::from_secs(s));
        }
        assert_eq!(a.player.log, ["stop"]);
        assert!(matches!(
            a.view(),
            View::NowPlaying {
                note: Some("stopped"),
                ..
            }
        ));
    }

    /// Every restart "plays" for a moment and then fails again.
    fn fail_again(a: &mut App<Fake>, t: Instant) {
        a.refresh();
        a.tick(t);
        a.player.playing = false;
        a.refresh();
    }

    #[test]
    fn failed_stream_restarts_with_backoff() {
        let mut a = App::new(Fake {
            error: Some("connection refused".into()),
            ..Default::default()
        });
        let t = Instant::now();
        let at = |s: u64| t + Duration::from_secs(s);
        a.tick(t); // arms the retry: 1 s
        a.tick(t + Duration::from_millis(500));
        assert!(a.player.log.is_empty());
        a.tick(at(1));
        assert_eq!(a.player.log.len(), 1);
        fail_again(&mut a, at(1));
        a.tick(at(2));
        a.tick(at(2));
        assert_eq!(a.player.log.len(), 1, "second retry waits 2 s");
        a.tick(at(4));
        assert_eq!(a.player.log.len(), 2);
        fail_again(&mut a, at(4));
        a.tick(at(4));
        a.tick(at(7));
        assert_eq!(a.player.log.len(), 2, "third retry waits 4 s");
        a.tick(at(8));
        assert_eq!(a.player.log.len(), 3);
    }

    #[test]
    fn long_playback_resets_backoff() {
        let mut a = App::new(Fake {
            error: Some("x".into()),
            ..Default::default()
        });
        let t = Instant::now();
        a.tick(t);
        a.tick(t + Duration::from_secs(1));
        fail_again(&mut a, t + Duration::from_secs(1));
        assert_eq!(a.retry_wait, Duration::from_secs(2));
        a.player.playing = true;
        a.refresh();
        a.tick(t + Duration::from_secs(2));
        a.tick(t + Duration::from_secs(2) + HEALTHY_AFTER);
        assert_eq!(a.retry_wait, RETRY_MIN);
    }

    #[test]
    fn stop_from_elsewhere_is_left_alone() {
        let mut a = app(true);
        a.player.playing = false; // e.g. `mpc stop` or the bot, no error
        a.refresh();
        let t = Instant::now();
        for s in 0..100 {
            a.tick(t + Duration::from_secs(s));
        }
        assert!(a.player.log.is_empty());
    }

    #[test]
    fn playing_from_elsewhere_clears_user_stop() {
        let mut a = app(true);
        let t = Instant::now();
        a.on_input(Input::PlayPause, t);
        a.player.playing = true; // e.g. the bot
        a.refresh();
        assert!(!a.user_stopped);
    }
}
