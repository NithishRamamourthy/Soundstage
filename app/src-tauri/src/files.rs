//! Names and checks for the files the shell writes for the user. Standard library only, so
//! the tests run without the Tauri toolchain:
//! `rustc --edition 2021 --test src/files.rs -o /tmp/files && /tmp/files`.

/// Largest diagnostic report the shell saves.
pub const MAX_REPORT_BYTES: usize = 2 * 1024 * 1024;

/// A report must be a JSON object of bounded size. The window builds it; this only stops
/// something that is plainly not a report from being written into the user's Documents.
pub fn check_report(text: &str) -> Result<(), String> {
    if text.len() > MAX_REPORT_BYTES {
        return Err("The report is too large to save.".into());
    }
    let t = text.trim();
    if !(t.starts_with('{') && t.ends_with('}')) {
        return Err("That is not a diagnostic report.".into());
    }
    Ok(())
}

/// The calendar date (UTC) of a day count since 1970-01-01 (Howard Hinnant's algorithm).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// soundstage-report-YYYYMMDD-HHMMSS.json (UTC), with "-n" before the extension when n > 0.
pub fn report_file_name(unix_secs: u64, n: u32) -> String {
    let secs = unix_secs as i64;
    let (y, mo, d) = civil_from_days(secs.div_euclid(86_400));
    let t = secs.rem_euclid(86_400);
    let suffix = if n > 0 {
        format!("-{}", n)
    } else {
        String::new()
    };
    format!(
        "soundstage-report-{:04}{:02}{:02}-{:02}{:02}{:02}{}.json",
        y,
        mo,
        d,
        t / 3600,
        (t / 60) % 60,
        t % 60,
        suffix
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_reports_by_utc_time() {
        assert_eq!(
            report_file_name(0, 0),
            "soundstage-report-19700101-000000.json"
        );
        assert_eq!(
            report_file_name(951_782_400, 0),
            "soundstage-report-20000229-000000.json"
        );
        assert_eq!(
            report_file_name(1_797_674_166, 0),
            "soundstage-report-20261219-095606.json"
        );
        assert_eq!(
            report_file_name(1_797_674_166, 3),
            "soundstage-report-20261219-095606-3.json"
        );
    }

    #[test]
    fn checks_report_text() {
        assert!(check_report("{\"a\":1}").is_ok());
        assert!(check_report("  {}\n").is_ok());
        assert!(check_report("not json").is_err());
        assert!(check_report("[1]").is_err());
        assert!(check_report(&format!("{{\"x\":\"{}\"}}", "y".repeat(MAX_REPORT_BYTES))).is_err());
    }
}
