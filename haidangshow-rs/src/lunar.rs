//! Vietnamese lunar calendar (âm lịch), time zone +7, after Hồ Ngọc Đức's algorithm.

use std::f64::consts::PI;

const TZ: f64 = 7.0;

pub fn jd_from_date(dd: i64, mm: i64, yy: i64) -> i64 {
    let a = (14 - mm) / 12;
    let y = yy + 4800 - a;
    let m = mm + 12 * a - 3;
    let mut jd = dd + (153 * m + 2) / 5 + 365 * y + y / 4 - y / 100 + y / 400 - 32045;
    if jd < 2299161 {
        jd = dd + (153 * m + 2) / 5 + 365 * y + y / 4 - 32083;
    }
    jd
}

fn new_moon(k: i64) -> f64 {
    let k = k as f64;
    let t = k / 1236.85;
    let t2 = t * t;
    let t3 = t2 * t;
    let dr = PI / 180.0;
    let mut jd1 = 2415020.75933 + 29.53058868 * k + 0.0001178 * t2 - 0.000000155 * t3;
    jd1 += 0.00033 * ((166.56 + 132.87 * t - 0.009173 * t2) * dr).sin();
    let m = 359.2242 + 29.10535608 * k - 0.0000333 * t2 - 0.00000347 * t3;
    let mpr = 306.0253 + 385.81691806 * k + 0.0107306 * t2 + 0.00001236 * t3;
    let f = 21.2964 + 390.67050646 * k - 0.0016528 * t2 - 0.00000239 * t3;
    let mut c1 = (0.1734 - 0.000393 * t) * (m * dr).sin() + 0.0021 * (2.0 * dr * m).sin();
    c1 = c1 - 0.4068 * (mpr * dr).sin() + 0.0161 * (dr * 2.0 * mpr).sin();
    c1 -= 0.0004 * (dr * 3.0 * mpr).sin();
    c1 = c1 + 0.0104 * (dr * 2.0 * f).sin() - 0.0051 * (dr * (m + mpr)).sin();
    c1 = c1 - 0.0074 * (dr * (m - mpr)).sin() + 0.0004 * (dr * (2.0 * f + m)).sin();
    c1 = c1 - 0.0004 * (dr * (2.0 * f - m)).sin() - 0.0006 * (dr * (2.0 * f + mpr)).sin();
    c1 = c1 + 0.0010 * (dr * (2.0 * f - mpr)).sin() + 0.0005 * (dr * (2.0 * mpr + m)).sin();
    let deltat = if t < -11.0 { 0.001 + 0.000839 * t + 0.0002261 * t2 - 0.00000845 * t3 - 0.000000081 * t * t3 } else { -0.000278 + 0.000265 * t + 0.000262 * t2 };
    jd1 + c1 - deltat
}

fn new_moon_day(k: i64) -> i64 {
    (new_moon(k) + 0.5 + TZ / 24.0).floor() as i64
}

fn sun_longitude(jdn: f64) -> f64 {
    let t = (jdn - 2451545.0) / 36525.0;
    let t2 = t * t;
    let dr = PI / 180.0;
    let m = 357.52910 + 35999.05030 * t - 0.0001559 * t2 - 0.00000048 * t * t2;
    let l0 = 280.46645 + 36000.76983 * t + 0.0003032 * t2;
    let mut dl = (1.914600 - 0.004817 * t - 0.000014 * t2) * (dr * m).sin();
    dl += (0.019993 - 0.000101 * t) * (dr * 2.0 * m).sin() + 0.000290 * (dr * 3.0 * m).sin();
    let mut l = (l0 + dl) * dr;
    l -= PI * 2.0 * (l / (PI * 2.0)).floor();
    l
}

fn sun_longitude_day(day: i64) -> i64 {
    (sun_longitude(day as f64 - 0.5 - TZ / 24.0) / PI * 6.0).floor() as i64
}

fn lunar_month_11(yy: i64) -> i64 {
    let off = jd_from_date(31, 12, yy) - 2415021;
    let k = (off as f64 / 29.530588853).floor() as i64;
    let mut nm = new_moon_day(k);
    if sun_longitude_day(nm) >= 9 {
        nm = new_moon_day(k - 1);
    }
    nm
}

fn leap_month_offset(a11: i64) -> i64 {
    let k = ((a11 as f64 - 2415021.076998695) / 29.530588853 + 0.5).floor() as i64;
    let mut i = 1;
    let mut arc = sun_longitude_day(new_moon_day(k + i));
    loop {
        let last = arc;
        i += 1;
        arc = sun_longitude_day(new_moon_day(k + i));
        if arc == last || i >= 14 {
            break;
        }
    }
    i - 1
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LunarDate {
    pub day: i64,
    pub month: i64,
    pub year: i64,
    pub leap: bool,
}

/// solar date → lunar date
pub fn solar_to_lunar(dd: i64, mm: i64, yy: i64) -> LunarDate {
    let day_number = jd_from_date(dd, mm, yy);
    let k = ((day_number as f64 - 2415021.076998695) / 29.530588853).floor() as i64;
    let mut month_start = new_moon_day(k + 1);
    if month_start > day_number {
        month_start = new_moon_day(k);
    }
    let mut a11 = lunar_month_11(yy);
    let mut b11 = a11;
    let mut lunar_year;
    if a11 >= month_start {
        lunar_year = yy;
        a11 = lunar_month_11(yy - 1);
    } else {
        lunar_year = yy + 1;
        b11 = lunar_month_11(yy + 1);
    }
    let lunar_day = day_number - month_start + 1;
    let diff = (month_start - a11) / 29;
    let mut leap = false;
    let mut lunar_month = diff + 11;
    if b11 - a11 > 365 {
        let leap_diff = leap_month_offset(a11);
        if diff >= leap_diff {
            lunar_month = diff + 10;
            if diff == leap_diff {
                leap = true;
            }
        }
    }
    if lunar_month > 12 {
        lunar_month -= 12;
    }
    if lunar_month >= 11 && diff < 4 {
        lunar_year -= 1;
    }
    LunarDate { day: lunar_day, month: lunar_month, year: lunar_year, leap }
}

const CAN: [&str; 10] = ["Giáp", "Ất", "Bính", "Đinh", "Mậu", "Kỷ", "Canh", "Tân", "Nhâm", "Quý"];
const CHI: [&str; 12] = ["Tý", "Sửu", "Dần", "Mão", "Thìn", "Tỵ", "Ngọ", "Mùi", "Thân", "Dậu", "Tuất", "Hợi"];

/// "Bính Ngọ"
pub fn year_name(lunar_year: i64) -> String {
    format!("{} {}", CAN[((lunar_year + 6) % 10) as usize], CHI[((lunar_year + 8) % 12) as usize])
}

/// "Ngày 25 tháng 10 năm Bính Ngọ" (short: "25/10 Bính Ngọ")
pub fn describe(dd: i64, mm: i64, yy: i64, short: bool) -> String {
    let l = solar_to_lunar(dd, mm, yy);
    let leap = if l.leap { " nhuận" } else { "" };
    if short {
        format!("{}/{}{leap} {}", l.day, l.month, year_name(l.year))
    } else {
        format!("Ngày {} tháng {}{leap} năm {}", l.day, l.month, year_name(l.year))
    }
}

/// "Thứ Hai" … "Chủ nhật" (0 = Sunday)
pub fn weekday_name(dd: i64, mm: i64, yy: i64) -> &'static str {
    // JDN + 1 mod 7: 0 = Sunday
    ["Chủ nhật", "Thứ Hai", "Thứ Ba", "Thứ Tư", "Thứ Năm", "Thứ Sáu", "Thứ Bảy"][((jd_from_date(dd, mm, yy) + 1) % 7) as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tet_days() {
        // mùng 1 Tết
        assert_eq!(solar_to_lunar(17, 2, 2026), LunarDate { day: 1, month: 1, year: 2026, leap: false });
        assert_eq!(solar_to_lunar(29, 1, 2025), LunarDate { day: 1, month: 1, year: 2025, leap: false });
        assert_eq!(solar_to_lunar(22, 1, 2023), LunarDate { day: 1, month: 1, year: 2023, leap: false });
        // last day of the lunar year 2025 (Ất Tỵ)
        assert_eq!(solar_to_lunar(16, 2, 2026).year, 2025);
    }

    #[test]
    fn leap_month_2025() {
        // 2025 has a leap 6th month: 25/07/2025 = 1/6 nhuận
        assert_eq!(solar_to_lunar(25, 7, 2025), LunarDate { day: 1, month: 6, year: 2025, leap: true });
    }

    #[test]
    fn names() {
        assert_eq!(year_name(2026), "Bính Ngọ");
        assert_eq!(year_name(2025), "Ất Tỵ");
        assert_eq!(weekday_name(15, 12, 2026), "Thứ Ba");
        assert_eq!(weekday_name(1, 1, 2026), "Thứ Năm");
    }
}
