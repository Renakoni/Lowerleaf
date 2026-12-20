//! Direct text runs and actual vertical-list boundaries in a private pdfTeX pass.
use std::{collections::BTreeMap, fs, ops::Range, path::Path};

#[derive(Default)]
pub(in crate::typeset) struct Flow {
    stops: BTreeMap<usize, (u32, String)>,
    finished_ms: u32,
    text: BTreeMap<usize, Vec<Range<usize>>>,
    reads: BTreeMap<usize, String>,
    ended: usize,
}

impl Flow {
    pub(super) fn prior(&self, page: usize, line: usize) -> usize {
        self.stops
            .range(..page)
            .rev()
            .filter_map(|(_, (_, state))| state.split_whitespace().nth(1)?.parse::<usize>().ok())
            .find(|&n| n < line)
            .unwrap_or(1)
    }
    pub(in crate::typeset) fn read(path: &Path) -> Self {
        let Ok(log) = fs::read_to_string(path) else {
            return Self::default();
        };
        let mut flow = Self::default();
        for line in log.lines() {
            if let Some(row) = line.strip_prefix("T ") {
                let mut pos = row.split_ascii_whitespace().map(str::parse::<usize>);
                if let (Some(Ok(n)), Some(Ok(a)), Some(Ok(b))) =
                    (pos.next(), pos.next(), pos.next())
                {
                    flow.text.entry(n).or_default().push(a..b);
                }
            } else if let Some((at, _)) = line.strip_prefix("M ").and_then(|s| s.split_once(' '))
                && let Ok(n) = at.parse::<usize>()
            {
                let reads = flow.reads.entry(n).or_default();
                reads.push_str(line);
                reads.push('\n');
            } else if let Some((ms, state)) =
                line.strip_prefix("B ").and_then(|s| s.split_once(' '))
                && let Ok(ms) = ms.parse::<u32>()
                && let Some(page) = state
                    .split_once(' ')
                    .and_then(|(n, _)| n.parse::<usize>().ok())
            {
                flow.stops.insert(page, (ms, state.to_owned()));
            } else if let Some(end) = line.strip_prefix("E ").and_then(|s| s.parse::<u32>().ok()) {
                flow.finished_ms = end;
                if flow.stops.is_empty() {
                    return Self::default();
                }
                return flow;
            } else if let Some(n) = line.strip_prefix("P ").and_then(|s| s.parse().ok()) {
                flow.ended = n;
                return flow;
            }
        }
        Self::default()
    }

    pub(super) fn point(
        &self,
        page: usize,
        before: &str,
        after: &str,
    ) -> Option<(usize, &str, String)> {
        // The engine may have pre-read nearly the whole prefix. Include the
        // sheets it can ship within one recorder poll of the requested page.
        let mut stops = self.stops.range((page + 1)..);
        let first @ (_, (ms, _)) = stops.next()?;
        let until = ms.saturating_add(super::PAUSE_POLL.as_millis() as u32);
        if self.finished_ms <= until {
            return None;
        }
        let (&last, (_, state)) = stops
            .take_while(|(_, (ms, _))| *ms <= until)
            .last()
            .unwrap_or(first);
        let cut = state.split_whitespace().nth(1)?.parse::<usize>().ok()?;
        let (edit, replacement) = crate::typeset::mapping::changed_bytes(before, after);
        // Boundaries and reads use physical line numbers. After an undo
        // the displayed edition can line up better than the last trial.
        if before[edit.clone()].matches('\n').count() != after[replacement].matches('\n').count() {
            return None;
        }
        let direct = |pos: usize| {
            let head = &before[..pos];
            let n = head.bytes().filter(|b| *b == b'\n').count() + 1;
            let x = head.rsplit('\n').next()?.len();
            (n < cut
                && self
                    .text
                    .get(&n)?
                    .iter()
                    .any(|r| r.start <= x && x <= r.end))
            .then_some(n)
        };
        let start = direct(edit.start)?;
        direct(edit.end)?;
        // Give the running pass the previous measurements in order. On
        // any difference it can just keep reading past the target page.
        let mut reads = format!("{start}\n");
        for (_, values) in self.reads.range(start..cut) {
            reads.push_str(values);
        }
        Some((last - 1, state, reads))
    }

    // Mask only characters both engines consumed as ordinary paragraph text.
    // Never hide a changed macro argument or a change after the proof ended.
    pub(super) fn same_program(&self, before: &str, after: &str, next: &Self) -> bool {
        let mut new = after.lines();
        for (i, a) in before.lines().enumerate() {
            let Some(b) = new.next() else { return false };
            if a == b {
                continue;
            }
            let n = i + 1;
            if n >= next.ended {
                return false;
            }
            let (Some(old), Some(now)) = (self.text.get(&n), next.text.get(&n)) else {
                return false;
            };
            if old.len() != now.len() {
                return false;
            }
            let (mut x, mut y) = (0, 0);
            for (p, q) in old.iter().zip(now) {
                let Some(left) = a.as_bytes().get(x..p.start) else {
                    return false;
                };
                if b.as_bytes().get(y..q.start) != Some(left) {
                    return false;
                }
                x = p.end;
                y = q.end;
            }
            if x > a.len() || y > b.len() || a.as_bytes()[x..] != b.as_bytes()[y..] {
                return false;
            }
        }
        new.next().is_none()
    }
}

#[test]
fn a_late_edit_can_keep_its_neighbor_and_skip_an_expensive_tail() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("spans");
    fs::write(&path, "T 1 0 4\nB 800 8 2\nB 810 9 3\nB 900 10 4\nE 1000\n")?;
    let flow = Flow::read(&path);
    let (through, state, _) = flow.point(7, "Text", "Word").unwrap();
    assert_eq!((through, state), (8, "9 3"));
    assert!(flow.point(7, "Text", "Two\nlines").is_none());
    Ok(())
}

#[test]
fn equal_page_totals_cannot_hide_a_late_assignment() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("spans");
    fs::write(
        &path,
        "T 1 0 6\nT 1 18 23\nM 1 79 105 1000\nB 25 1 2 0\nB 85 2 5 0\nE 100\n",
    )?;
    let old = Flow::read(&path);
    fs::write(&path, "T 1 0 8\nT 1 20 25\nP 2\n")?;
    let new = Flow::read(&path);
    let body = r"First \def\pick{0}last.";
    let good = r"Changed \def\pick{0}also.";
    let bad = r"Changed \def\pick{1}also.";
    assert_eq!(old.point(0, body, good).unwrap().2, "1\nM 1 79 105 1000\n");
    assert!(old.point(1, body, good).is_none());
    assert!(old.same_program(body, good, &new));
    assert!(!old.same_program(body, bad, &new));
    assert!(!old.same_program(&format!("{body}\nA"), &format!("{good}\nB"), &new));
    assert!(!old.same_program(body, good, &Flow::default()));
    Ok(())
}
