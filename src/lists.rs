use crate::writing::{self, Format};
use anyhow::{Context, Result, ensure};
use std::ops::Range;

struct List<'a> {
    name: &'a str,
    opening: Range<usize>,
    closing: Range<usize>,
    items: Vec<usize>,
    nested: bool,
    simple: bool,
}

// Only rewrite ordinary list delimiters on their own lines. Preserve item
// contents (including nested environments) as original source slices.
pub fn edit(
    source: &str,
    selection: Range<usize>,
    f: Format,
) -> Result<(Range<usize>, String, usize)> {
    let eol = if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut envs = Vec::<(&str, Option<usize>)>::new();
    let mut lists = Vec::<List>::new();
    let mut at = 0;
    let mut depth = 0usize;
    let mut math = false;
    let last_byte = selection
        .end
        .saturating_sub(usize::from(!selection.is_empty()));
    let mut owner = None;
    for line in source.split_inclusive('\n') {
        let start = at;
        at += line.len();
        let raw = line.trim_end_matches(['\r', '\n']);
        let selected = start <= last_byte
            && (selection.start < at
                || selection.start == at && at == source.len() && !line.ends_with('\n'));
        if selected {
            let current = envs.last().and_then(|(_, id)| *id);
            ensure!(
                depth == 0 && !math && (envs.is_empty() || current.is_some()),
                "请在普通正文或标准列表的条目中设置列表"
            );
            ensure!(
                *owner.get_or_insert(current) == current,
                "请选择同一层级的条目"
            );
        }
        if let Some(&(name @ ("verbatim" | "verbatim*" | "lstlisting" | "minted" | "comment"), _)) =
            envs.last()
        {
            if raw.trim() == format!(r"\end{{{name}}}") {
                envs.pop();
            }
            continue;
        }
        let mut skip = 0;
        for (offset, token, _) in writing::tokens(raw) {
            if offset < skip {
                continue;
            }
            match token {
                "%" => break,
                "{" => depth += 1,
                "}" => depth = depth.saturating_sub(1),
                "$" | "$$" => math = !math,
                r"\(" | r"\[" => math = true,
                r"\)" | r"\]" => math = false,
                "\\" => {
                    let tail = &raw[offset + 1..];
                    let n = tail.bytes().take_while(u8::is_ascii_alphabetic).count();
                    let (cmd, args) = tail.split_at(n);
                    if cmd == "verb" {
                        let args = args.strip_prefix('*').unwrap_or(args);
                        if let Some(c) = args.chars().next() {
                            skip = args[c.len_utf8()..].find(c).map_or(raw.len(), |i| {
                                raw.len() - args.len() + 2 * c.len_utf8() + i
                            });
                        }
                    } else if depth == 0
                        && matches!(cmd, "begin" | "end")
                        && let Some((name, rest)) = writing::tex_group(args, false)
                    {
                        ensure!(!selected, "请选中正文条目，不要跨越环境边界");
                        let standalone = raw[..offset].trim().is_empty() && rest.trim().is_empty();
                        if cmd == "begin" {
                            let id = if standalone && matches!(name, "itemize" | "enumerate") {
                                lists.push(List {
                                    name,
                                    opening: start..at,
                                    closing: 0..0,
                                    items: vec![],
                                    nested: envs.last().is_some_and(|(_, i)| i.is_some()),
                                    simple: true,
                                });
                                Some(lists.len() - 1)
                            } else {
                                None
                            };
                            envs.push((name, id));
                        } else if envs.last().is_some_and(|&(top, _)| top == name) {
                            if let Some((_, Some(id))) = envs.pop() {
                                lists[id].closing = start..start + raw.len();
                                lists[id].simple &= standalone;
                            }
                        }
                        skip = raw.len() - rest.len();
                    } else if cmd == "item" && depth == 0 {
                        if let Some(&(_, Some(id))) = envs.last() {
                            lists[id].simple &= raw[..offset].trim().is_empty();
                            lists[id].items.push(start);
                        } else {
                            ensure!(!selected, "请在标准列表内设置条目");
                        }
                    }
                }
                _ => {}
            }
        }
        ensure!(!selected || depth == 0 && !math, "请选中完整的正文行");
    }
    let wanted = match f {
        Format::Numbered => "enumerate",
        _ => "itemize",
    };
    if let Some(id) = owner.flatten() {
        let list = &lists[id];
        ensure!(
            list.simple && selection.end <= list.closing.end,
            "自定义或未闭合的列表请在源码中调整"
        );
        let first = list
            .items
            .partition_point(|&i| i <= selection.start)
            .saturating_sub(1);
        let last = list
            .items
            .partition_point(|&i| i <= last_byte)
            .saturating_sub(1);
        let start = *list.items.get(first).context("请将光标放在列表条目中")?;
        ensure!(
            selection.start >= start && last_byte < list.closing.start,
            "请选中条目正文"
        );
        let end = list
            .items
            .get(last + 1)
            .copied()
            .unwrap_or(list.closing.start);
        let items = &source[start..end];
        let open = &source[list.opening.clone()];
        let close = &source[list.closing.clone()];
        let indent = &open[..open.len() - open.trim_start().len()];
        if matches!(f, Format::List | Format::Numbered) && wanted != list.name {
            let opening = open.replacen(list.name, wanted, 1);
            let caret = opening.len() + selection.end - list.opening.end;
            let text = format!(
                "{opening}{}{}",
                &source[list.opening.end..list.closing.start],
                close.replacen(list.name, wanted, 1)
            );
            return Ok((list.opening.start..list.closing.end, text, caret));
        }
        if matches!(f, Format::Nest) {
            ensure!(first > 0, "增加层级需要前一个同级条目作为父项");
            let enclosing = lists
                .iter()
                .filter(|l| l.opening.start <= start && end <= l.closing.start);
            ensure!(
                enclosing.clone().filter(|l| l.name == list.name).count() < 4
                    && enclosing.count() < 6,
                "已达到标准 LaTeX 列表嵌套深度"
            );
            let prefix = format!("{indent}  \\begin{{{}}}{eol}", list.name);
            let caret = prefix.len() + items.trim_end_matches(['\r', '\n']).len();
            return Ok((
                start..end,
                format!("{prefix}{items}{indent}  \\end{{{}}}{eol}", list.name),
                caret,
            ));
        }
        let promoting = matches!(f, Format::Unnest);
        ensure!(!promoting || list.nested, "当前条目已在最外层");
        let mut text = String::new();
        // Keep the preamble/comments of this list exactly once.
        let prefix = &source[list.opening.end..list.items[0]];
        if first > 0 {
            text.push_str(open);
            text.push_str(&source[list.opening.end..start]);
            text.push_str(close);
            text.push_str(eol);
        } else {
            text.push_str(prefix);
        }
        if promoting {
            text.push_str(items);
        } else {
            for (idx, &a) in list.items[first..=last].iter().enumerate() {
                let b = list
                    .items
                    .get(first + idx + 1)
                    .copied()
                    .unwrap_or(list.closing.start);
                let rest = source[a..b]
                    .trim_start()
                    .strip_prefix(r"\item")
                    .unwrap()
                    .trim_start_matches([' ', '\t']);
                ensure!(!rest.starts_with('['), "带自定义标签的条目请在源码中调整");
                if idx > 0 {
                    text.push_str(eol);
                }
                text.push_str(rest);
            }
        }
        let caret = text.trim_end_matches(['\r', '\n']).len();
        if last + 1 < list.items.len() {
            text.push_str(open);
            text.push_str(&source[end..list.closing.start]);
            text.push_str(close);
        } else if text.ends_with(eol) {
            text.truncate(text.len() - eol.len());
        }
        return Ok((list.opening.start..list.closing.end, text, caret));
    }
    ensure!(
        !matches!(f, Format::Nest | Format::Unnest),
        "请在标准项目列表或编号列表的条目中调整层级"
    );
    let start = source[..selection.start].rfind('\n').map_or(0, |i| i + 1);
    let end = source.as_bytes()[last_byte..]
        .iter()
        .position(|&b| b == b'\n')
        .map_or(source.len(), |i| last_byte + i);
    let end = end - usize::from(end > start && source.as_bytes()[end - 1] == b'\r');
    let mut text = format!("\\begin{{{wanted}}}{eol}");
    for line in source[start..end].split('\n') {
        let line = line.trim();
        ensure!(
            ![r"\begin", r"\end", r"\item"]
                .iter()
                .any(|s| line.starts_with(s)),
            "请选中正文条目，不要跨越环境边界"
        );
        text.push_str("  \\item ");
        text.push_str(line);
        text.push_str(eol);
    }
    let caret = text.len() - eol.len();
    text.push_str(&format!("\\end{{{wanted}}}"));
    Ok((start..end, text, caret))
}
