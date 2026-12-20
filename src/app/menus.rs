use super::{
    App,
    convert::Format as Output,
    editing::View,
    insert::{Kind, Target},
    toolbar::Icon,
};
use crate::i18n::{self, Text};
use crate::tex::Format;
use eframe::egui::{self, Context as Gui, Key, Modifiers, RichText};

#[derive(Clone, Copy)]
pub(super) enum Command {
    New,
    NewTypst,
    NewWindow,
    Recent,
    OpenRecent(usize),
    ClearRecent,
    QuickOpen,
    Properties,
    Reveal,
    ImportZip,
    PageImage,
    #[cfg(windows)]
    Print,
    Submenu(&'static [Item]),
    Separator,
    Gallery,
    Open,
    OpenFolder,
    Clone,
    Find,
    Insert(Kind),
    Symbols,
    InsertSymbol(&'static crate::app::symbols::Symbol),
    Image,
    TableMenu,
    InsertTable {
        rows: usize,
        cols: usize,
    },
    Settings,
    Sidebar,
    FileNew,
    FolderNew,
    ImportFile,
    CopyProject,
    Archive,
    Convert(Output),
    History,
    Review,
    ToggleReview,
    ImportReview,
    Count,
    Shortcuts,
    Guide,
    FindFile,
    Replace,
    Reverse,
    Back,
    Present,
    Text(Key),
    FinishEditing,
    Forward,
    Save,
    SaveAs,
    Export,
    Close,
    Format(Format),
    View(View),
    Compile,
    AutoCompile,
    RefreshProof,
    CleanCompile,
}
#[derive(Clone, Copy)]
pub(super) struct Item(
    pub(super) Text,
    pub(super) Command,
    pub(super) Option<(Modifiers, Key)>,
);
pub(super) const CTRL: Modifiers = Modifiers::COMMAND;
pub(super) const SHIFT: Modifiers = Modifiers::COMMAND.plus(Modifiers::SHIFT);

impl Item {
    fn shortcut(self) -> Option<egui::KeyboardShortcut> {
        let (mods, key) = self.2.or(match self.1 {
            Command::Text(key) => Some((CTRL, key)),
            _ => None,
        })?;
        Some(egui::KeyboardShortcut::new(mods, key))
    }

    pub(super) fn shortcut_text(self, ctx: &Gui) -> Option<String> {
        self.shortcut().map(|key| ctx.format_shortcut(&key))
    }

    pub(super) fn tooltip(self, ctx: &Gui) -> String {
        match self.shortcut_text(ctx) {
            Some(key) => format!("{}  {key}", self.0.get()),
            None => self.0.get().to_owned(),
        }
    }
}

const LINE: Item = Item(Text::Empty, Command::Separator, None);
const FILE_MENU_PADDING: egui::Vec2 = egui::vec2(5., 2.);
const FILE: &[Item] = &[
    Item(Text::NewLaTeX, Command::New, Some((CTRL, Key::N))),
    Item(Text::NewTypst, Command::NewTypst, None),
    Item(Text::FromTemplate, Command::Gallery, Some((SHIFT, Key::N))),
    Item(Text::NewWindow, Command::NewWindow, None),
    LINE,
    Item(Text::OpenFile, Command::Open, Some((CTRL, Key::O))),
    Item(Text::OpenFolder, Command::OpenFolder, Some((SHIFT, Key::O))),
    Item(Text::Recent, Command::Recent, None),
    Item(Text::QuickOpen, Command::QuickOpen, Some((CTRL, Key::P))),
    LINE,
    Item(Text::Save, Command::Save, Some((CTRL, Key::S))),
    Item(Text::SaveAs, Command::SaveAs, Some((SHIFT, Key::S))),
    LINE,
    Item(Text::FilePropertiesMenu, Command::Properties, None),
    Item(Text::Reveal, Command::Reveal, None),
    Item(
        Text::Project,
        Command::Submenu(&[
            Item(Text::NewFile, Command::FileNew, None),
            Item(Text::NewFolder, Command::FolderNew, None),
            Item(Text::CloneProject, Command::CopyProject, None),
            LINE,
            Item(Text::History, Command::History, None),
            Item(Text::CountMenu, Command::Count, None),
        ]),
        None,
    ),
    LINE,
    Item(
        Text::Import,
        Command::Submenu(&[
            Item(Text::OpenZip, Command::ImportZip, None),
            Item(Text::CloneGit, Command::Clone, None),
            LINE,
            Item(Text::AddFile, Command::ImportFile, None),
            Item(Text::MergeReviews, Command::ImportReview, None),
        ]),
        None,
    ),
    Item(
        Text::Export,
        Command::Submenu(&[
            Item(Text::ExportPdf, Command::Export, None),
            Item(Text::ExportPage, Command::PageImage, None),
            LINE,
            Item(Text::Word, Command::Convert(Output::Word), None),
            Item(Text::OpenDocument, Command::Convert(Output::Odt), None),
            Item(Text::Markdown, Command::Convert(Output::Markdown), None),
            Item(Text::Html, Command::Convert(Output::Html), None),
            Item(Text::Epub, Command::Convert(Output::Epub), None),
            LINE,
            Item(Text::ExportZip, Command::Archive, None),
        ]),
        None,
    ),
    #[cfg(windows)]
    Item(
        Text::Print,
        Command::Print,
        Some((Modifiers::ALT.plus(Modifiers::SHIFT), Key::P)),
    ),
    LINE,
    Item(
        Text::Preferences,
        Command::Settings,
        Some((CTRL, Key::Comma)),
    ),
    Item(Text::CloseWindow, Command::Close, Some((CTRL, Key::W))),
];
const FORMAT: &[Item] = &[
    Item(
        Text::HeadingLevel,
        Command::Submenu(&[
            Item(
                Text::Body,
                Command::Format(Format::Body),
                Some((CTRL, Key::Num0)),
            ),
            Item(
                Text::HeadingOne,
                Command::Format(Format::Section),
                Some((CTRL, Key::Num1)),
            ),
            Item(
                Text::HeadingTwo,
                Command::Format(Format::Subsection),
                Some((CTRL, Key::Num2)),
            ),
            Item(
                Text::HeadingThree,
                Command::Format(Format::Subsubsection),
                Some((CTRL, Key::Num3)),
            ),
            Item(
                Text::Paragraph,
                Command::Format(Format::ParaTitle),
                Some((CTRL, Key::Num4)),
            ),
            Item(
                Text::Subparagraph,
                Command::Format(Format::SubparaTitle),
                Some((CTRL, Key::Num5)),
            ),
        ]),
        None,
    ),
    LINE,
    Item(
        Text::Bold,
        Command::Format(Format::Bold),
        Some((CTRL, Key::B)),
    ),
    Item(
        Text::Italic,
        Command::Format(Format::Italic),
        Some((CTRL, Key::I)),
    ),
    Item(
        Text::Underline,
        Command::Format(Format::Underline),
        Some((CTRL, Key::U)),
    ),
    Item(Text::Monospace, Command::Format(Format::Monospace), None),
    LINE,
    Item(Text::NewParagraph, Command::Format(Format::Paragraph), None),
    Item(Text::LineBreak, Command::Format(Format::LineBreak), None),
    Item(Text::BlankLine, Command::Format(Format::Space), None),
    Item(Text::Centered, Command::Format(Format::Center), None),
    Item(Text::Quote, Command::Format(Format::Quote), None),
    LINE,
    Item(Text::Bullets, Command::Format(Format::List), None),
    Item(Text::Numbered, Command::Format(Format::Numbered), None),
    Item(Text::Nest, Command::Format(Format::Nest), None),
    Item(Text::Unnest, Command::Format(Format::Unnest), None),
    LINE,
    Item(Text::Indent, Command::Format(Format::Indent), None),
    Item(Text::Outdent, Command::Format(Format::Outdent), None),
];
const EDIT: &[Item] = &[
    Item(Text::Undo, Command::Text(Key::Z), None),
    Item(Text::Redo, Command::Text(Key::Y), None),
    Item(Text::Cut, Command::Text(Key::X), None),
    Item(Text::Copy, Command::Text(Key::C), None),
    Item(Text::Paste, Command::Text(Key::V), None),
    Item(Text::SelectAll, Command::Text(Key::A), None),
    Item(Text::FinishEditing, Command::FinishEditing, None),
    Item(Text::FindInFile, Command::FindFile, Some((CTRL, Key::F))),
    Item(Text::FindReplace, Command::Replace, Some((CTRL, Key::H))),
    Item(Text::FindInProject, Command::Find, Some((SHIFT, Key::F))),
];
const INSERT: &[Item] = &[
    Item(
        Text::InlineMathMenu,
        Command::Insert(Kind::Math),
        Some((SHIFT, Key::M)),
    ),
    Item(Text::DisplayMathMenu, Command::Insert(Kind::Display), None),
    Item(Text::MathSymbols, Command::Symbols, None),
    LINE,
    Item(
        Text::LinkMenu,
        Command::Insert(Kind::Link),
        Some((CTRL, Key::K)),
    ),
    Item(Text::LabelMenu, Command::Insert(Kind::Label), None),
    Item(
        Text::CrossReferenceMenu,
        Command::Insert(Kind::Reference),
        None,
    ),
    Item(
        Text::CitationMenu,
        Command::Insert(Kind::Citation),
        Some((SHIFT, Key::J)),
    ),
    LINE,
    Item(Text::Image, Command::Image, None),
    Item(Text::Table, Command::TableMenu, None),
    LINE,
    Item(
        Text::Comment,
        Command::Review,
        Some((CTRL.plus(Modifiers::ALT), Key::M)),
    ),
];
const HELP: &[Item] = &[
    Item(
        Text::Shortcuts,
        Command::Shortcuts,
        Some((Modifiers::NONE, Key::F1)),
    ),
    Item(Text::Guide, Command::Guide, None),
];
pub(super) const REVERSE: Item = Item(
    Text::GoToSource,
    Command::Reverse,
    Some((CTRL.plus(Modifiers::ALT), Key::J)),
);
pub(super) const BACK: Item = Item(
    Text::Back,
    Command::Back,
    Some((Modifiers::ALT, Key::ArrowLeft)),
);
pub(super) const COMPILE: Item = Item(Text::Recompile, Command::Compile, Some((CTRL, Key::Enter)));
const VIEW: &[Item] = &[
    Item(Text::SourceOnly, Command::View(View::Source), None),
    Item(Text::SplitView, Command::View(View::Split), None),
    Item(Text::PreviewOnly, Command::View(View::Proof), None),
    Item(
        Text::ReviewMode,
        Command::ToggleReview,
        Some((SHIFT, Key::E)),
    ),
    Item(
        Text::ShowSidebar,
        Command::Sidebar,
        Some((Modifiers::NONE, Key::F9)),
    ),
    Item(Text::GoToPreview, Command::Forward, Some((CTRL, Key::J))),
    REVERSE,
    BACK,
    Item(
        Text::Presentation,
        Command::Present,
        Some((Modifiers::NONE, Key::F5)),
    ),
    COMPILE,
    Item(Text::AutoCompile, Command::AutoCompile, None),
    Item(Text::CleanCompile, Command::CleanCompile, None),
];

pub(super) const MENUS: &[(Text, Key, &[Item])] = &[
    (Text::File, Key::F, FILE),
    (Text::Edit, Key::E, EDIT),
    (Text::Format, Key::O, FORMAT),
    (Text::Insert, Key::I, INSERT),
    (Text::View, Key::V, VIEW),
    (Text::Help, Key::H, HELP),
];
fn table_size_menu(ui: &mut egui::Ui) -> Option<Command> {
    const CELL: f32 = 20.;
    let side = 10;
    let (grid, _) =
        ui.allocate_exact_size(egui::Vec2::splat(CELL * side as f32), egui::Sense::hover());
    let mut hovered = None;
    let mut focused = None;
    let mut cells = Vec::with_capacity(side * side);
    for row in 1..=side {
        for col in 1..=side {
            let origin = grid.min + egui::vec2((col - 1) as f32, (row - 1) as f32) * CELL;
            let rect = egui::Rect::from_min_size(origin, egui::Vec2::splat(CELL));
            let response = ui.interact(rect, ui.id().with((row, col)), egui::Sense::click());
            response.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    true,
                    i18n::table_size(row, col),
                )
            });
            if response.clicked() {
                ui.close_kind(egui::UiKind::Menu);
                return Some(Command::InsertTable {
                    rows: row,
                    cols: col,
                });
            }
            if response.hovered() {
                hovered = Some((row, col));
            }
            if response.has_focus() {
                focused = Some((row, col));
            }
            cells.push((row, col, rect));
        }
    }
    let size = hovered.or(focused);
    let visuals = ui.visuals();
    for (row, col, rect) in cells {
        let active = size.is_some_and(|(rows, cols)| row <= rows && col <= cols);
        let (fill, edge) = if active {
            (visuals.selection.bg_fill, visuals.hyperlink_color)
        } else {
            (
                visuals.extreme_bg_color,
                visuals.widgets.noninteractive.bg_stroke.color,
            )
        };
        ui.painter().rect(
            rect.shrink(1.),
            2.,
            fill,
            egui::Stroke::new(1.0_f32, edge),
            egui::StrokeKind::Inside,
        );
    }
    ui.small(size.map_or_else(
        || Text::SelectTableSize.get().into(),
        |(r, c)| i18n::table_size(r, c),
    ));
    None
}

pub(super) fn menu_commands(items: &[Item]) -> impl Iterator<Item = &Item> {
    let mut levels = vec![items.iter()];
    std::iter::from_fn(move || {
        loop {
            match levels.last_mut()?.next() {
                Some(Item(_, Command::Submenu(children), _)) => levels.push(children.iter()),
                Some(item) => return Some(item),
                None => {
                    levels.pop();
                }
            }
        }
    })
}

pub(super) fn shortcut(events: &[egui::Event]) -> Option<(usize, Command)> {
    // Build the shortcut list once. Ordinary typing never opens a menu or
    // needs its localized labels, submenus or keyboard-focus checks.
    static BINDINGS: std::sync::LazyLock<Vec<(Modifiers, Key, Command)>> =
        std::sync::LazyLock::new(|| {
            MENUS
                .iter()
                .flat_map(|(_, _, items)| menu_commands(items))
                .filter_map(|item| item.2.map(|(mods, key)| (mods, key, item.1)))
                .collect()
        });
    events.iter().enumerate().find_map(|(index, event)| {
        let egui::Event::Key {
            key,
            modifiers,
            pressed: true,
            ..
        } = event
        else {
            return None;
        };
        BINDINGS.iter().find_map(|&(mods, k, cmd)| {
            (*key == k && modifiers.matches_exact(mods)).then_some((index, cmd))
        })
    })
}

#[test]
fn shortcuts_keep_event_order_and_require_exact_modifiers() {
    let press = |modifiers| egui::Event::Key {
        key: Key::S,
        physical_key: None,
        pressed: true,
        modifiers,
        repeat: false,
    };
    assert!(shortcut(&[press(CTRL.plus(Modifiers::ALT))]).is_none());
    assert!(matches!(
        shortcut(&[press(SHIFT), press(CTRL)]),
        Some((0, Command::SaveAs))
    ));
    assert!(matches!(
        shortcut(&[press(Modifiers::NONE), press(CTRL)]),
        Some((1, Command::Save))
    ));
}

#[test]
fn menu_shortcuts_are_unique() {
    let mut owners = std::collections::HashMap::new();
    for item in MENUS.iter().flat_map(|(_, _, items)| menu_commands(items)) {
        if let Some(shortcut) = item.shortcut()
            && let Some(previous) = owners.insert(shortcut, item.0.get())
        {
            panic!(
                "{shortcut:?} is bound to both {previous} and {}",
                item.0.get()
            );
        }
    }
}

impl App {
    fn menu_items(&mut self, ui: &mut egui::Ui, name: Text, items: &[Item]) -> Option<Command> {
        let paper = self
            .editor
            .as_ref()
            .is_some_and(|e| Target::on_paper(e, self.view, self.blank_start));
        let padded = matches!(name, Text::File | Text::Format | Text::Insert);
        if padded {
            ui.spacing_mut().button_padding = FILE_MENU_PADDING;
        }
        if name == Text::Insert
            && let Some(e) = &self.editor
        {
            let target = if !paper {
                Text::InsertAtCursor.get()
            } else if self.blank_start || e.block.is_some() || e.inline.is_some() {
                Text::InsertOnPage.get()
            } else {
                Text::PickBody.get()
            };
            ui.small(target);
            ui.separator();
        }
        for item in items {
            match item.1 {
                Command::Insert(kind) if paper && kind.paper().is_none() => {
                    continue;
                }
                Command::Image if !paper && self.enabled(Command::Image) => {
                    let action = ui
                        .menu_button(Text::Image.get(), |ui| {
                            if ui.button(Text::ImagePath.get()).clicked() {
                                Some(Command::Insert(Kind::FigurePath))
                            } else if ui.button(Text::ChooseImage.get()).clicked() {
                                Some(Command::Image)
                            } else {
                                None
                            }
                        })
                        .inner
                        .flatten();
                    if let Some(action) = action {
                        ui.close_kind(egui::UiKind::Menu);
                        return Some(action);
                    }
                    continue;
                }
                Command::Symbols if self.enabled(item.1) => {
                    if let Some(symbol) = ui
                        .menu_button(item.0.get(), |ui| self.symbols.show(ui))
                        .inner
                        .flatten()
                    {
                        ui.close_kind(egui::UiKind::Menu);
                        return Some(Command::InsertSymbol(symbol));
                    }
                    continue;
                }
                Command::TableMenu if self.enabled(item.1) => {
                    if let Some(size) = ui
                        .menu_button(item.0.get(), table_size_menu)
                        .inner
                        .flatten()
                    {
                        ui.close_kind(egui::UiKind::Menu);
                        return Some(size);
                    }
                    continue;
                }
                Command::Separator => {
                    ui.separator();
                    continue;
                }
                Command::Submenu(children) => {
                    let menu = ui.menu_button(item.0.get(), |ui| {
                        ui.set_min_width(210.);
                        self.menu_items(ui, name, children)
                    });
                    if let Some(cmd) = menu.inner.flatten() {
                        ui.close_kind(egui::UiKind::Menu);
                        return Some(cmd);
                    }
                    continue;
                }
                Command::Recent => {
                    let menu = ui.menu_button(item.0.get(), |ui| {
                        ui.spacing_mut().button_padding = FILE_MENU_PADDING;
                        ui.set_min_width(230.);
                        ui.set_max_width(430.);
                        if self.recent.is_empty() {
                            ui.add_enabled(false, egui::Button::new(Text::NoRecent.get()));
                            return None;
                        }
                        for (i, path) in self.recent.iter().enumerate() {
                            let name = path
                                .file_name()
                                .unwrap_or(path.as_os_str())
                                .to_string_lossy();
                            let parent = path
                                .parent()
                                .and_then(|p| p.file_name())
                                .unwrap_or_default();
                            let label = format!("{name}   ·   {}", parent.to_string_lossy());
                            if ui
                                .add(egui::Button::new(label).truncate())
                                .on_hover_text(crate::project::display_path(path))
                                .clicked()
                            {
                                ui.close_kind(egui::UiKind::Menu);
                                return Some(Command::OpenRecent(i));
                            }
                        }
                        ui.separator();
                        if ui.button(Text::ClearRecent.get()).clicked() {
                            ui.close_kind(egui::UiKind::Menu);
                            return Some(Command::ClearRecent);
                        }
                        None
                    });
                    if let Some(cmd) = menu.inner.flatten() {
                        ui.close_kind(egui::UiKind::Menu);
                        return Some(cmd);
                    }
                    continue;
                }
                _ => {}
            }
            if matches!(
                item.1,
                Command::Text(Key::A) | Command::ToggleReview | Command::Compile
            ) {
                ui.separator();
            }
            let label = match item.1 {
                Command::Insert(_) if !paper => item.0.get().trim_end_matches('…'),
                Command::Image if paper => Text::ImageMenu.get(),
                Command::SaveAs
                    if self
                        .editor
                        .as_ref()
                        .is_some_and(|e| e.reviewing && e.untitled.is_none()) =>
                {
                    Text::SaveAcceptedAs.get()
                }
                Command::SaveAs if self.editor.as_ref().is_some_and(|e| e.untitled.is_none()) => {
                    Text::SaveSourceAs.get()
                }
                Command::Export if self.editor.as_ref().is_some_and(|e| e.reviewing) => {
                    Text::AcceptedPdf.get()
                }
                Command::PageImage if self.editor.as_ref().is_some_and(|e| e.reviewing) => {
                    Text::SuggestedPage.get()
                }
                #[cfg(windows)]
                Command::Print if self.editor.as_ref().is_some_and(|e| e.reviewing) => {
                    Text::PrintAccepted.get()
                }
                _ => item.0.get(),
            };
            let mut btn = egui::Button::new(label).frame(padded).selected(
                matches!(item.1,Command::View(v) if v==self.view)
                    || matches!(item.1, Command::ToggleReview)
                        && self.editor.as_ref().is_some_and(|e| e.reviewing)
                    || matches!(item.1, Command::AutoCompile)
                        && self.editor.as_ref().is_some_and(|e| {
                            if e.paper_cursor
                                || self.view == View::Proof
                                || self.groups.resource.is_some()
                            {
                                e.automatic()
                            } else {
                                e.target_automatic(&e.source_target(&e.file))
                            }
                        })
                    || matches!(item.1, Command::Sidebar) && self.prefs.sidebar,
            );
            if let Some(shortcut) = item.shortcut_text(ui.ctx()) {
                btn = btn.shortcut_text(shortcut);
            }
            let response = ui.add_enabled(self.enabled(item.1), btn);
            let response = match item.1 {
                Command::PageImage => response.on_hover_text(Text::PageImageHint.get()),
                Command::Convert(_) if self.editor.as_ref().is_some_and(|e| e.reviewing) => {
                    response.on_hover_text(Text::ConvertAccepted.get())
                }
                Command::Convert(Output::Markdown) => {
                    response.on_hover_text(Text::ConvertMarkdown.get())
                }
                Command::Convert(_) => response.on_hover_text(Text::ConvertPandoc.get()),
                Command::Format(_) if self.editor.as_ref().is_some_and(|e| e.typst_source()) => {
                    response
                }
                Command::Format(Format::Body) => response.on_hover_text(Text::BodyHint.get()),
                Command::Format(Format::Section) => response.on_hover_text(Text::SectionHint.get()),
                Command::Format(Format::Subsection) => {
                    response.on_hover_text(Text::SubsectionHint.get())
                }
                Command::Format(Format::Subsubsection) => {
                    response.on_hover_text(Text::SubsubsectionHint.get())
                }
                Command::Format(Format::ParaTitle) => {
                    response.on_hover_text(Text::ParagraphHint.get())
                }
                Command::Format(Format::SubparaTitle) => {
                    response.on_hover_text(Text::SubparagraphHint.get())
                }
                Command::Format(Format::LineBreak) => {
                    response.on_hover_text(Text::LineBreakHint.get())
                }
                Command::Format(Format::Space) => response.on_hover_text(Text::BlankLineHint.get()),
                _ => response,
            };
            if response.clicked() {
                ui.close_kind(egui::UiKind::Menu);
                return Some(item.1);
            }
        }
        None
    }
    fn menu_titles(&mut self, ui: &mut egui::Ui, cmd: &mut Option<Command>) {
        let ctx = ui.ctx().clone();
        // Resolve the whole bar before painting a popup so hovering in either
        // direction can only render one menu in this frame.
        let buttons = ui
            .scope(|ui| {
                ui.spacing_mut().button_padding = egui::vec2(8., 1.);
                ui.spacing_mut().item_spacing.x = 0.;
                MENUS
                    .iter()
                    .map(|&(name, key, _)| {
                        let title = match self.prefs.language {
                            i18n::Language::Chinese => {
                                RichText::new(format!("{}({})", name.get(), key.name()))
                            }
                            i18n::Language::English => RichText::new(name.get()),
                        };
                        ui.add(egui::Button::new(title.size(13.)).corner_radius(5))
                            .on_hover_ui(|ui| {
                                ui.label(format!("Alt+{}", key.name()));
                            })
                    })
                    .collect::<Vec<_>>()
            })
            .inner;
        let popup_id = egui::Popup::default_response_id;
        let open = buttons
            .iter()
            .any(|b| egui::Popup::is_id_open(&ctx, popup_id(b)));
        let shortcut = ctx
            .input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Key {
                        key,
                        pressed: true,
                        repeat: false,
                        modifiers,
                        ..
                    } if modifiers.matches_exact(Modifiers::ALT) => Some(*key),
                    _ => None,
                })
            })
            .filter(|_| {
                ctx.memory(|m| m.top_modal_layer().is_none())
                    && (open || !egui::Popup::is_any_open(&ctx))
            });
        if let Some((button, _)) = buttons
            .iter()
            .zip(MENUS)
            .find(|(button, (_, key, _))| button.clicked() || shortcut == Some(*key))
        {
            if let Some(key) = shortcut {
                ctx.input_mut(|i| i.consume_key(Modifiers::ALT, key));
            }
            egui::Popup::toggle_id(&ctx, popup_id(button));
        } else if open
            && ctx.input(|i| i.pointer.delta() != egui::Vec2::ZERO)
            && let Some(button) = buttons.iter().find(|b| b.hovered())
        {
            egui::Popup::open_id(&ctx, popup_id(button));
        }
        let mut file_open = false;
        for (button, &(name, _, items)) in buttons.iter().zip(MENUS) {
            let menu = egui::Popup::menu(button).open_memory(None);
            if !menu.is_open() {
                continue;
            }
            if name == Text::File {
                file_open = true;
                if !self.file_menu_open {
                    self.recent = crate::app::recent::load();
                }
            }
            button.clone().highlight();
            menu.show(|ui| {
                ui.set_min_width(203.);
                ui.spacing_mut().button_padding = egui::vec2(10., 5.);
                let height = ctx.screen_rect().height() - 60.;
                ui.set_max_height(height);
                egui::ScrollArea::vertical()
                    .id_salt(name)
                    .max_height(height)
                    .show(ui, |ui| {
                        if let Some(action) = self.menu_items(ui, name, items) {
                            *cmd = Some(action);
                        }
                    });
            });
            self.menu_open = egui::Popup::is_id_open(&ctx, popup_id(button));
            break;
        }
        self.file_menu_open = file_open && self.menu_open;
    }

    pub fn header(&mut self, ctx: &Gui) {
        let mut cmd = None;
        self.menu_open = false;
        egui::TopBottomPanel::top("menu")
            .exact_height(29.)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(super::theme::CHROME)
                    .inner_margin(egui::Margin {
                        left: super::theme::GUTTER,
                        right: 4,
                        top: 3,
                        bottom: 3,
                    }),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().interact_size.y = 23.;
                egui::MenuBar::new().ui(ui, |ui| {
                    ui.spacing_mut().button_padding = egui::vec2(5., 1.);
                    ui.spacing_mut().item_spacing.x = 1.;
                    let enabled = self.editor.is_some();
                    let sidebar = ui
                        .add_enabled_ui(enabled, |ui| {
                            Icon::Sidebar.button(
                                ui,
                                "",
                                Text::ToggleSidebar.get(),
                                self.prefs.sidebar,
                            )
                        })
                        .inner;
                    if sidebar.clicked() {
                        cmd = Some(Command::Sidebar);
                    }
                    ui.painter().vline(
                        ui.painter().round_to_pixel_center(sidebar.rect.right()),
                        sidebar.rect.y_range(),
                        (
                            1. / ui.ctx().pixels_per_point(),
                            super::theme::PANEL_EDGE.color,
                        ),
                    );
                    self.menu_titles(ui, &mut cmd);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        for (view, label) in [
                            (View::Proof, Text::Preview.get()),
                            (View::Split, Text::Split.get()),
                            (View::Source, Text::Source.get()),
                        ] {
                            let selected = view == self.view;
                            let button = egui::Button::new(RichText::new(label).size(13.))
                                .selected(selected)
                                .corner_radius(5);
                            if ui.add_enabled(enabled, button).clicked()
                                && (!selected || view == View::Split)
                            {
                                cmd = Some(Command::View(view));
                            }
                        }
                    });
                });
            });
        if let Some(cmd) = cmd {
            let r = self.run(cmd, ctx);
            self.record(r);
        }
    }
}
