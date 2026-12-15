use std::{fs, path::Path};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    Error,
    Warning,
    Info,
}

pub struct Entry {
    pub level: Level,
    pub message: String,
}

#[derive(Default)]
pub struct CompileLog {
    pub raw: String,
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
    } else if line.starts_with("Overfull ")
        || line.starts_with("Underfull ")
        || line.contains(" Info:")
        || line.starts_with("Output written on ")
    {
        Some(Level::Info)
    } else if line.starts_with('!') || location || line.contains(" Error:") {
        Some(Level::Error)
    } else {
        None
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

    pub fn read(path: &Path) -> Self {
        let Ok(bytes) = fs::read(path) else {
            return Self::default();
        };
        let raw = String::from_utf8(bytes)
            .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
        let mut entries: Vec<Entry> = Vec::new();
        let mut lines = raw.lines().peekable();
        while let Some(line) = lines.next() {
            let Some(level) = classify(line) else {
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
                if next.is_empty() || classify(next).is_some() {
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
            entries.push(Entry { level, message });
        }
        entries.sort_by_key(|entry| entry.level);
        Self { raw, entries }
    }
}
