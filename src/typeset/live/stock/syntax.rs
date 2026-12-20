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
pub(super) const LETTERS: &[(&str, char, char)] = &[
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

pub(super) fn token(s: &str) -> Option<(&str, &str)> {
    let n = s.strip_prefix('\\').map_or(0, |cmd| {
        cmd.bytes().take_while(u8::is_ascii_alphabetic).count()
    });
    s.split_at_checked(n + 1)
}

pub(super) fn group(input: &str) -> Option<(&str, &str)> {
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
                    token(next)?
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

    // The original ink matcher handles inline material. A newly inserted
    // display also needs its own line and the text on both sides.
    pub(in crate::typeset::live) fn paragraph(self, text: &str) -> Option<()> {
        if let Some((before, rest)) = text.split_once(r"\[") {
            let (body, after) = rest.split_once(r"\]")?;
            self.visible(before)?;
            self.formula(body, Level::Outer, &mut String::new())?;
            self.visible(after)?;
        } else {
            self.visible(text)?;
        }
        Some(())
    }

    // Keep the unchanged suffix out of an unfinished formula. Only
    // the private preview uses this completion, never the editor buffer.
    pub(in crate::typeset::live) fn typing_math(self, text: &str, cursor: usize) -> Option<String> {
        let (prefix, mut rest) = text.split_at_checked(cursor)?;
        let (open, close) = [("$", "$"), (r"\(", r"\)"), (r"\[", r"\]")]
            .into_iter()
            .max_by_key(|(open, _)| prefix.rfind(open))?;
        let (left, body) = prefix.rsplit_once(open)?;
        if left.ends_with(['$', '\\']) || body.contains(['\n', '\r', '%']) {
            return None;
        }
        let mut part = body.trim_end();
        if let Some((start, command)) = part.rsplit_once('\\')
            && command.bytes().all(|c| c.is_ascii_alphabetic())
            && self
                .formula(part, Level::Outer, &mut String::new())
                .is_none()
        {
            part = start;
        }
        let part = part
            .strip_suffix("{}")
            .unwrap_or(part)
            .trim_end_matches('{');
        let part = part.strip_suffix(['_', '^']).unwrap_or(part);
        let mut trial = String::from(left);
        if !part.is_empty() {
            trial.push_str(open);
            trial.push_str(part);
            let open = part
                .matches('{')
                .count()
                .checked_sub(part.matches('}').count())?;
            trial.extend(std::iter::repeat_n('}', open));
            // The editor may have paired the braces and the math delimiter.
            let tail = rest.trim_start_matches('}');
            if rest.len() - tail.len() == open && tail.starts_with(close) {
                rest = tail;
            }
            // A thin space lets TeX place the numerator and fraction bar
            // without showing a made-up denominator in the draft.
            if let Some((_, args)) = trial.rsplit_once(r"\frac")
                && group(args).is_some_and(|(_, tail)| tail.is_empty())
            {
                trial.push_str(r"{\,}");
            }
            trial.push_str(close);
        }
        trial.push_str(rest.strip_prefix(close).unwrap_or(rest));
        self.paragraph(&trial)?;
        Some(trial)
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
            } else if let Some(run) = cmd.strip_prefix(r"\(") {
                let (body, rest) = run.split_once(r"\)")?;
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

#[test]
fn show_the_numerator_before_the_denominator_is_typed() {
    let alphabet = Alphabet::default();
    let preview = |s: &str| {
        let (a, b) = s.split_once('|').unwrap();
        alphabet.typing_math(&format!("{a}{b} next $y$."), a.len())
    };
    for s in [
        r"Pass $x+\frac{a_i|",
        r"Pass $x+\frac{a_i}|",
        r"Pass $x+\frac{a_i}{|",
        r"Pass $x+\frac{a_i|}$",
        r"Pass $x+\frac{a_i}{}|$",
    ] {
        assert_eq!(
            preview(s).as_deref(),
            Some(r"Pass $x+\frac{a_i}{\,}$ next $y$."),
            "{s}"
        );
    }
    assert_eq!(
        preview(r"Pass \(\frac{x^{2|}}\)").as_deref(),
        Some(r"Pass \(\frac{x^{2}}{\,}\) next $y$.")
    );
    for s in [
        r"Pass $\frac{\input{foo}|}$",
        r"Pass $\frac{a|}}$",
        r"Pass $\frac{a}{b}|}$",
    ] {
        assert!(preview(s).is_none(), "{s}");
    }
}

#[test]
fn a_new_display_keeps_both_halves_of_the_paragraph() {
    let alphabet = Alphabet::default();
    for (before, after, expected) in [
        (r"Text \[x_", " next.", r"Text \[x\] next."),
        (
            r"Text \[x_i+\frac{a",
            r"}\] next.",
            r"Text \[x_i+\frac{a}{\,}\] next.",
        ),
        (
            r"Text \[x+\sqrt{y",
            " next $z$.",
            r"Text \[x+\sqrt{y}\] next $z$.",
        ),
        (r"Text \[", r"\] next.", "Text  next."),
    ] {
        assert_eq!(
            alphabet
                .typing_math(&format!("{before}{after}"), before.len())
                .as_deref(),
            Some(expected)
        );
    }
    for before in [r"Text \[\input{foo}", r"Text \[a^^41", r"Text \[x\]\[y"] {
        assert!(alphabet.typing_math(before, before.len()).is_none());
    }
}

#[test]
fn unbraced_scripts_consume_one_known_symbol() {
    let alphabet = Alphabet::default();
    for (a, b) in [
        (r"$x_\alpha+y$", r"$x_{\alpha}+y$"),
        (r"$e^\theta_i$", r"$e^{\theta}_i$"),
    ] {
        assert_eq!(alphabet.visible(a).unwrap(), alphabet.visible(b).unwrap());
    }
    for text in [
        r"$x_\alphaz$",
        r"$x_\input{file}$",
        r"$x^\frac{1}{2}$",
        r"$x_\$",
        r"$x^^41$",
    ] {
        assert!(alphabet.visible(text).is_none(), "{text}");
    }
}

#[test]
fn incomplete_math_does_not_swallow_the_text_after_the_edit() {
    let alphabet = Alphabet::default();
    let try_at = |prefix: &str| alphabet.typing_math(&format!("{prefix} next $y$."), prefix.len());
    assert_eq!(try_at("Pass $").as_deref(), Some("Pass  next $y$."));
    for s in [
        "Pass $x",
        "Pass $x_",
        "Pass $x^",
        "Pass $x_{",
        r"Pass $x\alp",
    ] {
        assert_eq!(try_at(s).as_deref(), Some("Pass $x$ next $y$."));
    }
    assert_eq!(
        try_at("Pass $x_{i").as_deref(),
        Some("Pass $x_{i}$ next $y$.")
    );
    assert_eq!(
        try_at(r"Pass $\alpha").as_deref(),
        Some(r"Pass $\alpha$ next $y$.")
    );
    assert_eq!(
        alphabet.typing_math("Pass $$ next", 6).as_deref(),
        Some("Pass  next")
    );
    assert_eq!(
        alphabet.typing_math("Pass $x_{}$ next", 10).as_deref(),
        Some("Pass $x$ next")
    );
    assert_eq!(
        alphabet.typing_math(r"Pass \(x_\) next", 9).as_deref(),
        Some(r"Pass \(x\) next")
    );
    assert_eq!(
        alphabet.visible(r"Pass \(x_i\)"),
        alphabet.visible("Pass $x_i$")
    );
    for s in [
        r"Pass \$",
        "Pass $$",
        "Pass $x\ntext",
        r"Pass $\input{test}",
        r"Pass $x^^",
    ] {
        assert!(try_at(s).is_none(), "{s}");
    }
}
