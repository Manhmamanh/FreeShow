//! Adobe/Resolve .cube 3D LUT files.

#[derive(Clone, Debug, PartialEq)]
pub struct Lut {
    pub size: u32,
    /// RGBA8, red fastest (matches a 3D texture of size^3)
    pub rgba: Vec<u8>,
}

pub fn parse_cube(text: &str) -> Result<Lut, String> {
    let mut size = 0u32;
    let mut values: Vec<[f32; 3]> = vec![];
    let mut domain_min = [0.0f32; 3];
    let mut domain_max = [1.0f32; 3];
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let first = parts.next().unwrap_or("");
        match first {
            "LUT_3D_SIZE" => size = parts.next().and_then(|s| s.parse().ok()).ok_or("LUT_3D_SIZE không hợp lệ")?,
            "LUT_1D_SIZE" => return Err("Chỉ hỗ trợ LUT 3D".into()),
            "DOMAIN_MIN" | "DOMAIN_MAX" => {
                let v: Vec<f32> = parts.filter_map(|s| s.parse().ok()).collect();
                if v.len() == 3 {
                    if first == "DOMAIN_MIN" {
                        domain_min = [v[0], v[1], v[2]];
                    } else {
                        domain_max = [v[0], v[1], v[2]];
                    }
                }
            }
            "TITLE" => {}
            _ => {
                let Ok(r) = first.parse::<f32>() else { continue };
                let g: f32 = parts.next().and_then(|s| s.parse().ok()).ok_or("Dòng LUT thiếu giá trị")?;
                let b: f32 = parts.next().and_then(|s| s.parse().ok()).ok_or("Dòng LUT thiếu giá trị")?;
                values.push([r, g, b]);
            }
        }
    }
    if !(2..=128).contains(&size) {
        return Err("Thiếu LUT_3D_SIZE".into());
    }
    if values.len() != (size * size * size) as usize {
        return Err(format!("LUT cần {} dòng, có {}", size * size * size, values.len()));
    }
    let mut rgba = Vec::with_capacity(values.len() * 4);
    for v in values {
        for c in 0..3 {
            let n = (v[c] - domain_min[c]) / (domain_max[c] - domain_min[c]).max(1e-6);
            rgba.push((n.clamp(0.0, 1.0) * 255.0).round() as u8);
        }
        rgba.push(255);
    }
    Ok(Lut { size, rgba })
}

pub fn identity(size: u32) -> Lut {
    let mut rgba = vec![];
    let s = (size - 1) as f32;
    for b in 0..size {
        for g in 0..size {
            for r in 0..size {
                rgba.extend([(r as f32 / s * 255.0).round() as u8, (g as f32 / s * 255.0).round() as u8, (b as f32 / s * 255.0).round() as u8, 255]);
            }
        }
    }
    Lut { size, rgba }
}

pub fn load(path: &str) -> Result<Lut, String> {
    parse_cube(&std::fs::read_to_string(path).map_err(|e| format!("Không đọc được LUT: {e}"))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_cube_file() {
        let text = "TITLE \"x\"\n# comment\nLUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n";
        let lut = parse_cube(text).unwrap();
        assert_eq!(lut, identity(2));
    }

    #[test]
    fn rejects_broken_files() {
        assert!(parse_cube("LUT_3D_SIZE 2\n0 0 0\n").is_err());
        assert!(parse_cube("LUT_1D_SIZE 4\n").is_err());
        assert!(parse_cube("0 0 0\n").is_err());
    }
}
