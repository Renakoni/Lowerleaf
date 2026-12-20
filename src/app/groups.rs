use super::{
    editing::View,
    theme::{PANEL, PANEL_RADIUS, SOURCE},
};
use crate::i18n::{self, Text};
mod strip;
use eframe::egui::{self, Color32, RichText, Sense, Ui, vec2};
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
    ) -> (egui::Response, Option<Action>) {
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
        let fg = if active {
            Color32::from_rgb(230, 239, 244)
        } else {
            Color32::from_rgb(169, 183, 193)
        };
        let bg = if active { SOURCE } else { Color32::TRANSPARENT };
        let mut action = None;
        let block = egui::Frame::new()
            .fill(bg)
            .corner_radius(egui::CornerRadius {
                nw: top_left,
                ne: PANEL_RADIUS,
                sw: 0,
                se: 0,
            })
            .inner_margin(egui::Margin {
                left: 10,
                right: 5,
                top: 0,
                bottom: 0,
            })
            .show(ui, |ui| {
                if tab.proof().is_some() {
                    let (rect, _) = ui.allocate_exact_size(vec2(18., 20.), Sense::hover());
                    super::toolbar::Icon::Proof.paint(
                        ui,
                        rect.center(),
                        if active {
                            Color32::from_rgb(130, 201, 182)
                        } else {
                            fg
                        },
                    );
                }
                let width = (ui
                    .painter()
                    .layout_no_wrap(label.clone(), egui::FontId::proportional(13.), fg)
                    .size()
                    .x
                    + 6.)
                    .clamp(58., 174.);
                let r = ui.add_sized(
                    [width, 32.],
                    egui::Label::new(RichText::new(label).size(13.).color(fg))
                        .truncate()
                        // The path tooltip below also covers truncated labels.
                        .show_tooltip_when_elided(false)
                        .selectable(false)
                        .sense(Sense::click_and_drag()),
                );
                r.dnd_set_drag_payload(tab.clone());
                if r.clicked() {
                    action = Some(Action::Select(tab.clone()));
                }
                if closable
                    && (ui
                        .add_sized([20., 23.], egui::Button::new("×").frame(false))
                        .on_hover_text(Text::CloseTab.get())
                        .clicked()
                        || r.middle_clicked())
                {
                    action = Some(Action::Close(tab.clone()));
                }
                r.on_hover_text(match tab {
                    Tab::Proof(f) => i18n::preview_tab(f.display()),
                    Tab::File(f) | Tab::Resource(f) => f.display().to_string(),
                });
            })
            .response;
        (block, action)
    }

    pub fn strip(&self, ui: &mut Ui, i: usize, reserved: f32) -> Option<Action> {
        let group = &self.panes[i];
        let area = ui.available_rect_before_wrap();
        let mut action = None;
        let mut before = None;
        let pointer = ui.input(|s| s.pointer.interact_pos());
        let payload = egui::DragAndDrop::payload::<Tab>(ui.ctx());
        let total = self.panes.iter().map(|g| g.tabs.len()).sum::<usize>();
        let header = egui::Frame::new()
            .fill(PANEL)
            .corner_radius(egui::CornerRadius {
                nw: if i == 0 { PANEL_RADIUS } else { 0 },
                ne: if i + 1 == self.panes.len() {
                    PANEL_RADIUS
                } else {
                    0
                },
                sw: 0,
                se: 0,
            })
            .inner_margin(egui::Margin {
                right: 6,
                ..Default::default()
            })
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.spacing_mut().item_spacing = vec2(0., 0.);
                // The wheel pans the overflowing row only while the pointer is over it.
                ui.style_mut().always_scroll_the_only_direction = true;
                let tabs = egui::ScrollArea::horizontal()
                    .id_salt("tabs")
                    .max_width((ui.available_width() - reserved).max(1.))
                    .animated(false)
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.set_height(32.);
                            let mut previous_active = true;
                            for (index, tab) in group.tabs.iter().enumerate() {
                                let active = group.active == *tab;
                                let (block, hit) = self.tab_button(
                                    ui,
                                    tab,
                                    active,
                                    total > 1 || matches!(tab, Tab::Resource(_)),
                                    if i > 0 && index == 0 { 0 } else { PANEL_RADIUS },
                                );
                                if hit.is_some() {
                                    action = hit;
                                }
                                if !active && !previous_active {
                                    ui.painter().vline(
                                        block.rect.left(),
                                        block.rect.y_range().shrink(7.),
                                        (1., Color32::from_rgb(51, 56, 60)),
                                    );
                                }
                                previous_active = active;
                                if active {
                                    strip::connect(ui, block.rect, index > 0);
                                    let id = ui.id().with("active-tab");
                                    let changed = ui.data_mut(|d| {
                                        if d.get_temp::<Tab>(id).as_ref() == Some(tab) {
                                            false
                                        } else {
                                            d.insert_temp(id, tab.clone());
                                            true
                                        }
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
                                        (2., Color32::LIGHT_GREEN),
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
            painter.rect_stroke(
                target,
                3.,
                (1.5, Color32::LIGHT_GREEN),
                egui::StrokeKind::Inside,
            );
            if released {
                action = Some(drop);
            }
        }
        action
    }
}

#[test]
fn move_split_reveal_and_close() {
    let mut g = Groups::default();
    let a = Path::new("a.tex");
    let b = Path::new("b.tex");
    g.preset(View::Split, a, a);
    g.open(b);
    g.apply(Action::Move(Tab::File(b.into()), 1, None));
    assert_eq!(g.panes[0].active, Tab::File(a.into()));
    assert_eq!(g.panes[1].active, Tab::File(b.into()));
    g.reveal(b, a);
    assert_eq!(g.panes[0].active, Tab::Proof(a.into()));
    g.apply(Action::Move(Tab::Proof(a.into()), 1, None));
    assert_eq!(g.owner(&Tab::Proof(a.into())), Some(1));
    g.apply(Action::Move(Tab::File(a.into()), 1, None));
    assert_eq!(g.panes.len(), 1);
    g.apply(Action::Split(Tab::Proof(a.into()), 0));
    assert_eq!(g.panes.len(), 2);
    g.apply(Action::Close(Tab::File(a.into())));
    assert_eq!(g.panes[1].active, Tab::File(b.into()));
}

#[test]
fn independent_proofs_survive_layout_changes_and_close_without_closing_source() {
    let mut g = Groups::default();
    let paper = Path::new("paper.tex");
    let letter = Path::new("other/letter.typ");
    g.preset(View::Split, paper, paper);
    g.open(letter);
    assert_eq!(g.visible_proofs().collect::<Vec<_>>(), [paper]);
    g.reveal(letter, letter);
    g.reveal(letter, letter);
    assert_eq!(g.panes[1].tabs.len(), 2);
    g.preset(View::Source, letter, letter);
    g.preset(View::Split, letter, letter);
    assert_eq!(g.panes[1].tabs.len(), 2);
    g.apply(Action::Move(Tab::Proof(paper.into()), 0, None));
    assert_eq!(g.visible_proofs().collect::<Vec<_>>(), [paper, letter]);
    g.apply(Action::Close(Tab::Proof(paper.into())));
    assert!(g.owner(&Tab::File(paper.into())).is_some());
    assert_eq!(g.visible_proofs().collect::<Vec<_>>(), [letter]);
    g.apply(Action::Close(Tab::Proof(letter.into())));
    assert!(g.view() == View::Source);
    g.reveal(letter, letter);
    assert_eq!(g.visible_proofs().collect::<Vec<_>>(), [letter]);
}

#[test]
fn first_build_replaces_empty_proof_after_a_layout_change() {
    let mut groups = Groups::default();
    let file = Path::new("module.typ");
    groups.preset(View::Split, file, Path::new(""));
    groups.preset(View::Source, file, Path::new(""));
    groups.reveal(file, file);
    assert_eq!(groups.panes[1].tabs, [Tab::Proof(file.into())]);
}
