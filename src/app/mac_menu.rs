// Keep AppKit's menu bar in sync with the same commands and translations
// used by the workspace. Custom symbol and table pickers stay in the workspace.
use super::{
    App,
    menus::{Command, Item, MENUS, TEMPLATES, recent_label},
};
use crate::{
    i18n::{Language, Text},
    platform::macos,
};
use eframe::egui::{Context, Id, Key, TextEdit};

// A menu-bar click doesn't transfer focus in the window. Honor the same
// field as a keyboard shortcut, including Find, Replace and sidebar inputs.
fn focused_field(ctx: &Context) -> Option<Id> {
    ctx.memory(|m| m.focused())
        .filter(|&id| TextEdit::load_state(ctx, id).is_some())
}

#[derive(Default)]
pub(super) struct Menu {
    language: Option<Language>,
    commands: Vec<Command>,
    recent: Vec<std::path::PathBuf>,
    enabled: Vec<bool>,
}

impl Menu {
    fn add(&mut self, item: Item) {
        let mut key = String::new();
        let mut shift = false;
        let mut option = false;
        if let Some(binding) = item.shortcut().filter(|b| b.modifiers.command) {
            key = match binding.logical_key {
                Key::Comma => ",".into(),
                Key::Enter => "\r".into(),
                Key::OpenBracket => "[".into(),
                k if k.name().len() == 1 => k.name().to_ascii_lowercase(),
                _ => String::new(),
            };
            shift = binding.modifiers.shift;
            option = binding.modifiers.alt;
        }
        macos::item(item.0.get(), &key, shift, option);
        self.commands.push(item.1);
    }

    fn group(&mut self, items: &[Item]) {
        for &item in items {
            match item.1 {
                Command::Separator => macos::separator(),
                Command::Submenu(children) => {
                    macos::menu(item.0.get(), true);
                    self.group(children);
                    macos::end_submenu();
                }
                Command::Recent => {
                    macos::menu(item.0.get(), true);
                    if self.recent.is_empty() {
                        self.add(Item(Text::NoRecent, Command::Recent, None));
                    } else {
                        for (i, path) in self.recent.iter().enumerate() {
                            macos::item(&recent_label(path), "", false, false);
                            self.commands.push(Command::OpenRecent(i));
                        }
                        macos::separator();
                        self.add(Item(Text::ClearRecent, Command::ClearRecent, None));
                    }
                    macos::end_submenu();
                }
                Command::Symbols | Command::TableMenu => {}
                _ if item.0 == Text::Preferences => {}
                _ => {
                    self.add(item);
                    if matches!(item.1, Command::NewTypst) {
                        self.add(TEMPLATES);
                    }
                }
            }
        }
    }

    fn rebuild(&mut self, ctx: &Context, language: Language, recent: &[std::path::PathBuf]) {
        self.commands.clear();
        self.enabled.clear();
        self.language = Some(language);
        self.recent = recent.to_owned();
        macos::reset_menu(ctx, language == Language::Chinese);
        if let Some(item) = MENUS[0].2.iter().find(|item| item.0 == Text::Preferences) {
            self.add(*item);
        }
        for &(title, _, items) in MENUS {
            if title == Text::Help {
                macos::window_menu(language == Language::Chinese);
            }
            macos::menu(title.get(), false);
            self.group(items);
        }
        self.enabled.resize(self.commands.len(), true);
    }
}

impl App {
    pub(super) fn update_menu(&mut self, ctx: &Context) {
        if self.mac_menu.language != Some(self.prefs.language)
            || self.mac_menu.recent != self.recent
        {
            self.mac_menu
                .rebuild(ctx, self.prefs.language, &self.recent);
        }
        let blocked = self.closing
            || self.next.is_some()
            || self.inserting()
            || ctx.memory(|m| m.top_modal_layer().is_some())
            || self.presentation.is_some();
        let editing = focused_field(ctx).is_some();
        for (tag, &cmd) in self.mac_menu.commands.iter().enumerate() {
            let enabled = !blocked
                && !matches!(cmd, Command::Recent)
                && (self.enabled(cmd) || editing && matches!(cmd, Command::Text(_)));
            if self.mac_menu.enabled[tag] != enabled {
                macos::enable(tag, enabled);
                self.mac_menu.enabled[tag] = enabled;
            }
        }
    }

    pub(super) fn native_action(
        &mut self,
        ctx: &Context,
        event: macos::Event,
    ) -> anyhow::Result<()> {
        use anyhow::Context as _;
        match event {
            macos::Event::Menu(tag) => {
                if let Some(&cmd) = self.mac_menu.commands.get(tag) {
                    if let Command::Text(key) = cmd
                        && let Some(id) = focused_field(ctx)
                    {
                        self.edit_key = Some((id, key));
                    } else {
                        self.run(cmd, ctx)?;
                    }
                }
            }
            // Each workspace owns one project. Keep all files in a Finder selection.
            macos::Event::Open {
                path,
                additional: true,
            } => {
                crate::platform::new_window(&[path.as_os_str()])
                    .context(Text::NewWindowFailed.get())?;
            }
            macos::Event::Open { path, .. } => self.request(Self::open_action(path), ctx)?,
        }
        Ok(())
    }
}
