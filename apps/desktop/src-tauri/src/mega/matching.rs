//! Pure helpers to match "the same Mega file" across two accounts (ROOMS 3.4/9).
//!
//! Ported from spike S0.3 (formats verified against MEGAcmd 2.6.0.0). Nothing
//! here touches MEGAcmd or logs: callers feed it raw output and must never log
//! `find` output (it can print export links with their keys).

use std::collections::HashSet;
use unicode_normalization::UnicodeNormalization;

/// One data line of `ls -l --time-format=ISO6081_WITH_TIME`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LsEntry {
    pub name: String,
    /// Exact bytes. `None` for folders (the column prints `-`).
    pub size_bytes: Option<u64>,
    /// UTC seconds since the epoch. `None` if the date was not recognised.
    pub mtime_utc: Option<i64>,
    pub is_file: bool,
}

/// Parse one `ls -l` line. Returns `None` for the header, the `"/path: "`
/// section header printed for folders with spaces, blank lines and anything
/// else that is not an entry.
///
/// Layout: `FLAGS(4) VERS SIZE DATE [TIME] NAME`, separated by runs of spaces;
/// the name is everything after the single space that follows the date (it may
/// contain or end in spaces). Dates: `2021-12-02T19:11:55` (ISO) or the default
/// `02Dec2021 19:11:55`.
pub fn parse_ls_long_line(line: &str) -> Option<LsEntry> {
    let line = line.strip_suffix('\r').unwrap_or(line);
    if line.len() < 6 {
        return None;
    }
    let flags = line.get(..4)?.as_bytes();
    if !matches!(flags[0], b'd' | b'-' | b'r' | b'i' | b'b' | b'x')
        || !matches!(flags[1], b'e' | b'-')
        || !matches!(flags[2], b'p' | b't' | b'-')
        || !matches!(flags[3], b's' | b'i' | b'-')
    {
        return None;
    }
    let rest = line.get(4..)?;
    let (_vers, rest) = take_token(rest)?;
    let (size_tok, rest) = take_token(rest)?;
    let size_bytes = if size_tok == "-" {
        None
    } else {
        Some(size_tok.parse::<u64>().ok()?)
    };
    let (date_tok, rest) = take_token(rest)?;
    let (mtime_utc, after) = if date_tok.contains('T') {
        (parse_iso_datetime(date_tok), rest)
    } else {
        let (time_tok, r2) = take_token(rest)?;
        (parse_short_datetime(date_tok, time_tok), r2)
    };
    let name = after.strip_prefix(' ').unwrap_or(after);
    if name.is_empty() {
        return None;
    }
    Some(LsEntry {
        name: name.to_string(),
        size_bytes,
        mtime_utc,
        is_file: flags[0] == b'-',
    })
}

/// Next space-delimited token and the remainder (starting at the delimiter).
fn take_token(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start_matches(' ');
    if s.is_empty() {
        return None;
    }
    let end = s.find(' ').unwrap_or(s.len());
    Some((&s[..end], &s[end..]))
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn parse_hms(t: &str) -> Option<i64> {
    let mut it = t.split(':');
    let h: i64 = it.next()?.parse().ok()?;
    let m: i64 = it.next()?.parse().ok()?;
    let s: i64 = it.next()?.parse().ok()?;
    if it.next().is_some() || h > 23 || m > 59 || s > 60 {
        return None;
    }
    Some(h * 3600 + m * 60 + s)
}

fn parse_iso_datetime(tok: &str) -> Option<i64> {
    let (d, t) = tok.split_once('T')?;
    let mut it = d.split('-');
    let y: i64 = it.next()?.parse().ok()?;
    let m: i64 = it.next()?.parse().ok()?;
    let day: i64 = it.next()?.parse().ok()?;
    if it.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&day) {
        return None;
    }
    Some(days_from_civil(y, m, day) * 86400 + parse_hms(t)?)
}

fn parse_short_datetime(date: &str, time: &str) -> Option<i64> {
    if date.len() != 9 || !date.is_ascii() {
        return None;
    }
    let day: i64 = date[..2].parse().ok()?;
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let m = MONTHS.iter().position(|x| *x == &date[2..5])? as i64 + 1;
    let y: i64 = date[5..].parse().ok()?;
    Some(days_from_civil(y, m, day) * 86400 + parse_hms(time)?)
}

/// Absolute path from one line of plain `find <root> --type=f` output.
///
/// Cloud results start with `/`; results inside an incoming share come back
/// relative to `//from/`, which is re-prepended. Error lines (`[...]`), blank
/// lines and anything with a trailing ` (...)` decoration we did not ask for
/// are not touched except for blanks and `[` lines being dropped.
pub fn parse_find_path_line(line: &str) -> Option<String> {
    let line = line.strip_suffix('\r').unwrap_or(line);
    if line.trim().is_empty() || line.starts_with('[') {
        return None;
    }
    let abs = if line.starts_with('/') {
        line.to_string()
    } else {
        format!("//from/{line}")
    };
    // Last component must be non-empty (a bare root is not a file).
    if abs.rsplit('/').next().is_some_and(|n| !n.is_empty()) {
        Some(abs)
    } else {
        None
    }
}

/// Last path component.
pub fn base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// NFC + lowercase + collapse runs of whitespace (trimmed). A space before the
/// extension (`"Name .mkv"`) survives; the exact size is what disambiguates.
pub fn normalize_name(name: &str) -> String {
    let nfc: String = name.nfc().collect();
    let lower = nfc.to_lowercase();
    lower.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `find --size` argument for exactly `bytes` (both bounds inclusive; a bare
/// `NB` is rejected by MEGAcmd).
pub fn size_exact_arg(bytes: u64) -> String {
    format!("--size=+{bytes}B-{bytes}B")
}

/// A same-size file found by `find`, before its mtime is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub path: String,
    pub name: String,
}

/// Dice coefficient over character bigrams of the normalized names, 0..=1000.
pub fn name_similarity(a: &str, b: &str) -> u32 {
    let (a, b) = (normalize_name(a), normalize_name(b));
    if a == b {
        return 1000;
    }
    let bigrams = |s: &str| -> Vec<(char, char)> {
        let c: Vec<char> = s.chars().collect();
        c.windows(2).map(|w| (w[0], w[1])).collect()
    };
    let (ba, mut bb) = (bigrams(&a), bigrams(&b));
    if ba.is_empty() || bb.is_empty() {
        return 0;
    }
    let total = ba.len() + bb.len();
    let mut hits = 0;
    for g in &ba {
        if let Some(i) = bb.iter().position(|x| x == g) {
            bb.swap_remove(i);
            hits += 1;
        }
    }
    (2000 * hits / total) as u32
}

/// Order same-size candidates for the UI, best first, de-duplicated by path.
///
/// Returns `(ordered, name_equal)`: when at least one candidate's normalized
/// name equals `target_name`, ONLY those are returned and `name_equal` is
/// true (the frontend treats exactly one as "found", several as a choice).
/// Otherwise every same-size candidate is returned sorted by name similarity
/// (ties by path) and `name_equal` is false, i.e. "ambiguous".
pub fn rank_candidates(candidates: Vec<Candidate>, target_name: &str) -> (Vec<Candidate>, bool) {
    let mut seen = HashSet::new();
    let mut all: Vec<Candidate> = candidates
        .into_iter()
        .filter(|c| seen.insert(c.path.clone()))
        .collect();
    let want = normalize_name(target_name);
    let exact: Vec<Candidate> = all
        .iter()
        .filter(|c| normalize_name(&c.name) == want)
        .cloned()
        .collect();
    if !exact.is_empty() {
        let mut exact = exact;
        exact.sort_by(|a, b| a.path.cmp(&b.path));
        return (exact, true);
    }
    all.sort_by(|a, b| {
        name_similarity(&b.name, target_name)
            .cmp(&name_similarity(&a.name, target_name))
            .then_with(|| a.path.cmp(&b.path))
    });
    (all, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LS_FILE: &str = include_str!("fixtures/ls_long_file_iso.txt");
    const LS_FOLDER: &str = include_str!("fixtures/ls_long_folder_iso.txt");
    const FIND_PLAIN: &str = include_str!("fixtures/find_plain.txt");

    // "Cafe" + U+0301 (NFD) vs "Caf" + U+00E9 (NFC), synthetic.
    const NFC: &str = "Caf\u{e9} Ni\u{f1}o 01.mkv";
    const NFD: &str = "Cafe\u{301} Nin\u{303}o 01.mkv";

    fn cand(path: &str) -> Candidate {
        Candidate {
            path: path.to_string(),
            name: base_name(path).to_string(),
        }
    }

    #[test]
    fn ls_file_exact_bytes_and_utc() {
        let e = LS_FILE.lines().find_map(parse_ls_long_line).unwrap();
        assert_eq!(e.name, "Show Alpha (1080p Mkv BD) 01.mkv");
        assert_eq!(e.size_bytes, Some(968_428_321));
        // 2021-12-02T19:11:55Z
        assert_eq!(e.mtime_utc, Some(1_638_472_315));
        assert!(e.is_file);
    }

    #[test]
    fn ls_folder_skips_headers_keeps_trailing_space_names() {
        let entries: Vec<_> = LS_FOLDER.lines().filter_map(parse_ls_long_line).collect();
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].name, "01 Beta, Gamma Delta .mkv");
        assert_eq!(entries[2].name, "Show [Alpha] (v2) 100% #3 & more.mkv");
        assert_eq!(entries[2].size_bytes, Some(1_028_640_703));
        assert!(!entries[3].is_file);
        assert_eq!(entries[3].size_bytes, None);
    }

    #[test]
    fn ls_short_date_and_garbage() {
        let l = "----    1    123 02Dec2021 19:11:55 a b.mkv";
        let e = parse_ls_long_line(l).unwrap();
        assert_eq!(e.mtime_utc, Some(1_638_472_315));
        assert_eq!(e.name, "a b.mkv");
        assert!(parse_ls_long_line("").is_none());
        assert!(parse_ls_long_line("FLAGS VERS      SIZE             DATE       NAME").is_none());
        assert!(parse_ls_long_line("[2026 cmd ERR  Couldn't find /x]").is_none());
    }

    #[test]
    fn find_lines_cloud_and_share() {
        let paths: Vec<_> = FIND_PLAIN.lines().filter_map(parse_find_path_line).collect();
        assert_eq!(paths.len(), 2);
        assert_eq!(paths[0], "/rootshare/Show Alpha/Show Alpha (1080p Mkv BD) 01.mkv");
        assert_eq!(
            parse_find_path_line("owner@example.com:Shared/x/y.mkv").unwrap(),
            "//from/owner@example.com:Shared/x/y.mkv"
        );
        assert!(parse_find_path_line("").is_none());
        assert!(parse_find_path_line("[err] boom").is_none());
        assert!(parse_find_path_line("/").is_none());
    }

    #[test]
    fn size_arg_is_inclusive_equality() {
        assert_eq!(size_exact_arg(968_428_321), "--size=+968428321B-968428321B");
    }

    #[test]
    fn nfc_nfd_normalize_equal() {
        assert_ne!(NFC, NFD);
        assert_eq!(normalize_name(NFC), normalize_name(NFD));
    }

    #[test]
    fn case_and_whitespace_insensitive() {
        assert_eq!(normalize_name("Show  ALPHA 01.MKV"), normalize_name("show alpha 01.mkv"));
        assert_eq!(normalize_name("  a\tb .mkv "), "a b .mkv");
    }

    #[test]
    fn space_before_extension_stays_distinct() {
        assert_ne!(normalize_name("Name .mkv"), normalize_name("Name.mkv"));
        let (r, equal) = rank_candidates(vec![cand("/a/Name .mkv")], "Name.mkv");
        assert!(!equal);
        assert_eq!(r.len(), 1);
    }

    #[test]
    fn unique_name_match_wins_over_other_same_size() {
        let (r, equal) = rank_candidates(
            vec![cand("/x/Other Thing.mkv"), cand(&format!("/x/{NFD}"))],
            NFC,
        );
        assert!(equal);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].name, NFD);
    }

    #[test]
    fn several_name_matches_are_all_returned_deduped() {
        let (r, equal) = rank_candidates(
            vec![
                cand("/b/Show 01.mkv"),
                cand("/a/show 01.MKV"),
                cand("/a/show 01.MKV"),
            ],
            "Show 01.mkv",
        );
        assert!(equal);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].path, "/a/show 01.MKV");
    }

    #[test]
    fn ambiguous_sorted_by_similarity() {
        let (r, equal) = rank_candidates(
            vec![cand("/x/Zzz Qqq.mkv"), cand("/x/Show Beta 77.mkv"), cand("/x/Show Alpha 01 v2.mkv")],
            "Show Alpha 01.mkv",
        );
        assert!(!equal);
        assert_eq!(r[0].name, "Show Alpha 01 v2.mkv");
        assert_eq!(r[2].name, "Zzz Qqq.mkv");
    }

    #[test]
    fn empty_candidates() {
        let (r, equal) = rank_candidates(vec![], "a.mkv");
        assert!(r.is_empty() && !equal);
    }
}
