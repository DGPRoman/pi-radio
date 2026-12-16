mod input;
mod lcd;
mod mpd;
mod ui;

use input::Input;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

enum Ev {
    In(Input),
    Mpd,
}

const BROWSE_TIMEOUT: Duration = Duration::from_millis(2500);
const VOL_STEP: i32 = 2;

#[derive(PartialEq)]
enum Screen {
    Now,
    Browse { cursor: usize, since: Instant },
}

struct App {
    mpd: mpd::Mpd,
    st: mpd::Status,
    stations: Vec<String>,
    screen: Screen,
    /// User pressed stop: the watchdog must not restart playback.
    user_stopped: bool,
    retry_at: Option<Instant>,
    retry_wait: Duration,
}

impl App {
    fn refresh(&mut self) {
        loop {
            match self.mpd.status() {
                Ok(s) => {
                    if s.playing {
                        // started from anywhere (knob, bot): watchdog is on again
                        self.user_stopped = false;
                        self.retry_wait = Duration::from_secs(1);
                        self.retry_at = None;
                    }
                    self.st = s;
                    return;
                }
                Err(e) => {
                    eprintln!("mpd status: {e}; reconnecting");
                    self.mpd = mpd::connect_retry();
                }
            }
        }
    }

    fn send(&mut self, cmd: &str) {
        if let Err(e) = self.mpd.cmd(cmd) {
            eprintln!("mpd `{cmd}`: {e}");
            if e.kind() != std::io::ErrorKind::Other {
                self.mpd = mpd::connect_retry();
                let _ = self.mpd.cmd(cmd);
            }
        }
    }

    fn handle(&mut self, i: Input) {
        match i {
            Input::Volume(d) => {
                let v = (self.st.volume.max(0) + d * VOL_STEP).clamp(0, 100);
                self.send(&format!("setvol {v}"));
            }
            Input::Station(d) if !self.stations.is_empty() => {
                let n = self.stations.len() as i32;
                let from = match self.screen {
                    Screen::Browse { cursor, .. } => cursor,
                    Screen::Now => self.st.pos.unwrap_or(0),
                };
                let cursor = (from as i32 + d).rem_euclid(n) as usize;
                self.screen = Screen::Browse { cursor, since: Instant::now() };
            }
            Input::Select => {
                if let Screen::Browse { cursor, .. } = self.screen {
                    self.play(cursor);
                } else if !self.stations.is_empty() {
                    let cursor = self.st.pos.unwrap_or(0);
                    self.screen = Screen::Browse { cursor, since: Instant::now() };
                }
            }
            Input::PlayPause => {
                if self.st.playing {
                    self.user_stopped = true;
                    // stop, not pause: resuming a paused stream plays stale audio
                    self.send("stop");
                } else {
                    self.user_stopped = false;
                    self.send("play");
                }
            }
            Input::SelectLong | Input::Station(_) => {}
        }
        self.refresh();
    }

    fn play(&mut self, pos: usize) {
        self.user_stopped = false;
        self.screen = Screen::Now;
        self.send(&format!("play {pos}"));
    }

    /// Streams drop; mpd (repeat+single) retries once, then stops. Restart
    /// with backoff unless the user stopped it.
    fn watchdog(&mut self) {
        if self.st.playing || self.user_stopped || self.stations.is_empty() {
            return;
        }
        let now = Instant::now();
        match self.retry_at {
            None => self.retry_at = Some(now + self.retry_wait),
            Some(t) if now >= t => {
                eprintln!("watchdog: restarting playback");
                self.send("play");
                self.retry_wait = (self.retry_wait * 2).min(Duration::from_secs(30));
                self.retry_at = Some(now + self.retry_wait);
                self.refresh();
            }
            _ => {}
        }
    }

    fn draw(&self, fb: &mut ui::Fb) {
        match self.screen {
            Screen::Browse { cursor, .. } => ui::station_list(fb, &self.stations, cursor, self.st.pos),
            Screen::Now => {
                let station = self
                    .st
                    .pos
                    .and_then(|p| self.stations.get(p))
                    .map(String::as_str)
                    .filter(|s| !s.starts_with("http"))
                    .unwrap_or(if self.st.name.is_empty() { "pi-radio" } else { &self.st.name });
                let status = if self.st.playing {
                    None
                } else if self.user_stopped {
                    Some("stop")
                } else if self.st.error.is_some() {
                    Some("нема зв'язку")
                } else {
                    Some("з'єднання...")
                };
                ui::now_playing(fb, &ui::NowPlaying {
                    station,
                    title: &self.st.title,
                    playing: self.st.playing,
                    volume: self.st.volume,
                    status,
                });
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--render-demo") {
        demo(args.get(2).map(String::as_str).unwrap_or("."));
        return;
    }

    let mut lcd = match lcd::Lcd::open() {
        Ok(l) => Some(l),
        Err(e) => {
            eprintln!("display unavailable: {e}; running headless");
            None
        }
    };
    let mut fb = ui::Fb::new();
    let mut show = |fb: &ui::Fb| {
        if let Some(l) = lcd.as_mut() {
            if let Err(e) = l.flush(fb) {
                eprintln!("{e}");
            }
        }
    };
    ui::message(&mut fb, "pi-radio", "чекаю mpd...");
    show(&fb);

    let (tx, rx) = mpsc::channel();
    let (itx, irx) = mpsc::channel();
    eprintln!("input devices: {}", input::spawn(itx));
    {
        let tx = tx.clone();
        std::thread::spawn(move || for i in irx { if tx.send(Ev::In(i)).is_err() { return; } });
    }
    {
        let tx = tx.clone();
        std::thread::spawn(move || loop {
            let mut m = mpd::connect_retry();
            while m.idle("player mixer playlist options").is_ok() {
                if tx.send(Ev::Mpd).is_err() {
                    return;
                }
            }
        });
    }

    let mut app = App {
        mpd: mpd::connect_retry(),
        st: Default::default(),
        stations: Vec::new(),
        screen: Screen::Now,
        user_stopped: false,
        retry_at: None,
        retry_wait: Duration::from_secs(1),
    };
    app.stations = app.mpd.stations().unwrap_or_else(|e| {
        eprintln!("stations playlist: {e}");
        Vec::new()
    });
    app.refresh();
    app.draw(&mut fb);
    show(&fb);

    loop {
        let ev = rx.recv_timeout(Duration::from_millis(500));
        match ev {
            Ok(Ev::In(i)) => app.handle(i),
            Ok(Ev::Mpd) => app.refresh(),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        // coalesce bursts (fast knob turns) into one redraw
        while let Ok(ev) = rx.try_recv() {
            match ev {
                Ev::In(i) => app.handle(i),
                Ev::Mpd => app.refresh(),
            }
        }
        if let Screen::Browse { cursor, since } = app.screen {
            if since.elapsed() >= BROWSE_TIMEOUT {
                if Some(cursor) != app.st.pos {
                    app.play(cursor);
                    app.refresh();
                } else {
                    app.screen = Screen::Now;
                }
            }
        }
        app.watchdog();
        app.draw(&mut fb);
        show(&fb);
    }
}

/// Write each screen as a PPM, to check the layout without hardware.
fn demo(dir: &str) {
    let mut fb = ui::Fb::new();
    let save = |fb: &ui::Fb, name: &str| {
        use std::io::Write;
        use embedded_graphics::pixelcolor::{Rgb888, RgbColor};
        let mut out = format!("P6\n{} {}\n255\n", ui::W, ui::H).into_bytes();
        for p in &fb.px {
            let c: Rgb888 = (*p).into();
            out.extend_from_slice(&[c.r(), c.g(), c.b()]);
        }
        std::fs::File::create(format!("{dir}/{name}.ppm")).unwrap().write_all(&out).unwrap();
    };
    ui::now_playing(&mut fb, &ui::NowPlaying {
        station: "Radio z Kryjivky",
        title: "Океан Ельзи — Обійми (live у Львові, 2024)",
        playing: true,
        volume: 40,
        status: None,
    });
    save(&fb, "now");
    ui::now_playing(&mut fb, &ui::NowPlaying {
        station: "ROKS",
        title: "",
        playing: false,
        volume: 40,
        status: Some("з'єднання..."),
    });
    save(&fb, "connecting");
    let names: Vec<String> = ["ROKS", "Hromadske", "Radio z Kryjivky", "Urban Space", "1Live", "Metal"]
        .iter().map(|s| s.to_string()).collect();
    ui::station_list(&mut fb, &names, 2, Some(0));
    save(&fb, "list");
}
