use eframe::egui::{
    self, Event, Key,
    text::{CCursor, CCursorRange},
};

fn pair(
    text: &str,
    a: usize,
    b: usize,
    key: Option<char>,
    typst: bool,
) -> Option<(String, usize, usize)> {
    let left = crate::tex::byte_index(text, a);
    let right = crate::tex::byte_index(text, b);
    let before = &text[..left];
    let after = &text[right..];
    let line = before.rsplit('\n').next()?;
    let comment = if typst {
        line.contains("//")
    } else {
        crate::tex::tokens(line).any(|(_, token, _)| token == "%")
    };
    if comment {
        return None;
    }
    let slash = before.chars().rev().take_while(|&c| c == '\\').count() % 2 != 0;
    if !typst {
        for (l, r) in [('(', r"\)"), ('[', r"\]")] {
            if slash && key == Some(l) {
                let mut result = text.to_owned();
                result.insert_str(right, r);
                result.insert(left, l);
                return Some((result, a + 1, b + 1));
            }
            if slash && a == b && key.is_some_and(|c| r.ends_with(c)) && after.starts_with(r) {
                // The backslash was just typed in front of the existing closer.
                let mut result = text.to_owned();
                result.remove(left - 1);
                return Some((result, a + 1, a + 1));
            }
            if a == b
                && !slash
                && key.is_none()
                && before.ends_with(&format!("\\{l}"))
                && after.starts_with(r)
            {
                let mut result = text.to_owned();
                result.replace_range(left - 2..right + 2, "");
                return Some((result, a - 2, a - 2));
            }
        }
    }
    if slash {
        return None;
    }
    let pairs = [('{', '}'), ('[', ']'), ('(', ')'), ('$', '$')];
    let mut result = text.to_owned();
    if let Some(c) = key {
        if a == b && pairs.iter().any(|&(_, r)| r == c) && after.starts_with(c) {
            return Some((result, a + 1, a + 1));
        }
        if c == '$'
            && a == b
            && crate::tex::tokens(line)
                .filter(|(_, s, _)| *s == "$")
                .count()
                % 2
                != 0
        {
            return None;
        }
        let (_, r) = pairs.iter().find(|(l, _)| *l == c)?;
        if a == b && after.starts_with(char::is_alphanumeric) {
            return None;
        }
        result.insert(right, *r);
        result.insert(left, c);
        Some((result, a + 1, b + 1))
    } else if a == b
        && pairs
            .iter()
            .any(|&(l, r)| before.ends_with(l) && after.starts_with(r))
    {
        result.replace_range(left - 1..right + 1, "");
        Some((result, a - 1, a - 1))
    } else {
        None
    }
}

pub(super) fn input(ui: &egui::Ui, id: egui::Id, text: &mut String, typst: bool) -> bool {
    if !ui.memory(|m| m.has_focus(id)) {
        return false;
    }
    let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) else {
        return false;
    };
    let Some(range) = state.cursor.char_range() else {
        return false;
    };
    let [a, b] = range.sorted_cursors();
    let Some((pos, key)) = ui.input(|i| {
        if i.modifiers.command
            || i.modifiers.alt
            || i.events
                .iter()
                .any(|ev| matches!(ev, Event::Ime(_) | Event::Paste(_) | Event::Cut))
        {
            return None;
        }
        i.events.iter().enumerate().find_map(|(n, ev)| match ev {
            Event::Text(t) if t.len() == 1 && "{}[]()$".contains(t.as_str()) => {
                Some((n, t.chars().next()))
            }
            Event::Key {
                key: Key::Backspace,
                pressed: true,
                ..
            } => Some((n, None)),
            Event::Text(_)
            | Event::Key {
                key: Key::Enter,
                pressed: true,
                ..
            } => Some((n, Some('\0'))),
            _ => None,
        })
    }) else {
        return false;
    };
    if key == Some('\0') || b.index > text.chars().count() {
        return false;
    }
    let Some((new, start, end)) = pair(text, a.index, b.index, key, typst) else {
        return false;
    };
    ui.input_mut(|i| {
        i.events.remove(pos);
    });
    let changed = *text != new;
    if changed {
        let mut undo = state.undoer();
        undo.add_undo(&(range, std::mem::replace(text, new)));
        state.set_undoer(undo);
    }
    state.cursor.set_char_range(Some(CCursorRange::two(
        CCursor::new(start),
        CCursor::new(end),
    )));
    state.store(ui.ctx(), id);
    changed
}

#[test]
fn typing_a_math_closer_reuses_the_paired_delimiter() {
    assert_eq!(
        pair(r"写 \(x\\)后", 6, 6, Some(')'), false),
        Some((r"写 \(x\)后".into(), 7, 7))
    );
    assert_eq!(
        pair(r"\[a\\]", 4, 4, Some(']'), false),
        Some((r"\[a\]".into(), 5, 5))
    );
    assert_eq!(pair(r"\[a\\\]", 5, 5, Some(']'), false), None);
    assert_eq!(pair(r"\(x\\)", 4, 4, Some(']'), false), None);
    assert_eq!(pair(r"\(x\\)", 4, 4, Some(')'), true), None);
    assert_eq!(pair(r"% \(x\\)", 6, 6, Some(')'), false), None);
}

#[test]
fn pairs_wrap_skip_and_delete_without_touching_escapes() {
    assert_eq!(pair("\\", 1, 1, Some('['), true), None);
    assert_eq!(pair("//", 2, 2, Some('['), true), None);
    assert_eq!(
        pair("75% ", 4, 4, Some('['), true),
        Some(("75% []".into(), 5, 5))
    );
    assert_eq!(
        pair("甲乙", 0, 2, Some('{'), false),
        Some(("{甲乙}".into(), 1, 3))
    );
    assert_eq!(pair("[]", 1, 1, None, false), Some(("".into(), 0, 0)));
    assert_eq!(
        pair("()", 1, 1, Some(')'), false),
        Some(("()".into(), 2, 2))
    );
    assert_eq!(
        pair("\\", 1, 1, Some('['), false),
        Some((r"\[\]".into(), 2, 2))
    );
    assert_eq!(pair(r"\(\)", 2, 2, None, false), Some(("".into(), 0, 0)));
    assert_eq!(pair("$x", 2, 2, Some('$'), false), None);
    assert_eq!(pair("% x", 3, 3, Some('$'), false), None);
    assert_eq!(pair("\\", 1, 1, Some('{'), false), None);
}
