//! Screen layout, drawn into an in-memory framebuffer (flushed in one go, so
//! no flicker). 160x128 landscape.
use crate::app::{SettingsInfo, View};
use crate::clock::LocalTime;
use crate::settings::{default_colors, COLORS};
use crate::weather::Weather;
use embedded_graphics::{
    pixelcolor::{Rgb565, Rgb888},
    prelude::*,
    primitives::{PrimitiveStyle, Rectangle, Triangle},
    Pixel,
};
use u8g2_fonts::{
    fonts,
    types::{FontColor, HorizontalAlignment, VerticalPosition},
    FontRenderer,
};

pub const W: u32 = 160;
pub const H: u32 = 128;

pub struct Fb {
    pub px: Vec<Rgb565>,
}

impl Fb {
    pub fn new() -> Self {
        Fb {
            px: vec![Rgb565::BLACK; (W * H) as usize],
        }
    }
}

impl OriginDimensions for Fb {
    fn size(&self) -> Size {
        Size::new(W, H)
    }
}

impl DrawTarget for Fb {
    type Color = Rgb565;
    type Error = core::convert::Infallible;
    fn draw_iter<I: IntoIterator<Item = Pixel<Rgb565>>>(
        &mut self,
        pixels: I,
    ) -> Result<(), Self::Error> {
        for Pixel(p, c) in pixels {
            if p.x >= 0 && p.y >= 0 && (p.x as u32) < W && (p.y as u32) < H {
                self.px[(p.y as u32 * W + p.x as u32) as usize] = c;
            }
        }
        Ok(())
    }
}

/// Screen colors, from the settings (slots in [`COLORS`] order) and scaled
/// by the brightness: the backlight itself is not dimmable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    pub bg: Rgb565,
    pub name: Rgb565,
    pub title: Rgb565,
    pub dim: Rgb565,
    pub accent: Rgb565,
    pub sel: Rgb565,
    pub clock: Rgb565,
    pub colon: Rgb565,
    pub temp: Rgb565,
    pub cond: Rgb565,
}

impl Theme {
    pub fn new(colors: &[u32], brightness: u8) -> Self {
        let b = u32::from(brightness.min(100));
        let c = |i: usize| {
            let v = colors.get(i).copied().unwrap_or(COLORS[i].1);
            let ch = |shift: u32| ((v >> shift & 0xFF) * b / 100) as u8;
            Rgb565::from(Rgb888::new(ch(16), ch(8), ch(0)))
        };
        Theme {
            bg: c(0),
            name: c(1),
            title: c(2),
            dim: c(3),
            accent: c(4),
            sel: c(5),
            clock: c(6),
            colon: c(7),
            temp: c(8),
            cond: c(9),
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        Theme::new(&default_colors(), 100)
    }
}

fn big() -> FontRenderer {
    FontRenderer::new::<fonts::u8g2_font_10x20_t_cyrillic>().with_ignore_unknown_chars(true)
}
fn small() -> FontRenderer {
    FontRenderer::new::<fonts::u8g2_font_6x13_t_cyrillic>().with_ignore_unknown_chars(true)
}

/// The u8g2 cyrillic fonts lack typographic punctuation: map it to ASCII.
fn plain(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '—' | '–' | '‐' | '−' => o.push('-'),
            '…' => o.push_str(".."),
            '’' | '‘' | 'ʼ' | '`' => o.push('\''),
            '“' | '”' | '«' | '»' | '„' => o.push('"'),
            '\u{a0}' => o.push(' '),
            c => o.push(c),
        }
    }
    o
}

fn text(fb: &mut Fb, f: &FontRenderer, s: &str, x: i32, y: i32, c: Rgb565) {
    let _ = f.render(
        plain(s).as_str(),
        Point::new(x, y),
        VerticalPosition::Top,
        FontColor::Transparent(c),
        fb,
    );
}

fn play_icon(fb: &mut Fb, x: i32, y: i32, c: Rgb565) {
    Triangle::new(
        Point::new(x, y),
        Point::new(x, y + 8),
        Point::new(x + 6, y + 4),
    )
    .into_styled(PrimitiveStyle::with_fill(c))
    .draw(fb)
    .ok();
}

fn stop_icon(fb: &mut Fb, x: i32, y: i32, c: Rgb565) {
    Rectangle::new(Point::new(x, y + 1), Size::new(7, 7))
        .into_styled(PrimitiveStyle::with_fill(c))
        .draw(fb)
        .ok();
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(n.saturating_sub(2)).collect();
        t.push_str("..");
        t
    }
}

/// Greedy word wrap by character count (monospace fonts).
fn wrap(s: &str, width: usize, max_lines: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    for word in s.split_whitespace() {
        let w = clip(word, width);
        let need = if cur.is_empty() {
            w.chars().count()
        } else {
            cur.chars().count() + 1 + w.chars().count()
        };
        if need > width && !cur.is_empty() {
            lines.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(&w);
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    if lines.len() > max_lines {
        lines.truncate(max_lines);
        let last = lines.last_mut().unwrap();
        *last = clip(&format!("{last} .."), width);
    }
    lines
}

/// Draw `view` into `fb`.
pub fn draw(fb: &mut Fb, view: &View, t: &Theme) {
    match *view {
        View::NowPlaying {
            station,
            title,
            playing,
            volume,
            note,
        } => now_playing(fb, t, station, title, playing, volume, note),
        View::Browse {
            stations,
            cursor,
            current,
        } => station_list(fb, t, stations, cursor, current),
        View::Clock {
            now,
            weather,
            station,
            playing,
            volume,
        } => clock(fb, t, &now, weather, station, playing, volume),
        View::Settings(info) => settings(fb, t, info),
    }
}

fn now_playing(
    fb: &mut Fb,
    t: &Theme,
    station: &str,
    title: &str,
    playing: bool,
    volume: Option<u8>,
    note: Option<&str>,
) {
    fb.clear(t.bg).ok();
    let sm = small();
    // top bar: state, note, volume
    if playing {
        play_icon(fb, 3, 3, t.accent)
    } else {
        stop_icon(fb, 2, 2, t.dim)
    }
    if let Some(n) = note {
        text(fb, &sm, &clip(n, 18), 14, 1, t.dim);
    }
    let vol = volume.map_or_else(|| "--".to_string(), |v| format!("{v}%"));
    text(
        fb,
        &sm,
        &vol,
        W as i32 - 6 * vol.chars().count() as i32 - 2,
        1,
        t.dim,
    );
    // station name, up to two lines
    let bf = big();
    let name = wrap(station, 16, 2);
    for (i, l) in name.iter().enumerate() {
        text(fb, &bf, l, 0, 17 + 20 * i as i32, t.name);
    }
    // track title in the remaining space
    let y0 = 17 + 20 * name.len().max(1) as i32 + 6;
    let lines = ((H as i32 - 8 - y0) / 13).max(1) as usize;
    for (i, l) in wrap(title, 26, lines).iter().enumerate() {
        text(fb, &sm, l, 1, y0 + 13 * i as i32, t.title);
    }
    // volume bar
    if let Some(v) = volume {
        let w = (W - 4) * u32::from(v.min(100)) / 100;
        bar(fb, W - 4, t.sel);
        bar(fb, w, t.accent);
    }
}

fn bar(fb: &mut Fb, width: u32, c: Rgb565) {
    Rectangle::new(Point::new(2, H as i32 - 4), Size::new(width, 2))
        .into_styled(PrimitiveStyle::with_fill(c))
        .draw(fb)
        .ok();
}

fn station_list(fb: &mut Fb, t: &Theme, names: &[String], cursor: usize, playing: Option<usize>) {
    fb.clear(t.bg).ok();
    let sm = small();
    const ROWS: usize = 9;
    let n = names.len();
    let first = if n <= ROWS {
        0
    } else {
        cursor.saturating_sub(ROWS / 2).min(n - ROWS)
    };
    for (row, i) in (first..n.min(first + ROWS)).enumerate() {
        let y = 2 + 14 * row as i32;
        if i == cursor {
            Rectangle::new(Point::new(0, y - 1), Size::new(W, 14))
                .into_styled(PrimitiveStyle::with_fill(t.sel))
                .draw(fb)
                .ok();
        }
        if Some(i) == playing {
            play_icon(fb, 3, y + 2, t.accent);
        }
        let c = if i == cursor { t.name } else { t.dim };
        text(fb, &sm, &clip(&names[i], 24), 12, y, c);
    }
}

/// The framebuffer as a 24-bit BMP (the colors page shows it as a preview).
pub fn bmp(fb: &Fb) -> Vec<u8> {
    let row = (W * 3 + 3) & !3;
    let data = row * H;
    let mut b = Vec::with_capacity((54 + data) as usize);
    b.extend_from_slice(b"BM");
    for v in [54 + data, 0, 54, 40] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(&(W as i32).to_le_bytes());
    b.extend_from_slice(&(H as i32).to_le_bytes()); // positive: bottom-up rows
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&24u16.to_le_bytes());
    for v in [0u32, data, 2835, 2835, 0, 0] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for y in (0..H).rev() {
        for x in 0..W {
            let c: Rgb888 = fb.px[(y * W + x) as usize].into();
            b.extend_from_slice(&[c.b(), c.g(), c.r()]);
        }
        b.resize(b.len() + (row - W * 3) as usize, 0);
    }
    b
}

pub fn message(fb: &mut Fb, t: &Theme, line1: &str, line2: &str) {
    fb.clear(t.bg).ok();
    text(fb, &big(), &clip(line1, 16), 0, 40, t.name);
    text(fb, &small(), &clip(line2, 26), 1, 70, t.dim);
}

fn centered(fb: &mut Fb, f: &FontRenderer, s: &str, y: i32, c: Rgb565) {
    let _ = f.render_aligned(
        plain(s).as_str(),
        Point::new(W as i32 / 2, y),
        VerticalPosition::Top,
        HorizontalAlignment::Center,
        FontColor::Transparent(c),
        fb,
    );
}

/// How far the pen moves for `s`.
fn width(f: &FontRenderer, s: &str) -> i32 {
    f.get_rendered_dimensions(s, Point::zero(), VerticalPosition::Top)
        .map_or(0, |d| d.advance.x)
}

/// Whole degrees.
fn deg(v: f32) -> String {
    format!("{}°", v.round() as i32)
}

fn clock(
    fb: &mut Fb,
    t: &Theme,
    now: &LocalTime,
    weather: Option<&Weather>,
    station: &str,
    playing: bool,
    volume: Option<u8>,
) {
    fb.clear(t.bg).ok();
    let sm = small();
    // time: HH:MM, centered, colon in its own color
    let digits = FontRenderer::new::<fonts::u8g2_font_logisoso42_tn>();
    let (hh, mm) = (format!("{:02}", now.hour), format!("{:02}", now.min));
    let (wh, wc, wm) = (
        width(&digits, &hh),
        width(&digits, ":"),
        width(&digits, &mm),
    );
    let gap = 1;
    let mut x = (W as i32 - (wh + wc + wm + 2 * gap)) / 2;
    for (s, c, w) in [
        (hh.as_str(), t.clock, wh),
        (":", t.colon, wc),
        (mm.as_str(), t.clock, wm),
    ] {
        text(fb, &digits, s, x, 2, c);
        x += w + gap;
    }
    centered(fb, &sm, &now.date(), 48, t.dim);
    // weather: temperature, condition, high/low and wind
    match weather {
        Some(w) => {
            let tf = FontRenderer::new::<fonts::u8g2_font_logisoso20_tf>();
            let temp = deg(w.temp);
            text(fb, &tf, &temp, 4, 66, t.temp);
            let x = 4 + width(&tf, &temp) + 8;
            let lines = wrap(w.describe(), ((W as i32 - x) / 6) as usize, 2);
            let y0 = if lines.len() > 1 { 64 } else { 71 };
            for (i, l) in lines.iter().enumerate() {
                text(fb, &sm, l, x, y0 + 12 * i as i32, t.cond);
            }
            let detail = format!(
                "{} / {}  wind {} km/h",
                deg(w.high),
                deg(w.low),
                w.wind.round() as i32
            );
            centered(fb, &sm, &detail, 92, t.dim);
        }
        None => centered(fb, &sm, "no weather: set the place", 76, t.dim),
    }
    // what is playing, and the volume
    if playing {
        play_icon(fb, 3, 115, t.accent)
    } else {
        stop_icon(fb, 2, 114, t.dim)
    }
    let vol = volume.map_or_else(String::new, |v| format!("{v}%"));
    let room = 24 - vol.chars().count();
    text(fb, &sm, &clip(station, room), 13, 113, t.dim);
    text(
        fb,
        &sm,
        &vol,
        W as i32 - 6 * vol.chars().count() as i32 - 2,
        113,
        t.dim,
    );
}

/// QR code with a white quiet zone, as large as fits in `max` pixels.
/// Returns its size in pixels.
fn qr(fb: &mut Fb, data: &str, x: i32, y: i32, max: u32) -> u32 {
    use qrcode::{Color, EcLevel, QrCode};
    let Ok(code) = QrCode::with_error_correction_level(data, EcLevel::L) else {
        return 0;
    };
    let n = code.width() as u32;
    let scale = (max / (n + 2)).max(1);
    let size = (n + 2) * scale;
    Rectangle::new(Point::new(x, y), Size::new(size, size))
        .into_styled(PrimitiveStyle::with_fill(Rgb565::WHITE))
        .draw(fb)
        .ok();
    for (i, c) in code.to_colors().iter().enumerate() {
        if *c == Color::Dark {
            let i = i as u32;
            let (cx, cy) = ((i % n + 1) * scale, (i / n + 1) * scale);
            Rectangle::new(
                Point::new(x + cx as i32, y + cy as i32),
                Size::new(scale, scale),
            )
            .into_styled(PrimitiveStyle::with_fill(Rgb565::BLACK))
            .draw(fb)
            .ok();
        }
    }
    size
}

fn settings(fb: &mut Fb, t: &Theme, info: &SettingsInfo) {
    fb.clear(t.bg).ok();
    let sm = small();
    let host = info
        .url
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_string();
    let (data, side, bottom): (String, &[&str], Vec<String>) = match &info.hotspot {
        Some((ssid, pass)) => (
            format!("WIFI:T:WPA;S:{ssid};P:{pass};;"),
            &["Setup", "", "Join this", "Wi-Fi,", "then open", "the page"],
            vec![format!("{ssid} / {pass}"), format!("open {host}")],
        ),
        None => (
            info.url.clone(),
            &["Settings", "", "Scan it", "with the", "phone, or", "open:"],
            vec![host, "hold left knob: close".into()],
        ),
    };
    let size = qr(fb, &data, 2, 2, 96) as i32;
    for (i, l) in side.iter().enumerate() {
        let c = if i == 0 { t.accent } else { t.name };
        text(fb, &sm, l, size + 7, 4 + 13 * i as i32, c);
    }
    for (i, l) in bottom.iter().enumerate() {
        let c = if i == 0 { t.name } else { t.dim };
        text(fb, &sm, &clip(l, 26), 2, size + 5 + 13 * i as i32, c);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bmp_size() {
        let b = bmp(&Fb::new());
        assert_eq!(&b[..2], b"BM");
        assert_eq!(b.len(), 54 + 160 * 3 * 128);
    }

    #[test]
    fn wraps() {
        assert_eq!(wrap("a bb ccc", 4, 5), vec!["a bb", "ccc"]);
        assert_eq!(wrap("", 4, 2), Vec::<String>::new());
        let w = wrap("one two three four five", 5, 2);
        assert_eq!(w.len(), 2);
        assert!(w[1].ends_with(".."));
    }
}
