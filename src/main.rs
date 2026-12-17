//! pi-radio: internet radio controller for a Raspberry Pi Zero 2 W.
//!
//! Threads: one per input device, one waiting on mpd `idle`, one fetching the
//! weather and, while settings are open, the settings web server. They feed a
//! single channel; the main loop applies events to [`app::App`] and redraws.
mod app;
mod clock;
mod input;
mod lcd;
#[allow(dead_code)] // shared with pi-bot; not every helper is used here
mod mpd;
mod player;
mod settings;
mod stations;
mod ui;
mod weather;
mod web;
mod wifi;

use app::{Action, App, SettingsInfo};
use input::Input;
use log::{error, info, warn};
use settings::{Location, Settings};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use weather::Weather;

enum Event {
    Input(Input),
    PlayerChanged,
    StationsChanged,
    Web(web::Note),
    Weather(Option<Weather>),
}

/// Wake-up interval for the long press, browse timeout, clock and watchdog.
const TICK: Duration = Duration::from_millis(250);
const WEATHER_EVERY: Duration = Duration::from_secs(15 * 60);
const WEATHER_RETRY: Duration = Duration::from_secs(2 * 60);

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .format_timestamp(None) // journald adds its own
        .init();

    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("--render-demo") => return demo(args.get(2).map_or(".", String::as_str)),
        Some("--version") => return println!("pi-radio {}", env!("CARGO_PKG_VERSION")),
        Some(a) => {
            eprintln!("usage: pi-radio [--render-demo DIR | --version] (unknown: {a})");
            std::process::exit(2);
        }
        None => {}
    }

    let settings = Arc::new(Mutex::new(Settings::load()));
    let mut theme = theme_of(&settings.lock().unwrap());
    let mut lcd = lcd::Lcd::open()
        .map_err(|e| warn!("display unavailable, running headless: {e}"))
        .ok();
    let mut fb = ui::Fb::new();
    let mut shown: Vec<_> = Vec::new();
    let mut show = |fb: &ui::Fb| {
        // flush only what changed since the last frame (the clock ticks often)
        if fb.px == shown {
            return;
        }
        shown.clone_from(&fb.px);
        if let Some(l) = lcd.as_mut() {
            if let Err(e) = l.flush(fb) {
                error!("{e}");
            }
        }
    };
    ui::message(&mut fb, &theme, "pi-radio", "waiting for mpd...");
    show(&fb);

    let (tx, rx) = mpsc::channel();
    let inputs = input::spawn({
        let tx = tx.clone();
        move |i| tx.send(Event::Input(i)).is_ok()
    });
    info!("{inputs} input devices");
    std::thread::spawn({
        let tx = tx.clone();
        move || loop {
            let mut c = mpd::Connection::open_retry();
            while let Ok(changed) = c.idle("player mixer playlist options stored_playlist") {
                let ev = if changed.iter().any(|(_, v)| v == "stored_playlist") {
                    Event::StationsChanged
                } else {
                    Event::PlayerChanged
                };
                if tx.send(ev).is_err() {
                    return;
                }
            }
        }
    });
    let weather_tx = spawn_weather(tx.clone(), settings.lock().unwrap().location.clone());

    restore_queue();
    let mut app = App::new(mpd::MpdPlayer::connect());
    let mut portal = Portal {
        server: None,
        hotspot: Arc::new(AtomicBool::new(false)),
        pass: None,
        settings: settings.clone(),
        tx: tx.clone(),
    };
    loop {
        let mut events = Vec::new();
        match rx.recv_timeout(TICK) {
            Ok(ev) => {
                events.push(ev);
                // coalesce bursts (a fast knob turn) into one redraw
                events.extend(rx.try_iter());
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let now = Instant::now();
        for ev in events {
            let action = match ev {
                Event::Input(i) => app.on_input(i, now),
                Event::PlayerChanged => {
                    app.refresh();
                    None
                }
                Event::StationsChanged | Event::Web(web::Note::StationsChanged) => {
                    app.reload_stations();
                    app.refresh();
                    None
                }
                Event::Web(web::Note::SettingsChanged) => {
                    let s = settings.lock().unwrap();
                    theme = theme_of(&s);
                    let _ = weather_tx.send(s.location.clone());
                    None
                }
                Event::Web(web::Note::NetworkChanged) => {
                    if app.settings_open() {
                        app.set_settings(portal.reopen_network());
                    }
                    None
                }
                Event::Web(web::Note::Close) => Some(Action::CloseSettings),
                Event::Weather(w) => {
                    app.set_weather(w);
                    None
                }
            };
            act(&mut app, &mut portal, action);
        }
        let action = app.tick(now);
        act(&mut app, &mut portal, action);
        ui::draw(&mut fb, &app.view(&clock::now()), &theme);
        show(&fb);
    }
}

/// mpd keeps the queue in its state file. A power cut while mpd writes that
/// file leaves it empty: then load the stations again, as setup.sh does.
fn restore_queue() {
    let mut c = mpd::Connection::open_retry();
    let empty = c
        .cmd("status")
        .map(|s| mpd::get(&s, "playlistlength") == Some("0"))
        .unwrap_or(false);
    if !empty {
        return;
    }
    warn!("mpd queue is empty (lost state?): loading the stations");
    for cmd in [
        "load stations",
        "repeat 1",
        "single 1",
        "setvol 40",
        "play 0",
    ] {
        if let Err(e) = c.cmd(cmd) {
            warn!("mpd {cmd}: {e}");
        }
    }
}

fn theme_of(s: &Settings) -> ui::Theme {
    ui::Theme::new(&s.colors, s.brightness)
}

fn act<P: player::Player>(app: &mut App<P>, portal: &mut Portal, action: Option<Action>) {
    match action {
        Some(Action::OpenSettings) if !app.settings_open() => app.set_settings(portal.open()),
        Some(Action::CloseSettings) => {
            portal.close();
            app.set_settings(None);
        }
        _ => {}
    }
}

/// The settings web server and, when the radio has no Wi-Fi, its own setup
/// network.
struct Portal {
    server: Option<web::Server>,
    hotspot: Arc<AtomicBool>,
    pass: Option<String>,
    settings: Arc<Mutex<Settings>>,
    tx: Sender<Event>,
}

fn port() -> u16 {
    std::env::var("PI_RADIO_HTTP_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(80)
}

impl Portal {
    fn open(&mut self) -> Option<SettingsInfo> {
        let ctx = web::Ctx {
            settings: self.settings.clone(),
            hotspot: self.hotspot.clone(),
            notify: Arc::new({
                let tx = Mutex::new(self.tx.clone());
                move |n| {
                    let _ = tx.lock().unwrap().send(Event::Web(n));
                }
            }),
        };
        match web::Server::start(port(), ctx) {
            Ok(s) => self.server = Some(s),
            Err(e) => {
                error!("settings server: {e}");
                return None;
            }
        }
        self.reopen_network()
    }

    /// Where the pages are now: the home network, or else the setup network
    /// (started here if needed).
    fn reopen_network(&mut self) -> Option<SettingsInfo> {
        let url = |host: &str| match port() {
            80 => format!("http://{host}/"),
            p => format!("http://{host}:{p}/"),
        };
        if wifi::connected() {
            return Some(SettingsInfo {
                url: url(&local_ip().unwrap_or_else(|| "pi-radio.local".into())),
                hotspot: None,
            });
        }
        if !self.hotspot.load(Ordering::Relaxed) {
            match wifi::hotspot_start() {
                Ok(p) => {
                    self.pass = Some(p);
                    self.hotspot.store(true, Ordering::Relaxed);
                }
                Err(e) => error!("setup network: {e}"),
            }
        }
        Some(SettingsInfo {
            url: url(wifi::HOTSPOT_IP),
            hotspot: self
                .pass
                .clone()
                .filter(|_| self.hotspot.load(Ordering::Relaxed))
                .map(|p| (wifi::HOTSPOT.to_string(), p)),
        })
    }

    fn close(&mut self) {
        self.server = None; // stops the server thread
        if self.hotspot.swap(false, Ordering::Relaxed) {
            wifi::hotspot_stop();
        }
    }
}

/// Our address on the network the default route uses (no packet is sent).
fn local_ip() -> Option<String> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:80").ok()?;
    Some(s.local_addr().ok()?.ip().to_string())
}

/// Fetch the weather for the location now and then; a new location (or
/// `None`) arrives over the returned channel.
fn spawn_weather(tx: Sender<Event>, mut loc: Option<Location>) -> Sender<Option<Location>> {
    let (ltx, lrx) = mpsc::channel::<Option<Location>>();
    std::thread::spawn(move || {
        let mut wait = Duration::ZERO;
        loop {
            match lrx.recv_timeout(wait) {
                Ok(l) if l == loc => continue, // other settings changed
                Ok(l) => {
                    loc = l;
                    if loc.is_none() && tx.send(Event::Weather(None)).is_err() {
                        return;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            wait = WEATHER_EVERY;
            let Some(l) = &loc else { continue };
            match weather::fetch(l.lat, l.lon) {
                Ok(w) => {
                    info!("weather: {:.0}°C, code {}", w.temp, w.code);
                    if tx.send(Event::Weather(Some(w))).is_err() {
                        return;
                    }
                }
                Err(e) => {
                    warn!("weather: {e}");
                    wait = WEATHER_RETRY;
                }
            }
        }
    });
    ltx
}

/// Write each screen as a PPM image, to check the layout without hardware.
fn demo(dir: &str) {
    use app::View;
    use embedded_graphics::pixelcolor::{Rgb888, RgbColor};
    let save = |fb: &ui::Fb, name: &str| {
        let mut out = format!("P6\n{} {}\n255\n", ui::W, ui::H).into_bytes();
        for p in &fb.px {
            let c: Rgb888 = (*p).into();
            out.extend_from_slice(&[c.r(), c.g(), c.b()]);
        }
        let path = format!("{dir}/{name}.ppm");
        std::fs::write(&path, out).unwrap_or_else(|e| panic!("{path}: {e}"));
        println!("{path}");
    };
    let stations: Vec<String> = [
        "ROKS",
        "Hromadske",
        "Radio z Kryjivky",
        "Urban Space",
        "1Live",
        "Metal",
    ]
    .map(String::from)
    .to_vec();
    let now = clock::LocalTime {
        hour: 9,
        min: 41,
        sec: 0,
        wday: 4,
        mday: 17,
        mon: 11,
    };
    let w = Weather {
        temp: -3.4,
        code: 2,
        wind: 12.0,
        high: -1.0,
        low: -6.5,
    };
    let home = SettingsInfo {
        url: "http://192.168.50.71/".into(),
        hotspot: None,
    };
    let setup = SettingsInfo {
        url: format!("http://{}/", wifi::HOTSPOT_IP),
        hotspot: Some((wifi::HOTSPOT.into(), "12345678".into())),
    };
    let mut fb = ui::Fb::new();
    let screens = [
        (
            "now",
            View::NowPlaying {
                station: "Radio z Kryjivky",
                title: "Океан Ельзи — Обійми (live у Львові, 2024)",
                playing: true,
                volume: Some(40),
                note: None,
            },
        ),
        (
            "connecting",
            View::NowPlaying {
                station: "ROKS",
                title: "",
                playing: false,
                volume: Some(40),
                note: Some("reconnecting..."),
            },
        ),
        (
            "browse",
            View::Browse {
                stations: &stations,
                cursor: 2,
                current: Some(0),
            },
        ),
        (
            "clock",
            View::Clock {
                now,
                weather: Some(&w),
                station: "Radio z Kryjivky",
                playing: true,
                volume: Some(40),
            },
        ),
        (
            "clock-noweather",
            View::Clock {
                now,
                weather: None,
                station: "ROKS",
                playing: false,
                volume: Some(40),
            },
        ),
        ("settings", View::Settings(&home)),
        ("settings-hotspot", View::Settings(&setup)),
    ];
    let theme = ui::Theme::default();
    for (name, view) in &screens {
        ui::draw(&mut fb, view, &theme);
        save(&fb, name);
    }
}
