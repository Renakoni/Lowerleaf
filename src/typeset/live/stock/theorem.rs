//! Recreate the numbered heading in the same paragraph as the statement.
//! Never execute a theorem environment or expand a project declaration.
use super::{Edition, package};

#[derive(Default)]
pub(in crate::typeset::live) struct Headers(Vec<(String, String, bool)>);

fn name(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphabetic())
}

fn counter(s: &str) -> Option<(&str, &str)> {
    let (n, rest) = s.strip_prefix('[')?.split_once(']')?;
    name(n).then_some((n, rest))
}

impl Headers {
    pub(super) fn read(source: &str) -> Self {
        let Some((pre, _)) = source.split_once(r"\begin{document}") else {
            return Self::default();
        };
        if [
            r"\swapnumbers",
            r"\newtheoremstyle",
            r"\renewenvironment",
            r"\theoremstyle{remark}",
            r"\thm@",
        ]
        .iter()
        .any(|p| source.contains(p))
        {
            return Self::default();
        }
        let mut items = Vec::new();
        let mut plain = true;
        let mut enabled = false;
        for line in pre.lines() {
            let s = line.split('%').next().unwrap_or_default().trim();
            if let Some(("", names)) = s.strip_prefix(r"\usepackage").and_then(package) {
                enabled |= names.split(',').any(|n| n.trim() == "amsthm");
            } else if s.starts_with(r"\theoremstyle") {
                match s {
                    r"\theoremstyle{plain}" => plain = true,
                    r"\theoremstyle{definition}" => plain = false,
                    _ => return Self::default(),
                }
            } else if enabled
                && let Some((env, tail)) = s
                    .strip_prefix(r"\newtheorem{")
                    .and_then(|t| t.split_once('}'))
            {
                let shared = counter(tail);
                let rest = shared.map_or(tail, |p| p.1);
                if let Some((title, after)) = rest.strip_prefix('{').and_then(|t| t.split_once('}'))
                    && name(env)
                    && name(title)
                    && (after.is_empty()
                        || shared.is_none() && counter(after).is_some_and(|p| p.1.is_empty()))
                {
                    items.push((env.to_owned(), title.to_owned(), plain));
                }
            }
        }
        Self(items)
    }

    pub(in crate::typeset::live) fn prefix(
        &self,
        doc: &Edition,
        left: &str,
        right: &str,
    ) -> Option<String> {
        if self.0.is_empty() {
            return None;
        }
        let line = left.lines().next_back()?.trim();
        let (env, rest) = line.strip_prefix(r"\begin{")?.split_once('}')?;
        let mut declared = self.0.iter().filter(|(key, ..)| key == env);
        let (_, title, plain) = declared.next()?;
        if declared.next().is_some() || right.lines().nth(1)?.trim() != format!(r"\end{{{env}}}") {
            return None;
        }
        let (note, rest) = match rest.trim_start().strip_prefix('[') {
            Some(t) => t.split_once(']')?,
            None => ("", rest),
        };
        if !note
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" ,.-".contains(&b))
        {
            return None;
        }
        let key = rest.trim().strip_prefix(r"\label{")?.strip_suffix('}')?;
        let n = doc.theorem_number(key)?;
        let cmd = if *plain { "LLPlain" } else { "LLDefinition" };
        Some(format!(r"\{cmd}{{{title} {n}}}{{{note}}}"))
    }
}
