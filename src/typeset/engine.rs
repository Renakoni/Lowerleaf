//! Engine selection is a hint to the existing driver, never a command line.
use crate::{
    project::{Inputs, draft},
    tex::tex_group,
};
use std::path::Path;

const PDF: &str = "pdfLaTeX";
const XE: &str = "XeLaTeX";
const LUA: &str = "LuaLaTeX";

fn name(value: &str) -> Option<&'static str> {
    [PDF, XE, LUA]
        .into_iter()
        .find(|s| value.eq_ignore_ascii_case(s))
}

// The settings dialog must replace exactly the same header that the
// compiler reads. Keep the original twelve-line window and UTF-8 BOM.
pub(crate) fn directive(source: &str) -> Option<(usize, &'static str)> {
    for (i, line) in source
        .trim_start_matches('\u{feff}')
        .lines()
        .take(12)
        .enumerate()
    {
        let Some(comment) = line.trim_start().strip_prefix('%') else {
            if line.trim_start().starts_with(r"\begin{") {
                break;
            }
            continue;
        };
        let Some((key, value)) = comment
            .trim_start()
            .strip_prefix('!')
            .and_then(|s| s.split_once('='))
        else {
            continue;
        };
        if matches!(
            key.to_ascii_lowercase().replace([' ', '\t'], "").as_str(),
            "texprogram" | "texengine" | "ts-program" | "texts-program"
        ) && let Some(value) = name(value.split('%').next()?.trim())
        {
            return Some((i, value));
        }
    }
    None
}

pub(crate) struct Selection {
    pub name: &'static str,
    pub reason: &'static str,
    pub suggestion: Option<&'static str>,
}

pub fn engine(source: &str) -> &'static str {
    let chosen = directive(source).map_or_else(|| infer(source, None, None).name, |p| p.1);
    flag(chosen)
}

fn flag(chosen: &str) -> &'static str {
    match chosen {
        PDF => "-pdf",
        XE => "-xelatex",
        _ => "-lualatex",
    }
}

pub(crate) fn project_selection(source: &str, main: &Path, metadata: Option<&str>) -> Selection {
    select(source, main, metadata, None)
}

fn select(source: &str, main: &Path, metadata: Option<&str>, inputs: Option<&Inputs>) -> Selection {
    let explicit = directive(source)
        .map(|(_, value)| (value, "由主文件开头的引擎指令指定。"))
        .or_else(|| {
            let (file, program) = draft::submission(metadata?)?;
            if file != main {
                return None;
            }
            Some((name(&program)?, "由 arXiv 工程的 00README.json 指定。"))
        });
    infer(source, explicit, inputs)
}

impl Inputs {
    pub(crate) fn manifest(&self) -> Option<&str> {
        self.texts.get(Path::new(draft::ARXIV)).map(String::as_str)
    }

    pub(crate) fn driver(&self, main: &Path) -> &'static str {
        let source = &self.texts[main];
        directive(source).map_or_else(|| flag(self.selection(main, source).name), |p| flag(p.1))
    }

    pub(crate) fn selection(&self, main: &Path, source: &str) -> Selection {
        select(source, main, self.manifest(), Some(self))
    }

    // Resolve only a literal preamble input in this snapshot. Never read
    // from disk or follow a user-supplied TeX search path on the UI thread.
    fn preamble_input(&self, arg: &str) -> Option<&str> {
        let name = arg.trim();
        let path = Path::new(name.strip_prefix("./").unwrap_or(name));
        let file = if path.extension().is_none() {
            self.texts.get(&path.with_extension("tex"))?
        } else if crate::project::is_tex(path) {
            self.texts.get(path)?
        } else {
            return None;
        };
        Some(file)
    }
}

// A local class can ask NFSS to form font names by appending the size.
// For a fractional script size that can send LuaTeX looking for "cmr6.5".
fn fractional_cmr(source: &str) -> bool {
    if !source.contains("gen*cmr") {
        return false;
    }
    let mut generated = false;
    let mut fractional = false;
    for line in source.lines().map(str::trim_start) {
        generated |= line.starts_with(r"\DeclareFontShape{OT1}{cmr}{m}{n}{<-10>gen*cmr");
        if let Some(sizes) = line.strip_prefix(r"\DeclareMathSizes{") {
            fractional |= sizes
                .split('}')
                .skip(2)
                .take(2)
                .filter_map(|s| s.strip_prefix('{')?.parse::<f32>().ok())
                .any(|pt| pt > 0. && pt < 10. && pt.fract() != 0.);
        }
        if generated && fractional {
            return true;
        }
    }
    false
}

fn infer(
    source: &str,
    explicit: Option<(&'static str, &'static str)>,
    inputs: Option<&Inputs>,
) -> Selection {
    let mut preference = None;
    let (mut xe, mut lua, mut modern, mut pdf) = (false, false, false, false);
    let (mut t1, mut ctex) = (false, false);
    let (mut acm, mut bm, mut fractional) = (false, false, false);
    let mut conditional = 0usize;
    let mut text = &source[..source.floor_char_boundary(source.len().min(128 * 1024))];
    // Only inspect top-level preamble declarations. Skip macro arguments,
    // conditionals and comments. Never infer a driver from quoted source.
    let mut resume = None;
    let mut remaining = 128 * 1024;
    loop {
        let Some(index) = text.find(['\\', '%', '{']) else {
            let Some(tail) = resume.take() else { break };
            text = tail;
            continue;
        };
        text = &text[index..];
        if text.starts_with('%') {
            text = text.split_once('\n').map_or("", |p| p.1);
            continue;
        }
        if text.starts_with('{') {
            let Some((_, rest)) = tex_group(text, false) else {
                break;
            };
            text = rest;
            continue;
        }
        text = &text[1..];
        let count = text.bytes().take_while(u8::is_ascii_alphabetic).count();
        if count == 0 {
            let mut symbol = text.chars();
            symbol.next();
            text = symbol.as_str();
            continue;
        }
        let cmd = &text[..count];
        text = &text[count..];
        if cmd == "newif" {
            text = text.trim_start().strip_prefix('\\').unwrap_or(text);
        } else if cmd.starts_with("if") {
            conditional += 1;
        } else if cmd == "fi" {
            conditional = conditional.saturating_sub(1);
        } else if conditional == 0 {
            match cmd {
                "begin" | "catcode" | "verb" => break,
                // Inspect direct includes only. Nested and cyclic inputs
                // cannot take us outside this preamble or exhaust the stack.
                "input" if resume.is_none() => {
                    if let Some((arg, tail)) = tex_group(text, false)
                        && let Some(child) = inputs.and_then(|i| i.preamble_input(arg))
                        && child.len() <= remaining
                    {
                        remaining -= child.len();
                        resume = Some(tail);
                        text = child;
                    }
                }
                "directlua" | "luaexec" => lua = true,
                "pdfoutput" | "pdfminorversion" | "pdfpagewidth" | "pdfpageheight"
                    if text.trim_start().starts_with('=') =>
                {
                    pdf = true
                }
                "XeTeXlinebreaklocale" | "XeTeXinterchartokenstate" => xe = true,
                "setmainfont" | "setsansfont" | "setmonofont" | "setmathfont" => modern = true,
                "usepackage" | "RequirePackage" | "documentclass" => {
                    let (options, tail) = tex_group(text, true).unwrap_or(("", text));
                    let Some((args, tail)) = tex_group(tail, false) else {
                        continue;
                    };
                    text = tail;
                    if cmd == "documentclass" {
                        // The standard elsarticle class selects T1 internally.
                        t1 |= args.trim() == "elsarticle";
                        acm |= args.trim() == "acmart";
                        fractional |= inputs
                            .and_then(|i| i.texts.get(Path::new(&format!("{}.cls", args.trim()))))
                            .is_some_and(|class| fractional_cmr(class));
                        ctex |= matches!(args.trim(), "ctexart" | "ctexbook" | "ctexrep");
                        preference = options.split(',').find_map(|opt| name(opt.trim()));
                        continue;
                    }
                    for package in args.split(',').map(str::trim) {
                        match package {
                            "xeCJK" | "xltxtra" => xe = true,
                            "luatexja" | "luatexja-fontspec" | "luatexja-preset" | "luacode" => {
                                lua = true
                            }
                            "fontspec" | "unicode-math" => modern = true,
                            "ctex" => ctex = true,
                            "bm" => bm = true,
                            "fontenc" => {
                                t1 = options
                                    .split(',')
                                    .next_back()
                                    .is_some_and(|s| s.trim() == "T1")
                            }
                            "graphicx" | "graphics" | "hyperref" | "xcolor" | "geometry" => {
                                for option in options.split(',').map(str::trim) {
                                    match option {
                                        "pdftex" => pdf = true,
                                        "xetex" => xe = true,
                                        "luatex" => lua = true,
                                        _ => {}
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let (auto, reason) = if (xe && lua) || (pdf && (modern || xe || lua)) {
        return Selection {
            name: explicit.map_or(LUA, |(name, _)| name),
            reason: "导言区的宏包或驱动要求不同的引擎，请检查后再排版。",
            suggestion: None,
        };
    } else if xe {
        (XE, "导言区使用了 XeTeX 专用功能。")
    } else if lua {
        (LUA, "导言区使用了 LuaTeX 专用功能。")
    } else if pdf {
        (PDF, "导言区使用了 pdfTeX 专用命令或驱动。")
    } else if modern {
        (
            preference.filter(|p| *p != PDF).unwrap_or(LUA),
            "字体设置支持 LuaLaTeX 和 XeLaTeX。",
        )
    } else if let Some(p) = preference {
        (p, "按文档类的引擎选项自动选择。")
    } else if acm && bm && !ctex {
        (
            PDF,
            "acmart 的 Unicode 数学字体与 bm 宏包可能冲突，优先选择 pdfLaTeX。",
        )
    } else if fractional && !ctex {
        (
            PDF,
            "文档类按小数字号生成传统数学字体名，优先选择 pdfLaTeX。",
        )
    } else if t1 && !ctex {
        // A Unicode engine with a legacy T1 text font can silently lose
        // punctuation. This is only a preference, never a hard constraint.
        (PDF, "按传统 T1 字体编码优先选择 pdfLaTeX。")
    } else {
        (LUA, "主文件未指定引擎，默认使用 LuaLaTeX。")
    };
    if let Some((value, origin)) = explicit {
        let incompatible = (xe && value != XE)
            || (lua && value != LUA)
            || (pdf && value != PDF)
            || (modern && value == PDF);
        return Selection {
            name: value,
            reason: if incompatible { reason } else { origin },
            suggestion: incompatible.then_some(auto),
        };
    }
    Selection {
        name: auto,
        reason,
        suggestion: None,
    }
}
