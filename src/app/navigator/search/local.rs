use super::{Editor, Icon, Range, Search, field};
use crate::app::editing::{self, editing_id};
use crate::i18n::{self, Text};
use eframe::egui::{self, Align2, Color32, FontId, Id, Key, Modifiers, Rect, Ui, pos2, vec2};

#[derive(Default)]
pub(in crate::app) struct FileFind {
    search: Search,
    file: Option<std::path::PathBuf>,
    replacing: bool,
    hits: Vec<Range<usize>>,
    snapshot: String,
    anchor: usize,
    note: String,
}

fn selection(ctx: &egui::Context, e: &Editor) -> Option<Range<usize>> {
    let [a, b] = egui::TextEdit::load_state(ctx, editing_id(e))?
        .cursor
        .char_range()?
        .sorted_cursors();
    let byte = |n| {
        e.draft
            .char_indices()
            .filter(|(_, c)| *c != '\r')
            .nth(n)
            .map_or(e.draft.len(), |(i, _)| i)
    };
    Some(byte(a.index)..byte(b.index))
}

impl Search {
    fn collect_hits(&mut self, src: &str, hits: &mut Vec<Range<usize>>, anchor: usize) {
        hits.clear();
        if let Some(Ok(re)) = &self.compiled {
            hits.extend(
                re.find_iter(src)
                    .map(|m| m.range())
                    .filter(|r| self.includes(r.clone())),
            );
        }
        self.index = hits.partition_point(|r| r.start < anchor);
        if self.index == hits.len() {
            self.index = 0;
        }
    }
}

impl FileFind {
    pub(in crate::app) fn open(&mut self, ctx: &egui::Context, e: &Editor, replace: bool) {
        let selected = selection(ctx, e).unwrap_or(0..0);
        let text = &e.draft[selected.clone()];
        if !text.is_empty()
            && !text.contains('\n')
            && (self.file.as_ref() != Some(&e.file) || ctx.memory(|m| m.has_focus(editing_id(e))))
        {
            self.search.query = if self.search.regex {
                regex::escape(text)
            } else {
                text.to_owned()
            };
        }
        self.anchor = selected.start;
        self.search.focus = true;
        self.search.compiled = None;
        if self.file.as_ref() != Some(&e.file) {
            self.search.scope = None;
        }
        self.file = Some(e.file.clone());
        self.replacing = replace;
        self.note.clear();
    }

    pub(in crate::app) fn show(&mut self, ui: &mut Ui, e: &mut Editor) -> bool {
        if self.file.is_none() {
            return false;
        }
        if self.file.as_ref() != Some(&e.file) {
            self.file = None;
            self.snapshot.clear();
            return false;
        }
        let bounds = ui.available_rect_before_wrap();
        let width = (bounds.width() - 6.).clamp(160., 432.);
        let pos = pos2(bounds.right() - 4. - width, bounds.top() + 6.);
        let id = ui.id().with("file-find");
        egui::Area::new(id)
            .fixed_pos(pos)
            .constrain(false)
            .order(egui::Order::Middle)
            .movable(false)
            .fade_in(false)
            .default_size(vec2(width, 36.))
            .show(ui.ctx(), |ui| self.bar(ui, e, width, id))
            .inner
    }

    fn bar(&mut self, ui: &mut Ui, e: &mut Editor, width: f32, id: Id) -> bool {
        let query = id.with("query");
        let replace = id.with("replacement");
        let focused = |id| ui.memory(|m| m.has_focus(id));
        let q = focused(query);
        let r = focused(replace);
        let keys = q || r || focused(editing_id(e)) || !ui.ctx().wants_keyboard_input();
        let mut close =
            keys && !e.composing && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let mut action = None;
        let mut step = 0;
        if keys && !e.composing {
            ui.input_mut(|i| {
                if r && i.consume_key(Modifiers::COMMAND.plus(Modifiers::ALT), Key::Enter) {
                    action = Some(true);
                } else if i.consume_key(Modifiers::SHIFT, Key::F3)
                    || q && i.consume_key(Modifiers::SHIFT, Key::Enter)
                {
                    step = -1;
                } else if i.consume_key(Modifiers::NONE, Key::F3)
                    || q && i.consume_key(Modifiers::NONE, Key::Enter)
                {
                    step = 1;
                } else if r && i.consume_key(Modifiers::NONE, Key::Enter) {
                    action = Some(false);
                }
            });
        }
        let origin = ui.max_rect().min;
        let rect = |x, y, w, h| Rect::from_min_size(origin + vec2(x, y), vec2(w, h));
        let narrow = width < 336.;
        let tools_y = if narrow { 33. } else { 4. };
        let input_width = if narrow { width - 32. } else { width - 184. };
        let second = tools_y + 29.;
        let bg = ui.painter().add(egui::Shape::Noop);
        let toggle = if self.replacing {
            Icon::Collapse
        } else {
            Icon::Expand
        };
        if toggle.button(
            ui,
            rect(
                3.,
                4.,
                20.,
                if self.replacing {
                    second + 26. - 4.
                } else {
                    26.
                },
            ),
            true,
            false,
        ) {
            self.replacing = !self.replacing;
            ui.memory_mut(|m| m.request_focus(query));
        }
        let s = &mut self.search;
        let mut changed = s.input(ui, rect(24., 4., input_width, 26.), query);
        if changed {
            self.note.clear();
        }
        let mut x = width - 96.;
        let button = |x| rect(x, tools_y + 1., 23., 24.);
        if Icon::Selection.button(ui, button(x + 46.), true, s.scope.is_some()) {
            self.note.clear();
            if s.scope.take().is_none() {
                s.scope = selection(ui.ctx(), e).filter(|r| !r.is_empty());
                if s.scope.is_none() {
                    self.note = Text::SelectScope.get().into();
                }
            }
            changed = true;
        }
        close |= Icon::Close.button(ui, button(x + 69.), true, false);
        if close {
            self.file = None;
            self.hits.clear();
            self.snapshot.clear();
            ui.memory_mut(|m| m.request_focus(editing_id(e)));
            ui.ctx().request_repaint();
            return false;
        }
        if changed || self.snapshot != e.draft {
            if self.snapshot != e.draft {
                s.scope = None;
                self.note.clear();
            }
            self.snapshot.clone_from(&e.draft);
            s.collect_hits(&e.draft, &mut self.hits, self.anchor);
        }
        let n = self.hits.len();
        if Icon::Up.button(ui, button(x), n > 0, false) {
            step = -1;
        }
        if Icon::Down.button(ui, button(x + 23.), n > 0, false) {
            step = 1;
        }
        if n > 0 && step != 0 {
            s.index = if step < 0 {
                (s.index + n - 1) % n
            } else {
                (s.index + 1) % n
            };
            self.anchor = self.hits[s.index].start;
        }
        let error = s.compiled.as_ref().and_then(|r| r.as_ref().err());
        let count = if error.is_some() {
            Text::InvalidRegex.get().into()
        } else if n == 0 {
            Text::NoResults.get().into()
        } else {
            format!("{}/{}", s.index + 1, n)
        };
        let warning = error.is_some() || n == 0 && !s.query.is_empty();
        let count_rect = rect(
            if narrow { 24. } else { 24. + input_width + 3. },
            tools_y,
            if narrow { x - 24. } else { 60. },
            26.,
        );
        ui.painter().with_clip_rect(count_rect).text(
            count_rect.center(),
            Align2::CENTER_CENTER,
            count,
            FontId::proportional(if n > 999 { 10. } else { 12. }),
            if warning {
                ui.visuals().error_fg_color
            } else {
                ui.visuals().text_color()
            },
        );
        if let Some(err) = error {
            ui.allocate_rect(count_rect, egui::Sense::hover())
                .on_hover_text(err.to_string());
        }
        let mut height = tools_y + 30.;
        let editable = n > 0
            && !e.conflict
            && !e.composing
            && e.inline.is_none()
            && e.block.is_none()
            && !e.paper_cursor;
        if self.replacing {
            x = if narrow {
                width - 52.
            } else {
                24. + input_width + 4.
            };
            field(
                ui,
                rect(24., second, x - 28., 26.),
                replace,
                &mut s.replacement,
                Text::Replace.get(),
                &mut [(Icon::Preserve, &mut s.preserve)],
                false,
            );
            if Icon::Replace.button(ui, rect(x, second, 23., 26.), editable, false) {
                action = Some(false);
            }
            if Icon::All.button(ui, rect(x + 24., second, 23., 26.), editable, false) {
                action = Some(true);
            }
            height = second + 30.;
        }
        let mut jump = (changed || step != 0) && n > 0 && !e.paper_cursor && !e.composing;
        if jump {
            e.jump = Some(self.hits[s.index].clone());
        }
        if let Some(all) = action.filter(|_| editable && self.replacing)
            && let Some(Ok(re)) = &s.compiled
            && let Some((new, end)) = s.replace(re, &e.draft, all)
        {
            if !e.current_text(&e.file).is_ok_and(|text| text == e.base) {
                self.note = Text::ReloadFile.get().into();
            } else if new != e.draft {
                if let Some(scope) = &mut s.scope {
                    scope.end = scope.end + new.len() - e.draft.len();
                }
                let (old, after) = crate::typeset::mapping::changed_bytes(&e.draft, &new);
                editing::replace(ui.ctx(), e, old, &new[after], false);
                self.anchor = end;
                self.snapshot.clone_from(&e.draft);
                s.collect_hits(&e.draft, &mut self.hits, self.anchor);
                if !all && !self.hits.is_empty() {
                    e.jump = Some(self.hits[s.index].clone());
                }
                self.note = if all {
                    i18n::replaced(n)
                } else {
                    String::new()
                };
                jump = true;
                ui.ctx().request_repaint();
            } else {
                self.note = Text::Unchanged.get().into();
            }
        }
        if !self.note.is_empty() {
            ui.painter().text(
                origin + vec2(25., height + 7.),
                Align2::LEFT_CENTER,
                &self.note,
                FontId::proportional(12.),
                ui.visuals().text_color(),
            );
            height += 20.;
        }
        let panel = rect(0., 0., width, height);
        ui.set_min_size(panel.size());
        let shadow = egui::epaint::Shadow {
            offset: [0, 3],
            blur: 13,
            spread: 0,
            color: Color32::from_black_alpha(68),
        };
        ui.painter().set(
            bg,
            egui::Shape::Vec(vec![
                shadow.as_shape(panel, 8.).into(),
                egui::epaint::RectShape::new(
                    panel,
                    8.,
                    ui.visuals().panel_fill,
                    ui.visuals().widgets.noninteractive.bg_stroke,
                    egui::StrokeKind::Inside,
                )
                .into(),
            ]),
        );
        jump
    }

    pub(in crate::app) fn highlight(
        &self,
        ui: &Ui,
        out: &egui::text_edit::TextEditOutput,
        src: &str,
    ) {
        if self.file.is_none() || self.hits.is_empty() {
            return;
        }
        // Follow the actual wrapped rows. Offset accounting includes hidden folds and CRLF.
        let mut start = 0;
        let mut hit = 0;
        for row in &out.galley.rows {
            let rect = row.rect().translate(out.galley_pos.to_vec2());
            if rect.top() > ui.clip_rect().bottom() || hit >= self.hits.len() {
                break;
            }
            let end = start + row.glyphs.iter().map(|g| g.chr.len_utf8()).sum::<usize>();
            while hit < self.hits.len() && self.hits[hit].end < start {
                hit += 1;
            }
            if row.size.y > 0. && ui.is_rect_visible(rect) {
                let mut byte = start;
                let mut column = 0;
                let mut x = |target| {
                    while byte < target && column < row.glyphs.len() {
                        byte += row.glyphs[column].chr.len_utf8();
                        column += 1;
                    }
                    row.x_offset(column) + out.galley_pos.x
                };
                for (i, r) in self
                    .hits
                    .iter()
                    .enumerate()
                    .skip(hit)
                    .take_while(|(_, r)| r.start <= end)
                {
                    let left = x(r.start);
                    let right = x(r.end);
                    let active = i == self.search.index;
                    let mark = Rect::from_min_max(
                        pos2(left, rect.top()),
                        pos2(right.max(left + 1.5), rect.bottom()),
                    );
                    let color = if active {
                        Color32::from_rgba_unmultiplied(231, 165, 67, 90)
                    } else {
                        Color32::from_rgba_unmultiplied(102, 182, 218, 60)
                    };
                    ui.painter().rect_filled(mark, 2., color);
                    if active {
                        ui.painter().hline(
                            mark.x_range(),
                            mark.bottom() - 1.,
                            (1.5, Color32::from_rgb(242, 183, 94)),
                        );
                    }
                }
            }
            start = end
                + usize::from(row.ends_with_newline)
                    * (1 + usize::from(src.as_bytes().get(end) == Some(&b'\r')));
        }
    }
}
#[test]
fn replace_all_is_one_undo_step() -> anyhow::Result<()> {
    use egui::{Event, PointerButton};
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("main.tex");
    let original =
        "\\documentclass{article}\r\n\\begin{document}\r\nTest other test.\r\n\\end{document}";
    std::fs::write(&path, original)?;
    let ctx = egui::Context::default();
    crate::app::theme::configure(&ctx);
    let mut e = Editor::open(&path, &ctx)?;
    let mut find = FileFind::default();
    find.open(&ctx, &e, true);
    find.search.query = "test".into();
    find.search.replacement = "new".into();
    let mut frame = |events| {
        ctx.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.set_width(280.);
                    find.show(ui, &mut e);
                });
            },
        )
    };
    frame(vec![]);
    let out = frame(vec![]);
    let p = out
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(t) if t.galley.text() == "ac" => Some(t.pos + t.galley.size() * 0.5),
            _ => None,
        })
        .unwrap();
    for pressed in [true, false] {
        frame(vec![
            Event::PointerMoved(p),
            Event::PointerButton {
                pos: p,
                button: PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            },
        ]);
    }
    assert_eq!(
        e.draft,
        original.replace("Test", "new").replace("test", "new")
    );
    let state = egui::TextEdit::load_state(&ctx, crate::app::editing::editing_id(&e)).unwrap();
    let current = (
        state.cursor.char_range().unwrap(),
        e.draft.replace("\r\n", "\n"),
    );
    assert_eq!(
        state.undoer().undo(&current).unwrap().1,
        original.replace("\r\n", "\n")
    );
    Ok(())
}
