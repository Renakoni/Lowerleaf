//! Short formulas while the paragraph engine is starting. Use TeX's
//! own script positions, italic corrections, fraction clearances and radicals.
use super::{
    super::syntax::{LETTERS, group, token},
    BP, Bank, Word,
};

const BINARY: &[&str] = &["+", "-", r"\cdot", r"\times", r"\pm"];
const RELATIONS: &[&str] = &[
    "=",
    r"\le",
    r"\leq",
    r"\ge",
    r"\geq",
    r"\to",
    r"\rightarrow",
    r"\in",
    r"\approx",
];

pub(super) fn probes(words: &mut Vec<String>) {
    let latin = ('a'..='z')
        .chain('A'..='Z')
        .chain('0'..='9')
        .map(|c| c.to_string());
    let greek = LETTERS.iter().map(|(name, ..)| format!(r"\{name}"));
    for c in latin
        .chain(greek)
        .chain([r"\partial".into(), r"\infty".into()])
    {
        words.push(format!("${c}$"));
        words.push(format!("${c}_{c}$"));
        words.push(format!(r"$\scriptstyle {c}$"));
        for body in [format!(r"\frac{{{c}}}{{{c}}}"), format!(r"\sqrt{{{c}}}")] {
            words.push(format!("${body}$"));
            words.push(format!(r"$\displaystyle {body}$"));
        }
    }
    for body in BINARY.iter().chain(RELATIONS).chain(&["(", ")", ".", "/"]) {
        words.push(format!("${body}$"));
        words.push(format!(r"$\scriptstyle {body}$"));
    }
    words.extend(["$0+0$".into(), "$0=0$".into()]);
    for body in [r"\frac{0}{\,}", "1^1", "x_x^1", "x_f^g"] {
        words.push(format!("${body}$"));
        words.push(format!(r"$\displaystyle {body}$"));
    }
}

struct Math<'a> {
    bank: &'a Bank,
    display: bool,
}

impl Math<'_> {
    fn atom(&self, text: &str) -> Option<&Word> {
        if self.display
            && (text.contains('^') || text.starts_with(r"\frac") || text.starts_with(r"\sqrt"))
        {
            self.bank.map.get(&format!(r"$\displaystyle {text}$"))
        } else {
            self.bank.map.get(&format!("${text}$"))
        }
    }

    fn fraction(&self, top: &str, bottom: &str) -> Option<Word> {
        if !token(top)?.1.is_empty() || (bottom != r"\," && !token(bottom)?.1.is_empty()) {
            return None;
        }
        let pair = |c: &str| self.atom(&format!(r"\frac{{{c}}}{{{c}}}"));
        let num = pair(top)?;
        let mut result = num.clone();
        result.marks.truncate(1);
        if bottom == r"\," {
            result.depth = self.atom(r"\frac{0}{\,}")?.depth;
        } else {
            let den = pair(bottom)?;
            let mut lower = den.marks.get(1)?.clone();
            let shift = (den.width - num.width) as f32 * BP * 0.5;
            if shift > 0. {
                result.marks.first_mut()?.x += shift;
                result.width = den.width;
                result.rules.clone_from(&den.rules);
            } else {
                lower.x -= shift;
            }
            result.marks.push(lower);
            result.depth = den.depth;
        }
        Some(result)
    }

    fn script(&self, mut text: &str) -> Option<Word> {
        let mut row = Word::default();
        // TeX omits binary and relation skips in script style.
        while !text.is_empty() {
            let (c, rest) = token(text)?;
            let part = self.bank.map.get(&format!(r"$\scriptstyle {c}$"))?;
            row.add(part, 0., row.width);
            text = rest.trim_start();
        }
        (!row.marks.is_empty()).then_some(row)
    }

    fn scripts(&self, base: &str, sub: Option<&str>, sup: Option<&str>) -> Option<Word> {
        let mut result = self.atom(base)?.clone();
        if sub.is_none() && sup.is_none() {
            return Some(result);
        }
        let upper = self.atom("1^1")?;
        let space = upper.width - self.atom("1")?.width - self.script("1")?.width;
        let x_height = self.atom("x")?.height;
        let lower = if let Some(arg) = sub {
            Some(self.script(arg)?)
        } else {
            None
        };
        let mut down = self.atom("x_x")?.marks.get(1)?.y;
        if let Some(arg) = sup {
            let high = self.script(arg)?;
            let mut up = (-upper.marks.get(1)?.y).max((high.depth + x_height / 4) as f32 * BP);
            if let Some(low) = &lower {
                // A tall lower script can collide with a deep upper one.
                // Measure the normal baseline and the tight pair separately.
                let tight = self.atom("x_f^g")?;
                let limit = -tight.marks.get(1)?.y - self.script("g")?.depth as f32 * BP;
                let clearance =
                    limit + tight.marks.get(2)?.y - self.script("f")?.height as f32 * BP;
                let separation = clearance + (low.height + high.depth) as f32 * BP;
                down = self.atom("x_x^1")?.marks.get(2)?.y;
                if separation > down + up {
                    up = up.max(limit + high.depth as f32 * BP);
                    down = separation - up;
                }
            }
            result.add(&high, -up, result.width);
        }
        if let Some(low) = lower {
            // Only the upper script follows the italic correction.
            let x = self.atom(&format!("{base}_{base}"))?.marks.get(1)?.x;
            if sup.is_none() {
                down = down.max((low.height - 4 * x_height / 5) as f32 * BP);
            }
            result.add(&low, down, (x / BP).round() as i32);
        }
        result.width += space;
        Some(result)
    }

    fn next_atom<'a>(&self, s: &'a str) -> Option<(Word, &'a str)> {
        if let Some(rest) = s.strip_prefix(r"\frac") {
            let (a, tail) = group(rest)?;
            let (b, tail) = group(tail)?;
            return Some((self.fraction(a, b)?, tail));
        }
        if let Some(rest) = s.strip_prefix(r"\sqrt") {
            let (a, tail) = group(rest)?;
            return Some((self.atom(&format!(r"\sqrt{{{a}}}"))?.clone(), tail));
        }
        let (base, rest) = token(s)?;
        let mut body = rest.trim_start();
        let mut sub = None;
        let mut sup = None;
        while body.starts_with(['^', '_']) {
            let slot = if body.starts_with('^') {
                &mut sup
            } else {
                &mut sub
            };
            let next = body[1..].trim_start();
            let (arg, rest) = if next.starts_with('{') {
                group(next)?
            } else {
                token(next)?
            };
            if slot.replace(arg.trim()).is_some() {
                return None;
            }
            body = rest.trim_start();
        }
        Some((self.scripts(base, sub, sup)?, body))
    }

    fn append(&self, s: &str, out: &mut Vec<Word>) -> Option<()> {
        let start = out.len();
        let join = |words: &mut Vec<Word>, gap, penalty| {
            if words.len() > start {
                let last = words.last_mut().unwrap();
                last.gap = Some(gap);
                last.penalty = penalty;
            }
        };
        let mut runs = s.split('$');
        loop {
            let text = runs.next()?;
            if !text.is_empty() {
                join(out, [0.; 3], 10000);
                self.bank.push(text, out)?;
            }
            let Some(mut body) = runs.next() else { break };
            if body.trim().is_empty() {
                return None;
            }
            let mut right = [0.; 3];
            let mut penalty = 10000;
            let mut previous = None;
            body = body.trim_start();
            while !body.is_empty() {
                let (c, _) = token(body)?;
                let (w, rest) = self.next_atom(body)?;
                body = rest.trim_start();
                let binary = BINARY.contains(&c)
                    && previous.is_some_and(|p| {
                        p != "(" && !BINARY.contains(&p) && !RELATIONS.contains(&p)
                    })
                    && token(body).is_some_and(|(n, _)| n != ")" && !RELATIONS.contains(&n));
                let (gap, next) = if RELATIONS.contains(&c) || binary {
                    let op = if binary { "+" } else { "=" };
                    let width = (self.atom(&format!("0{op}0"))?.width
                        - self.atom(op)?.width
                        - 2 * self.atom("0")?.width) as f32
                        / 2.;
                    // LaTeX's medium and thick math skips and break penalties.
                    if binary {
                        ([width, width / 2., width], 700)
                    } else {
                        ([width, width, 0.], 500)
                    }
                } else {
                    ([0.; 3], 10000)
                };
                let left = if previous.is_none() || right[0] > 0. {
                    right
                } else {
                    gap
                };
                join(out, left, penalty);
                out.push(w);
                previous = Some(c);
                right = gap;
                penalty = next;
            }
        }
        Some(())
    }
}

impl Word {
    fn add(&mut self, part: &Self, dy: f32, x: i32) {
        part.put(x as f32 * BP, dy, 1., &mut self.marks, &mut self.rules);
        let y = (dy / BP).round() as i32;
        self.height = self.height.max(part.height - y);
        self.depth = self.depth.max(part.depth + y);
        self.width = self.width.max(x + part.width);
    }
}

impl Bank {
    pub(super) fn inline(&self, s: &str, out: &mut Vec<Word>) -> Option<()> {
        Math {
            bank: self,
            display: false,
        }
        .append(s, out)
    }

    pub(super) fn displayed(&self, body: &str) -> Option<Word> {
        let mut pieces = Vec::new();
        Math {
            bank: self,
            display: true,
        }
        .append(&format!("${body}$"), &mut pieces)?;
        let mut equation = Word::default();
        for word in pieces {
            equation.add(&word, 0., equation.width);
            equation.width += word.gap.unwrap_or_default()[0].round() as i32;
        }
        Some(equation)
    }
}
