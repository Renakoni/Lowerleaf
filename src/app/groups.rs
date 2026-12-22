use super::{
    editing::View,
    theme,
    toolbar::{self, Glyph},
};
use crate::i18n::{self, Text};
mod strip;

pub(super) const TAB_HEIGHT: f32 = 35.;
use eframe::egui::{self, Color32, Sense, Ui, vec2};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Tab {
    File(PathBuf),
    Resource(PathBuf),
    Proof(PathBuf),
}

impl Tab {
    pub fn proof(&self) -> Option<&Path> {
        if let Self::Proof(path) = self {
            Some(path)
        } else {
            None
        }
    }
}

#[derive(Clone)]
pub(super) struct Group {
    tabs: Vec<Tab>,
    pub active: Tab,
}

impl Group {
    fn new(tab: Tab) -> Self {
        Self {
            tabs: vec![tab.clone()],
            active: tab,
        }
    }
    fn remove(&mut self, tab: &Tab) {
        if let Some(i) = self.tabs.iter().position(|t| t == tab) {
            self.tabs.remove(i);
            if self.active == *tab
                && let Some(next) = self.tabs.get(i).or_else(|| self.tabs.last())
            {
                self.active = next.clone();
            }
        }
    }
}

pub(super) enum Action {
    Select(Tab),
    Close(Tab),
    Move(Tab, usize, Option<Tab>),
    Split(Tab, usize),
    Swap,
}

#[derive(Clone, Default)]
pub(super) struct Groups {
    pub panes: Vec<Group>,
    pub source: PathBuf,
    pub resource: Option<PathBuf>,
}

impl Groups {
    pub fn view(&self) -> View {
        if self.panes.len() == 2 {
            View::Split
        } else if self.panes[0].active.proof().is_some() {
            View::Proof
        } else {
            View::Source
        }
    }
    pub fn owner(&self, tab: &Tab) -> Option<usize> {
        self.panes.iter().position(|g| g.tabs.contains(tab))
    }
    pub fn open(&mut self, file: &Path) {
        self.resource = None;
        self.open_tab(Tab::File(file.to_owned()));
        self.source = file.to_owned();
    }
    fn open_tab(&mut self, tab: Tab) {
        let i = self.owner(&tab).unwrap_or_else(|| {
            let i = self
                .owner(&Tab::File(self.source.clone()))
                .filter(|&i| self.panes[i].active.proof().is_none())
                .or_else(|| self.panes.iter().position(|g| g.active.proof().is_none()))
                .unwrap_or(0);
            self.panes[i].tabs.push(tab.clone());
            i
        });
        self.panes[i].active = tab;
    }
    pub fn follow_proof(&mut self, file: &Path) {
        let tab = Tab::File(file.to_owned());
        if self.panes.len() == 2
            && let Some(i) = self.owner(&tab)
            && self.panes[i].active.proof().is_some()
        {
            self.apply(Action::Move(tab, 1 - i, None));
        } else {
            self.open(file);
        }
    }
    pub fn has_proof(&self, path: &Path) -> bool {
        self.panes
            .iter()
            .any(|g| g.tabs.iter().any(|t| t.proof() == Some(path)))
    }
    pub fn visible_proofs(&self) -> impl Iterator<Item = &Path> {
        self.panes.iter().filter_map(|g| g.active.proof())
    }

    pub fn preset(&mut self, view: View, file: &Path, main: &Path) {
        let tab = Tab::File(file.to_owned());
        let proof = Tab::Proof(main.to_owned());
        let (mut proofs, mut files): (Vec<_>, Vec<_>) = self
            .panes
            .drain(..)
            .flat_map(|g| g.tabs)
            .filter(|tab| tab.proof().is_none_or(|path| !path.as_os_str().is_empty()))
            .partition(|t| t.proof().is_some());
        if !files.contains(&tab) {
            files.push(tab.clone());
        }
        if view != View::Source && !proofs.contains(&proof) {
            proofs.push(proof.clone());
        }
        self.source = file.to_owned();
        self.resource = None;
        if view == View::Split {
            self.panes.push(Group {
                tabs: files,
                active: tab,
            });
            self.panes.push(Group {
                tabs: proofs,
                active: proof,
            });
        } else {
            files.extend(proofs);
            self.panes.push(Group {
                tabs: files,
                active: if view == View::Proof { proof } else { tab },
            });
        }
    }

    // Reveal the entry opposite its source without replacing a different proof.
    pub fn reveal(&mut self, file: &Path, main: &Path) {
        if self.panes.len() != 2 {
            self.preset(View::Split, file, main);
            return;
        }
        self.open(file);
        let i = 1 - self.owner(&Tab::File(file.to_owned())).unwrap();
        let proof = Tab::Proof(main.to_owned());
        if !main.as_os_str().is_empty() {
            self.panes[i]
                .tabs
                .retain(|t| !t.proof().is_some_and(|p| p.as_os_str().is_empty()));
        }
        if self.owner(&proof) == Some(i) {
            self.panes[i].active = proof;
        } else {
            self.apply(Action::Move(proof, i, None));
        }
    }
    pub fn apply(&mut self, action: Action) -> Tab {
        let tab = match action {
            Action::Select(t) => {
                if self.owner(&t).is_none() {
                    self.open_tab(t.clone());
                }
                t
            }
            Action::Swap => {
                self.panes.reverse();
                return self.focused();
            }
            Action::Split(t, i) => {
                self.panes[0].remove(&t);
                self.panes.insert(i, Group::new(t.clone()));
                t
            }
            Action::Move(t, i, before) => {
                if before.as_ref() != Some(&t) {
                    if let Some(from) = self.owner(&t) {
                        self.panes[from].remove(&t);
                    }
                    let tabs = &mut self.panes[i].tabs;
                    let pos = before
                        .and_then(|b| tabs.iter().position(|a| a == &b))
                        .unwrap_or(tabs.len());
                    tabs.insert(pos, t.clone());
                }
                t
            }
            Action::Close(t) => {
                let i = self.owner(&t).unwrap();
                let active = self.panes[i].active == t;
                self.panes[i].remove(&t);
                if self.panes.len() == 1 && self.panes[i].tabs.is_empty() {
                    self.open(&self.source.clone());
                    return self.focused();
                }
                self.panes.retain(|g| !g.tabs.is_empty());
                if !active {
                    return self.focused();
                }
                self.panes[i.min(self.panes.len() - 1)].active.clone()
            }
        };
        self.panes.retain(|g| !g.tabs.is_empty());
        let i = self.owner(&tab).unwrap();
        self.panes[i].active = tab.clone();
        self.resource = match &tab {
            Tab::Resource(path) => Some(path.clone()),
            _ => None,
        };
        if let Tab::File(f) = &tab {
            self.source = f.clone();
        } else if tab.proof().is_some()
            && let Some(Tab::File(f)) = self
                .panes
                .iter()
                .map(|g| &g.active)
                .find(|t| matches!(t, Tab::File(_)))
        {
            self.source = f.clone();
        }
        tab
    }
    fn focused(&self) -> Tab {
        if let Some(file) = &self.resource {
            return Tab::Resource(file.clone());
        }
        self.panes
            .iter()
            .find(|g| g.active == Tab::File(self.source.clone()))
            .unwrap_or(&self.panes[0])
            .active
            .clone()
    }
    fn tab_button(
        &self,
        ui: &mut Ui,
        tab: &Tab,
        active: bool,
        closable: bool,
        top_left: u8,
        limit: f32,
    ) -> (egui::Response, Option<Action>) {
        let colors = theme::colors(ui);
        let label = match tab {
            Tab::Proof(f) if f.as_os_str().is_empty() => Text::Proof.get().to_string(),
            Tab::Proof(f) | Tab::File(f) | Tab::Resource(f) => {
                let duplicate =
                    self.panes.iter().flat_map(|g| &g.tabs).any(
                        |t| matches!(t, Tab::Proof(p) | Tab::File(p) | Tab::Resource(p) if p != f && p.file_name() == f.file_name()),
                    );
                if f.as_os_str().is_empty() {
                    Text::Project.get().into()
                } else if duplicate {
                    f.display().to_string()
                } else {
                    f.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                }
            }
        };
        let fg = if active { colors.ink } else { colors.muted };
        let compact = limit < 115.;
        let inset = match (tab, compact) {
            (Tab::File(_), true) => 9.,
            (Tab::File(_), false) => 13.,
            (_, true) => 26.,
            (_, false) => 31.,
        };
        let padding = inset
            + if !closable {
                14.
            } else if compact {
                28.
            } else {
                34.
            };
        let text = toolbar::file_label(ui, &label, (limit - padding).clamp(28., 186.));
        let width = text.size().x + padding;
        let (rect, tab_response) =
            ui.allocate_exact_size(vec2(width, TAB_HEIGHT), Sense::click_and_drag());
        let role = match tab {
            Tab::File(_) => Text::Source,
            Tab::Proof(_) => Text::Preview,
            Tab::Resource(_) => Text::File,
        };
        tab_response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                true,
                active,
                format!("{} · {label}", role.get()),
            )
        });
        tab_response.dnd_set_drag_payload(tab.clone());
        let hovered = tab_response.hovered() || tab_response.has_focus();
        if active {
            ui.painter().rect_filled(
                rect,
                egui::CornerRadius {
                    nw: top_left,
                    ne: theme::PANEL_RADIUS,
                    sw: 0,
                    se: 0,
                },
                colors.source,
            );
        } else if hovered {
            ui.painter().rect_filled(rect.shrink(3.), 5., colors.hover);
        }
        let path = match tab {
            Tab::Proof(p) | Tab::Resource(p) => {
                let (icon, ink) = if matches!(tab, Tab::Proof(_)) {
                    (Glyph::FileText, colors.green)
                } else {
                    toolbar::file_icon(ui, p)
                };
                let center = rect.left_center() + vec2(inset - 13., 0.);
                if ui
                    .clip_rect()
                    .contains_rect(egui::Rect::from_center_size(center, vec2(16., 16.)))
                {
                    toolbar::paint(ui, icon, center, 16., if active { ink } else { fg });
                }
                p
            }
            Tab::File(p) => p,
        };
        ui.painter().galley(
            rect.left_center() + vec2(inset, -text.size().y / 2.),
            text,
            fg,
        );
        if tab_response.has_focus() {
            ui.painter().rect_stroke(
                rect.shrink(3.),
                5.,
                (1., colors.green),
                egui::StrokeKind::Inside,
            );
        }
        let mut action = tab_response.clicked().then(|| Action::Select(tab.clone()));
        if closable {
            let close = egui::Rect::from_center_size(
                rect.right_center() - vec2(if compact { 14. } else { 17. }, 0.),
                vec2(26., 26.),
            );
            let hit = ui.interact(close, tab_response.id.with("close"), Sense::click());
            hit.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, Text::CloseTab.get())
            });
            if hit.hovered() || hit.has_focus() {
                ui.painter().rect_filled(close, 5., colors.hover);
            }
            if active || hovered || hit.hovered() || hit.has_focus() {
                toolbar::paint(ui, Glyph::X, close.center(), 13., colors.muted);
            }
            if hit.on_hover_text(Text::CloseTab.get()).clicked() || tab_response.middle_clicked() {
                action = Some(Action::Close(tab.clone()));
            }
        }
        let name = path.to_string_lossy();
        let tip = if tab.proof().is_some() {
            i18n::preview_tab(name)
        } else {
            name.into_owned()
        };
        (tab_response.on_hover_text(tip), action)
    }

    pub fn strip(&self, ui: &mut Ui, i: usize, reserved: f32) -> Option<Action> {
        let colors = theme::colors(ui);
        let group = &self.panes[i];
        let area = ui.available_rect_before_wrap();
        let width = (area.width() - reserved - 6.).max(1.);
        // Truncate long names before letting the row scroll past its neighbours.
        let tab_limit = (width / group.tabs.len() as f32)
            .floor()
            .max(92.)
            .min(width);
        let mut action = None;
        let mut before = None;
        let pointer = ui.input(|s| s.pointer.interact_pos());
        let payload = egui::DragAndDrop::payload::<Tab>(ui.ctx());
        let total = self.panes.iter().map(|g| g.tabs.len()).sum::<usize>();
        let header = egui::Frame::new().fill(colors.tabs).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            // The wheel pans the overflowing row only while the pointer is over it.
            ui.style_mut().always_scroll_the_only_direction = true;
            let tabs = egui::ScrollArea::horizontal()
                .id_salt("tabs")
                .max_width(width)
                .animated(false)
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.set_height(TAB_HEIGHT);
                        for (index, tab) in group.tabs.iter().enumerate() {
                            let active = group.active == *tab;
                            let (block, hit) = self.tab_button(
                                ui,
                                tab,
                                active,
                                total > 1 || matches!(tab, Tab::Resource(_)),
                                if index == 0 && i > 0 {
                                    0
                                } else {
                                    theme::PANEL_RADIUS
                                },
                                tab_limit,
                            );
                            if hit.is_some() {
                                action = hit;
                            }
                            if !active && index > 0 && group.tabs[index - 1] != group.active {
                                ui.painter().vline(
                                    block.rect.left(),
                                    block.rect.y_range().shrink(8.),
                                    (1., colors.border),
                                );
                            }
                            if active {
                                strip::connect(ui, block.rect, index > 0);
                                let id = ui.id().with("active-tab");
                                let changed = ui.data_mut(|d| {
                                    // Re-reveal after a resize or opening the file tree. A manual
                                    // horizontal scroll should still stay put at a fixed width.
                                    let visible = egui::Id::new((
                                        tab,
                                        width.round() as i32,
                                        group.tabs.len(),
                                    ));
                                    if d.get_temp::<egui::Id>(id) == Some(visible) {
                                        return false;
                                    }
                                    d.insert_temp(id, visible);
                                    true
                                });
                                if changed {
                                    block.scroll_to_me(None);
                                }
                            }
                            if payload.is_some()
                                && before.is_none()
                                && pointer.is_some_and(|p| {
                                    p.x < block.rect.center().x && p.y < block.rect.bottom()
                                })
                            {
                                before = Some(tab.clone());
                                ui.painter().vline(
                                    block.rect.left() + 1.,
                                    block.rect.y_range(),
                                    (2., colors.green),
                                );
                            }
                        }
                    });
                });
            strip::scrollbar(ui, tabs);
        });
        if let (Some(t), Some(pos)) = (payload, pointer)
            && area.contains(pos)
            && let Some(from) = self.owner(&t)
        {
            let released = ui.input(|s| s.pointer.any_released());
            let side = usize::from(pos.x > area.center().x);
            let edge = (pos.x - area.left()).min(area.right() - pos.x) < area.width() * 0.22;
            let mut target = area;
            let drop = if pos.y <= header.response.rect.bottom() {
                target = header.response.rect;
                Action::Move((*t).clone(), i, before)
            } else if self.panes.len() == 1 && edge && total > 1 {
                if side == 0 {
                    target.max.x = area.center().x;
                } else {
                    target.min.x = area.center().x;
                }
                Action::Split((*t).clone(), side)
            } else if from != i && self.panes[from].tabs.len() == 1 && edge && side == i {
                Action::Swap
            } else {
                Action::Move((*t).clone(), i, None)
            };
            let painter = ui.ctx().layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                ui.id().with("drop"),
            ));
            painter.rect_filled(
                target,
                3.,
                Color32::from_rgba_unmultiplied(82, 177, 153, 60),
            );
            painter.rect_stroke(target, 3., (1.5, colors.green), egui::StrokeKind::Inside);
            if released {
                action = Some(drop);
            }
        }
        action
    }
}
