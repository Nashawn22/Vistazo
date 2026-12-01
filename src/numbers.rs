// Numbers the way the spreadsheet shows them, in the user's own language.
use std::sync::OnceLock;
use windows::core::PCWSTR;
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::Globalization::*;

struct Locale {
    point: String,
    group: String,
    months: Vec<String>,
    short_months: Vec<String>,
    days: Vec<String>,
    short_days: Vec<String>,
}
fn locale() -> &'static Locale {
    static LOCALE: OnceLock<Locale> = OnceLock::new();
    LOCALE.get_or_init(|| {
        let get = |kind: u32| {
            let mut text = [0u16; 128];
            let n = unsafe { GetLocaleInfoEx(PCWSTR::null(), kind, Some(&mut text)) };
            String::from_utf16_lossy(&text[..(n.max(1) - 1) as usize])
        };
        let list = |first: u32, count: u32| (0..count).map(|i| get(first + i)).collect::<Vec<_>>();
        // Windows starts the week on Monday.
        let week = |first| {
            let mut days = list(first, 7);
            days.rotate_right(1);
            days
        };
        Locale { point: get(LOCALE_SDECIMAL), group: get(LOCALE_STHOUSAND), months: list(LOCALE_SMONTHNAME1, 12), short_months: list(LOCALE_SABBREVMONTHNAME1, 12), days: week(LOCALE_SDAYNAME1), short_days: week(LOCALE_SABBREVDAYNAME1) }
    })
}

#[derive(Clone, Copy)]
pub struct Moment {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    weekday: usize,
}
impl Moment {
    pub fn from_serial(value: f64, from1904: bool) -> Option<Moment> {
        let mut value = if from1904 { value + 1462.0 } else { value };
        if !(0.0..=2958465.99).contains(&value) {
            return None;
        }
        // Excel counts a 29 February 1900 that never was.
        if value < 60.0 {
            value += 1.0;
        }
        let seconds = (value * 86400.0).round() as i64;
        let (days, rest) = (seconds.div_euclid(86400), seconds.rem_euclid(86400) as u32);
        let (year, month, day) = civil(days - 25569);
        Some(Moment { year, month, day, hour: rest / 3600, minute: rest / 60 % 60, second: rest % 60, weekday: (days + 6).rem_euclid(7) as usize })
    }
    // 2026-11-30T18:00:00
    pub fn from_iso(text: &str) -> Option<Moment> {
        let number = |from: usize, to: usize| text.get(from..to)?.parse::<u32>().ok();
        let (year, month, day) = (number(0, 4)? as i32, number(5, 7)?, number(8, 10)?);
        if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
            return None;
        }
        let days = days_from(year, month, day);
        Some(Moment { year, month, day, hour: number(11, 13).unwrap_or(0), minute: number(14, 16).unwrap_or(0), second: number(17, 19).unwrap_or(0), weekday: (days + 4).rem_euclid(7) as usize })
    }
    fn system(&self) -> SYSTEMTIME {
        SYSTEMTIME { wYear: self.year as u16, wMonth: self.month as u16, wDay: self.day as u16, wHour: self.hour as u16, wMinute: self.minute as u16, wSecond: self.second as u16, ..Default::default() }
    }
    pub fn short_date(&self) -> String {
        let mut text = [0u16; 80];
        let n = unsafe { GetDateFormatEx(PCWSTR::null(), DATE_SHORTDATE, Some(&self.system()), PCWSTR::null(), Some(&mut text), PCWSTR::null()) };
        String::from_utf16_lossy(&text[..(n.max(1) - 1) as usize])
    }
    pub fn short_time(&self) -> String {
        let mut text = [0u16; 80];
        let n = unsafe { GetTimeFormatEx(PCWSTR::null(), TIME_NOSECONDS, Some(&self.system()), PCWSTR::null(), Some(&mut text)) };
        String::from_utf16_lossy(&text[..(n.max(1) - 1) as usize])
    }
    pub fn short(&self) -> String {
        format!("{} {}", self.short_date(), self.short_time())
    }
    pub fn date(&self) -> String {
        if (self.hour, self.minute, self.second) == (0, 0, 0) { self.short_date() } else { self.short() }
    }
}
fn days_from(year: i32, month: u32, day: u32) -> i64 {
    let y = (if month <= 2 { year - 1 } else { year }) as i64;
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) as i64 + 2) / 5 + day as i64 - 1;
    era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468
}
fn civil(days: i64) -> (i32, u32, u32) {
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    ((yoe + era * 400 + i64::from(month <= 2)) as i32, month, (doy - (153 * mp + 2) / 5 + 1) as u32)
}

pub fn built_in(id: i32) -> Option<&'static str> {
    Some(match id {
        1 => "0",
        2 => "0.00",
        3 | 37 | 38 => "#,##0",
        4 | 39 | 40 => "#,##0.00",
        9 => "0%",
        10 => "0.00%",
        11 => "0.00E+00",
        14 => "\u{1}",
        15 => "d-mmm-yy",
        16 => "d-mmm",
        17 => "mmm-yy",
        18 => "h:mm AM/PM",
        19 => "h:mm:ss AM/PM",
        20 => "h:mm",
        21 => "h:mm:ss",
        22 => "\u{2}",
        41 | 42 => "#,##0",
        43 | 44 => "#,##0.00",
        45 | 47 => "mm:ss",
        46 => "[h]:mm:ss",
        48 => "0.0E+0",
        49 => "@",
        _ => return None,
    })
}

// Fifteen significant digits, rounded half up: (digits, position of the point).
fn digits(value: f64) -> (Vec<u8>, i32) {
    let text = format!("{:.14e}", value.abs());
    let (mantissa, exponent) = text.split_once('e').unwrap();
    (mantissa.bytes().filter(u8::is_ascii_digit).map(|b| b - b'0').collect(), exponent.parse::<i32>().unwrap_or(0) + 1)
}
// Digits before and after the point, with `places` decimals.
fn fixed(value: f64, places: usize) -> (String, String) {
    let (mut d, mut point) = digits(value);
    let keep = point + places as i32;
    if keep < 0 {
        d = vec![];
    } else if (keep as usize) < d.len() {
        let up = d[keep as usize] >= 5;
        d.truncate(keep as usize);
        if up {
            let mut i = d.len();
            loop {
                if i == 0 {
                    d.insert(0, 1);
                    point += 1;
                    break;
                }
                i -= 1;
                if d[i] == 9 {
                    d[i] = 0;
                } else {
                    d[i] += 1;
                    break;
                }
            }
        }
    }
    let at = |i: i32| if i >= 0 { d.get(i as usize).copied().unwrap_or(0) } else { 0 };
    let whole: String = (0..point.max(0)).map(|i| (at(i) + b'0') as char).collect();
    let part: String = (0..places as i32).map(|i| (at(point + i) + b'0') as char).collect();
    (whole.trim_start_matches('0').to_owned(), part)
}
fn grouped(whole: &str, group: &str) -> String {
    let mut result = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            result.push_str(group);
        }
        result.push(c);
    }
    result
}
// `least` and `most` decimals; `zeros` digits at least before the point.
fn plain(value: f64, zeros: usize, least: usize, most: usize, groups: bool) -> String {
    let l = locale();
    let (mut whole, mut part) = fixed(value, most);
    while part.len() > least && part.ends_with('0') {
        part.pop();
    }
    let nothing = whole.is_empty() && part.bytes().all(|b| b == b'0');
    while whole.len() < zeros {
        whole.insert(0, '0');
    }
    if groups {
        whole = grouped(&whole, &l.group);
    }
    let sign = if value < 0.0 && !nothing { "-" } else { "" };
    if part.is_empty() { format!("{sign}{whole}") } else { format!("{sign}{whole}{}{part}", l.point) }
}
fn scientific(value: f64, least: usize, most: usize, exponent_digits: usize) -> String {
    if value == 0.0 {
        return format!("{}E+{}", plain(0.0, 1, least, most, false), "0".repeat(exponent_digits));
    }
    let mut exponent = digits(value).1 - 1;
    let mut mantissa = value / 10f64.powi(exponent);
    if fixed(mantissa, most).0.len() > 1 {
        exponent += 1;
        mantissa = value / 10f64.powi(exponent);
    }
    format!("{}E{}{:0width$}", plain(mantissa, 1, least, most, false), if exponent < 0 { '-' } else { '+' }, exponent.abs(), width = exponent_digits)
}
pub fn general(value: f64) -> String {
    let size = value.abs();
    if size >= 1e15 || size > 0.0 && size < 1e-9 {
        return scientific(value, 0, 5, 1);
    }
    let whole = if size < 1.0 { 1 } else { size.log10().floor() as i32 + 1 };
    plain(value, 1, 0, (11 - whole).clamp(0, 10) as usize, false)
}

pub fn show(value: f64, code: Option<&str>, from1904: bool) -> String {
    let Some(code) = code.filter(|c| !c.is_empty() && *c != "@" && !c.to_ascii_lowercase().starts_with("general")) else { return general(value) };
    if code == "\u{1}" || code == "\u{2}" {
        return Moment::from_serial(value, from1904).map_or_else(|| general(value), |m| if code == "\u{1}" { m.short_date() } else { m.short() });
    }
    let sections = sections(code);
    let section = if sections.len() > 1 && value < 0.0 { 1 } else if sections.len() > 2 && value == 0.0 { 2 } else { 0 };
    let value = if section == 1 { value.abs() } else { value };
    let chosen: Vec<char> = sections[section].chars().collect();
    if is_date(&chosen) { date_text(value, &chosen, from1904) } else { number(value, &chosen) }
}
fn sections(code: &str) -> Vec<String> {
    let mut result = vec![String::new()];
    let mut chars = code.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                let last = result.last_mut().unwrap();
                last.push(c);
                for c in chars.by_ref() {
                    last.push(c);
                    if c == '"' {
                        break;
                    }
                }
            }
            '\\' => {
                let last = result.last_mut().unwrap();
                last.push(c);
                last.extend(chars.next());
            }
            ';' => result.push(String::new()),
            _ => result.last_mut().unwrap().push(c),
        }
    }
    result
}
fn find(code: &[char], from: usize, wanted: char) -> Option<usize> {
    (from..code.len()).find(|i| code[*i] == wanted)
}
fn is_date(code: &[char]) -> bool {
    let mut i = 0;
    while i < code.len() {
        match code[i] {
            '"' => match find(code, i + 1, '"') {
                Some(end) => i = end,
                None => return false,
            },
            '\\' | '_' | '*' => i += 1,
            '[' => match find(code, i, ']') {
                Some(end) => {
                    if end > i + 1 && code[i + 1..end].iter().all(|c| "hHmMsS".contains(*c)) {
                        return true;
                    }
                    i = end;
                }
                None => return false,
            },
            c if "yYdDhHsSmM".contains(c) => return true,
            '0' | '#' | '?' => return false,
            _ => {}
        }
        i += 1;
    }
    false
}
fn date_text(value: f64, code: &[char], from1904: bool) -> String {
    let Some(date) = Moment::from_serial(value, from1904) else { return general(value) };
    let l = locale();
    let upper: String = code.iter().collect::<String>().to_uppercase();
    let half = upper.contains("AM/PM") || upper.contains("A/P");
    let mut result = String::new();
    let mut previous = ' ';
    let mut i = 0;
    while i < code.len() {
        let c = code[i].to_ascii_lowercase();
        match c {
            '"' => {
                let Some(end) = find(code, i + 1, '"') else { break };
                result.extend(&code[i + 1..end]);
                i = end;
            }
            '\\' => {
                if i + 1 < code.len() {
                    i += 1;
                    result.push(code[i]);
                }
            }
            '_' | '*' => i += 1,
            '[' => {
                let Some(end) = find(code, i, ']') else { break };
                let inside: String = code[i + 1..end].iter().collect::<String>().to_lowercase();
                let long = inside.len() > 1;
                for (letter, factor, round) in [('h', 24.0, false), ('m', 1440.0, false), ('s', 86400.0, true)] {
                    if !inside.is_empty() && inside.chars().all(|x| x == letter) {
                        let count = if round { (value * factor).round() } else { (value * factor + 1e-9).floor() } as i64;
                        result.push_str(&if long && !round { format!("{count:02}") } else { count.to_string() });
                        previous = letter;
                    }
                }
                i = end;
            }
            'a' if half && ["AM/PM", "A/P"].iter().any(|s| upper.chars().skip(i).take(s.len()).eq(s.chars())) => {
                result.push_str(if date.hour < 12 { "AM" } else { "PM" });
                i += if upper.chars().skip(i).take(5).eq("AM/PM".chars()) { 4 } else { 2 };
            }
            'y' | 'm' | 'd' | 'h' | 's' => {
                let run = code[i..].iter().take_while(|x| x.to_ascii_lowercase() == c).count();
                let hour = if half { if date.hour % 12 == 0 { 12 } else { date.hour % 12 } } else { date.hour };
                let next = code[i + run..].iter().find(|x| x.is_alphabetic()).map(|x| x.to_ascii_lowercase());
                let minutes = c == 'm' && run <= 2 && (previous == 'h' || next == Some('s'));
                let two = |n: u32, long: bool| if long { format!("{n:02}") } else { n.to_string() };
                result.push_str(&match c {
                    'y' => if run > 2 { format!("{:04}", date.year) } else { format!("{:02}", date.year % 100) },
                    'd' => match run { 1 | 2 => two(date.day, run == 2), 3 => l.short_days[date.weekday].clone(), _ => l.days[date.weekday].clone() },
                    'h' => two(hour, run > 1),
                    's' => two(date.second, run > 1),
                    _ if minutes => two(date.minute, run > 1),
                    _ => match run { 1 | 2 => two(date.month, run == 2), 3 => l.short_months[date.month as usize - 1].clone(), 5 => l.months[date.month as usize - 1].chars().take(1).collect(), _ => l.months[date.month as usize - 1].clone() },
                });
                previous = c;
                i += run - 1;
            }
            '@' => {}
            // Fractions of a second are not shown.
            '.' if code.get(i + 1) == Some(&'0') => {
                while code.get(i + 1) == Some(&'0') {
                    i += 1;
                }
            }
            _ => result.push(code[i]),
        }
        i += 1;
    }
    result.trim().to_owned()
}
fn number(mut value: f64, code: &[char]) -> String {
    let (mut before, mut after, mut shape) = (String::new(), String::new(), String::new());
    let mut percent = false;
    let mut i = 0;
    while i < code.len() {
        let c = code[i];
        let literal = if shape.is_empty() { &mut before } else { &mut after };
        match c {
            '"' => {
                let end = find(code, i + 1, '"').unwrap_or(code.len());
                literal.extend(&code[i + 1..end]);
                i = end;
            }
            '\\' => {
                if i + 1 < code.len() {
                    i += 1;
                    literal.push(code[i]);
                }
            }
            '_' | '*' => i += 1,
            '[' => {
                let Some(end) = find(code, i, ']') else { break };
                // Currency; colours and conditions are dropped.
                if code.get(i + 1) == Some(&'$') {
                    literal.extend(code[i + 2..end].iter().take_while(|c| **c != '-'));
                }
                i = end;
            }
            '0' | '#' | '?' | '.' | ',' => shape.push(c),
            '%' => {
                percent = true;
                after.push(c);
            }
            'E' | 'e' if matches!(code.get(i + 1), Some('+' | '-')) => {
                let places = shape.find('.').map_or(0, |dot| shape.len() - dot - 1);
                return format!("{before}{}{after}", scientific(value, places, places, 2));
            }
            '/' if !shape.is_empty() => return general(value), // fractions
            _ => literal.push(c),
        }
        i += 1;
    }
    if shape.is_empty() {
        return format!("{before}{after}").trim().to_owned();
    }
    if percent {
        value *= 100.0;
    }
    while shape.ends_with(',') {
        value /= 1000.0;
        shape.pop();
    }
    let (whole, part) = shape.split_once('.').unwrap_or((&shape, ""));
    let part = part.replace(',', "");
    let groups = whole.contains(',');
    let zeros = whole.matches('0').count();
    let least = part.rfind(['0', '?']).map_or(0, |i| i + 1);
    format!("{before}{}{after}", plain(value, zeros, least, part.len(), groups)).trim().to_owned()
}
// When a file changed, in local time.
pub fn local_time(time: std::time::SystemTime) -> String {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let Ok(since) = time.duration_since(std::time::UNIX_EPOCH) else { return String::new() };
    let ticks = since.as_nanos() as u64 / 100 + 116_444_736_000_000_000;
    let file = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        if FileTimeToSystemTime(&file, &mut utc).is_err() || SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_err() {
            return String::new();
        }
    }
    Moment { year: local.wYear as i32, month: local.wMonth as u32, day: local.wDay as u32, hour: local.wHour as u32, minute: local.wMinute as u32, second: 0, weekday: 0 }.short()
}