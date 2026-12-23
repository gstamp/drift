//! Display formatting for sizes, counts and dates shown in listings,
//! Inspector and dialogs. Pure functions: no filesystem access.

/// Byte count plus sortable megabytes.
pub fn format_size(bytes: u64) -> (String, f32) {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if bytes < 1024 {
        (format!("{bytes} B"), bytes as f32 / MB as f32)
    } else if b < MB {
        (format!("{:.1} KB", b / KB), bytes as f32 / MB as f32)
    } else if b < GB {
        (format!("{:.1} MB", b / MB), bytes as f32 / MB as f32)
    } else {
        let g = b / GB;
        let text = if (g * 10.0).fract() == 0.0 {
            format!("{g:.0} GB")
        } else {
            format!("{g:.1} GB")
        };
        (text, g as f32 * 1024.0)
    }
}

/// Compact counts like 18.7K and 2.6M.
pub fn format_count(n: u64) -> String {
    if n >= 1_000_000 {
        let m = n as f64 / 1_000_000.0;
        format!("{m:.1}M")
    } else if n >= 1000 {
        let k = n as f64 / 1000.0;
        format!("{k:.1}K")
    } else {
        n.to_string()
    }
}

/// Display local Windows time plus an absolute timestamp for chronological sorting.
pub fn format_modified(t: std::time::SystemTime) -> (String, u64) {
    let (y, mo, d, hh, mm, secs) = local_datetime(t);
    let (h12, ap) = match hh {
        0 => (12, "AM"),
        1..=11 => (hh, "AM"),
        12 => (12, "PM"),
        _ => (hh - 12, "PM"),
    };
    let text = format!("{d:02}/{mo:02}/{y} {h12}:{mm:02} {ap}");
    (text, secs)
}

/// Local calendar date (year, month 1-12, day 1-31) for timeline grouping.
pub(crate) fn local_date(t: std::time::SystemTime) -> (i64, u32, u32) {
    let (year, month, day, _, _, _) = local_datetime(t);
    (year, month, day)
}

pub fn format_filename_date(t: std::time::SystemTime) -> String {
    let (year, month, day, _, _, _) = local_datetime(t);
    format!("{year:04}-{month:02}-{day:02}")
}

fn local_datetime(t: std::time::SystemTime) -> (i64, u32, u32, u32, u32, u64) {
    let secs = t
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs()) as i64;
    let days = secs.div_euclid(86_400);
    let secs_day = secs.rem_euclid(86_400);
    let (mut y, mut mo, mut d) = civil_from_days(days);
    let mut hh = (secs_day / 3600) as u32;
    let mut mm = ((secs_day % 3600) / 60) as u32;
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::SYSTEMTIME;
        use windows_sys::Win32::System::Time::SystemTimeToTzSpecificLocalTime;

        let utc = SYSTEMTIME {
            wYear: y as u16,
            wMonth: mo as u16,
            wDay: d as u16,
            wHour: hh as u16,
            wMinute: mm as u16,
            wSecond: secs_day.rem_euclid(60) as u16,
            wMilliseconds: 0,
            wDayOfWeek: 0,
        };
        // SAFETY: SYSTEMTIME is plain old data, so an all-zero value is a valid starting point.
        let mut local: SYSTEMTIME = unsafe { std::mem::zeroed() };
        // SAFETY: utc is a valid SYSTEMTIME for the call, and a null time zone means the local zone. local is read only when the call succeeds.
        if unsafe { SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) } != 0 {
            y = local.wYear as i64;
            mo = local.wMonth as u32;
            d = local.wDay as u32;
            hh = local.wHour as u32;
            mm = local.wMinute as u32;
        }
    }
    (y, mo, d, hh, mm, secs as u64)
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_pick_the_unit_that_fits() {
        assert_eq!(format_size(0).0, "0 B");
        assert_eq!(format_size(1023).0, "1023 B");
        assert_eq!(format_size(1536).0, "1.5 KB");
        assert_eq!(format_size(5 * 1024 * 1024).0, "5.0 MB");
        assert_eq!(format_size(3 * 1024 * 1024 * 1024).0, "3 GB");
        assert_eq!(format_size(2 * 1024 * 1024).1, 2.0);
        assert_eq!(format_size(3 * 1024 * 1024 * 1024).1, 3072.0);
    }

    #[test]
    fn counts_abbreviate_thousands_and_millions() {
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(18_700), "18.7K");
        assert_eq!(format_count(2_600_000), "2.6M");
    }

    #[test]
    fn civil_dates_follow_the_unix_epoch() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
    }
}
