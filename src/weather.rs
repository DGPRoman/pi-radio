//! Current weather from Open-Meteo (free, no key), for the clock screen.
//! Plain http: the radio needs no TLS stack for this.
use serde_json::Value;
use std::io;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub struct Weather {
    /// °C
    pub temp: f32,
    /// WMO weather code
    pub code: u8,
    /// km/h
    pub wind: f32,
    /// today's high and low, °C
    pub high: f32,
    pub low: f32,
}

impl Weather {
    pub fn describe(&self) -> &'static str {
        describe(self.code)
    }
}

fn url(lat: f64, lon: f64) -> String {
    format!(
        "http://api.open-meteo.com/v1/forecast?latitude={lat:.4}&longitude={lon:.4}\
         &current=temperature_2m,weather_code,wind_speed_10m\
         &daily=temperature_2m_max,temperature_2m_min&timezone=auto&forecast_days=1"
    )
}

pub fn fetch(lat: f64, lon: f64) -> io::Result<Weather> {
    let body = ureq::get(&url(lat, lon))
        .timeout(Duration::from_secs(15))
        .call()
        .map_err(io::Error::other)?
        .into_string()?;
    parse(&body).ok_or_else(|| io::Error::other("unexpected Open-Meteo reply"))
}

pub fn parse(json: &str) -> Option<Weather> {
    let v: Value = serde_json::from_str(json).ok()?;
    let cur = &v["current"];
    let day = |k: &str| v["daily"][k][0].as_f64();
    Some(Weather {
        temp: cur["temperature_2m"].as_f64()? as f32,
        code: cur["weather_code"].as_u64()?.min(255) as u8,
        wind: cur["wind_speed_10m"].as_f64().unwrap_or(0.0) as f32,
        high: day("temperature_2m_max")? as f32,
        low: day("temperature_2m_min")? as f32,
    })
}

/// WMO code, as Open-Meteo documents them, in a few words.
pub fn describe(code: u8) -> &'static str {
    match code {
        0 => "Clear",
        1 => "Mostly clear",
        2 => "Partly cloudy",
        3 => "Overcast",
        45 | 48 => "Fog",
        51 | 53 | 55 => "Drizzle",
        56 | 57 => "Freezing drizzle",
        61 | 63 => "Rain",
        65 => "Heavy rain",
        66 | 67 => "Freezing rain",
        71 | 73 => "Snow",
        75 => "Heavy snow",
        77 => "Snow grains",
        80 | 81 => "Showers",
        82 => "Heavy showers",
        85 | 86 => "Snow showers",
        95 => "Thunderstorm",
        96 | 99 => "Storm, hail",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_reply() {
        let j = r#"{"latitude":50.45,"current":{"time":"2026-12-17T09:30","temperature_2m":-3.4,
            "weather_code":71,"wind_speed_10m":12.1},
            "daily":{"time":["2026-12-17"],"temperature_2m_max":[-1.0],"temperature_2m_min":[-6.5]}}"#;
        let w = parse(j).unwrap();
        assert_eq!(w.code, 71);
        assert_eq!(w.describe(), "Snow");
        assert!((w.temp + 3.4).abs() < 0.01 && (w.low + 6.5).abs() < 0.01);
    }

    #[test]
    fn rejects_errors() {
        assert_eq!(parse(r#"{"error":true,"reason":"bad latitude"}"#), None);
        assert_eq!(parse("<html>"), None);
    }
}
