//! Screen layout, drawn into an in-memory framebuffer (flushed in one go, so
//! no flicker). 160x128 landscape.
use crate::app::View;
use embedded_graphics::{
    pixelcolor::Rgb565,
    prelude::*,
    primitives::{PrimitiveStyle, Rectangle, Triangle},
    Pixel,
};
use u8g2_fonts::{
    fonts,
    types::{FontColor, VerticalPosition},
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

const ACCENT: Rgb565 = Rgb565::new(31, 40, 0); // amber
const DIM: Rgb565 = Rgb565::new(12, 24, 12);
const SEL_BG: Rgb565 = Rgb565::new(6, 14, 10);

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
pub fn draw(fb: &mut Fb, view: &View) {
    match *view {
        View::NowPlaying {
            station,
            title,
            playing,
            volume,
            note,
        } => now_playing(fb, station, title, playing, volume, note),
        View::Browse {
            stations,
            cursor,
            current,
        } => station_list(fb, stations, cursor, current),
    }
}

fn now_playing(
    fb: &mut Fb,
    station: &str,
    title: &str,
    playing: bool,
    volume: Option<u8>,
    note: Option<&str>,
) {
    fb.clear(Rgb565::BLACK).ok();
    let sm = small();
    // top bar: state, note, volume
    if playing {
        play_icon(fb, 3, 3, ACCENT)
    } else {
        stop_icon(fb, 2, 2, DIM)
    }
    if let Some(n) = note {
        text(fb, &sm, &clip(n, 18), 14, 1, DIM);
    }
    let vol = volume.map_or_else(|| "--".to_string(), |v| format!("{v}%"));
    text(
        fb,
        &sm,
        &vol,
        W as i32 - 6 * vol.chars().count() as i32 - 2,
        1,
        DIM,
    );
    // station name, up to two lines
    let bf = big();
    let name = wrap(station, 16, 2);
    for (i, l) in name.iter().enumerate() {
        text(fb, &bf, l, 0, 17 + 20 * i as i32, Rgb565::WHITE);
    }
    // track title in the remaining space
    let y0 = 17 + 20 * name.len().max(1) as i32 + 6;
    let lines = ((H as i32 - 8 - y0) / 13).max(1) as usize;
    for (i, l) in wrap(title, 26, lines).iter().enumerate() {
        text(fb, &sm, l, 1, y0 + 13 * i as i32, ACCENT);
    }
    // volume bar
    if let Some(v) = volume {
        let w = (W - 4) * u32::from(v.min(100)) / 100;
        bar(fb, W - 4, SEL_BG);
        bar(fb, w, ACCENT);
    }
}

fn bar(fb: &mut Fb, width: u32, c: Rgb565) {
    Rectangle::new(Point::new(2, H as i32 - 4), Size::new(width, 2))
        .into_styled(PrimitiveStyle::with_fill(c))
        .draw(fb)
        .ok();
}

fn station_list(fb: &mut Fb, names: &[String], cursor: usize, playing: Option<usize>) {
    fb.clear(Rgb565::BLACK).ok();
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
                .into_styled(PrimitiveStyle::with_fill(SEL_BG))
                .draw(fb)
                .ok();
        }
        if Some(i) == playing {
            play_icon(fb, 3, y + 2, ACCENT);
        }
        let c = if i == cursor { Rgb565::WHITE } else { DIM };
        text(fb, &sm, &clip(&names[i], 24), 12, y, c);
    }
}

pub fn message(fb: &mut Fb, line1: &str, line2: &str) {
    fb.clear(Rgb565::BLACK).ok();
    text(fb, &big(), &clip(line1, 16), 0, 40, Rgb565::WHITE);
    text(fb, &small(), &clip(line2, 26), 1, 70, DIM);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wraps() {
        assert_eq!(wrap("a bb ccc", 4, 5), vec!["a bb", "ccc"]);
        assert_eq!(wrap("", 4, 2), Vec::<String>::new());
        let w = wrap("one two three four five", 5, 2);
        assert_eq!(w.len(), 2);
        assert!(w[1].ends_with(".."));
    }
}
