//! Small tools the chat readers share: running a job over many files at
//! once, a time as `Date#toISOString` writes it, and a time read back.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::thread;

/// The most threads one fan-out uses.
const THREADS_MAX: usize = 8;

/// `f` over each of `items`, several at once; results in `items`' order.
pub fn parallel_map<T, R, F>(items: &[T], f: F) -> Vec<R>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> R + Sync,
{
    let workers = thread::available_parallelism()
        .map_or(1, usize::from)
        .min(THREADS_MAX)
        .min(items.len());
    if workers <= 1 {
        return items.iter().map(f).collect();
    }
    let next = AtomicUsize::new(0);
    let done: Mutex<Vec<(usize, R)>> = Mutex::new(Vec::with_capacity(items.len()));
    thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let at = next.fetch_add(1, Ordering::Relaxed);
                let Some(item) = items.get(at) else { break };
                let result = f(item);
                if let Ok(mut done) = done.lock() {
                    done.push((at, result));
                }
            });
        }
    });
    let mut done = done.into_inner().unwrap_or_default();
    done.sort_by_key(|(at, _)| *at);
    done.into_iter().map(|(_, result)| result).collect()
}

/// `new Date(ms).toISOString()` for a time after 1970.
pub fn iso8601(ms: u64) -> String {
    let days = (ms / 86_400_000) as i64;
    let rest = ms % 86_400_000;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / 3_600_000,
        rest / 60_000 % 60,
        rest / 1000 % 60,
        rest % 1000
    )
}

/// Days since 1970-01-01 of a date (Howard Hinnant's days_from_civil).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Now, in ms since 1970.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

/// Digits of `text` from `at`, exactly `len` of them.
fn digits(text: &[u8], at: usize, len: usize) -> Option<i64> {
    let part = text.get(at..at + len)?;
    part.iter().all(u8::is_ascii_digit).then(|| {
        part.iter().fold(0i64, |sum, digit| sum * 10 + i64::from(digit - b'0'))
    })
}

/// An ISO 8601 time as ms since 1970: `YYYY-MM-DD`, or that with
/// `THH:MM[:SS[.fff…]]` and `Z` or `±HH:MM` (no zone is UTC). A date
/// alone is its first instant, UTC. None for anything else.
pub fn parse_iso(text: &str) -> Option<u64> {
    let bytes = text.trim().as_bytes();
    let (year, month, day) = (digits(bytes, 0, 4)?, digits(bytes, 5, 2)?, digits(bytes, 8, 2)?);
    if bytes.get(4) != Some(&b'-') || bytes.get(7) != Some(&b'-') {
        return None;
    }
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let mut ms = days_from_civil(year, month, day) * 86_400_000;
    let mut at = 10;
    if bytes.len() > at {
        if !matches!(bytes[at], b'T' | b't' | b' ') {
            return None;
        }
        let (hour, minute) = (digits(bytes, at + 1, 2)?, digits(bytes, at + 4, 2)?);
        if bytes.get(at + 3) != Some(&b':') || hour > 23 || minute > 59 {
            return None;
        }
        ms += hour * 3_600_000 + minute * 60_000;
        at += 6;
        if bytes.get(at) == Some(&b':') {
            let second = digits(bytes, at + 1, 2)?;
            if second > 60 {
                return None;
            }
            ms += second * 1000;
            at += 3;
            if bytes.get(at) == Some(&b'.') {
                at += 1;
                let start = at;
                let mut fraction = 0i64;
                while let Some(digit) = bytes.get(at).filter(|b| b.is_ascii_digit()) {
                    if at - start < 3 {
                        fraction = fraction * 10 + i64::from(digit - b'0');
                    }
                    at += 1;
                }
                if at == start {
                    return None;
                }
                for _ in (at - start)..3 {
                    fraction *= 10;
                }
                ms += fraction;
            }
        }
        match bytes.get(at) {
            None => {}
            Some(b'Z' | b'z') if at + 1 == bytes.len() => {}
            Some(sign @ (b'+' | b'-')) => {
                let (hours, minutes) = (digits(bytes, at + 1, 2)?, digits(bytes, at + 4, 2)?);
                if bytes.get(at + 3) != Some(&b':') || at + 6 != bytes.len() {
                    return None;
                }
                let offset = hours * 3_600_000 + minutes * 60_000;
                ms += if *sign == b'+' { -offset } else { offset };
            }
            _ => return None,
        }
    }
    u64::try_from(ms).ok()
}

/// A time a person gives for `since` or `until`: ISO 8601 ([`parse_iso`]),
/// or how long ago, as a whole number and `m`, `h`, `d` or `w` (`7d`).
///
/// `end`: a date alone means the end of that day (for `until`), not its
/// start.
pub fn parse_when(text: &str, end: bool) -> Option<u64> {
    let text = text.trim();
    if let Some(unit) = text.chars().last().filter(|c| matches!(c, 'm' | 'h' | 'd' | 'w')) {
        let count: u64 = text[..text.len() - 1].parse().ok()?;
        let unit_ms = match unit {
            'm' => 60_000,
            'h' => 3_600_000,
            'd' => 86_400_000,
            _ => 7 * 86_400_000,
        };
        return Some(now_ms().saturating_sub(count.checked_mul(unit_ms)?));
    }
    let at = parse_iso(text)?;
    Some(if end && text.len() == 10 { at + 86_399_999 } else { at })
}
