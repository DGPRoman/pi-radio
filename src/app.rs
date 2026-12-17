//! Controller logic: knobs in, player commands and a view out. No hardware
//! and no clock of its own (time is passed in), so it is unit-tested.
//!
//! Knobs: left turns the volume, a short press switches radio <-> clock, a
//! long press opens or closes the settings pages. Right turns through the
//! stations; a press picks the highlighted one, or else plays/stops.
use crate::clock::LocalTime;
use crate::input::Input;
use crate::player::{Player, Status};
use crate::weather::Weather;
use log::{info, warn};
use std::time::{Duration, Instant};

/// After the last turn of the station knob, start the highlighted station.
pub const BROWSE_TIMEOUT: Duration = Duration::from_millis(2500);
/// Holding the left button this long opens (or closes) the settings.
pub const LONG_PRESS: Duration = Duration::from_millis(1500);
/// Volume change per encoder detent, in percent.
pub const VOLUME_STEP: i32 = 2;
const RETRY_MIN: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(30);
/// Playing this long counts as recovered: the backoff starts over.
const HEALTHY_AFTER: Duration = Duration::from_secs(10);

/// The main screen the left button switches between. The radio plays on both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Radio,
    Clock,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Browse {
    cursor: usize,
    since: Instant,
}

/// Something the caller has to do outside the controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    OpenSettings,
    CloseSettings,
}

/// Where to reach the settings pages, shown on the screen while they are open.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SettingsInfo {
    /// e.g. "http://192.168.1.20/"
    pub url: String,
    /// Set while the radio runs its own setup network: (name, password).
    pub hotspot: Option<(String, String)>,
}

/// What the screen shows.
#[derive(Debug, PartialEq)]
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
    Clock {
        now: LocalTime,
        weather: Option<&'a Weather>,
        station: &'a str,
        playing: bool,
        volume: Option<u8>,
    },
    Settings(&'a SettingsInfo),
}

pub struct App<P: Player> {
    player: P,
    status: Status,
    stations: Vec<String>,
    screen: Screen,
    browse: Option<Browse>,
    /// Left button held since; `long_done` once its long press has fired.
    mode_down: Option<Instant>,
    long_done: bool,
    settings: Option<SettingsInfo>,
    weather: Option<Weather>,
    /// The listener pressed stop: do not restart playback on our own.
    user_stopped: bool,
    retry_at: Option<Instant>,
    retry_wait: Duration,
    playing_since: Option<Instant>,
}

impl<P: Player> App<P> {
    pub fn new(player: P) -> Self {
        let mut app = App {
            player,
            status: Status::default(),
            stations: Vec::new(),
            screen: Screen::Radio,
            browse: None,
            mode_down: None,
            long_done: false,
            settings: None,
            weather: None,
            user_stopped: false,
            retry_at: None,
            retry_wait: RETRY_MIN,
            playing_since: None,
        };
        app.reload_stations();
        app.refresh();
        app
    }

    /// Re-read the station list (call when the stored playlist changed).
    pub fn reload_stations(&mut self) {
        match self.player.stations() {
            Ok(s) => {
                info!("{} stations", s.len());
                self.stations = s;
            }
            Err(e) => warn!("stations playlist: {e}"),
        }
        if let Some(b) = &mut self.browse {
            if b.cursor >= self.stations.len() {
                self.browse = None;
            }
        }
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

    pub fn settings_open(&self) -> bool {
        self.settings.is_some()
    }

    /// The caller opened (`Some`) or closed (`None`) the settings pages.
    pub fn set_settings(&mut self, info: Option<SettingsInfo>) {
        self.settings = info;
    }

    pub fn set_weather(&mut self, w: Option<Weather>) {
        self.weather = w;
    }

    fn check(&self, what: &str, r: std::io::Result<()>) {
        if let Err(e) = r {
            warn!("{what}: {e}");
        }
    }

    fn long_press(&mut self) -> Action {
        self.long_done = true;
        if self.settings.is_some() {
            Action::CloseSettings
        } else {
            Action::OpenSettings
        }
    }

    pub fn on_input(&mut self, input: Input, now: Instant) -> Option<Action> {
        let mut action = None;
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
                    return None;
                }
                let from = match self.browse {
                    Some(b) => b.cursor,
                    None => self.status.pos.unwrap_or(0),
                };
                let cursor = (from as i64 + i64::from(d)).rem_euclid(n as i64) as usize;
                self.browse = Some(Browse { cursor, since: now });
            }
            Input::Select => match self.browse {
                Some(b) => self.play(b.cursor),
                None => self.play_pause(),
            },
            Input::ModeDown => {
                self.mode_down = Some(now);
                self.long_done = false;
            }
            Input::ModeUp => {
                let t = self.mode_down.take()?;
                if self.long_done {
                    // fired already from tick()
                } else if now.duration_since(t) >= LONG_PRESS {
                    action = Some(self.long_press());
                } else if self.settings.is_some() {
                    action = Some(Action::CloseSettings);
                } else if self.browse.take().is_none() {
                    self.screen = match self.screen {
                        Screen::Radio => Screen::Clock,
                        Screen::Clock => Screen::Radio,
                    };
                }
            }
        }
        self.refresh();
        action
    }

    fn play_pause(&mut self) {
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

    fn play(&mut self, pos: usize) {
        self.browse = None;
        self.user_stopped = false;
        if Some(pos) != self.status.pos || !self.status.playing {
            let r = self.player.play(Some(pos));
            self.check("play", r);
        }
    }

    /// Periodic work: long press, finish browsing, and restart a failed
    /// stream with backoff. Only a stop with a player error counts as failed:
    /// a stop from the knob, the bot or `mpc` is left alone.
    pub fn tick(&mut self, now: Instant) -> Option<Action> {
        let mut action = None;
        if let Some(t) = self.mode_down {
            if !self.long_done && now.duration_since(t) >= LONG_PRESS {
                action = Some(self.long_press());
            }
        }
        if let Some(b) = self.browse {
            if now.duration_since(b.since) >= BROWSE_TIMEOUT {
                self.play(b.cursor);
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
            return action;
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
        action
    }

    fn station_name(&self) -> &str {
        let s = &self.status;
        s.pos
            .and_then(|p| self.stations.get(p))
            .map(String::as_str)
            .filter(|n| !n.contains("://"))
            .or((!s.name.is_empty()).then_some(s.name.as_str()))
            .unwrap_or("pi-radio")
    }

    /// What to draw; `now` is the local wall-clock time for the clock screen.
    pub fn view(&self, now: &LocalTime) -> View<'_> {
        if let Some(b) = self.browse {
            return View::Browse {
                stations: &self.stations,
                cursor: b.cursor,
                current: self.status.pos,
            };
        }
        if let Some(info) = &self.settings {
            return View::Settings(info);
        }
        let s = &self.status;
        match self.screen {
            Screen::Clock => View::Clock {
                now: *now,
                weather: self.weather.as_ref(),
                station: self.station_name(),
                playing: s.playing,
                volume: s.volume,
            },
            Screen::Radio => {
                let note = if s.playing {
                    None
                } else if s.error.is_some() && !self.user_stopped {
                    Some("reconnecting...")
                } else {
                    Some("stopped")
                };
                View::NowPlaying {
                    station: self.station_name(),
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

    const T0: LocalTime = LocalTime {
        hour: 9,
        min: 41,
        sec: 0,
        wday: 2,
        mday: 1,
        mon: 11,
    };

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
        assert!(matches!(a.view(&T0), View::Browse { cursor: 2, .. }));
        a.tick(t + BROWSE_TIMEOUT / 2);
        assert!(a.player.log.is_empty());
        a.tick(t + BROWSE_TIMEOUT);
        assert_eq!(a.player.log, ["play Some(2)"]);
        assert!(matches!(a.view(&T0), View::NowPlaying { station: "C", .. }));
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
        a.on_input(Input::Select, t);
        for s in 1..100 {
            a.tick(t + Duration::from_secs(s));
        }
        assert_eq!(a.player.log, ["stop"]);
        assert!(matches!(
            a.view(&T0),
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
        a.on_input(Input::Select, t);
        a.player.playing = true; // e.g. the bot
        a.refresh();
        assert!(!a.user_stopped);
    }

    #[test]
    fn short_press_switches_screen_and_keeps_playing() {
        let mut a = app(true);
        let t = Instant::now();
        a.on_input(Input::ModeDown, t);
        assert_eq!(
            a.on_input(Input::ModeUp, t + Duration::from_millis(200)),
            None
        );
        assert!(matches!(a.view(&T0), View::Clock { playing: true, .. }));
        a.on_input(Input::ModeDown, t);
        a.on_input(Input::ModeUp, t);
        assert!(matches!(a.view(&T0), View::NowPlaying { .. }));
        assert!(a.player.log.is_empty(), "the stream is not touched");
    }

    #[test]
    fn long_press_fires_while_held_then_closes() {
        let mut a = app(true);
        let t = Instant::now();
        a.on_input(Input::ModeDown, t);
        assert_eq!(a.tick(t + LONG_PRESS / 2), None);
        assert_eq!(a.tick(t + LONG_PRESS), Some(Action::OpenSettings));
        assert_eq!(a.tick(t + LONG_PRESS * 2), None, "fires once");
        assert_eq!(a.on_input(Input::ModeUp, t + LONG_PRESS * 2), None);
        assert_eq!(a.screen, Screen::Radio, "release does not switch screens");
        a.set_settings(Some(SettingsInfo::default()));
        assert!(matches!(a.view(&T0), View::Settings(_)));
        // a short press closes, like a long one
        a.on_input(Input::ModeDown, t);
        assert_eq!(
            a.on_input(Input::ModeUp, t + Duration::from_millis(100)),
            Some(Action::CloseSettings)
        );
    }

    #[test]
    fn long_press_released_between_ticks_still_counts() {
        let mut a = app(true);
        let t = Instant::now();
        a.on_input(Input::ModeDown, t);
        assert_eq!(
            a.on_input(Input::ModeUp, t + LONG_PRESS),
            Some(Action::OpenSettings)
        );
    }

    #[test]
    fn select_plays_and_stops_outside_browsing() {
        let mut a = app(true);
        let t = Instant::now();
        a.on_input(Input::Select, t);
        a.on_input(Input::Select, t);
        assert_eq!(a.player.log, ["stop", "play None"]);
    }

    #[test]
    fn browsing_from_the_clock_returns_to_it() {
        let mut a = app(true);
        let t = Instant::now();
        a.on_input(Input::ModeDown, t);
        a.on_input(Input::ModeUp, t);
        a.on_input(Input::Station(1), t);
        assert!(matches!(a.view(&T0), View::Browse { .. }));
        a.on_input(Input::Select, t);
        assert!(matches!(a.view(&T0), View::Clock { station: "B", .. }));
    }
}
