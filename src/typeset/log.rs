use std::{
    fs,
    path::{Path, PathBuf},
};

pub(super) const LABEL_RERUN: &str =
    "LaTeX Warning: Label(s) may have changed. Rerun to get cross-references right.";

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    Error,
    Warning,
    Info,
}

#[derive(Clone)]
pub struct Entry {
    pub level: Level,
    pub message: String,
    pub location: Option<(PathBuf, usize)>,
}

#[derive(Clone, Default)]
pub struct CompileLog {
    pub raw: String,
    pub duplicate_targets: usize,
    pub entries: Vec<Entry>,
}

fn classify(line: &str) -> Option<Level> {
    let location = line.split_once(": ").is_some_and(|(prefix, _)| {
        prefix
            .rsplit_once(':')
            .is_some_and(|(_, n)| n.parse::<usize>().is_ok())
    });
    if line.contains("Warning:")
        || line.contains("warning:")
        || line.starts_with("Missing character:")
        || line.contains(" warning ")
    {
        Some(Level::Warning)
    } else if line.starts_with("Overfull ") || line.starts_with("Underfull ") {
        Some(Level::Info)
    } else if line.starts_with('!') || location || line.contains(" Error:") {
        Some(Level::Error)
    } else {
        None
    }
}

fn location(
    message: &str,
    current: Option<&PathBuf>,
    inputs: &crate::project::Inputs,
) -> Option<(PathBuf, usize)> {
    let number = |text: &str| {
        text.trim_start()
            .split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse::<usize>()
            .ok()
            .filter(|n| *n > 0)
    };
    if let Some((prefix, _)) = message.split_once(": ")
        && let Some((file, n)) = prefix.rsplit_once(':')
        && let Ok(n) = n.parse::<usize>()
    {
        let file = Path::new(file.trim_start_matches("./"));
        return inputs
            .texts
            .get_key_value(file)
            .map(|(p, _)| (p.clone(), n));
    }
    let joined = message.replace('\n', "");
    let n = message
        .lines()
        .find_map(|s| s.strip_prefix("l.").and_then(number))
        .or_else(|| {
            ["lines ", "line "]
                .iter()
                .find_map(|s| joined.rsplit_once(s).and_then(|(_, v)| number(v)))
        })?;
    Some((current?.clone(), n))
}

// Parentheses in TeX's transcript delimit nested inputs. Resolve only paths
// from the project snapshot; never open a path supplied by a log message.
fn track_files(line: &str, stack: &mut Vec<Option<PathBuf>>, inputs: &crate::project::Inputs) {
    for (at, c) in line.match_indices(['(', ')']) {
        if c == ")" {
            stack.pop();
            continue;
        }
        let name = line[at + 1..]
            .split(['(', ')'])
            .next()
            .unwrap()
            .trim_start_matches('"');
        let name = name.strip_prefix("./").unwrap_or(name);
        let candidate = name
            .find(".tex")
            .map(|i| &name[..i + 4])
            .unwrap_or_else(|| name.split_whitespace().next().unwrap_or(""));
        let file = inputs
            .texts
            .get_key_value(Path::new(candidate.trim_end_matches('"')))
            .map(|(p, _)| p.clone());
        stack.push(file);
    }
}

impl CompileLog {
    pub(crate) fn suggested_engine(&self) -> Option<&'static str> {
        let error = &self
            .entries
            .iter()
            .find(|e| e.level == Level::Error)?
            .message;
        if self.raw.starts_with("This is pdfTeX") {
            // TeX wraps diagnostics at a fixed column, sometimes through a
            // package name. Stay inside the first error, before any blank.
            let start = self.raw.find(error.lines().next()?)?;
            let joined: String = self.raw[start..]
                .lines()
                .take(8)
                .take_while(|line| !line.is_empty())
                .collect();
            return ((joined.contains("fontspec Error:")
                && joined.contains("requires either XeTeX or"))
                || (joined.contains("babel Error:")
                    && joined.contains("only in LuaLaTeX and XeLaTeX")))
            .then_some("XeLaTeX");
        }
        // A legacy class may request a fractional optical size as a
        // filename. Lua's font loader treats the decimal as an extension.
        if self.raw.starts_with("This is LuaHBTeX")
            && self.raw.contains("fontloader-basics-gen.lua:")
            && self.raw.contains("to 'find_file' (invalid option")
        {
            return Some("pdfLaTeX");
        }
        if (self.raw.starts_with("This is LuaHBTeX") || self.raw.starts_with("This is XeTeX"))
            && error.contains("Undefined control sequence.")
            && error.lines().skip(1).take(2).any(|line| {
                [
                    r"\pdfpagewidth",
                    r"\pdfpageheight",
                    r"\pdfminorversion",
                    r"\pdfoutput",
                ]
                .iter()
                .any(|cmd| line.trim_end().ends_with(cmd))
            })
        {
            return Some("pdfLaTeX");
        }
        None
    }

    pub(crate) fn missing_eps(
        &self,
        inputs: &crate::project::Inputs,
    ) -> Option<std::path::PathBuf> {
        let message = &self
            .entries
            .iter()
            .find(|e| e.level == Level::Error)?
            .message;
        let joined = message.replace('\n', "");
        let (_, file) = joined.split_once("Error: File `")?;
        let (stem, _) = file.split_once("-eps-converted-to.pdf' not found")?;
        let name = stem.strip_prefix("./").unwrap_or(stem);
        let name = name.replace('/', std::path::MAIN_SEPARATOR_STR);
        let wanted = std::path::PathBuf::from(format!("{name}.eps"));
        let dest = std::path::PathBuf::from(format!("{name}-eps-converted-to.pdf"));
        if inputs
            .paths()
            .any(|p| p.as_os_str().eq_ignore_ascii_case(dest.as_os_str()))
        {
            return None;
        }
        let mut candidates = inputs.paths().filter(|p| {
            p.as_os_str().eq_ignore_ascii_case(wanted.as_os_str()) && inputs.has_asset(p)
        });
        let file = candidates.next()?;
        candidates.next().is_none().then(|| file.clone())
    }

    pub fn read(path: &Path, inputs: &crate::project::Inputs) -> Self {
        let Ok(bytes) = fs::read(path) else {
            return Self::default();
        };
        let raw = String::from_utf8(bytes)
            .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
        let mut stack = Vec::new();
        let mut duplicate_targets = 0;
        let has_eps = inputs
            .paths()
            .any(|p| p.extension().is_some_and(|s| s.eq_ignore_ascii_case("eps")));
        let mut entries: Vec<Entry> = Vec::new();
        let mut lines = raw.lines().peekable();
        while let Some(line) = lines.next() {
            if line.starts_with("pdfTeX warning")
                && line.contains("destination with the same identifier")
            {
                duplicate_targets += 1;
                continue;
            }
            if !has_eps
                && line.starts_with("Package epstopdf Warning: Shell escape feature is not enabled")
            {
                continue;
            }
            let Some(level) = classify(line) else {
                track_files(line, &mut stack, inputs);
                continue;
            };
            if line.contains("Fatal error occurred")
                && entries.iter().any(|entry| entry.level == Level::Error)
            {
                continue;
            }
            let mut message = line.to_owned();
            // TeX wraps long messages and prefixes package continuations with (name).
            let mut wrapped =
                line.len() >= 79 || line.starts_with("Overfull ") || line.starts_with("Underfull ");
            for _ in 0..8 {
                let Some(&next) = lines.peek() else { break };
                if next.is_empty()
                    || next.starts_with(')')
                    || next.starts_with("(./")
                    || classify(next).is_some()
                {
                    break;
                }
                let continuation = next.starts_with('(') && next.contains(") ");
                if level != Level::Error && !wrapped && !continuation && !next.starts_with(' ') {
                    break;
                }
                message.push('\n');
                message.push_str(next);
                lines.next();
                wrapped = next.len() >= 79;
            }
            let location = location(&message, stack.iter().rev().flatten().next(), inputs);
            entries.push(Entry {
                level,
                message,
                location,
            });
        }
        entries.sort_by_key(|entry| entry.level);
        Self {
            raw,
            entries,
            duplicate_targets,
        }
    }
}

#[test]
fn diagnostics_retain_project_locations_and_raw_output() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let main = Path::new("main.tex");
    fs::write(tmp.path().join(main), "")?;
    fs::write(tmp.path().join("chapter.tex"), "")?;
    let inputs = crate::project::Inputs::read(tmp.path(), main)?;
    let path = tmp.path().join("test.log");
    let raw = r"(./main.tex
LaTeX Font Info: normal
(./chapter.tex
Overfull \hbox (2.1pt too wide) in paragraph at lines 60--61
[]\OT1

)
LaTeX Warning: Reference undefined on input line 12.

./chapter.tex:18: Undefined control sequence.
l.18 \missing

Output written on main.pdf";
    fs::write(&path, raw)?;
    let log = CompileLog::read(&path, &inputs);
    assert_eq!(log.raw, raw);
    assert_eq!(log.entries.len(), 3);
    for (entry, (file, line)) in
        log.entries
            .iter()
            .zip([("chapter.tex", 18), ("main.tex", 12), ("chapter.tex", 60)])
    {
        assert_eq!(entry.location, Some((file.into(), line)));
    }
    Ok(())
}
