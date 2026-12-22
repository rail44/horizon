//! Numbers and dates as text, as a person reads them in English.

/// `number` with `decimals` of them (at most three, as many as it has,
/// where that is not said), its thousands apart where `grouping`.
pub fn number(number: f64, decimals: Option<usize>, grouping: bool) -> String {
    let places = decimals.unwrap_or(3).min(20);
    // (A half goes away from zero, where Rust's own goes to the even.)
    let scale = 10f64.powi(places as i32);
    let rounded = match (number * scale).abs() < 1e15 {
        true => (number * scale).round() / scale,
        false => number,
    };
    let mut written = format!("{:.places$}", rounded.abs());
    if decimals.is_none() && written.contains('.') {
        written.truncate(written.trim_end_matches('0').trim_end_matches('.').len());
    }
    let (whole, fraction) = match written.split_once('.') {
        Some((whole, fraction)) => (whole, format!(".{fraction}")),
        None => (written.as_str(), String::new()),
    };
    let whole = match grouping {
        true => grouped(whole),
        false => whole.to_string(),
    };
    let sign = if rounded < 0.0 { "-" } else { "" };
    format!("{sign}{whole}{fraction}")
}

fn grouped(digits: &str) -> String {
    let mut written = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            written.push(',');
        }
        written.push(digit);
    }
    written
}

/// `amount` of `currency`, an ISO 4217 code.
pub fn currency(amount: f64, currency: &str, decimals: Option<usize>, grouping: bool) -> String {
    let code = currency.to_ascii_uppercase();
    let (symbol, places) = match code.as_str() {
        "USD" => ("$", 2),
        "EUR" => ("€", 2),
        "GBP" => ("£", 2),
        "JPY" => ("¥", 0),
        "CNY" => ("CN¥", 2),
        "KRW" => ("₩", 0),
        "INR" => ("₹", 2),
        "BRL" => ("R$", 2),
        "CAD" => ("CA$", 2),
        "AUD" => ("A$", 2),
        _ => ("", 2),
    };
    let written = number(amount, Some(decimals.unwrap_or(places)), grouping);
    let (sign, written) = match written.strip_prefix('-') {
        Some(written) => ("-", written),
        None => ("", written.as_str()),
    };
    match symbol {
        "" => format!("{sign}{code}\u{a0}{written}"),
        symbol => format!("{sign}{symbol}{written}"),
    }
}

/// A date and a time as they were written, whatever their offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Moment {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub millisecond: u32,
    /// How far ahead of UTC it was written, in minutes.
    offset: i64,
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

fn is_leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn days_of(year: i64, month: u32) -> u32 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// The days from 1970-01-01 to a day.
fn day_number(year: i64, month: u32, day: u32) -> i64 {
    let years = year - 1;
    let before = years * 365 + years.div_euclid(4) - years.div_euclid(100) + years.div_euclid(400);
    let months: u32 = (1..month).map(|month| days_of(year, month)).sum();
    before + i64::from(months + day) - 719_163
}

impl Moment {
    /// An ISO 8601 date, time, or both: `2026-12-22`, `18:30`,
    /// `2026-12-22T18:30:00+09:00`. None for what is not one, or is no day
    /// there is.
    pub fn read(written: &str) -> Option<Self> {
        let written = written.trim();
        let (date, time) = match written.split_once(['T', ' ']) {
            Some((date, time)) => (Some(date), Some(time)),
            None if written.contains(':') => (None, Some(written)),
            None => (Some(written), None),
        };
        let mut moment = Self {
            year: 1970,
            month: 1,
            day: 1,
            hour: 0,
            minute: 0,
            second: 0,
            millisecond: 0,
            offset: 0,
        };
        if let Some(date) = date {
            let mut parts = date.split('-');
            moment.year = digits(parts.next()?, 4)?.into();
            moment.month = digits(parts.next()?, 2)?;
            moment.day = digits(parts.next()?, 2)?;
            let is_day = parts.next().is_none()
                && (1..=12).contains(&moment.month)
                && (1..=days_of(moment.year, moment.month)).contains(&moment.day);
            if !is_day {
                return None;
            }
        }
        if let Some(time) = time {
            let zone = time.find(['Z', 'z', '+', '-']).unwrap_or(time.len());
            let (clock, zone) = time.split_at(zone);
            let mut parts = clock.split(':');
            moment.hour = digits(parts.next()?, 2)?;
            moment.minute = digits(parts.next()?, 2)?;
            if let Some(seconds) = parts.next() {
                let (seconds, fraction) = seconds.split_once('.').unwrap_or((seconds, "0"));
                moment.second = digits(seconds, 2)?;
                let fraction = format!("{fraction:0<3}");
                moment.millisecond = digits(fraction.get(..3)?, 3)?;
            }
            if parts.next().is_some()
                || moment.hour > 23
                || moment.minute > 59
                || moment.second > 60
            {
                return None;
            }
            moment.offset = offset(zone)?;
        }
        Some(moment)
    }

    /// The moment `ms` milliseconds after the Unix epoch, in UTC.
    pub fn of_epoch_ms(ms: f64) -> Option<Self> {
        if !ms.is_finite() || ms.abs() > 8.64e15 {
            return None;
        }
        let ms = ms as i64;
        let (mut day, of_day) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000) as u32);
        // (Off by at most one: a year's days are its number times 365.2425.)
        let mut year = 1970 + (day as f64 / 365.2425).floor() as i64;
        while day_number(year + 1, 1, 1) <= day {
            year += 1;
        }
        while day_number(year, 1, 1) > day {
            year -= 1;
        }
        day -= day_number(year, 1, 1);
        let mut month = 1;
        while day >= i64::from(days_of(year, month)) {
            day -= i64::from(days_of(year, month));
            month += 1;
        }
        Some(Self {
            year,
            month,
            day: day as u32 + 1,
            hour: of_day / 3_600_000,
            minute: of_day / 60_000 % 60,
            second: of_day / 1000 % 60,
            millisecond: of_day % 1000,
            offset: 0,
        })
    }

    fn epoch_ms(&self) -> i64 {
        let minutes = i64::from(self.hour * 60 + self.minute) - self.offset;
        let seconds = day_number(self.year, self.month, self.day) * 86_400
            + minutes * 60
            + i64::from(self.second);
        seconds * 1000 + i64::from(self.millisecond)
    }

    /// The moment as `pattern` writes it: Unicode's date fields (UTS 35),
    /// text between quotes as it is, or `ISO`.
    pub fn written(&self, pattern: &str) -> String {
        if pattern == "ISO" {
            let utc = Self::of_epoch_ms(self.epoch_ms() as f64).unwrap_or(*self);
            return utc.written("yyyy-MM-dd'T'HH:mm:ss.SSS'Z'");
        }
        let mut written = String::new();
        let mut rest = pattern.chars().peekable();
        while let Some(next) = rest.next() {
            if next == '\'' {
                if rest.next_if_eq(&'\'').is_some() {
                    written.push('\'');
                } else {
                    written.extend((&mut rest).take_while(|next| *next != '\''));
                }
                continue;
            }
            let mut count = 1;
            while rest.next_if_eq(&next).is_some() {
                count += 1;
            }
            written.push_str(&self.field(next, count));
        }
        written
    }

    fn field(&self, letter: char, count: usize) -> String {
        let name = |name: &str| match count {
            ..=3 => name[..3].to_string(),
            _ => name.to_string(),
        };
        let padded = |number: u32| format!("{number:0count$}");
        match letter {
            'y' if count == 2 => format!("{:02}", self.year.rem_euclid(100)),
            'y' | 'u' => format!("{:0count$}", self.year),
            'M' | 'L' if count >= 3 => name(MONTHS[self.month as usize - 1]),
            'M' | 'L' => padded(self.month),
            'd' => padded(self.day),
            'E' => {
                let day = day_number(self.year, self.month, self.day);
                name(DAYS[(day + 4).rem_euclid(7) as usize])
            }
            'a' => (if self.hour < 12 { "AM" } else { "PM" }).to_string(),
            'H' => padded(self.hour),
            'h' => padded((self.hour + 11) % 12 + 1),
            'm' => padded(self.minute),
            's' => padded(self.second),
            'S' => format!("{:03}", self.millisecond)[..count.min(3)].to_string(),
            'X' | 'Z' | 'x' => match self.offset {
                0 if letter == 'X' => "Z".to_string(),
                offset => {
                    let sign = if offset < 0 { '-' } else { '+' };
                    format!("{sign}{:02}:{:02}", offset.abs() / 60, offset.abs() % 60)
                }
            },
            other => other.to_string().repeat(count),
        }
    }
}

fn digits(written: &str, count: usize) -> Option<u32> {
    let all = written.len() == count && written.bytes().all(|byte| byte.is_ascii_digit());
    all.then(|| written.parse().ok()).flatten()
}

fn offset(zone: &str) -> Option<i64> {
    let sign = match zone.chars().next() {
        None | Some('Z' | 'z') => return Some(0),
        Some('-') => -1,
        Some(_) => 1,
    };
    let hours = digits(zone.get(1..3)?, 2)?;
    let minutes = match zone.get(3..)?.trim_start_matches(':') {
        "" => 0,
        minutes => digits(minutes, 2)?,
    };
    Some(sign * i64::from(hours * 60 + minutes))
}
