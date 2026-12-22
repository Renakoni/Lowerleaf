use super::{Preferences, controls::hint};
use crate::{
    app::{
        menus::{self, Command, Item, command_groups, menu_commands},
        theme,
        toolbar::{self, Glyph},
    },
    i18n::{self, Text},
};
use eframe::egui::{self, Align, Key, Layout, RichText, Ui};

#[derive(Default)]
pub(super) struct Shortcuts {
    search: String,
    expanded: bool,
    recording: Option<Text>,
    warning: Option<String>,
}

fn available(item: &Item) -> bool {
    #[cfg(windows)]
    if matches!(item.1, Command::Overleaf | Command::SaveOverleaf) {
        return true;
    }
    item.2.is_some()
        || matches!(
            item.1,
            Command::NewTypst
                | Command::NewWindow
                | Command::History
                | Command::Count
                | Command::View(_)
                | Command::AutoCompile
                | Command::Export
                | Command::Symbols
        )
}

impl Shortcuts {
    pub(super) fn listen(&mut self, ctx: &egui::Context, prefs: &mut Preferences) {
        let Some(action) = self.recording else { return };
        if ctx.input(|i| i.pointer.any_pressed()) {
            self.recording = None;
            self.warning = None;
            return;
        }
        let key = ctx.input_mut(|i| {
            let mut key = None;
            i.events.retain(|event| {
                if let egui::Event::Key {
                    key: k,
                    modifiers,
                    pressed: true,
                    ..
                } = event
                {
                    key.get_or_insert((*k, *modifiers));
                    return false;
                }
                !matches!(event, egui::Event::Text(_))
            });
            key
        });
        let Some((k, mods)) = key else { return };
        self.warning = None;
        if k == Key::Backspace || k == Key::Delete {
            prefs.shortcuts.remove(action.id());
        } else if k != Key::Escape {
            let chord = if mods.command {
                format!(
                    "Ctrl+{}{}",
                    if mods.shift { "Shift+" } else { "" },
                    k.name()
                )
            } else {
                k.name().to_owned()
            };
            let conflict = command_groups()
                .flat_map(|(_, items)| menu_commands(items))
                .find(|item| {
                    item.shortcut().is_some_and(|key| {
                        key.logical_key == k && mods.matches_exact(key.modifiers)
                    }) || item.0 != action && item.extra(prefs) == Some(&chord)
                });
            if let Some(item) = conflict {
                self.warning = Some(i18n::shortcut_in_use(item.0.get()));
                return;
            }
            if !menus::assignable(mods, k) {
                self.warning = Some(Text::InvalidShortcut.get().to_owned());
                return;
            }
            prefs.shortcuts.insert(action.id().into(), chord);
        }
        self.recording = None;
    }

    pub(super) fn show(&mut self, ui: &mut Ui, prefs: &Preferences) {
        let colors = theme::colors(ui);
        ui.horizontal(|ui| {
            ui.allocate_ui(egui::vec2(ui.available_width() - 134., 34.), |ui| {
                toolbar::search(ui, &mut self.search, Text::SearchShortcuts);
            });
            let (label, icon) = if self.expanded {
                (Text::FewerShortcuts, Glyph::ChevronUp)
            } else {
                (Text::AllShortcuts, Glyph::ChevronDown)
            };
            if ui
                .add_enabled(
                    self.search.is_empty(),
                    egui::Button::new((label.get(), toolbar::glyph(icon, 15.)))
                        .min_size(egui::vec2(ui.available_width(), 33.)),
                )
                .clicked()
            {
                self.expanded = !self.expanded;
            }
        });
        let query = self.search.to_lowercase().replace(' ', "");
        ui.add_space(7.);
        let mut any = false;
        for (group, items) in command_groups() {
            let mut header = self.expanded && query.is_empty();
            for item in menu_commands(items) {
                let common = matches!(
                    item.1,
                    Command::Save
                        | Command::FindFile
                        | Command::Compile
                        | Command::Forward
                        | Command::Reverse
                );
                let display = item.extra(prefs).map(menus::display_chord);
                let extra = display.as_deref();
                if query.is_empty() && !self.expanded && !common && extra.is_none() {
                    continue;
                }
                let keys = item.shortcut_text(ui.ctx());
                if keys.is_none() && !available(item) {
                    continue;
                }
                if !query.is_empty()
                    && ![
                        item.0.get(),
                        keys.as_deref().unwrap_or_default(),
                        extra.unwrap_or_default(),
                        group.get(),
                    ]
                    .into_iter()
                    .any(|s| s.to_lowercase().replace(' ', "").contains(&query))
                {
                    continue;
                }
                if header {
                    ui.add_space(6.);
                    ui.label(RichText::new(group.get()).size(13.).color(colors.muted));
                    header = false;
                }
                any = true;
                let recording = self.recording == Some(item.0);
                ui.push_id(item.0, |ui| {
                    ui.horizontal(|ui| {
                        ui.set_min_height(36.);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 5.;
                            if available(item) {
                                let button = if recording {
                                    ui.button(
                                        RichText::new(Text::RecordShortcut.get())
                                            .color(colors.green),
                                    )
                                } else if let Some(chord) = extra {
                                    ui.button(RichText::new(chord).color(colors.green))
                                        .on_hover_text(Text::EditShortcut.get())
                                } else {
                                    toolbar::icon_button(
                                        ui,
                                        Glyph::CirclePlus,
                                        Text::AddShortcut.get(),
                                    )
                                };
                                if button.clicked() {
                                    self.recording = Some(item.0);
                                    self.warning = None;
                                }
                            }
                            if let Some(keys) = keys {
                                ui.label(
                                    RichText::new(keys.replace('+', " + "))
                                        .size(14.)
                                        .color(colors.muted),
                                )
                                .on_hover_text(Text::ShortcutHint.get());
                            }
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.add(
                                    egui::Label::new(item.0.get().trim_end_matches('…')).truncate(),
                                )
                                .on_hover_text(item.0.get());
                            });
                        });
                    });
                    if recording {
                        hint(ui, Text::EditShortcut.get());
                        if let Some(warning) = &self.warning {
                            ui.colored_label(ui.visuals().warn_fg_color, warning);
                        }
                    }
                });
            }
        }
        if !any {
            ui.label(RichText::new(Text::NoShortcuts.get()).color(colors.muted));
        }
    }
}
