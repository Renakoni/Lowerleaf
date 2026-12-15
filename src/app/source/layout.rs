//! Reuse complete, syntax-coloured hard lines without splitting TextEdit's buffer.
use super::syntax;
use eframe::egui::{
    self, FontId, Galley, Ui,
    epaint::{TextureAtlas, mutex::Mutex},
};
use std::sync::{Arc, Weak};

struct Page {
    atlas: Weak<Mutex<TextureAtlas>>,
    font: FontId,
    parts: Vec<Arc<Galley>>,
    all: Arc<Galley>,
}

// Only the active pane survives to the next frame. A new atlas invalidates all UVs,
// even if the zoom level and the text haven't changed.
type Last = egui::cache::FramePublisher<(), Arc<Page>>;

pub(super) fn layout(ui: &Ui, text: &str, width: f32) -> Arc<Galley> {
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let atlas = ui.fonts(|f| Arc::downgrade(&f.texture_atlas()));
    let width = width.round();
    let old = ui
        .memory_mut(|m| m.caches.cache::<Last>().get(&()).cloned())
        .filter(|p| p.font == font && p.all.job.wrap.max_width == width && p.atlas.ptr_eq(&atlas));
    let page = match old {
        Some(p) if p.all.text() == text => p,
        old => {
            let parts = update(ui, text, width, old.as_ref().map_or(&[], |p| &p.parts[..]));
            let all = if parts.len() == 1 {
                parts[0].clone()
            } else {
                let mut job = egui::text::LayoutJob {
                    text: text.to_owned(),
                    ..Default::default()
                };
                job.wrap.max_width = width;
                job.sections
                    .reserve(parts.iter().map(|g| g.job.sections.len()).sum());
                let mut offset = 0;
                for g in &parts {
                    if let Some(last) = job.sections.last_mut() {
                        last.byte_range.end += 1;
                    }
                    job.sections
                        .extend(g.job.sections.iter().cloned().map(|mut s| {
                            s.byte_range = s.byte_range.start + offset..s.byte_range.end + offset;
                            s
                        }));
                    offset += g.text().len() + 1;
                }
                Arc::new(Galley::concat(Arc::new(job), &parts, ui.pixels_per_point()))
            };
            Arc::new(Page {
                atlas,
                font,
                parts,
                all,
            })
        }
    };
    let result = page.all.clone();
    ui.memory_mut(|m| m.caches.cache::<Last>().set((), page));
    result
}

fn update(ui: &Ui, mut text: &str, width: f32, old: &[Arc<Galley>]) -> Vec<Arc<Galley>> {
    // A seam stands for exactly one newline, restored by Galley::concat. Reuse
    // only whole matches, so joins, splits and newline edits re-lex both sides.
    let mut head = 0;
    let mut tail = old.len();
    while head + 1 < tail
        && let Some(rest) = text
            .strip_prefix(old[head].text())
            .and_then(|r| r.strip_prefix('\n'))
    {
        head += 1;
        text = rest;
    }
    while head + 1 < tail
        && let Some(rest) = text
            .strip_suffix(old[tail - 1].text())
            .and_then(|r| r.strip_suffix('\n'))
    {
        tail -= 1;
        text = rest;
    }
    let mut parts = old[..head].to_vec();
    loop {
        // Cap the number of joins without ever breaking a physical source line.
        let cut = text
            .as_bytes()
            .get(4096..)
            .and_then(|s| s.iter().position(|&b| b == b'\n'))
            .map(|p| p + 4096);
        let piece = &text[..cut.unwrap_or(text.len())];
        let job = syntax(ui, piece, width);
        parts.push(ui.fonts(|f| f.layout_job(job)));
        let Some(end) = cut else { break };
        text = &text[end + 1..];
    }
    parts.extend_from_slice(&old[tail..]);
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui;

    #[test]
    fn reuse_matches_complete_layout() {
        let ctx = egui::Context::default();
        let a = "\\textbf{明} a $x_1$ and a very long line with extra words to wrap % colored\n"
            .repeat(120);
        let b = "tail @demo & more\n\n".repeat(290);
        let seam = a.floor_char_boundary(4096);
        let seam = seam + a[seam..].find('\n').unwrap();
        let mut changed = a.clone();
        changed.remove(seam);
        let inputs = [
            a.clone() + &b,
            changed + &b,
            a.clone() + &b,
            a + "%\n\n\\\n" + &b,
            b.clone(),
            format!("{}\n{}", "中".repeat(1500), b),
            b + "end",
            String::new(),
        ];
        for ppp in [1., 1.25, 1.5, 2.] {
            ctx.set_pixels_per_point(ppp);
            for text in &inputs {
                let _ = ctx.run(Default::default(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        for w in [232.5, 403.25, 232.5] {
                            let actual = layout(ui, text, w);
                            let job = syntax(ui, text, w);
                            let expected = ui.fonts(|f| f.layout_job(job));
                            assert_eq!(actual.text(), text);
                            assert_eq!(actual.rows.len(), expected.rows.len());
                            for (n, (a, b)) in actual.rows.iter().zip(&expected.rows).enumerate() {
                                assert_eq!(a.pos, b.pos, "scale {ppp} row {n}");
                                assert!(a.row == b.row, "row content at scale {ppp} row {n}");
                            }
                            assert_eq!(actual.rect, expected.rect);
                            assert_eq!(actual.mesh_bounds, expected.mesh_bounds);
                            assert_eq!(actual.num_vertices, expected.num_vertices);
                            assert!(Arc::ptr_eq(&actual, &layout(ui, text, w)));
                        }
                    });
                });
            }
        }
    }
}
