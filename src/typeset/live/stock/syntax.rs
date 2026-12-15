//! Complete input language of the private worker. No project macros.
use std::borrow::Cow;

#[derive(Clone, Copy, Default)]
pub(in crate::typeset::live) struct Alphabet {
    pub unicode_math: bool,
    pub caps: bool,
    pub blackboard: bool,
}

fn italic(c: char) -> char {
    match c {
        'h' => 'ℎ',
        'A'..='Z' => char::from_u32(0x1d434 + c as u32 - 'A' as u32).unwrap(),
        'a'..='z' => char::from_u32(0x1d44e + c as u32 - 'a' as u32).unwrap(),
        _ => c,
    }
}

fn double_struck(c: char) -> Option<char> {
    "𝔸𝔹ℂ𝔻𝔼𝔽𝔾ℍ𝕀𝕁𝕂𝕃𝕄ℕ𝕆ℙℚℝ𝕊𝕋𝕌𝕍𝕎𝕏𝕐ℤ"
        .chars()
        .nth((c as usize).checked_sub('A' as usize)?)
}

// The order follows the OML letters in LaTeX's fontmath.ltx, starting at 0B.
// The last two columns are what pdftotext reads from classic and Unicode math.
const LETTERS: &[(&str, char, char)] = &[
    ("alpha", 'α', '𝛼'),
    ("beta", 'β', '𝛽'),
    ("gamma", 'γ', '𝛾'),
    ("delta", 'δ', '𝛿'),
    ("epsilon", 'ϵ', '𝜖'),
    ("zeta", 'ζ', '𝜁'),
    ("eta", 'η', '𝜂'),
    ("theta", 'θ', '𝜃'),
    ("iota", 'ι', '𝜄'),
    ("kappa", 'κ', '𝜅'),
    ("lambda", 'λ', '𝜆'),
    ("mu", 'µ', '𝜇'),
    ("nu", 'ν', '𝜈'),
    ("xi", 'ξ', '𝜉'),
    ("pi", 'π', '𝜋'),
    ("rho", 'ρ', '𝜌'),
    ("sigma", 'σ', '𝜎'),
    ("tau", 'τ', '𝜏'),
    ("upsilon", 'υ', '𝜐'),
    ("phi", 'ϕ', '𝜙'),
    ("chi", 'χ', '𝜒'),
    ("psi", 'ψ', '𝜓'),
    ("omega", 'ω', '𝜔'),
];
#[derive(PartialEq)]
enum Level {
    Outer,
    Part,
    Script,
}

fn group(input: &str) -> Option<(&str, &str)> {
    let rest = input.trim_start().strip_prefix('{')?;
    let mut depth = 0;
    for (i, b) in rest.bytes().enumerate() {
        match b {
            b'{' => depth += 1,
            b'}' if depth == 0 => return Some((&rest[..i], &rest[i + 1..])),
            b'}' => depth -= 1,
            _ => {}
        }
    }
    None
}

impl Alphabet {
    fn symbol(self, name: &str) -> Option<char> {
        if let Some(&(_, plain, math)) = LETTERS.iter().find(|s| s.0 == name) {
            return Some(if self.unicode_math { math } else { plain });
        }
        Some(match name {
            "partial" => {
                if self.unicode_math {
                    '𝜕'
                } else {
                    '∂'
                }
            }
            "cdot" => {
                if self.unicode_math {
                    '⋅'
                } else {
                    '·'
                }
            }
            "le" | "leq" => '≤',
            "ge" | "geq" => '≥',
            "rightarrow" | "to" => '→',
            "times" => '×',
            "pm" => '±',
            "approx" => '≈',
            "infty" => '∞',
            "in" => '∈',
            "sum" => '∑',
            "prod" => '∏',
            "int" => '∫',
            _ => return None,
        })
    }

    // The only nesting is formula -> fraction part or radical -> script.
    // Never pass TeX's ^^ character substitution through.
    fn formula(self, text: &str, level: Level, output: &mut String) -> Option<()> {
        let script = level == Level::Script;
        let mut rest = text.trim();
        let mut can_script = false;
        let mut previous_script = None;
        while !rest.is_empty() {
            let c = rest.chars().next()?;
            rest = rest.get(1..)?;
            if c == '\\' {
                if let Some(tail) = rest.strip_prefix(',') {
                    rest = tail.trim_start();
                    continue;
                }
                let n = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
                let (cmd, tail) = rest.split_at(n);
                rest = tail;
                match cmd {
                    "frac" | "sqrt" if level == Level::Outer => {
                        if cmd == "sqrt" {
                            output.push('√');
                        }
                        for _ in 0..if cmd == "sqrt" { 1 } else { 2 } {
                            let (body, tail) = group(rest)?;
                            self.formula(body, Level::Part, output)?;
                            rest = tail;
                        }
                    }
                    "lim" | "log" | "ln" | "sin" | "cos" | "tan" if !script => output.push_str(cmd),
                    "mathbf" | "mathbb" if !script => {
                        let (body, tail) = rest.strip_prefix('{')?.split_once('}')?;
                        if body.is_empty() || !body.bytes().all(|b| b.is_ascii_alphabetic()) {
                            return None;
                        }
                        for ch in body.chars() {
                            if cmd == "mathbb" {
                                if !self.blackboard {
                                    return None;
                                }
                                let bb = double_struck(ch)?;
                                output.push(if self.unicode_math { bb } else { ch });
                            } else {
                                output.push(ch);
                            }
                        }
                        rest = tail;
                    }
                    _ => output.push(self.symbol(cmd)?),
                }
                can_script = true;
                previous_script = None;
            } else if matches!(c, '^' | '_') && can_script && !script && previous_script != Some(c)
            {
                let next = rest.trim_start();
                let (body, tail) = if let Some(group) = next.strip_prefix('{') {
                    group.split_once('}')?
                } else {
                    (next.get(..1)?, next.get(1..)?)
                };
                self.formula(body, Level::Script, output)?;
                rest = tail;
                can_script = previous_script.is_none();
                previous_script = Some(c);
            } else if c.is_ascii_alphanumeric() || "()+.=-/".contains(c) {
                output.push(if c == '-' {
                    '−'
                } else if self.unicode_math {
                    italic(c)
                } else {
                    c
                });
                can_script = c.is_ascii_alphanumeric() || c == ')';
                previous_script = None;
            } else {
                return None;
            }
            rest = rest.trim_start();
        }
        (!text.trim().is_empty()).then_some(())
    }

    // Only plain alignments and fully validated cells. Column templates,
    // rules, row spacing commands and nested environments are not replayed.
    pub(in crate::typeset::live) fn tabular(self, text: &str) -> Option<&str> {
        let (cols, cells) = text
            .trim()
            .strip_prefix(r"\begin{tabular}{")?
            .strip_suffix(r"\end{tabular}")?
            .split_once('}')?;
        if cols.is_empty() || !cols.bytes().all(|c| matches!(c, b'l' | b'c' | b'r')) {
            return None;
        }
        let body = cells.trim_end();
        for row in body.strip_suffix(r"\\").unwrap_or(body).split(r"\\") {
            if row.split('&').count() != cols.len() {
                return None;
            }
            for cell in row.split('&') {
                self.visible(cell)?;
            }
        }
        Some(cols)
    }

    pub(in crate::typeset::live) fn display_prefix(self, text: &str) -> Option<&str> {
        let (prefix, body) = text.trim().strip_suffix(r"\]")?.split_once(r"\[")?;
        self.visible(prefix)?;
        self.formula(body, Level::Outer, &mut String::new())?;
        Some(prefix)
    }

    pub(in crate::typeset::live) fn visible(self, mut text: &str) -> Option<Cow<'_, str>> {
        let plain = |s: &str| !s.contains(['\\', '{', '}', '$', '%', '&', '#', '_', '^']);
        // Match the printed punctuation. The worker receives the original
        // bytes, so TeX still decides about ligatures and line breaking.
        let typeset = |s: &str| {
            s.replace('~', " ")
                .replace("---", "—")
                .replace("--", "–")
                .replace("``", "“")
                .replace("''", "”")
                .replace('`', "‘")
                .replace('\'', "’")
        };
        if plain(text) {
            return Some(if text.contains(['~', '`', '\'']) || text.contains("--") {
                typeset(text).into()
            } else {
                text.into()
            });
        }
        let mut printed = String::new();
        while let Some(i) = text.find(['\\', '$']) {
            let (prefix, cmd) = text.split_at(i);
            if !plain(prefix) {
                return None;
            }
            printed.push_str(prefix);
            if let Some(run) = cmd.strip_prefix('$') {
                let (body, rest) = run.split_once('$')?;
                if rest.starts_with('$') {
                    return None;
                }
                self.formula(body, Level::Outer, &mut printed)?;
                text = rest;
            } else if let Some(c @ (b'%' | b'#' | b'&' | b'_' | b'$')) =
                cmd.as_bytes().get(1).copied()
            {
                printed.push(char::from(c));
                text = &cmd[2..];
            } else {
                let (style, rest) = cmd[1..].split_once('{')?;
                let (body, rest) = rest.split_once('}')?;
                if matches!(style, "LLFoot" | "LLSquare" | "LLNumber" | "LLCitation") {
                    let decimal = matches!(style, "LLNumber" | "LLCitation");
                    if body.is_empty()
                        || !body
                            .bytes()
                            .all(|b| b.is_ascii_digit() || decimal && b == b'.')
                    {
                        return None;
                    }
                    if matches!(style, "LLSquare" | "LLCitation") {
                        printed.push('[');
                        printed.push_str(body);
                        printed.push(']');
                    } else {
                        printed.push_str(body);
                    }
                    text = rest;
                    continue;
                }
                if matches!(style, "LLSection" | "LLSubsection" | "LLMinor") {
                    if !printed.is_empty() || !body.bytes().all(|b| b.is_ascii_digit() || b == b'.')
                    {
                        return None;
                    }
                    if !body.is_empty() {
                        printed.push_str(body);
                        printed.push(' ');
                    }
                    text = rest;
                    continue;
                }
                if matches!(style, "LLPlain" | "LLDefinition") {
                    let (note, tail) = rest.strip_prefix('{')?.split_once('}')?;
                    if !printed.is_empty() || !plain(body) || !plain(note) {
                        return None;
                    }
                    printed.push_str(body);
                    if !note.is_empty() {
                        printed.push_str(&format!(" ({note})"));
                    }
                    printed.push_str(". ");
                    text = tail;
                    continue;
                }
                if !matches!(style, "textbf" | "textit" | "emph" | "textsc")
                    || body.trim().is_empty()
                    || !plain(body)
                {
                    return None;
                }
                if self.caps && style == "textsc" {
                    printed.push_str(&body.to_ascii_uppercase());
                } else {
                    printed.push_str(body);
                }
                text = rest;
            }
        }
        if !plain(text) {
            return None;
        }
        printed.push_str(text);
        if printed.contains(['~', '`', '\'']) || printed.contains("--") {
            printed = typeset(&printed);
        }
        Some(printed.into())
    }
}
