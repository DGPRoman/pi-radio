//! pi-radio: internet radio controller for a Raspberry Pi Zero 2 W.
//!
//! Threads: one per input device and one waiting on mpd `idle` feed a single
//! channel; the main loop applies events to [`app::App`] and redraws.
mod app;
mod input;
mod lcd;
#[allow(dead_code)] // shared with pi-radio-bot; not every helper is used here
mod mpd;
mod player;
mod ui;

use app::App;
use input::Input;
use log::{error, info, warn};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

enum Event {
    Input(Input),
    PlayerChanged,
}

/// Wake-up interval for browse timeout and the stream watchdog.
const TICK: Duration = Duration::from_millis(250);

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

    let mut lcd = lcd::Lcd::open()
        .map_err(|e| warn!("display unavailable, running headless: {e}"))
        .ok();
    let mut fb = ui::Fb::new();
    let mut show = |fb: &ui::Fb| {
        if let Some(l) = lcd.as_mut() {
            if let Err(e) = l.flush(fb) {
                error!("{e}");
            }
        }
    };
    ui::message(&mut fb, "pi-radio", "waiting for mpd...");
    show(&fb);

    let (tx, rx) = mpsc::channel();
    let inputs = input::spawn({
        let tx = tx.clone();
        move |i| tx.send(Event::Input(i)).is_ok()
    });
    info!("{inputs} input devices");
    std::thread::spawn(move || loop {
        let mut c = mpd::Connection::open_retry();
        while c.idle("player mixer playlist options").is_ok() {
            if tx.send(Event::PlayerChanged).is_err() {
                return;
            }
        }
    });

    let mut app = App::new(mpd::MpdPlayer::connect());
    loop {
        match rx.recv_timeout(TICK) {
            Ok(ev) => {
                apply(&mut app, ev);
                // coalesce bursts (a fast knob turn) into one redraw
                while let Ok(ev) = rx.try_recv() {
                    apply(&mut app, ev);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        app.tick(Instant::now());
        ui::draw(&mut fb, &app.view());
        show(&fb);
    }
}

fn apply<P: player::Player>(app: &mut App<P>, ev: Event) {
    match ev {
        Event::Input(i) => app.on_input(i, Instant::now()),
        Event::PlayerChanged => app.refresh(),
    }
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
    ];
    for (name, view) in &screens {
        ui::draw(&mut fb, view);
        save(&fb, name);
    }
}
