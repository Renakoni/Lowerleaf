use super::{
    App,
    convert::Format as Output,
    editing::View,
    insert::{Kind, Target},
    toolbar::Icon,
};
use crate::tex::Format;
use eframe::egui::{self, Context as Gui, Key, Modifiers, RichText};

#[derive(Clone, Copy)]
pub(super) enum Command {
    New,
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
}
#[derive(Clone, Copy)]
pub(super) struct Item(
    pub(super) &'static str,
    pub(super) Command,
    pub(super) Option<(Modifiers, Key)>,
);
pub(super) const CTRL: Modifiers = Modifiers::COMMAND;
pub(super) const SHIFT: Modifiers = Modifiers::COMMAND.plus(Modifiers::SHIFT);
const LINE: Item = Item("", Command::Separator, None);
const FILE_MENU_PADDING: egui::Vec2 = egui::vec2(5., 2.);
const FILE: &[Item] = &[
    Item("新建文稿", Command::New, Some((CTRL, Key::N))),
    Item("从模板新建…", Command::Gallery, Some((SHIFT, Key::N))),
    Item("新建窗口", Command::NewWindow, None),
    LINE,
    Item("打开文件…", Command::Open, Some((CTRL, Key::O))),
    Item(
        "打开工程文件夹…",
        Command::OpenFolder,
        Some((SHIFT, Key::O)),
    ),
    Item("最近打开", Command::Recent, None),
    Item(
        "快速打开工程文件…",
        Command::QuickOpen,
        Some((CTRL, Key::P)),
    ),
    LINE,
    Item("保存", Command::Save, Some((CTRL, Key::S))),
    Item("另存为…", Command::SaveAs, Some((SHIFT, Key::S))),
    LINE,
    Item("文件属性…", Command::Properties, None),
    Item("打开文件位置", Command::Reveal, None),
    Item(
        "工程",
        Command::Submenu(&[
            Item("新建工程文件…", Command::FileNew, None),
            Item("新建文件夹…", Command::FolderNew, None),
            Item("创建工程副本…", Command::CopyProject, None),
            LINE,
            Item("版本历史", Command::History, None),
            Item("字数统计…", Command::Count, None),
        ]),
        None,
    ),
    LINE,
    Item(
        "导入",
        Command::Submenu(&[
            Item("打开 LaTeX 工程 ZIP…", Command::ImportZip, None),
            Item("从 Git 克隆工程…", Command::Clone, None),
            LINE,
            Item("添加文件到当前工程…", Command::ImportFile, None),
            Item("合并审阅意见 ZIP…", Command::ImportReview, None),
        ]),
        None,
    ),
    Item(
        "导出",
        Command::Submenu(&[
            Item("排版稿 PDF…", Command::Export, None),
            Item("当前页 PNG…", Command::PageImage, None),
            LINE,
            Item("Word（.docx）…", Command::Convert(Output::Word), None),
            Item("OpenDocument（.odt）…", Command::Convert(Output::Odt), None),
            Item("Markdown…", Command::Convert(Output::Markdown), None),
            Item("HTML…", Command::Convert(Output::Html), None),
            Item("EPUB 电子书…", Command::Convert(Output::Epub), None),
            LINE,
            Item("LaTeX 工程 ZIP（含审阅记录）…", Command::Archive, None),
        ]),
        None,
    ),
    #[cfg(windows)]
    Item(
        "打印…",
        Command::Print,
        Some((Modifiers::ALT.plus(Modifiers::SHIFT), Key::P)),
    ),
    LINE,
    Item("偏好设置…", Command::Settings, Some((CTRL, Key::Comma))),
    Item("关闭窗口", Command::Close, Some((CTRL, Key::W))),
];
const FORMAT: &[Item] = &[
    Item(
        "标题层级",
        Command::Submenu(&[
            Item(
                "正文",
                Command::Format(Format::Body),
                Some((CTRL, Key::Num0)),
            ),
            Item(
                "一级标题",
                Command::Format(Format::Section),
                Some((CTRL, Key::Num1)),
            ),
            Item(
                "二级标题",
                Command::Format(Format::Subsection),
                Some((CTRL, Key::Num2)),
            ),
            Item(
                "三级标题",
                Command::Format(Format::Subsubsection),
                Some((CTRL, Key::Num3)),
            ),
            Item(
                "段标题",
                Command::Format(Format::ParaTitle),
                Some((CTRL, Key::Num4)),
            ),
            Item(
                "子段标题",
                Command::Format(Format::SubparaTitle),
                Some((CTRL, Key::Num5)),
            ),
        ]),
        None,
    ),
    LINE,
    Item("粗体", Command::Format(Format::Bold), Some((CTRL, Key::B))),
    Item(
        "斜体",
        Command::Format(Format::Italic),
        Some((CTRL, Key::I)),
    ),
    Item(
        "下划线",
        Command::Format(Format::Underline),
        Some((CTRL, Key::U)),
    ),
    Item("等宽文字", Command::Format(Format::Monospace), None),
    LINE,
    Item("另起一段", Command::Format(Format::Paragraph), None),
    Item("换行", Command::Format(Format::LineBreak), None),
    Item("插入一行留白", Command::Format(Format::Space), None),
    Item("居中段落", Command::Format(Format::Center), None),
    Item("引用段落", Command::Format(Format::Quote), None),
    LINE,
    Item("项目列表", Command::Format(Format::List), None),
    Item("编号列表", Command::Format(Format::Numbered), None),
    Item("增加列表层级", Command::Format(Format::Nest), None),
    Item("减少列表层级", Command::Format(Format::Unnest), None),
    LINE,
    Item("增加源码缩进", Command::Format(Format::Indent), None),
    Item("减少源码缩进", Command::Format(Format::Outdent), None),
];
const EDIT: &[Item] = &[
    Item("撤销", Command::Text(Key::Z), None),
    Item("重做", Command::Text(Key::Y), None),
    Item("剪切", Command::Text(Key::X), None),
    Item("复制", Command::Text(Key::C), None),
    Item("粘贴", Command::Text(Key::V), None),
    Item("全选", Command::Text(Key::A), None),
    Item("完成排版页编辑", Command::FinishEditing, None),
    Item("在当前文件中查找", Command::FindFile, Some((CTRL, Key::F))),
    Item("在工程中查找", Command::Find, Some((SHIFT, Key::F))),
];
const INSERT: &[Item] = &[
    Item(
        "行内公式…",
        Command::Insert(Kind::Math),
        Some((SHIFT, Key::M)),
    ),
    Item("独立公式…", Command::Insert(Kind::Display), None),
    Item("数学符号", Command::Symbols, None),
    LINE,
    Item("超链接…", Command::Insert(Kind::Link), Some((CTRL, Key::K))),
    Item("标签…", Command::Insert(Kind::Label), None),
    Item("交叉引用…", Command::Insert(Kind::Reference), None),
    Item(
        "文献引用…",
        Command::Insert(Kind::Citation),
        Some((SHIFT, Key::J)),
    ),
    LINE,
    Item("图片", Command::Image, None),
    Item("表格", Command::TableMenu, None),
    LINE,
    Item(
        "批注",
        Command::Review,
        Some((CTRL.plus(Modifiers::ALT), Key::M)),
    ),
];
const HELP: &[Item] = &[
    Item(
        "键盘快捷键",
        Command::Shortcuts,
        Some((Modifiers::NONE, Key::F1)),
    ),
    Item("LaTeX 使用指南 ↗", Command::Guide, None),
];
const VIEW: &[Item] = &[
    Item("仅源码", Command::View(View::Source), None),
    Item("源码与排版", Command::View(View::Split), None),
    Item("仅排版", Command::View(View::Proof), None),
    Item("审阅视图", Command::ToggleReview, Some((SHIFT, Key::E))),
    Item(
        "显示侧栏",
        Command::Sidebar,
        Some((Modifiers::NONE, Key::F9)),
    ),
    Item("定位到排版页", Command::Forward, Some((CTRL, Key::J))),
    Item("重新排版", Command::Compile, Some((CTRL, Key::Enter))),
];

pub(super) const MENUS: &[(&str, &[Item])] = &[
    ("文件", FILE),
    ("编辑", EDIT),
    ("格式", FORMAT),
    ("插入", INSERT),
    ("视图", VIEW),
    ("帮助", HELP),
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
                    format!("{row} 行 × {col} 列"),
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
    ui.small(size.map_or_else(|| "选择行列数".into(), |(r, c)| format!("{r} 行 × {c} 列")));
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

impl App {
    fn menu_items(&mut self, ui: &mut egui::Ui, name: &str, items: &[Item]) -> Option<Command> {
        let paper = self
            .editor
            .as_ref()
            .is_some_and(|e| Target::on_paper(e, self.view, self.blank_start));
        let padded = matches!(name, "文件" | "格式" | "插入");
        if padded {
            ui.spacing_mut().button_padding = FILE_MENU_PADDING;
        }
        if name == "插入"
            && let Some(e) = &self.editor
        {
            let target = if !paper {
                "插入到源码光标处"
            } else if self.blank_start || e.block.is_some() || e.inline.is_some() {
                "插入到排版正文"
            } else {
                "请点选可编辑的排版正文"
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
                        .menu_button("图片", |ui| {
                            if ui.button("填写图片路径").clicked() {
                                Some(Command::Insert(Kind::FigurePath))
                            } else if ui.button("选择图片文件…").clicked() {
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
                        .menu_button(item.0, |ui| self.symbols.show(ui))
                        .inner
                        .flatten()
                    {
                        ui.close_kind(egui::UiKind::Menu);
                        return Some(Command::InsertSymbol(symbol));
                    }
                    continue;
                }
                Command::TableMenu if self.enabled(item.1) => {
                    if let Some(size) = ui.menu_button(item.0, table_size_menu).inner.flatten() {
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
                    let menu = ui.menu_button(item.0, |ui| {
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
                    let menu = ui.menu_button(item.0, |ui| {
                        ui.spacing_mut().button_padding = FILE_MENU_PADDING;
                        ui.set_min_width(230.);
                        ui.set_max_width(430.);
                        if self.recent.is_empty() {
                            ui.add_enabled(false, egui::Button::new("暂无最近打开记录"));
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
                        if ui.button("清空最近打开记录").clicked() {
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
                Command::Insert(_) if !paper => item.0.trim_end_matches('…'),
                Command::Image if paper => "图片…",
                Command::SaveAs
                    if self
                        .editor
                        .as_ref()
                        .is_some_and(|e| e.reviewing && e.untitled.is_none()) =>
                {
                    "已接受的源文件另存为…"
                }
                Command::SaveAs if self.editor.as_ref().is_some_and(|e| e.untitled.is_none()) => {
                    "当前源文件另存为…"
                }
                Command::Export if self.editor.as_ref().is_some_and(|e| e.reviewing) => {
                    "已接受稿 PDF…"
                }
                Command::PageImage if self.editor.as_ref().is_some_and(|e| e.reviewing) => {
                    "当前建议稿页面 PNG…"
                }
                #[cfg(windows)]
                Command::Print if self.editor.as_ref().is_some_and(|e| e.reviewing) => {
                    "打印已接受稿…"
                }
                _ => item.0,
            };
            let mut btn = egui::Button::new(label).frame(padded).selected(
                matches!(item.1,Command::View(v) if v==self.view)
                    || matches!(item.1, Command::ToggleReview)
                        && self.editor.as_ref().is_some_and(|e| e.reviewing)
                    || matches!(item.1, Command::Sidebar) && self.prefs.sidebar,
            );
            if let Some((mods, key)) = item.2.or(match item.1 {
                Command::Text(k) => Some((CTRL, k)),
                _ => None,
            }) {
                btn = btn.shortcut_text(
                    ui.ctx()
                        .format_shortcut(&egui::KeyboardShortcut::new(mods, key)),
                );
            }
            let response = ui.add_enabled(self.enabled(item.1), btn);
            let response = match item.1 {
                Command::PageImage => response
                    .on_hover_text("导出当前页的排版图像，保留公式和插图。审阅标记属于屏幕视图。"),
                Command::Convert(_) if self.editor.as_ref().is_some_and(|e| e.reviewing) => {
                    response.on_hover_text("使用本机 Pandoc 转换已接受的源码")
                }
                Command::Convert(Output::Markdown) => {
                    response.on_hover_text("使用本机 Pandoc 转换，图片沿用工程内的相对路径")
                }
                Command::Convert(_) => response.on_hover_text("使用本机 Pandoc 转换文稿"),
                Command::Format(Format::Body) => response.on_hover_text("将标题还原为正文"),
                Command::Format(Format::Section) => response.on_hover_text(r"节 · \section"),
                Command::Format(Format::Subsection) => {
                    response.on_hover_text(r"小节 · \subsection")
                }
                Command::Format(Format::Subsubsection) => {
                    response.on_hover_text(r"子小节 · \subsubsection")
                }
                Command::Format(Format::ParaTitle) => {
                    response.on_hover_text(r"\paragraph · 标准 article 中与后文接排")
                }
                Command::Format(Format::SubparaTitle) => {
                    response.on_hover_text(r"\subparagraph · 标准 article 中缩进并与后文接排")
                }
                Command::Format(Format::LineBreak) => {
                    response.on_hover_text("Shift+Enter 在正文中换行，在标题中进入正文")
                }
                Command::Format(Format::Space) => {
                    response.on_hover_text("在最终排版中留出一行高度")
                }
                _ => response,
            };
            if response.clicked() {
                ui.close_kind(egui::UiKind::Menu);
                return Some(item.1);
            }
        }
        None
    }
    pub fn header(&mut self, ctx: &Gui) {
        let mut cmd = None;
        self.menu_open = false;
        egui::TopBottomPanel::top("menu")
            .exact_height(22.)
            .frame(
                egui::Frame::new()
                    .fill(super::theme::CHROME)
                    .inner_margin(egui::Margin {
                        left: 0,
                        right: 4,
                        top: 1,
                        bottom: 1,
                    }),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().interact_size.y = 20.;
                egui::MenuBar::new().ui(ui, |ui| {
                    ui.spacing_mut().button_padding = egui::vec2(5., 1.);
                    ui.spacing_mut().item_spacing.x = 1.;
                    let enabled = self.editor.is_some();
                    let sidebar = ui
                        .add_enabled_ui(enabled, |ui| {
                            Icon::Sidebar.button(ui, "", "显示或收起侧栏 · F9", self.prefs.sidebar)
                        })
                        .inner;
                    if sidebar.clicked() {
                        cmd = Some(Command::Sidebar);
                    }
                    let divider = ui.visuals().widgets.noninteractive.bg_stroke;
                    ui.painter().vline(
                        sidebar.rect.right() - divider.width * 0.5,
                        sidebar.rect.y_range().expand(1.),
                        divider,
                    );
                    for &(name, items) in MENUS {
                        let menu = ui.menu_button(RichText::new(name).size(14.), |ui| {
                            if name == "文件" && !self.file_menu_open {
                                self.recent = crate::app::recent::load();
                            }
                            ui.set_min_width(203.);
                            ui.spacing_mut().button_padding = egui::vec2(10., 5.);
                            let height = ctx.screen_rect().height() - 60.;
                            ui.set_max_height(height);
                            egui::ScrollArea::vertical()
                                .id_salt(name)
                                .max_height(height)
                                .show(ui, |ui| {
                                    if let Some(action) = self.menu_items(ui, name, items) {
                                        cmd = Some(action);
                                    }
                                });
                        });
                        self.menu_open |= menu.inner.is_some();
                        if name == "文件" {
                            self.file_menu_open = menu.inner.is_some();
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        for (view, label) in [
                            (View::Proof, "排版"),
                            (View::Split, "分栏"),
                            (View::Source, "源码"),
                        ] {
                            let selected = view == self.view;
                            let button = egui::Button::new(RichText::new(label).size(13.))
                                .selected(selected)
                                .corner_radius(3);
                            if ui.add_enabled(enabled, button).clicked() && !selected {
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
