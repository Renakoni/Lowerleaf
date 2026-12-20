//! Effective LuaHBTeX paragraph settings indexed by the shipped SyncTeX box.
//! The worker accepts fixed instructions, numeric dimensions and literal
//! OpenType names only. Never copy source declarations or cached TeX code.
use std::{collections::HashMap, fmt::Write, fs, path::Path};

pub(in crate::typeset) struct Paragraph {
    pub start: usize,
    pub setup: String,
    pub body: Option<String>,
}

fn glue_part(size: i32, order: i32) -> Option<String> {
    if order == 0 {
        return Some(format!("{size}sp"));
    }
    // LuaTeX has an additional infinite order below fil.
    let unit = match order {
        1 => "fi",
        2 => "fil",
        3 => "fill",
        4 => "filll",
        _ => return None,
    };
    Some(format!("{}{unit}", size as f64 / 65536.))
}

fn record(line: &str) -> Option<((usize, usize), Paragraph)> {
    let mut parts = line.split('\t');
    let mut values = parts.next()?.split_whitespace();
    let tag = values.next()?.parse().ok()?;
    let end = values.next()?.parse().ok()?;
    let start = values.next()?.parse().ok()?;
    let mut value = || values.next()?.parse::<i32>().ok();
    let (em, leading, par) = (value()?, value()?, value()?);
    let (pre, tolerance, emergency) = (value()?, value()?, value()?);
    if em <= 0 || leading <= 0 || end <= start {
        return None;
    }
    let mut setup = format!(
        r"\baselineskip={leading}sp\parskip={par}sp\pretolerance={pre}\tolerance={tolerance}\emergencystretch={emergency}sp\relax "
    );
    let mut ordinary = emergency == 0;
    for skip in ["leftskip", "rightskip", "spaceskip", "xspaceskip"] {
        let data = parts.next()?;
        if data == "0 0 0 0 0" {
            continue;
        }
        ordinary = false;
        let mut it = data.split_whitespace().map(|n| n.parse::<i32>().ok());
        let width = it.next()??;
        let stretch = glue_part(it.next()??, it.next()??)?;
        let shrink = glue_part(it.next()??, it.next()??)?;
        write!(
            setup,
            r"\{skip}={width}sp plus {stretch} minus {shrink}\relax "
        )
        .ok()?;
    }
    let font = parts.next()?;
    let name = font.trim_matches('"');
    if !(name.starts_with('[') || name.starts_with("name:"))
        || name.contains("..")
        || !name
            .chars()
            .all(|c| c.is_alphanumeric() || "[]=:; +-,.".contains(c))
    {
        return None;
    }
    write!(setup, r"\LLface{{{em}}}{{{name}}}").ok()?;
    let body = ordinary.then(|| format!("{leading} {em} {font}"));
    Some(((tag, end), Paragraph { start, setup, body }))
}

pub(super) fn read(pdf: &Path, driver: &str) -> HashMap<(usize, usize), Paragraph> {
    if driver != "-lualatex" {
        return HashMap::new();
    }
    fs::read_to_string(pdf.with_file_name(".ll-context"))
        .unwrap_or_default()
        .lines()
        .filter_map(record)
        .collect()
}

#[test]
fn paragraph_state_is_data() {
    let row = "5 9 7 655360 786432 0 100 200 0\t0 0 0 0 0\t0 65536 2 0 0\t0 0 0 0 0\t0 0 0 0 0\t";
    let (key, p) = record(&format!("{row}[lmroman10-italic]:+tlig;")).unwrap();
    assert_eq!((key, p.start), ((5, 9), 7));
    assert_eq!(p.body, None);
    assert!(p.setup.contains(r"\rightskip=0sp plus 1fil"));
    assert!(
        p.setup
            .ends_with(r"\LLface{655360}{[lmroman10-italic]:+tlig;}")
    );
    for name in [
        r"name:Font}\input{file}",
        "name:^^5c",
        "name:./font",
        "[C:/font.otf]",
    ] {
        assert!(record(&format!("{row}{name}")).is_none());
    }
}
