//! Recover literal paragraph settings from the edition that supplied the pixels.
use crate::{project::Inputs, tex};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Weak},
};

// Restore the probe's diagnostic threshold after LaTeX sets its own default.
const LOOSE: &str = r"\sloppy\hfuzz=0pt\relax ";
const TIGHT: &str = r"\fussy\hfuzz=0pt\relax ";

pub(in crate::typeset::live) fn display_edge(line: &str) -> bool {
    line.strip_prefix(r"\begin{")
        .or_else(|| line.strip_prefix(r"\end{"))
        .and_then(|s| s.strip_suffix('}'))
        .is_some_and(|s| {
            matches!(
                s.trim_end_matches('*'),
                "align" | "equation" | "gather" | "multline" | "displaymath"
            )
        })
}

// An inline start with prose on the same line is not a safe cut.
pub(in crate::typeset::live) fn minipage_edge(line: &str) -> bool {
    if line == r"\end{minipage}" {
        return true;
    }
    let line = line.strip_prefix(r"\noindent").unwrap_or(line).trim_start();
    let Some(mut rest) = line.strip_prefix(r"\begin{minipage}") else {
        return false;
    };
    for _ in 0..3 {
        let Some((_, tail)) = tex::tex_group(rest, true) else {
            break;
        };
        rest = tail;
    }
    tex::tex_group(rest, false).is_some_and(|(width, tail)| {
        !width.trim().is_empty() && matches!(tail.trim(), "" | r"\sloppy" | r"\fussy")
    })
}

fn declaration(text: &str) -> bool {
    [r"\sloppy", r"\fussy", r"\tolerance", r"\emergencystretch"]
        .iter()
        .any(|s| text.contains(s))
}

fn relevant(text: &str) -> bool {
    text.contains("{minipage}")
        || text.contains("{sloppypar}")
        || text.contains(r"\parbox")
        || declaration(text)
}

// Repeated keystrokes share one source snapshot and paragraph. Cache both
// decisions, including a refusal, without keeping the old project alive.
#[derive(Default)]
pub(super) struct Settings {
    source: Weak<Inputs>,
    file: PathBuf,
    offset: usize,
    mode: Option<&'static str>,
}

impl Settings {
    pub(super) fn resolve(
        &mut self,
        proof: &super::Proof,
        main: &Path,
        file: &Path,
    ) -> Option<&'static str> {
        let source = Arc::downgrade(&proof.inputs);
        if !self.source.ptr_eq(&source) || self.offset != proof.offset || self.file != file {
            self.source = source;
            self.file = file.to_owned();
            self.offset = proof.offset;
            self.mode = setup(&proof.inputs, main, file, proof.offset);
        }
        self.mode
    }
}

fn setup(inputs: &Inputs, main: &Path, file: &Path, offset: usize) -> Option<&'static str> {
    let prefix = inputs.texts.get(file)?.get(..offset)?;
    let mut mode = "";
    // A separate input can change the mode even after it returns.
    if inputs.texts.iter().any(|(path, text)| {
        path != file
            && path != main
            && crate::project::is_tex(path)
            && (declaration(text)
                || (text.contains(r"\input") || text.contains(r"\include{")) && relevant(text))
    }) {
        return None;
    }
    if file != main {
        let parent = inputs.texts.get(main)?;
        if relevant(parent) {
            mode = scan(parent, mode, Some(file))?;
        }
    }
    if relevant(prefix) {
        mode = scan(prefix, mode, None)?;
    }
    Some(mode)
}

// For a separate input, require one direct literal caller. Do not expand user macros.
fn scan(text: &str, mut mode: &'static str, child: Option<&Path>) -> Option<&'static str> {
    let mut caller = None;
    let mut stack = Vec::new();
    let mut comment = false;
    // Unrelated declarations in a preamble need not disable a literal body.
    let text = match text.find(r"\begin{document}") {
        Some(i) if !relevant(&text[..i]) => &text[i..],
        _ => text,
    };
    for (i, token, _) in tex::tokens(text) {
        if comment {
            comment = token != "\n";
            continue;
        }
        match token {
            "%" => comment = true,
            "{" => stack.push(mode),
            "}" => mode = stack.pop()?,
            "\\" => {
                let rest = &text[i + 1..];
                let command = rest.split(|c: char| !c.is_ascii_alphabetic()).next()?;
                let argument =
                    || tex::tex_group(&rest[command.len()..], false).map(|(s, _)| s.trim());
                match command {
                    "begin" | "begingroup" => {
                        stack.push(mode);
                        if command == "begin" {
                            match argument()? {
                                "minipage" | "sloppypar" => mode = LOOSE,
                                "verbatim" | "verbatim*" | "lstlisting" | "minted" | "comment" => {
                                    return None;
                                }
                                _ => {}
                            }
                        }
                    }
                    "end" | "endgroup" => mode = stack.pop()?,
                    "sloppy" | "sloppypar" => mode = LOOSE,
                    "fussy" => mode = TIGHT,
                    // A skipped branch or a macro definition is not a declaration.
                    cmd if cmd.starts_with("if") => return None,
                    "def" | "gdef" | "edef" | "xdef" | "let" | "newcommand" | "renewcommand"
                    | "newenvironment" | "renewenvironment" | "parbox" | "tolerance"
                    | "emergencystretch" | "catcode" | "verb" => return None,
                    "input" | "include" if child.is_some() => {
                        let path = Path::new(argument()?);
                        if (Some(path) == child
                            || (path.extension().is_none()
                                && child == Some(&path.with_extension("tex"))))
                            && caller.replace(mode).is_some()
                        {
                            return None;
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    if child.is_some() { caller } else { Some(mode) }
}
