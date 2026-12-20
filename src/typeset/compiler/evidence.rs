//! Facts reported by a completed native pass. A draft can expose an
//! unresolved reference long before TeX prints its final warning.
use super::PassFiles;
use crate::typeset::edition::Auxiliary;
use std::{fs, path::Path};

fn labels(state: &Auxiliary) -> impl Iterator<Item = (&Path, &[u8])> {
    state
        .iter()
        .filter(|(p, _)| p.extension().is_some_and(|s| s == "aux"))
        .map(|(p, s)| (p.as_path(), s.as_slice()))
}

pub(super) fn cover(
    pass: &PassFiles,
    previous: Option<&Auxiliary>,
    log: &[u8],
    points: Option<&Path>,
) -> Option<usize> {
    let state = pass.auxiliary.as_ref()?;
    let mut references = false;
    if let Some(old) = previous {
        if !labels(old).eq(labels(state)) {
            return None;
        }
    } else {
        for (_, data) in labels(state) {
            for line in String::from_utf8_lossy(data).lines().map(str::trim_end) {
                if line.is_empty()
                    || line == r"\relax"
                    || line
                        .strip_prefix(r"\gdef \@abspage@last{")
                        .and_then(|s| s.strip_suffix('}'))
                        .is_some_and(|s| s.parse::<usize>().is_ok())
                {
                    continue;
                }
                match line.split_once('{')?.0 {
                    r"\newlabel" | r"\citation" | r"\bibcite" => references = true,
                    r"\bibstyle" | r"\bibdata" | r"\@writefile" => (),
                    _ => return None,
                }
            }
        }
    }
    // TeX's printed page numbers can be reset or forged by \typeout.
    // Count physical shipouts before the first unresolved read instead.
    let mut offset = 0;
    let mut unresolved = false;
    for bytes in log.split_inclusive(|&b| b == b'\n') {
        let line = String::from_utf8_lossy(bytes);
        if line.starts_with("No file ") && !line.trim_end().ends_with(".aux.")
            || line.contains("Warning: Citation ")
            || line.contains("Warning: Reference ")
        {
            unresolved = true;
            break;
        }
        offset += bytes.len();
    }
    let mut safe = 0;
    if let Some(report) = points.and_then(|p| fs::read_to_string(p).ok()) {
        for line in report.lines() {
            if references && line == "U" {
                unresolved = true;
                break;
            }
            if let Some((number, end)) = line.strip_prefix("S ").and_then(|s| s.split_once(' ')) {
                if number.parse::<usize>().ok()? != safe + 1 || end.parse::<usize>().ok()? > offset
                {
                    break;
                }
                safe += 1;
            }
        }
    }
    (safe > 0 || !(unresolved || references)).then_some(safe.max(1))
}

// An engine can attest that it never used a literal definition read
// from the previous .aux. Every difference must lie inside that body.
pub(super) fn unused_definitions(old: &[u8], new: &[u8], report: &Path) -> bool {
    if old.len() != new.len() {
        return false;
    }
    let Ok(data) = fs::read_to_string(report) else {
        return false;
    };
    let mut previous = old.to_vec();
    let mut before: Vec<_> = previous.split_mut(|&b| b == b'\n').collect();
    let after: Vec<_> = new.split(|&b| b == b'\n').collect();
    if before.len() != after.len() {
        return false;
    }
    for entry in data.lines() {
        let fields: Vec<_> = entry
            .split_whitespace()
            .filter_map(|f| f.parse::<usize>().ok())
            .collect();
        let &[n, start, len, width] = fields.as_slice() else {
            continue;
        };
        if n == 0 || n > before.len() || start == 0 || start.saturating_add(len) >= width {
            continue;
        }
        let row = &mut before[n - 1];
        let next = after[n - 1];
        let line = row.strip_suffix(b"\r").unwrap_or(row);
        if line.len() != width
            || row.len() != next.len()
            || !line.iter().all(|b| (32..=126).contains(b))
        {
            continue;
        }
        let valid = |s: &[u8]| {
            s[start - 1] == b'{'
                && s[start + len] == b'}'
                && s[start..start + len].iter().all(u8::is_ascii_alphanumeric)
        };
        if valid(row) && valid(next) {
            row[start..start + len].copy_from_slice(&next[start..start + len]);
        }
    }
    previous == new
}

// A delayed \write can move a label past immediate bibliography writes.
// Match the two aux reads by key and row, then compare the remaining
// records in their original order. Only a decimal page may have changed.
pub(super) fn unused_label_pages(
    before: &Auxiliary,
    after: &Auxiliary,
    aux: &Path,
    files: &str,
    lua: bool,
    report: &Path,
) -> bool {
    if before.len() != after.len()
        || before
            .iter()
            .any(|(p, data)| p != aux && after.get(p) != Some(data))
    {
        return false;
    }
    let target = Path::new(".lowerleaf").join(aux);
    let mut accesses = files
        .lines()
        .filter_map(|line| {
            let (op, file) = line.split_once(' ')?;
            let path = Path::new(file.strip_prefix("./").unwrap_or(file));
            path.extension()?
                .eq_ignore_ascii_case("aux")
                .then_some((op, path))
        })
        .peekable();
    let input = ("INPUT", target.as_path());
    if accesses.next() != Some(input) {
        return false;
    }
    // Web2C records lookup probes before the first read. These engines
    // also check the actual input stream and any separate \read in C.
    if !lua {
        while accesses.next_if_eq(&input).is_some() {}
    }
    if !accesses.eq([("OUTPUT", target.as_path()), input]) {
        return false;
    }
    let (Some(old), Some(new), Ok(trace)) =
        (before.get(aux), after.get(aux), fs::read_to_string(report))
    else {
        return false;
    };
    label_changes(old, new, &trace) == Some(true)
}

fn label_changes(old: &[u8], new: &[u8], trace: &str) -> Option<bool> {
    use std::collections::HashMap;
    // A normal definition tests whether r@key exists and defines it on
    // the same line. The kernel looks it up once more for its final \ifx.
    // A package or a computed reference adds another lookup.
    let mut reads = HashMap::<_, Vec<_>>::new();
    for line in trace.strip_suffix("!\n")?.lines() {
        let (tag, key) = line.split_once(' ')?;
        let (op, row) = tag.split_at_checked(1)?;
        reads
            .entry(key)
            .or_default()
            .push((op, row.parse::<usize>().ok()?));
    }
    let mut old: Vec<_> = std::str::from_utf8(old).ok()?.lines().map(Some).collect();
    let mut new: Vec<_> = std::str::from_utf8(new).ok()?.lines().map(Some).collect();
    let simple = regex::Regex::new(concat!(
        r"^\\newlabel\{([a-zA-Z0-9_./:-]+)\}\{\{[a-zA-Z0-9.()-]*\}",
        r"\{([0-9]+)\}(?:\{[^{}\\%#^]*\}){0,3}\}$"
    ))
    .unwrap();
    let mut changed = false;
    for (key, entries) in reads {
        let &[("?", i), ("+", j), ("+", k)] = entries.as_slice() else {
            continue;
        };
        if i == 0 || i != j || k == 0 {
            continue;
        }
        let (a, b) = (old.get_mut(i - 1)?, new.get_mut(k - 1)?);
        let (s, t) = ((*a)?, (*b)?);
        if s == t {
            continue;
        }
        let (Some(left), Some(right)) = (simple.captures(s), simple.captures(t)) else {
            continue;
        };
        let (x, y) = (left.get(2)?, right.get(2)?);
        if &left[1] == key && s[..x.start()] == t[..y.start()] && s[x.end()..] == t[y.end()..] {
            *a = None;
            *b = None;
            changed = true;
        }
    }
    Some(changed && old.into_iter().flatten().eq(new.into_iter().flatten()))
}

// logreq reads its own signature before rewriting the internal request.
// A document that also reads it, or any still-active job, requires a pass.
pub(super) fn completed_request(old: &[u8], new: &[u8], name: &Path, records: &str) -> bool {
    let (Ok(old), Ok(new)) = (std::str::from_utf8(old), std::str::from_utf8(new)) else {
        return false;
    };
    const DONE: &str = r#"<internal package="biblatex" priority="9" active="0">"#;
    const PENDING: &str = r#"<internal package="biblatex" priority="9" active="1">"#;
    if !new.contains("<!-- logreq request file -->")
        || new.contains("active=\"1\"")
        || new.replacen(DONE, PENDING, 1) != old
    {
        return false;
    }
    let request = Path::new(".lowerleaf").join(name);
    let mut lines = records.lines();
    let mut own = false;
    let mut bib = false;
    let mut logreq = false;
    while let Some(line) = lines.next() {
        let Some(file) = line.strip_prefix("INPUT ") else {
            continue;
        };
        let path = Path::new(file.strip_prefix("./").unwrap_or(file));
        if file.ends_with(".run.xml") {
            if own
                || path != request
                || lines
                    .next()
                    .and_then(|s| s.strip_prefix("OUTPUT "))
                    .map(|s| Path::new(s.strip_prefix("./").unwrap_or(s)))
                    != Some(request.as_path())
            {
                return false;
            }
            own = true;
        } else if path.ends_with("biblatex.sty") {
            if !path.ends_with("texmf-dist/tex/latex/biblatex/biblatex.sty") {
                return false;
            }
            bib = true;
        } else if path.ends_with("logreq.sty") {
            if !path.ends_with("texmf-dist/tex/latex/logreq/logreq.sty") {
                return false;
            }
            logreq = true;
        }
    }
    own && bib && logreq
}

#[test]
fn one_completed_logreq_read_may_use_an_explicit_current_directory() {
    let xml =
        "<!-- logreq request file -->\n<internal package=\"biblatex\" priority=\"9\" active=\"0\">";
    let previous = xml.replace("active=\"0\"", "active=\"1\"");
    let files = "INPUT d:/texmf-dist/tex/latex/biblatex/biblatex.sty\nINPUT d:/texmf-dist/tex/latex/logreq/logreq.sty\nINPUT ./.lowerleaf/main.run.xml\nOUTPUT .lowerleaf/main.run.xml\n";
    let matches = |f: &str| {
        completed_request(
            previous.as_bytes(),
            xml.as_bytes(),
            Path::new("main.run.xml"),
            f,
        )
    };
    assert!(matches(files));
    assert!(!matches(&format!("{files}INPUT .lowerleaf/main.run.xml")));
    assert!(!matches(
        &files.replace("d:/texmf-dist/tex/latex/logreq/", "./")
    ));
}

#[test]
fn no_guessing_which_definitions_were_used() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unused");
    fs::write(&path, "1 6 3 10\n").unwrap();
    assert!(unused_definitions(br"\data{ABC}", br"\data{X42}", &path));
    assert!(!unused_definitions(br"\data{ABC}", br"\note{X42}", &path));
    assert!(!unused_definitions(br"\data{ABC}", br"\data{X?2}", &path));
}

#[test]
fn only_unread_label_pages_can_move_past_a_citation() {
    let initial = "\\newlabel{eq:one}{{2.8}{9}{定理}{equation.2.8}{}}\n\\citation{A}\n";
    let next = "\\citation{A}\n\\newlabel{eq:one}{{2.8}{10}{定理}{equation.2.8}{}}\n";
    let trace = "?1 eq:one\n+1 eq:one\n+2 eq:one\n!\n";
    let skip = |text: &str, events: &str| {
        label_changes(initial.as_bytes(), text.as_bytes(), events) == Some(true)
    };
    assert!(skip(next, trace));
    assert!(!skip(&next.replace("2.8", "2.9"), trace));
    assert!(!skip(&next.replace("10", r"\value{page}"), trace));
    assert!(!skip(&next.replace("{A}", "{B}"), trace));
    assert!(!skip(next, &trace.replace("+2", "+0 eq:one\n+2")));
    assert!(!skip(next, &trace.replace("?1", "?0")));
    assert!(!skip(next, trace.trim_end_matches("!\n")));
}
