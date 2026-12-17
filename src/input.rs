//! Encoders and their buttons via the kernel's rotary-encoder and gpio-key
//! drivers (see config.txt in the README). Left encoder reports REL_X and its
//! button KEY_MENU; right encoder REL_Y and KEY_ENTER.
use evdev::{Device, InputEventKind, Key, RelativeAxisType};
use log::{info, warn};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    Volume(i32),
    Station(i32),
    /// Left button went down / up. Short and long presses are told apart in
    /// [`crate::app::App`], which has the clock.
    ModeDown,
    ModeUp,
    /// Right button pressed.
    Select,
}

fn wanted(d: &Device) -> bool {
    let rel = d.supported_relative_axes().is_some_and(|r| {
        r.contains(RelativeAxisType::REL_X) || r.contains(RelativeAxisType::REL_Y)
    });
    let key = d
        .supported_keys()
        .is_some_and(|k| k.contains(Key::KEY_MENU) || k.contains(Key::KEY_ENTER));
    // Skip keyboards/mice plugged in for debugging: they also have these codes
    // but many more keys. Our devices are tiny.
    let small = d.supported_keys().is_none_or(|k| k.iter().count() <= 2);
    (rel || key) && small
}

/// Spawn one reader thread per matching input device. `send` returns false
/// when the receiver is gone, which ends the thread.
pub fn spawn(send: impl Fn(Input) -> bool + Clone + Send + 'static) -> usize {
    let mut n = 0;
    for (path, dev) in evdev::enumerate() {
        if !wanted(&dev) {
            continue;
        }
        info!("input: {} ({})", path.display(), dev.name().unwrap_or("?"));
        n += 1;
        let send = send.clone();
        std::thread::spawn(move || read_loop(dev, send));
    }
    n
}

fn read_loop(mut dev: Device, send: impl Fn(Input) -> bool) {
    loop {
        let events = match dev.fetch_events() {
            Ok(e) => e.collect::<Vec<_>>(),
            Err(e) if e.raw_os_error() == Some(libc::ENODEV) => {
                warn!("input: device gone");
                return;
            }
            Err(e) => {
                warn!("input: {e}");
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }
        };
        for ev in events {
            // key values: 1 down, 0 up, 2 autorepeat (ignored)
            let msg = match ev.kind() {
                InputEventKind::RelAxis(RelativeAxisType::REL_X) => Some(Input::Volume(ev.value())),
                InputEventKind::RelAxis(RelativeAxisType::REL_Y) => {
                    Some(Input::Station(ev.value()))
                }
                InputEventKind::Key(Key::KEY_MENU) => match ev.value() {
                    1 => Some(Input::ModeDown),
                    0 => Some(Input::ModeUp),
                    _ => None,
                },
                InputEventKind::Key(Key::KEY_ENTER) if ev.value() == 1 => Some(Input::Select),
                _ => None,
            };
            if let Some(m) = msg {
                if !send(m) {
                    return;
                }
            }
        }
    }
}
