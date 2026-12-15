//! Current weather from Open-Meteo (free, no key): city name → coordinates → current conditions.

use crate::overlay::Weather;
use std::time::Duration;

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(Duration::from_secs(10)).user_agent("Haidangshow-Mixer").build()
}

fn get_json(url: &str) -> Result<serde_json::Value, String> {
    let resp = agent().get(url).call().map_err(|e| match e {
        ureq::Error::Status(code, _) => format!("máy chủ báo lỗi {code}"),
        ureq::Error::Transport(_) => "không kết nối được Internet".to_string(),
    })?;
    let body = resp.into_string().map_err(|e| e.to_string())?;
    serde_json::from_str(&body).map_err(|e| e.to_string())
}

fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// "Hà Nội" → (lat, lon, name as found)
pub fn geocode(city: &str) -> Result<(f64, f64, String), String> {
    // Vietnamese names are found more reliably without "Thành phố"/"Tỉnh"
    let q = city.trim().trim_start_matches("Thành phố ").trim_start_matches("TP. ").trim_start_matches("TP ").trim_start_matches("Tỉnh ");
    let url = format!("https://geocoding-api.open-meteo.com/v1/search?name={}&count=1&language=vi&format=json", encode(q));
    let v = get_json(&url).map_err(|e| format!("Không lấy được vị trí: {e}"))?;
    let r = v.get("results").and_then(|r| r.get(0)).ok_or_else(|| format!("Không tìm thấy \"{city}\""))?;
    let lat = r.get("latitude").and_then(|x| x.as_f64()).ok_or("thiếu vĩ độ")?;
    let lon = r.get("longitude").and_then(|x| x.as_f64()).ok_or("thiếu kinh độ")?;
    let name = r.get("name").and_then(|x| x.as_str()).unwrap_or(city).to_string();
    Ok((lat, lon, name))
}

pub fn current(lat: f64, lon: f64) -> Result<Weather, String> {
    let url = format!("https://api.open-meteo.com/v1/forecast?latitude={lat:.4}&longitude={lon:.4}&current=temperature_2m,relative_humidity_2m,weather_code,wind_speed_10m&timezone=auto");
    let v = get_json(&url).map_err(|e| format!("Không lấy được thời tiết: {e}"))?;
    parse_current(&v)
}

pub fn parse_current(v: &serde_json::Value) -> Result<Weather, String> {
    let c = v.get("current").ok_or("thiếu dữ liệu thời tiết")?;
    let f = |k: &str| c.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
    Ok(Weather { temp_c: f("temperature_2m"), code: f("weather_code") as u32, humidity: f("relative_humidity_2m"), wind_kmh: f("wind_speed_10m") })
}

/// weather for a city name (two requests)
pub fn for_city(city: &str) -> Result<Weather, String> {
    let (lat, lon, _) = geocode(city)?;
    current(lat, lon)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_open_meteo() {
        let v: serde_json::Value = serde_json::from_str(r#"{"current":{"time":"2026-12-15T10:00","temperature_2m":24.6,"relative_humidity_2m":81,"weather_code":61,"wind_speed_10m":7.9}}"#).unwrap();
        let w = parse_current(&v).unwrap();
        assert_eq!(w.code, 61);
        assert_eq!(w.describe(), "Mưa nhỏ");
        assert!((w.temp_c - 24.6).abs() < 0.01);
    }

    #[test]
    fn url_encoding() {
        assert_eq!(encode("Hà Nội"), "H%C3%A0%20N%E1%BB%99i");
    }
}
