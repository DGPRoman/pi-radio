//! Encoders and their buttons via the kernel's rotary-encoder and gpio-key
//! drivers (see config.txt in the README). Left encoder reports REL_X, right
//! REL_Y; the buttons send KEY_PLAYPAUSE and KEY_ENTER.
use evdev::{Device, InputEventKind, Key, RelativeAxisType};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy)]
pub enum Input {
    Volume(i32),
    Station(i32),
    PlayPause,
    Select,
    SelectLong,
}

const LONG_PRESS: Duration = Duration::from_millis(1500);

fn wanted(d: &Device) -> bool {
    let rel = d.supported_relative_axes().map_or(false, |r| {
        r.contains(RelativeAxisType::REL_X) || r.contains(RelativeAxisType::REL_Y)
    });
    let key = d.supported_keys().map_or(false, |k| {
        k.contains(Key::KEY_PLAYPAUSE) || k.contains(Key::KEY_ENTER)
    });
    // Skip keyboards/mice plugged in for debugging: they also have these codes
    // but many more keys. Our devices are tiny.
    let small = d.supported_keys().map_or(true, |k| k.iter().count() <= 2);
    (rel || key) && small
}

/// Spawn one reader thread per matching input device.
pub fn spawn(tx: Sender<Input>) -> usize {
    let mut n = 0;
    for (path, dev) in evdev::enumerate() {
        if !wanted(&dev) {
            continue;
        }
        eprintln!("input: {} ({})", path.display(), dev.name().unwrap_or("?"));
        n += 1;
        let tx = tx.clone();
        std::thread::spawn(move || read_loop(dev, tx));
    }
    n
}

fn read_loop(mut dev: Device, tx: Sender<Input>) {
    let mut pressed: Option<Instant> = None;
    loop {
        let events = match dev.fetch_events() {
            Ok(e) => e.collect::<Vec<_>>(),
            Err(e) => {
                eprintln!("input: {e}");
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }
        };
        for ev in events {
            let msg = match ev.kind() {
                InputEventKind::RelAxis(RelativeAxisType::REL_X) => Some(Input::Volume(ev.value())),
                InputEventKind::RelAxis(RelativeAxisType::REL_Y) => Some(Input::Station(ev.value())),
                InputEventKind::Key(Key::KEY_PLAYPAUSE) if ev.value() == 1 => Some(Input::PlayPause),
                InputEventKind::Key(Key::KEY_ENTER) => match ev.value() {
                    1 => { pressed = Some(Instant::now()); None }
                    0 => pressed.take().map(|t| {
                        if t.elapsed() >= LONG_PRESS { Input::SelectLong } else { Input::Select }
                    }),
                    _ => None,
                },
                _ => None,
            };
            if let Some(m) = msg {
                if tx.send(m).is_err() {
                    return;
                }
            }
        }
    }
}
