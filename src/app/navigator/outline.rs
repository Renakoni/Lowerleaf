use super::index::Heading;
use crate::app::preferences::Preferences;
use crate::i18n::Text;
use anyhow::Result;
use eframe::egui::{self, Align2, Color32, Id, Rect, Sense, Ui, pos2, vec2};
use std::{collections::HashMap, path::Path};

const HEADER: f32 = 36.;
const GRIP: f32 = 8.;
const ROW: f32 = 29.;

struct Entry {
    heading: Heading,
    label: String,
    id: Id,
    depth: usize,
    branch: bool,
}

#[derive(Default)]
pub(super) struct Outline {
    entries: Vec<Entry>,
    selected: Option<Id>,
}

impl Outline {
    pub(super) fn replace(&mut self, headings: Vec<Heading>, root: &Path, main: &Path) {
        let document = Id::new(("outline-tree", root, main));
        let mut parents: Vec<(usize, Id)> = Vec::new();
        let mut occurrences = HashMap::<Id, usize>::new();
        let mut headings = headings.into_iter().peekable();
        self.entries.clear();
        while let Some(mut h) = headings.next() {
            while parents.last().is_some_and(|(level, _)| *level >= h.level) {
                parents.pop();
            }
            let parent = parents.last().map_or(document, |(_, id)| *id);
            let name = parent.with((&h.file, h.level, &h.title));
            let occurrence = occurrences.entry(name).or_default();
            let id = name.with(*occurrence);
            *occurrence += 1;
            let branch = headings.peek().is_some_and(|next| next.level > h.level);
            let depth = parents.len();
            if branch {
                parents.push((h.level, id));
            }
            let label = match h.number.take() {
                Some(n) => format!("{}. {}", n.trim_end_matches('.'), h.title),
                None => h.title.clone(),
            };
            self.entries.push(Entry {
                label,
                heading: h,
                id,
                depth,
                branch,
            });
        }
    }

    pub(super) fn heading(&self, id: Id) -> Option<&Heading> {
        self.entries.iter().find(|e| e.id == id).map(|e| &e.heading)
    }

    pub(super) fn select(&mut self, id: Id) {
        self.selected = Some(id);
    }

    pub(super) fn panes(&self, ui: &mut Ui, prefs: &mut Preferences) -> Result<(Ui, Option<Ui>)> {
        let area = ui.available_rect_before_wrap();
        let pane = |ui: &mut Ui, rect: Rect, salt| {
            let mut child = ui.new_child(egui::UiBuilder::new().id_salt(salt).max_rect(rect));
            child.set_clip_rect(rect.intersect(ui.clip_rect()));
            child
        };
        let max_body = (area.height() - HEADER - GRIP - 40.).max(0.);
        let height = if prefs.outline_height > 0. {
            prefs.outline_height
        } else {
            (area.height() - HEADER - GRIP) / 2.
        }
        .clamp(60_f32.min(max_body), max_body);
        let id = ui.make_persistent_id("outline-pane");
        let resizing = ui.ctx().is_being_dragged(id.with("grip"));
        let open = ui.ctx().animate_bool_with_time_and_easing(
            id,
            !prefs.outline_collapsed,
            if resizing { 0. } else { 0.2 },
            egui::emath::easing::cubic_out,
        );
        let body_top = area.bottom() - height * open;
        let split = (body_top - HEADER - GRIP).max(area.top());
        let grip = Rect::from_min_size(pos2(area.left(), split), vec2(area.width(), GRIP));
        let drag = ui
            .interact(grip, id.with("grip"), Sense::drag())
            .on_hover_cursor(egui::CursorIcon::ResizeVertical);
        if drag.dragged()
            && let Some(pointer) = drag.interact_pointer_pos()
        {
            let desired = area.bottom() - pointer.y - HEADER - GRIP / 2.;
            if desired > 0. {
                prefs.outline_collapsed = false;
                prefs.outline_height = desired.clamp(60_f32.min(max_body), max_body);
            }
        }
        let line = if drag.dragged() || drag.hovered() {
            ui.visuals().widgets.hovered.fg_stroke.color
        } else {
            ui.visuals().widgets.noninteractive.bg_stroke.color
        };
        ui.painter()
            .hline(grip.x_range(), grip.center().y, (1., line));

        let header = Rect::from_min_size(grip.left_bottom(), vec2(area.width(), HEADER));
        let toggle = ui.interact(header, id.with("header"), Sense::click());
        toggle.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::CollapsingHeader,
                true,
                !prefs.outline_collapsed,
                Text::Outline.get(),
            )
        });
        let color = ui.style().interact(&toggle).fg_stroke.color;
        if toggle.hovered() || toggle.has_focus() {
            ui.painter()
                .rect_filled(header, 4., ui.visuals().widgets.inactive.weak_bg_fill);
        }
        chevron(
            ui,
            pos2(header.left() + 10., header.center().y),
            open,
            color,
        );
        ui.painter().text(
            pos2(header.left() + 23., header.center().y),
            Align2::LEFT_CENTER,
            Text::Outline.get(),
            super::theme::heading(14.),
            color,
        );
        if toggle.clicked() {
            prefs.outline_collapsed = !prefs.outline_collapsed;
        }
        if toggle.clicked() || drag.drag_stopped() {
            Preferences {
                outline_collapsed: prefs.outline_collapsed,
                outline_height: prefs.outline_height,
                ..Preferences::load()
            }
            .save()?;
        }
        let files = pane(
            ui,
            Rect::from_min_max(area.min, grip.right_top()),
            "file-pane",
        );
        let body = (height * open >= 1.).then(|| {
            let mut body = pane(
                ui,
                Rect::from_min_max(header.left_bottom(), area.max),
                "outline-body",
            );
            body.set_opacity(open);
            if prefs.outline_collapsed {
                body.disable();
            }
            body
        });
        Ok((files, body))
    }

    pub(super) fn rows(&self, ui: &mut Ui, root: &Path) -> Option<(Id, &Path)> {
        let mut navigate = None;
        let mut hidden_below = None;
        egui::ScrollArea::vertical()
            .id_salt(("outline-scroll", root))
            .auto_shrink([false, false])
            .min_scrolled_height(0.)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                for entry in &self.entries {
                    if hidden_below.is_some_and(|depth| entry.depth > depth) {
                        continue;
                    }
                    let closed =
                        entry.branch && ui.data(|d| d.get_temp::<bool>(entry.id).unwrap_or(false));
                    hidden_below = closed.then_some(entry.depth);
                    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), ROW));
                    if !ui.is_rect_visible(rect) {
                        continue;
                    }
                    let selected = self.selected == Some(entry.id);
                    let response = ui.interact(rect, entry.id, Sense::click());
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::WidgetType::SelectableLabel,
                            true,
                            selected,
                            &entry.label,
                        )
                    });
                    let color = if selected || response.hovered() || response.has_focus() {
                        ui.visuals().strong_text_color()
                    } else {
                        ui.visuals().text_color()
                    };
                    if selected || response.hovered() || response.has_focus() {
                        let fill = if selected {
                            ui.visuals().selection.bg_fill
                        } else {
                            ui.visuals().widgets.inactive.weak_bg_fill
                        };
                        ui.painter().rect_filled(rect, 5., fill);
                    }
                    let indent = (12. + entry.depth as f32 * 16.).min((rect.width() - 46.).max(0.));
                    let x = rect.left() + indent;
                    let room = rect.right() - x - if entry.branch { 23. } else { 5. };
                    let text: egui::WidgetText =
                        egui::RichText::new(&entry.label).size(13.5).into();
                    let galley = text.into_galley(
                        ui,
                        Some(egui::TextWrapMode::Truncate),
                        room.max(1.),
                        egui::TextStyle::Body,
                    );
                    let arrow_x = x + galley.size().x + 10.;
                    ui.painter().galley(
                        pos2(x, rect.center().y - galley.size().y / 2.),
                        galley,
                        color,
                    );
                    if entry.branch {
                        let t = motion(ui, entry.id.with("rotation"), !closed);
                        chevron(ui, pos2(arrow_x, rect.center().y), t, color);
                    }
                    let on_arrow = response
                        .interact_pointer_pos()
                        .is_some_and(|p| (p.x - arrow_x).abs() <= 9.);
                    if response.clicked() {
                        if entry.branch && (on_arrow || selected) {
                            ui.data_mut(|d| d.insert_temp(entry.id, !closed));
                            hidden_below = (!closed).then_some(entry.depth);
                        } else {
                            navigate = Some((entry.id, entry.heading.file.as_path()));
                        }
                    }
                    response.on_hover_text(format!(
                        "{} · {}",
                        entry.heading.file.display(),
                        entry.label
                    ));
                }
            });
        navigate
    }
}

fn motion(ui: &Ui, id: Id, open: bool) -> f32 {
    ui.ctx()
        .animate_bool_with_time_and_easing(id, open, 0.2, egui::emath::easing::cubic_out)
}

pub(super) fn chevron(ui: &Ui, center: egui::Pos2, open: f32, color: Color32) {
    let rotation = egui::emath::Rot2::from_angle(open * std::f32::consts::FRAC_PI_2);
    let pts = [vec2(-1.6, -3.3), vec2(1.7, 0.), vec2(-1.6, 3.3)];
    ui.painter().add(egui::Shape::line(
        pts.map(|p| center + rotation * p).to_vec(),
        (1.3, color),
    ));
}
