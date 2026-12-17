//! The settings pages, served only while settings are open (long press of the
//! left knob). Plain http on the home network, no login: that is why the
//! server runs only on demand and closes itself when left idle.
use crate::clock::LocalTime;
use crate::settings::{default_colors, Location, Settings, COLORS};
use crate::stations::{self, Edit};
use crate::ui;
use crate::weather::Weather;
use crate::wifi;
use log::{info, warn};
use serde_json::{json, Value};
use std::io::{Cursor, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tiny_http::{Header, Method, Request, Response};

/// Close the settings after this long without a request.
pub const IDLE: Duration = Duration::from_secs(10 * 60);
const BODY_MAX: u64 = 16 * 1024;

/// What the main loop has to know about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Note {
    StationsChanged,
    /// Colors, brightness or location: redraw, maybe fetch the weather.
    SettingsChanged,
    /// The radio left its setup network to join a saved one (or tried to).
    NetworkChanged,
    /// "Done" on a page, or idle too long.
    Close,
}

pub struct Ctx {
    pub settings: Arc<Mutex<Settings>>,
    /// The radio's own setup network is up.
    pub hotspot: Arc<AtomicBool>,
    pub notify: Arc<dyn Fn(Note) + Send + Sync>,
}

pub struct Server {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    pub fn start(port: u16, ctx: Ctx) -> std::io::Result<Server> {
        let http = tiny_http::Server::http(("0.0.0.0", port)).map_err(std::io::Error::other)?;
        info!("settings pages on port {port}");
        let stop = Arc::new(AtomicBool::new(false));
        let thread = std::thread::spawn({
            let stop = stop.clone();
            move || serve(http, ctx, stop)
        });
        Ok(Server {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        info!("settings pages closed");
    }
}

fn serve(http: tiny_http::Server, ctx: Ctx, stop: Arc<AtomicBool>) {
    let mut last = Instant::now();
    let mut idle_sent = false;
    while !stop.load(Ordering::Relaxed) {
        match http.recv_timeout(Duration::from_millis(300)) {
            Ok(Some(req)) => {
                last = Instant::now();
                handle(req, &ctx);
            }
            Ok(None) => {
                if !idle_sent && last.elapsed() >= IDLE {
                    idle_sent = true;
                    (ctx.notify)(Note::Close);
                }
            }
            Err(e) => {
                warn!("http: {e}");
                std::thread::sleep(Duration::from_millis(300));
            }
        }
    }
}

type Resp = Response<Cursor<Vec<u8>>>;

fn header(k: &str, v: &str) -> Header {
    Header::from_bytes(k.as_bytes(), v.as_bytes()).expect("valid header")
}

fn with_type(r: Resp, mime: &str) -> Resp {
    r.with_header(header("Content-Type", mime))
        .with_header(header("Cache-Control", "no-store"))
}

fn page(html: &str) -> Resp {
    with_type(
        Response::from_data(html.as_bytes().to_vec()),
        "text/html; charset=utf-8",
    )
}

fn json_resp(v: Value) -> Resp {
    with_type(
        Response::from_data(v.to_string().into_bytes()),
        "application/json",
    )
}

fn redirect(to: &str) -> Resp {
    Response::from_data(Vec::new())
        .with_status_code(303)
        .with_header(header("Location", to))
}

/// `a=1&b=x%20y` into pairs.
pub fn form(s: &str) -> Vec<(String, String)> {
    fn dec(s: &str) -> String {
        let b = s.as_bytes();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            match b[i] {
                b'+' => out.push(b' '),
                b'%' if i + 2 < b.len() => {
                    let hex = |c: u8| (c as char).to_digit(16);
                    match (hex(b[i + 1]), hex(b[i + 2])) {
                        (Some(h), Some(l)) => {
                            out.push((h * 16 + l) as u8);
                            i += 2;
                        }
                        _ => out.push(b'%'),
                    }
                }
                c => out.push(c),
            }
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }
    s.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (dec(k), dec(v))
        })
        .collect()
}

fn field<'a>(f: &'a [(String, String)], k: &str) -> Option<&'a str> {
    f.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
}

fn handle(mut req: Request, ctx: &Ctx) {
    let url = req.url().to_string();
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    let method = req.method().clone();
    let mut body = String::new();
    if method == Method::Post {
        let _ = req.as_reader().take(BODY_MAX).read_to_string(&mut body);
    }
    let f = form(if method == Method::Post { &body } else { query });
    let ap = ctx.hotspot.load(Ordering::Relaxed);
    let resp = match (&method, path) {
        (Method::Get, "/") => page(if ap { WIFI } else { STATIONS }),
        (Method::Get, "/s") => page(STATIONS),
        (Method::Get, "/w") => page(WIFI),
        (Method::Get, "/l") => page(LOCATION),
        (Method::Get, "/c") => page(COLORS_PAGE),
        (Method::Get, "/catalog.js") => with_type(
            Response::from_data(CATALOG.as_bytes().to_vec()),
            "text/javascript; charset=utf-8",
        ),
        (Method::Get, "/api/stations") => stations_json(true, ap),
        (Method::Post, "/api/add") => {
            let ok =
                match stations::checked(field(&f, "n").unwrap_or(""), field(&f, "u").unwrap_or(""))
                {
                    Some(st) => stations::add(st).unwrap_or_else(|e| {
                        warn!("add station: {e}");
                        false
                    }),
                    None => false,
                };
            if ok {
                (ctx.notify)(Note::StationsChanged);
            }
            stations_json(ok, ap)
        }
        (Method::Post, "/api/edit") => {
            let i = field(&f, "i").and_then(|v| v.parse().ok());
            let e = match (field(&f, "a"), i) {
                (Some("up"), Some(i)) => Some(Edit::Up(i)),
                (Some("down"), Some(i)) => Some(Edit::Down(i)),
                (Some("del"), Some(i)) => Some(Edit::Delete(i)),
                _ => None,
            };
            let ok = e.is_some_and(|e| {
                stations::edit(e).unwrap_or_else(|err| {
                    warn!("edit stations: {err}");
                    false
                })
            });
            if ok {
                (ctx.notify)(Note::StationsChanged);
            }
            stations_json(ok, ap)
        }
        (Method::Get, "/api/loc") => loc_json(ctx, true, ap),
        (Method::Post, "/api/loc") => {
            let num = |k| field(&f, k).and_then(|v| v.trim().parse::<f64>().ok());
            let ok = match (num("lat"), num("lon")) {
                (Some(lat), Some(lon)) if lat.abs() <= 90.0 && lon.abs() <= 180.0 => {
                    let name = stations::checked(field(&f, "name").unwrap_or(""), "http://x")
                        .map(|s| s.name)
                        .unwrap_or_default();
                    update(ctx, |s| s.location = Some(Location { lat, lon, name }))
                }
                _ => false,
            };
            loc_json(ctx, ok, ap)
        }
        (Method::Get, "/api/colors") => colors_json(ctx, true),
        (Method::Post, "/api/colors") => {
            let ok = if let Some(b) = field(&f, "b").and_then(|v| v.parse::<u8>().ok()) {
                update(ctx, |s| s.brightness = b.clamp(5, 100))
            } else if field(&f, "reset").is_some() {
                update(ctx, |s| s.colors = default_colors())
            } else if let Some(c) = field(&f, "c").and_then(parse_colors) {
                update(ctx, |s| s.colors = c)
            } else {
                false
            };
            colors_json(ctx, ok)
        }
        (Method::Get, "/preview.bmp") => preview(&f, ctx),
        (Method::Get, "/api/wifi") => wifi_json(ap),
        (Method::Post, "/api/wifi/add") => wifi_add(&f, ctx, ap),
        (Method::Post, "/api/wifi/forget") => {
            let r = wifi::forget(field(&f, "name").unwrap_or(""));
            json_resp(json!({"ok": r.is_ok(), "msg": r.err().map(|e| e.to_string())}))
        }
        (Method::Post, "/close") => {
            (ctx.notify)(Note::Close);
            page(DONE)
        }
        _ => redirect("/"),
    };
    if let Err(e) = req.respond(resp) {
        warn!("http respond: {e}");
    }
}

/// Change the settings, save them and tell the main loop.
fn update(ctx: &Ctx, f: impl FnOnce(&mut Settings)) -> bool {
    let r = {
        let mut s = ctx.settings.lock().unwrap();
        f(&mut s);
        s.save()
    };
    if let Err(e) = &r {
        warn!("save settings: {e}");
    }
    (ctx.notify)(Note::SettingsChanged);
    r.is_ok()
}

fn stations_json(ok: bool, ap: bool) -> Resp {
    let list = stations::load().unwrap_or_else(|e| {
        warn!("stations: {e}");
        Vec::new()
    });
    let list: Vec<Value> = list
        .iter()
        .map(|s| json!({"n": s.name, "u": s.url}))
        .collect();
    json_resp(json!({"ok": ok, "ap": ap, "max": stations::MAX, "list": list}))
}

fn loc_json(ctx: &Ctx, ok: bool, ap: bool) -> Resp {
    let s = ctx.settings.lock().unwrap();
    let l = s.location.as_ref();
    json_resp(json!({
        "ok": ok, "ap": ap, "set": l.is_some(),
        "lat": l.map(|l| l.lat), "lon": l.map(|l| l.lon), "name": l.map(|l| l.name.as_str()),
    }))
}

fn colors_json(ctx: &Ctx, ok: bool) -> Resp {
    let s = ctx.settings.lock().unwrap();
    let c: Vec<String> = s.colors.iter().map(|c| format!("#{c:06x}")).collect();
    let names: Vec<&str> = COLORS.iter().map(|c| c.0).collect();
    json_resp(json!({"ok": ok, "b": s.brightness, "c": c, "names": names}))
}

/// "rrggbb,rrggbb,..." with one value per slot.
fn parse_colors(v: &str) -> Option<Vec<u32>> {
    let c: Vec<u32> = v
        .split(',')
        .map(|x| {
            let x = x.trim().trim_start_matches('#');
            (x.len() == 6)
                .then(|| u32::from_str_radix(x, 16).ok())
                .flatten()
        })
        .collect::<Option<_>>()?;
    (c.len() == COLORS.len()).then_some(c)
}

/// The real screen, drawn with the colors being tried, as a BMP.
fn preview(f: &[(String, String)], ctx: &Ctx) -> Resp {
    let (colors, b) = {
        let s = ctx.settings.lock().unwrap();
        (s.colors.clone(), s.brightness)
    };
    let colors = field(f, "c").and_then(parse_colors).unwrap_or(colors);
    let b = field(f, "b").and_then(|v| v.parse().ok()).unwrap_or(b);
    let theme = ui::Theme::new(&colors, b);
    let mut fb = ui::Fb::new();
    let weather = sample_weather();
    let stations = [
        "Radio ROKS",
        "Hromadske",
        "Radio Jazz",
        "SomaFM Groove Salad",
    ]
    .map(String::from)
    .to_vec();
    let view = match field(f, "s") {
        Some("clock") => crate::app::View::Clock {
            now: LocalTime {
                hour: 9,
                min: 41,
                sec: 0,
                wday: 4,
                mday: 17,
                mon: 11,
            },
            weather: Some(&weather),
            station: "Radio ROKS",
            playing: true,
            volume: Some(40),
        },
        Some("list") => crate::app::View::Browse {
            stations: &stations,
            cursor: 1,
            current: Some(0),
        },
        _ => crate::app::View::NowPlaying {
            station: "Radio ROKS",
            title: "Okean Elzy - Obiymy (live)",
            playing: true,
            volume: Some(40),
            note: None,
        },
    };
    ui::draw(&mut fb, &view, &theme);
    with_type(Response::from_data(ui::bmp(&fb)), "image/bmp")
}

fn sample_weather() -> Weather {
    Weather {
        temp: -3.0,
        code: 71,
        wind: 12.0,
        high: -1.0,
        low: -6.0,
    }
}

fn wifi_json(ap: bool) -> Resp {
    let saved = wifi::saved().unwrap_or_else(|e| {
        warn!("wifi saved: {e}");
        Vec::new()
    });
    let nets = wifi::scan().unwrap_or_else(|e| {
        warn!("wifi scan: {e}");
        Vec::new()
    });
    let nets: Vec<Value> = nets
        .iter()
        .map(|n| {
            json!({"ssid": n.ssid, "signal": n.signal, "secure": n.secure, "active": n.active,
                   "saved": saved.iter().any(|s| s.ssid == n.ssid)})
        })
        .collect();
    let saved: Vec<Value> = saved
        .iter()
        .map(|s| json!({"name": s.name, "ssid": s.ssid, "active": s.active}))
        .collect();
    json_resp(json!({"ap": ap, "nets": nets, "saved": saved}))
}

fn wifi_add(f: &[(String, String)], ctx: &Ctx, ap: bool) -> Resp {
    let ssid = field(f, "ssid").unwrap_or("").trim().to_string();
    let pass = field(f, "pass").unwrap_or("").to_string();
    if ssid.is_empty() || ssid.len() > 32 || (!pass.is_empty() && !(8..=63).contains(&pass.len())) {
        return json_resp(
            json!({"ok": false, "msg": "network name up to 32 bytes; password empty or 8 to 63 characters"}),
        );
    }
    if !ap {
        let r = wifi::add(&ssid, &pass, false);
        return json_resp(json!({"ok": r.is_ok(), "msg": r.err().map(|e| e.to_string())}));
    }
    // On the setup network the phone is about to lose this page: answer first,
    // then switch. The main loop brings the setup network back if it fails.
    let hotspot = ctx.hotspot.clone();
    let notify = ctx.notify.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(1));
        wifi::hotspot_stop();
        hotspot.store(false, Ordering::Relaxed);
        if let Err(e) = wifi::add(&ssid, &pass, true) {
            warn!("wifi: joining '{ssid}' failed: {e}");
        }
        notify(Note::NetworkChanged);
    });
    json_resp(json!({"ok": true, "switching": true}))
}

const STATIONS: &str = include_str!("../web/stations.html");
const CATALOG: &str = include_str!("../web/catalog.js");
const LOCATION: &str = include_str!("../web/location.html");
const COLORS_PAGE: &str = include_str!("../web/colors.html");
const WIFI: &str = include_str!("../web/wifi.html");
const DONE: &str = include_str!("../web/done.html");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_forms() {
        let f = form("n=Radio+%D0%AF&u=http%3A%2F%2Fx%2F&bad=%zz&e");
        assert_eq!(field(&f, "n"), Some("Radio Я"));
        assert_eq!(field(&f, "u"), Some("http://x/"));
        assert_eq!(field(&f, "bad"), Some("%zz"));
        assert_eq!(field(&f, "e"), Some(""));
    }

    #[test]
    fn colors_need_every_slot() {
        let all = vec!["#00ff00"; COLORS.len()].join(",");
        assert_eq!(parse_colors(&all).unwrap()[0], 0x00ff00);
        assert!(parse_colors("ff0000,00ff00").is_none());
        assert!(parse_colors(&all.replace("#00ff00", "zzzzzz")).is_none());
    }
}
