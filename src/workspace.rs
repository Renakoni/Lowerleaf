use crate::convert::Format as Output;
use crate::{
    draft::{self, Draft, Template},
    editor::Editor,
    insert::{self, Kind, Target},
    preferences::{Preferences, Settings},
    writing::{self, Format},
};
use anyhow::{Context, Result, ensure};
use eframe::egui::{self, Context as Gui, Key, Modifiers, RichText};
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum View {
    Source,
    Split,
    Proof,
}

enum Next {
    New(Template),
    Open(PathBuf),
    Folder(PathBuf),
    Import(PathBuf),
    Close,
}

#[derive(Clone, Copy)]
enum Command {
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
    InsertSymbol(&'static crate::symbols::Symbol),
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
struct Item(&'static str, Command, Option<(Modifiers, Key)>);
const CTRL: Modifiers = Modifiers::COMMAND;
const SHIFT: Modifiers = Modifiers::COMMAND.plus(Modifiers::SHIFT);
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

const MENUS: &[(&str, &[Item])] = &[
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
                ui.close_menu();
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

fn menu_commands(items: &[Item]) -> impl Iterator<Item = &Item> {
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
enum Info {
    Shortcuts,
    Count(usize, usize, usize),
    Properties(&'static str),
}
pub struct App {
    pub editor: Option<Editor>,
    pub view: View,
    pub focus: bool,
    pub format: Option<Format>,
    pub zoom: f32,
    pub details: bool,
    pub message: Option<String>,
    pub nav: crate::navigator::Navigator,
    pub versions: crate::versions::Versions,
    pub blank_start: bool,
    menu_open: bool,
    pub prefs: Preferences,
    recent: Vec<PathBuf>,
    file_menu_open: bool,
    form: Option<insert::PaperForm>,
    pub(crate) paper_table: Option<insert::PaperTable>,
    symbols: crate::symbols::Palette,
    settings: Option<Settings>,
    convert: Option<crate::convert::Convert>,
    info: Option<Info>,
    edit_key: Option<(egui::Id, Key)>,
    pub(crate) proof_history: Option<(PathBuf, String)>,
    pdf_task: Option<std::sync::mpsc::Receiver<Result<String>>>,
    next: Option<Next>,
    gallery: bool,
    closing: bool,
    title: String,
    queued_keys: Vec<egui::Event>,
}

impl App {
    pub fn start(ctx: &Gui, entry: Option<PathBuf>) -> Self {
        let mut app = Self {
            editor: None,
            view: View::Source,
            focus: true,
            format: None,
            zoom: 1.,
            details: false,
            message: None,
            nav: Default::default(),
            versions: Default::default(),
            blank_start: false,
            menu_open: false,
            prefs: Preferences::load(),
            recent: crate::recent::load(),
            file_menu_open: false,
            form: None,
            paper_table: None,
            symbols: Default::default(),
            settings: None,
            convert: None,
            info: None,
            edit_key: None,
            proof_history: None,
            pdf_task: None,
            next: None,
            gallery: false,
            closing: false,
            title: String::new(),
            queued_keys: Vec::new(),
        };
        let action = entry.map_or(Next::New(Template::Blank), Self::open_action);
        if let Err(e) = app.perform(action, ctx) {
            if app.editor.is_none() {
                let _ = app.perform(Next::New(Template::Blank), ctx);
            }
            app.message = Some(format!("{e:#}"));
        }
        app
    }
    fn open_action(path: PathBuf) -> Next {
        if path.is_dir() {
            return Next::Folder(path);
        }
        if path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("zip"))
        {
            Next::Import(path)
        } else {
            Next::Open(path)
        }
    }
    fn install(&mut self, mut e: Editor, view: View) {
        self.blank_start = view == View::Proof && e.untitled.as_ref().is_some_and(|d| d.blank);
        self.nav = Default::default();
        self.versions = Default::default();
        self.form = None;
        self.paper_table = None;
        self.settings = None;
        self.convert = None;
        self.info = None;
        self.proof_history = None;
        self.edit_key = None;
        self.message = None;
        if !e.reviewing && e.root.join(crate::revisions::FILE).is_file() {
            let result = crate::revisions::Revisions::load(&e.root).and_then(|set| {
                if !set.pending.is_empty() {
                    e.set_review(true)?;
                }
                Ok(())
            });
            self.record(result);
        }
        if e.reviewing {
            self.nav.review();
        }
        self.editor = Some(e);
        self.view = view;
        self.focus = true;
        self.zoom = self.prefs.zoom;
        self.details = false;
        self.format = None;
    }
    fn perform(&mut self, action: Next, ctx: &Gui) -> Result<()> {
        match action {
            Next::New(t) => self.install(
                Editor::from_draft(Draft::new(t)?, ctx)?,
                if t == Template::Blank {
                    View::Proof
                } else {
                    View::Split
                },
            ),
            Next::Open(path) => {
                self.install(Editor::open(&path, ctx)?, View::Split);
                self.remember(&path);
            }
            Next::Folder(root) => {
                let root = root.canonicalize()?;
                if let Some(p) = draft::choose_main(&root)? {
                    self.install(Editor::open_in(&p, Some(&root), ctx)?, View::Split);
                    self.remember(&root);
                }
            }
            Next::Import(path) => {
                if let Some(draft) = Draft::from_archive(&path)? {
                    self.install(Editor::from_draft(draft, ctx)?, View::Split);
                    self.remember(&path);
                }
            }
            Next::Close => {
                self.closing = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        Ok(())
    }
    fn remember(&mut self, path: &std::path::Path) {
        match crate::recent::update(Some(path)) {
            Ok(entries) => self.recent = entries,
            Err(e) => self.message = Some(format!("无法更新最近打开记录 · {e}")),
        }
    }
    fn request(&mut self, action: Next, ctx: &Gui) -> Result<()> {
        if let Some(e) = &mut self.editor {
            if e.needs_name() {
                self.next = Some(action);
                return Ok(());
            }
            e.flush()?;
        }
        self.perform(action, ctx)
    }
    fn record(&mut self, result: Result<()>) {
        if let Err(err) = result {
            self.message = Some(format!("{err:#}"));
        }
    }
    fn save(&mut self, ctx: &Gui, as_new: bool) -> Result<bool> {
        let e = self.editor.as_mut().context("没有可保存的稿件")?;
        if !as_new && e.untitled.is_none() {
            e.flush()?;
            return Ok(true);
        }
        if e.reviewing {
            e.flush()?;
        }
        let is_project = e.untitled.as_ref().and_then(|d| d.project_name.as_deref());
        let picker = rfd::FileDialog::new();
        let target = if let Some(name) = is_project {
            picker
                .set_title("保存完整工程 · 输入新的文件夹名称")
                .set_file_name(name)
                .save_file()
        } else {
            let name = if e.untitled.is_some() {
                "未命名.tex".into()
            } else {
                e.file.file_name().unwrap_or_default().to_string_lossy()
            };
            let picker = if e.untitled.is_none() {
                picker.set_directory(&e.root)
            } else {
                picker
            };
            picker
                .set_title("保存源文件")
                .set_file_name(name.as_ref())
                .add_filter(
                    "源文件",
                    &[e.file
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .unwrap_or("tex")],
                )
                .save_file()
        };
        let Some(mut target) = target else {
            self.focus = true;
            return Ok(false);
        };
        let resume_blank = self.view == View::Proof
            && e.untitled.as_ref().is_some_and(|d| d.blank)
            && (self.blank_start || e.block.is_some());
        let id = if resume_blank {
            if let Some(b) = &e.block {
                egui::Id::new(("proof-block", &e.root, &e.file, e.edit_epoch, b.range.start))
            } else {
                egui::Id::new(("writing", &e.root, &e.file, e.edit_epoch))
            }
        } else {
            editing_id(e, self.view)
        };
        let cursor = egui::TextEdit::load_state(ctx, id);
        let mut next = if let Some(d) = &e.untitled
            && d.project_name.is_some()
        {
            e.flush()?;
            let path = e.untitled.as_ref().unwrap().save_project(&target)?;
            let mut saved = Editor::open_in(&path, Some(&target), ctx)?;
            saved.switch(&e.file)?;
            saved
        } else {
            if target.extension().is_none() {
                target.set_extension(
                    e.file
                        .extension()
                        .unwrap_or_else(|| std::ffi::OsStr::new("tex")),
                );
            }
            if target.canonicalize().ok().as_ref() == Some(&e.root.join(&e.file)) {
                e.flush()?;
                return Ok(true);
            }
            ensure!(
                e.untitled.as_ref().is_none_or(|d| target
                    .parent()
                    .and_then(|p| p.canonicalize().ok())
                    .is_none_or(|p| !p.starts_with(&d.root))),
                "请选择工作区以外的保存位置"
            );
            let text = if e.reviewing {
                std::fs::read_to_string(e.root.join(&e.file))?
            } else {
                e.inline
                    .as_ref()
                    .map_or_else(|| e.draft.clone(), |edit| edit.draft_source())
            };
            draft::write_source(&target, &text)?;
            if e.untitled.is_none() && e.file != e.main {
                e.status = format!("已另存为 {}", target.display());
                if crate::project::is_tex(&target) {
                    self.remember(&target);
                }
                return Ok(true);
            }
            Editor::open(&target, ctx)?
        };
        if e.reviewing {
            next.set_review(true)?;
        }
        next.status = "已保存".into();
        let view = self.view;
        self.install(next, view);
        self.remember(&target);
        self.blank_start = resume_blank;
        if let (Some(state), Some(e)) = (cursor, &self.editor) {
            state.store(
                ctx,
                if resume_blank {
                    egui::Id::new(("writing", &e.root, &e.file, e.edit_epoch))
                } else {
                    editing_id(e, view)
                },
            );
        }
        Ok(true)
    }
    pub(crate) fn import_review(&mut self, zip: &std::path::Path) -> Result<()> {
        let Some(package) = Draft::from_archive(zip)? else {
            return Ok(());
        };
        let e = self.editor.as_mut().context("请先打开接收意见的工程")?;
        e.flush()?;
        ensure!(
            package.root.join(".lowerleaf/project-id").is_file()
                && e.root.join(".lowerleaf/project-id").is_file()
                && draft::project_id(&e.root)? == draft::project_id(&package.root)?,
            "工程标识不同。请选择从当前工程导出的审阅 ZIP"
        );
        let other = crate::revisions::Revisions::load(&package.root)?;
        let changes = crate::revisions::Revisions::import(&e.root, &other)?;
        let notes = self.nav.import_notes(e, &package.root)?;
        e.set_review(true)?;
        self.nav.review();
        self.message = Some(format!("已导入 {changes} 条段落建议、{notes} 条批注"));
        Ok(())
    }
    fn enabled(&self, cmd: Command) -> bool {
        let Some(e) = &self.editor else {
            return matches!(
                cmd,
                Command::New
                    | Command::NewWindow
                    | Command::Recent
                    | Command::OpenRecent(_)
                    | Command::ClearRecent
                    | Command::ImportZip
                    | Command::Gallery
                    | Command::Open
                    | Command::OpenFolder
                    | Command::Close
            );
        };
        match cmd {
            Command::Reveal => e.untitled.is_none(),
            Command::QuickOpen => e.inputs.is_some() && !e.composing,
            Command::PageImage => {
                e.raster_ready
                    && e.texture.is_some()
                    && e.edition.is_some()
                    && !e.pending
                    && !e.dirty()
                    && !e.conflict
                    && e.inline.is_none()
                    && e.error.is_none()
            }
            Command::Format(Format::Indent | Format::Outdent)
                if Target::on_paper(e, self.view, self.blank_start) =>
            {
                false
            }
            Command::Forward => {
                self.view != View::Proof
                    && crate::project::is_tex(&e.file)
                    && e.edition.is_some()
                    && !e.pending
                    && !e.dirty()
                    && e.error.is_none()
                    && !e.conflict
            }
            Command::Insert(kind)
                if Target::on_paper(e, self.view, self.blank_start) && kind.paper().is_none() =>
            {
                false
            }
            Command::Format(_)
            | Command::Insert(_)
            | Command::Symbols
            | Command::InsertSymbol(_)
            | Command::Image
            | Command::TableMenu
            | Command::InsertTable { .. }
            | Command::Review => {
                crate::project::is_tex(&e.file)
                    && !e.conflict
                    && !e.composing
                    && (!Target::on_paper(e, self.view, self.blank_start)
                        || self.blank_start
                        || e.block.is_some()
                        || e.inline.is_some())
            }
            Command::Text(key) => {
                (self.view != View::Proof && !e.paper_cursor)
                    || self.blank_start
                    || e.block.is_some()
                    || e.inline.is_some()
                    || matches!(key, Key::Y | Key::Z)
                        && self
                            .proof_history
                            .as_ref()
                            .is_some_and(|(f, s)| f == &e.file && s == &e.draft)
            }
            Command::ToggleReview => {
                !e.composing && !e.conflict && e.inline.as_ref().is_none_or(|i| !i.composing)
            }
            Command::Count => e.edition.is_some() && !e.pending && !e.dirty() && e.error.is_none(),
            #[cfg(windows)]
            Command::Print => self.pdf_task.is_none() && self.enabled(Command::Export),
            Command::Export if e.reviewing => self.pdf_task.is_none(),
            Command::Export => {
                e.edition.is_some()
                    && !e.pending
                    && !e.dirty()
                    && !e.conflict
                    && e.inline.is_none()
                    && e.error.is_none()
            }
            _ => true,
        }
    }
    fn run(&mut self, cmd: Command, ctx: &Gui) -> Result<()> {
        if !self.enabled(cmd) {
            return Ok(());
        }
        match cmd {
            Command::New => self.request(Next::New(Template::Blank), ctx)?,
            Command::NewWindow => {
                std::process::Command::new(std::env::current_exe()?)
                    .spawn()
                    .context("无法打开新窗口")?;
            }
            Command::OpenRecent(i) => {
                let path = self.recent.get(i).context("最近打开记录已更新")?.clone();
                ensure!(path.try_exists()?, "文件或工程已移动：{}", path.display());
                self.request(Self::open_action(path), ctx)?;
            }
            Command::ClearRecent => self.recent = crate::recent::update(None)?,
            Command::QuickOpen => self.nav.quick_open(),
            Command::Reveal => {
                let e = self.editor.as_ref().unwrap();
                crate::project::reveal(&e.root.join(&e.file))?;
            }
            Command::Properties => {
                let e = self.editor.as_ref().unwrap();
                self.info = Some(Info::Properties(crate::preferences::engine_name(
                    &e.current_text(&e.main)?,
                )));
            }
            Command::ImportZip => {
                if let Some(zip) = rfd::FileDialog::new()
                    .set_title("打开 LaTeX 工程或模板 ZIP")
                    .add_filter("LaTeX 工程 ZIP", &["zip"])
                    .pick_file()
                {
                    self.request(Next::Import(zip), ctx)?;
                }
            }
            Command::Submenu(_)
            | Command::Symbols
            | Command::TableMenu
            | Command::Recent
            | Command::Separator => {
                return Ok(());
            }
            Command::Gallery => self.gallery = true,
            Command::OpenFolder => {
                if let Some(p) = rfd::FileDialog::new()
                    .set_title("打开 LaTeX 工程")
                    .pick_folder()
                {
                    self.request(Next::Folder(p), ctx)?;
                }
            }
            Command::Clone => self.versions.clone_form(),
            Command::Find | Command::FindFile => {
                self.prefs.sidebar = true;
                self.nav.search(if matches!(cmd, Command::FindFile) {
                    Some(self.editor.as_ref().unwrap().file.clone())
                } else {
                    None
                });
            }
            Command::Sidebar => {
                self.prefs.sidebar = !self.prefs.sidebar;
                self.prefs.save()?;
            }
            Command::FileNew | Command::FolderNew | Command::ImportFile => {
                self.prefs.sidebar = true;
                self.nav.files();
                match cmd {
                    Command::FileNew => self.nav.new_file(),
                    Command::FolderNew => self.nav.new_folder(),
                    _ => self.nav.import_file(),
                }
            }
            Command::History => {
                self.prefs.sidebar = true;
                self.nav.history();
            }
            Command::ImportReview => {
                let Some(zip) = rfd::FileDialog::new()
                    .set_title("选择导师返回的 Lowerleaf 工程 ZIP")
                    .add_filter("工程 ZIP", &["zip"])
                    .pick_file()
                else {
                    return Ok(());
                };
                self.import_review(&zip)?;
            }
            Command::ToggleReview => {
                let e = self.editor.as_mut().unwrap();
                e.set_review(!e.reviewing)?;
                if e.reviewing {
                    self.nav.review();
                } else {
                    self.nav.files();
                }
                self.proof_history = None;
                self.focus = true;
            }
            Command::Review => {
                let e = self.editor.as_mut().unwrap();
                let t = Target::capture(ctx, e, self.view, self.blank_start)?;
                self.nav.capture_note(e, t.range)?;
                self.focus = false;
            }
            Command::Settings => {
                let e = self.editor.as_mut().unwrap();
                e.flush()?;
                self.settings = Some(Settings::new(&self.prefs, e)?);
            }
            Command::Insert(kind) => {
                let e = self.editor.as_mut().unwrap();
                let target = Target::capture(ctx, e, self.view, self.blank_start)?;
                if target.paper {
                    let input = kind.paper().context("请在源码中插入标签或交叉引用")?;
                    let refs = if kind == Kind::Citation {
                        self.nav.citations(e)
                    } else {
                        Vec::new()
                    };
                    self.form = Some(insert::PaperForm::new(input, target, e, refs)?);
                } else {
                    target.insert_source(ctx, e, kind)?;
                    self.focus = true;
                    self.proof_history = None;
                }
            }
            Command::Image | Command::InsertTable { .. } | Command::InsertSymbol(_) => {
                let e = self.editor.as_mut().unwrap();
                let target = Target::capture(ctx, e, self.view, self.blank_start)?;
                if let Command::InsertSymbol(symbol) = cmd {
                    target.insert_symbol(ctx, e, symbol)?;
                } else if let Command::InsertTable { rows, cols } = cmd {
                    self.paper_table = target.insert_table(ctx, e, rows, cols)?;
                } else if !target.insert_image(ctx, e)? {
                    ctx.memory_mut(|m| m.request_focus(insert::widget_id(e, self.blank_start)));
                    return Ok(());
                }
                self.blank_start = false;
                self.proof_history = e.paper_cursor.then(|| (e.file.clone(), e.draft.clone()));
                self.focus = !e.paper_cursor;
            }
            Command::Convert(format) => {
                self.convert =
                    crate::convert::Convert::start(ctx, self.editor.as_mut().unwrap(), format)?;
            }
            Command::PageImage => {
                let e = self.editor.as_ref().unwrap();
                let name = format!(
                    "{}-p{}.png",
                    e.main.file_stem().unwrap_or_default().to_string_lossy(),
                    e.page + 1
                );
                if let Some(path) = rfd::FileDialog::new()
                    .set_file_name(name)
                    .add_filter("PNG", &["png"])
                    .save_file()
                {
                    e.export_page_png(&path)?;
                    self.message = Some(format!("已导出第 {} 页 · {}", e.page + 1, path.display()));
                }
            }
            #[cfg(windows)]
            Command::Print => {
                let e = self.editor.as_ref().unwrap();
                let proof = if e.reviewing {
                    None
                } else {
                    let doc = e.edition.clone().context("等待排版完成")?;
                    ensure!(
                        e.current_inputs()? == *doc.inputs,
                        "工程已更新，请等待当前排版"
                    );
                    Some(doc)
                };
                let root = e.root.clone();
                let main = e.main.clone();
                let (tx, rx) = std::sync::mpsc::channel();
                self.pdf_task = Some(rx);
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    let result = (|| {
                        let stage;
                        let pdf = if let Some(doc) = &proof {
                            doc.pdf.clone()
                        } else {
                            stage = tempfile::tempdir()?;
                            let pdf = stage.path().join("manuscript.pdf");
                            Editor::export_accepted(&root, &main, &pdf)?;
                            pdf
                        };
                        let out = crate::typeset::command("pdftocairo")
                            .arg("-printdlg")
                            .arg(pdf)
                            .output()
                            .context("无法启动 PDF 打印工具 pdftocairo")?;
                        ensure!(
                            out.status.success(),
                            "打印未完成 · {}",
                            String::from_utf8_lossy(&out.stderr).trim()
                        );
                        Ok("打印对话框已关闭".to_owned())
                    })();
                    let _ = tx.send(result);
                    ctx.request_repaint();
                });
            }
            Command::CopyProject | Command::Archive => {
                let archive = matches!(cmd, Command::Archive);
                let e = self.editor.as_mut().unwrap();
                let picker = rfd::FileDialog::new().set_title("保存文件树中的源码、资源与工程批注");
                let picker = if archive {
                    picker
                        .set_file_name("manuscript.zip")
                        .add_filter("ZIP", &["zip"])
                } else {
                    picker.set_file_name("manuscript-copy")
                };
                if let Some(p) = picker.save_file() {
                    e.flush()?;
                    draft::export_project(&e.root, &e.main, &p, archive)?;
                    e.status = format!("已保存到 {}", p.display());
                }
            }
            Command::Count => {
                let doc = self.editor.as_ref().unwrap().edition.as_ref().unwrap();
                let mut han = 0;
                let mut words = 0;
                for w in doc.pages.iter().flat_map(|p| &p.words) {
                    let mut word = false;
                    for c in w.text.chars() {
                        if matches!(c,'\u{3400}'..='\u{9fff}'|'\u{f900}'..='\u{faff}'|'\u{20000}'..='\u{323af}')
                        {
                            han += 1;
                            word = false;
                        } else if c.is_alphanumeric() {
                            if !word {
                                words += 1;
                            }
                            word = true;
                        } else if c != '\'' && c != '-' {
                            word = false;
                        }
                    }
                }
                self.info = Some(Info::Count(doc.pages.len(), words, han));
            }
            Command::Shortcuts => self.info = Some(Info::Shortcuts),
            Command::Guide => ctx.open_url(egui::OpenUrl::new_tab(
                "https://www.overleaf.com/learn/latex",
            )),
            Command::Text(key) => {
                let e = self.editor.as_mut().unwrap();
                if (self.view == View::Proof || e.paper_cursor)
                    && !self.blank_start
                    && e.block.is_none()
                    && e.inline.is_none()
                {
                    let id = editing_id(e, self.view);
                    let mut state =
                        egui::TextEdit::load_state(ctx, id).context("没有可撤销的编辑")?;
                    let mut undo = state.undoer();
                    let current = (
                        state.cursor.char_range().unwrap_or_default(),
                        e.draft.replace("\r\n", "\n"),
                    );
                    if let Some((sel, txt)) = if key == Key::Z {
                        undo.undo(&current)
                    } else {
                        undo.redo(&current)
                    }
                    .cloned()
                    {
                        ensure!(
                            !e.conflict && e.current_text(&e.file)? == e.base,
                            "文件已在外部更新"
                        );
                        e.draft = if e.base.contains("\r\n") {
                            txt.replace('\n', "\r\n")
                        } else {
                            txt
                        };
                        state.cursor.set_char_range(Some(sel));
                        state.set_undoer(undo);
                        state.store(ctx, id);
                        e.edited(true);
                        self.proof_history = Some((e.file.clone(), e.draft.clone()));
                    }
                } else {
                    self.edit_key = Some((insert::widget_id(e, self.blank_start), key));
                }
            }
            Command::Forward => {
                let e = self.editor.as_mut().unwrap();
                let pos = egui::TextEdit::load_state(ctx, editing_id(e, View::Source))
                    .and_then(|s| s.cursor.char_range())
                    .map_or(0, |c| c.primary.index);
                let displayed = e.draft.replace("\r\n", "\n");
                let line = displayed[..writing::byte_index(&displayed, pos)]
                    .bytes()
                    .filter(|b| *b == b'\n')
                    .count()
                    + 1;
                let doc = e.edition.as_ref().context("正在等待排版")?;
                ensure!(
                    e.current_inputs()? == *doc.inputs
                        && doc.inputs.texts.get(&e.file) == Some(&e.draft),
                    "工程已更新，请等待当前排版"
                );
                let (page, bounds) = doc.forward(&e.file, line)?;
                if page != e.page {
                    e.page = page;
                    e.load_page();
                }
                e.highlight = Some((page, bounds, std::time::Instant::now()));
                self.view = View::Split;
            }
            Command::Open => {
                self.focus = true;
                if let Some(p) = rfd::FileDialog::new()
                    .add_filter("LaTeX 稿件或模板", &["tex", "ltx", "zip"])
                    .pick_file()
                {
                    self.request(Self::open_action(p), ctx)?;
                }
            }
            Command::Save | Command::SaveAs => {
                self.save(ctx, matches!(cmd, Command::SaveAs))?;
            }
            Command::Close => self.request(Next::Close, ctx)?,
            Command::Export => {
                let e = self.editor.as_mut().unwrap();
                if let Some(p) = rfd::FileDialog::new()
                    .set_file_name(
                        e.main
                            .with_extension("pdf")
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy(),
                    )
                    .add_filter("PDF", &["pdf"])
                    .save_file()
                {
                    if e.reviewing {
                        let root = e.root.clone();
                        let main = e.main.clone();
                        let (tx, rx) = std::sync::mpsc::channel();
                        self.pdf_task = Some(rx);
                        std::thread::spawn(move || {
                            let result = Editor::export_accepted(&root, &main, &p)
                                .map(|()| format!("已导出已接受稿 PDF · {}", p.display()));
                            let _ = tx.send(result);
                        });
                        e.status = "正在导出已接受稿 PDF".into();
                    } else {
                        e.export(&p)?;
                        e.status = format!("已导出 {}", p.display());
                    }
                }
            }
            Command::View(view) => {
                self.paper_table = None;
                let e = self.editor.as_mut().unwrap();
                let cursor = (view != View::Proof && (e.inline.is_some() || e.block.is_some()))
                    .then(|| Target::capture(ctx, e, self.view, self.blank_start).ok())
                    .flatten();
                e.apply()?;
                if let Some(target) = cursor {
                    e.jump = Some(target.range);
                }
                e.block = None;
                if self.view != view {
                    self.blank_start = false;
                }
                self.editor.as_mut().unwrap().paper_cursor = view == View::Proof;
                self.view = view;
                self.focus = true;
            }
            Command::Compile => self.editor.as_mut().unwrap().refresh()?,
            Command::Format(f) => {
                let e = self.editor.as_mut().unwrap();
                let block = self.blank_start || e.block.is_some();
                if block && matches!(f, Format::Paragraph | Format::Space | Format::LineBreak) {
                    self.format = Some(f);
                    self.focus = true;
                } else {
                    let target = Target::capture(ctx, e, self.view, self.blank_start)?;
                    if f.is_heading() {
                        self.blank_start = target.format_heading(ctx, e, f, self.blank_start)?;
                    } else {
                        target.format(ctx, e, f)?;
                        self.blank_start = false;
                    }
                    self.proof_history = e.paper_cursor.then(|| (e.file.clone(), e.draft.clone()));
                    self.focus = self.blank_start || !e.paper_cursor;
                }
            }
        }
        Ok(())
    }
    pub fn begin(&mut self, ctx: &Gui) {
        if let Some(task) = &self.pdf_task {
            match task.try_recv() {
                Ok(result) => {
                    self.message = Some(match result {
                        Ok(message) => message,
                        Err(err) => format!("{err:#}"),
                    });
                    self.pdf_task = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.message = Some("PDF 任务已中断".into());
                    self.pdf_task = None;
                }
                _ => {}
            }
        }
        if let Some(path) = self.editor.as_mut().and_then(|e| self.versions.poll(e)) {
            let r = self.request(Next::Folder(path), ctx);
            self.record(r);
        }

        if !self.queued_keys.is_empty()
            || self.blank_start
            || self.editor.as_ref().is_some_and(|e| e.block.is_some())
        {
            ctx.input_mut(|i| {
                self.queued_keys.append(&mut i.events);
                std::mem::swap(&mut self.queued_keys, &mut i.events);
                // Execute a block command after the preceding text has updated the
                // caret. A busy frame can contain an entire title and two Returns.
                let mut edited = false;
                let mut boundary = false;
                for (at, event) in i.events.iter().enumerate() {
                    let command = matches!(
                        event,
                        egui::Event::Key {
                            key: Key::Enter | Key::Backspace,
                            pressed: true,
                            ..
                        } | egui::Event::Key {
                            pressed: true,
                            modifiers: Modifiers { command: true, .. },
                            ..
                        }
                    );
                    let input = matches!(
                        event,
                        egui::Event::Text(_)
                            | egui::Event::Paste(_)
                            | egui::Event::Key { pressed: true, .. }
                    );
                    if (edited && command) || (boundary && input) {
                        self.queued_keys = i.events.split_off(at);
                        break;
                    }
                    edited |= input;
                    boundary |= command
                        || matches!(event,egui::Event::Text(t) if t.ends_with([' ','　','、']));
                }
            });
            if !self.queued_keys.is_empty() {
                ctx.request_repaint();
            }
        }
        if let Some(e) = &mut self.editor {
            e.tick(ctx);
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.closing {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.gallery = false;
            let r = self.request(Next::Close, ctx);
            self.record(r);
        }
        if self.next.is_some()
            || self.gallery
            || self.closing
            || self.nav.modal_open()
            || self.versions.modal_open()
            || self.form.is_some()
            || self.settings.is_some()
            || self.convert.is_some()
            || self.info.is_some()
        {
            return;
        }
        if let Some(path) = ctx.input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone())) {
            let r = self.request(Self::open_action(path), ctx);
            self.record(r);
            return;
        }
        // Exact modifier matching keeps Save As distinct from Save.
        if let Some((id, key)) = self.edit_key.take() {
            ctx.memory_mut(|m| m.request_focus(id));
            match key {
                Key::C => ctx.send_viewport_cmd(egui::ViewportCommand::RequestCopy),
                Key::X => ctx.send_viewport_cmd(egui::ViewportCommand::RequestCut),
                Key::V => ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste),
                _ => ctx.input_mut(|i| {
                    i.events.push(egui::Event::Key {
                        key: if key == Key::Y { Key::Z } else { key },
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: if key == Key::Y { SHIFT } else { CTRL },
                    })
                }),
            }
        }
        if self
            .editor
            .as_ref()
            .is_some_and(|e| e.paper_cursor || self.view == View::Proof)
            && !ctx.wants_keyboard_input()
            && self.editor.as_ref().is_some_and(|e| {
                self.proof_history
                    .as_ref()
                    .is_some_and(|(f, s)| f == &e.file && s == &e.draft)
                    && e.block.is_none()
                    && e.inline.is_none()
            })
        {
            let key = ctx.input_mut(|i| {
                if i.consume_key(SHIFT, Key::Z) || i.consume_key(CTRL, Key::Y) {
                    Some(Key::Y)
                } else if i.consume_key(CTRL, Key::Z) {
                    Some(Key::Z)
                } else {
                    None
                }
            });
            if let Some(k) = key {
                let r = self.run(Command::Text(k), ctx);
                self.record(r);
            }
        }
        if !ctx.input(|i| {
            i.events
                .iter()
                .any(|e| matches!(e, egui::Event::Key { pressed: true, .. }))
        }) {
            return;
        }
        for item in MENUS.iter().flat_map(|(_, items)| menu_commands(items)) {
            if matches!(
                item.1,
                Command::Insert(_) | Command::Format(_) | Command::Review
            ) && ctx.wants_keyboard_input()
                && self.editor.as_ref().is_some_and(|e| {
                    !ctx.memory(|m| m.has_focus(insert::widget_id(e, self.blank_start)))
                })
            {
                continue;
            }
            if let Some((mods, key)) = item.2
                && ctx.input_mut(|i| i.events.iter().any(|v|matches!(v,egui::Event::Key{key:k,pressed:true,modifiers,..} if *k==key && modifiers.matches_exact(mods))) && i.consume_key(mods, key))
            {
                let r = self.run(item.1, ctx);
                self.record(r);
                break;
            }
        }
    }
    pub fn locate(&mut self, ctx: &Gui) {
        let r = self.run(Command::Forward, ctx);
        self.record(r);
    }
    pub fn export_pdf(&mut self, ctx: &Gui) {
        let r = self.run(Command::Export, ctx);
        self.record(r);
    }
    pub fn inserting(&self) -> bool {
        self.form.is_some() || self.menu_open
    }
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
                        ui.close_menu();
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
                        ui.close_menu();
                        return Some(Command::InsertSymbol(symbol));
                    }
                    continue;
                }
                Command::TableMenu if self.enabled(item.1) => {
                    if let Some(size) = ui.menu_button(item.0, table_size_menu).inner.flatten() {
                        ui.close_menu();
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
                        ui.close_menu();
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
                                ui.close_menu();
                                return Some(Command::OpenRecent(i));
                            }
                        }
                        ui.separator();
                        if ui.button("清空最近打开记录").clicked() {
                            ui.close_menu();
                            return Some(Command::ClearRecent);
                        }
                        None
                    });
                    if let Some(cmd) = menu.inner.flatten() {
                        ui.close_menu();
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
                ui.close_menu();
                return Some(item.1);
            }
        }
        None
    }
    pub fn header(&mut self, ctx: &Gui) {
        let mut cmd = None;
        self.menu_open = false;
        egui::TopBottomPanel::top("menu")
            .exact_height(42.)
            .frame(
                egui::Frame::new()
                    .fill(super::ui::PANEL)
                    .inner_margin(egui::Margin::symmetric(14, 7)),
            )
            .show(ctx, |ui| {
                egui::menu::bar(ui, |ui| {
                    ui.spacing_mut().button_padding = egui::vec2(7., 4.);
                    ui.spacing_mut().item_spacing.x = 4.;
                    let (rect, toggle) =
                        ui.allocate_exact_size(egui::vec2(29., 25.), egui::Sense::click());
                    let expanded = self.prefs.sidebar;
                    let action = if expanded {
                        "收起侧栏"
                    } else {
                        "展开侧栏"
                    };
                    toggle.widget_info(|| {
                        egui::WidgetInfo::selected(egui::WidgetType::Button, true, expanded, action)
                    });
                    let style = ui.style().interact(&toggle);
                    if toggle.hovered() || toggle.has_focus() {
                        ui.painter().rect_filled(rect, 3., style.weak_bg_fill);
                    }
                    let icon = egui::Rect::from_center_size(rect.center(), egui::vec2(17., 13.));
                    let stroke = egui::Stroke::new(1.4_f32, style.fg_stroke.color);
                    ui.painter()
                        .rect_stroke(icon, 2., stroke, egui::StrokeKind::Inside);
                    let rail = egui::Rect::from_min_max(
                        icon.min + egui::vec2(2., 2.),
                        egui::pos2(icon.left() + 6., icon.bottom() - 2.),
                    );
                    if expanded {
                        ui.painter().rect_filled(rail, 1., stroke.color);
                    } else {
                        ui.painter().vline(rail.right(), rail.y_range(), stroke);
                    }
                    if toggle.on_hover_text(format!("{action} · F9")).clicked() {
                        cmd = Some(Command::Sidebar);
                    }
                    ui.separator();
                    for &(name, items) in MENUS {
                        let menu = ui.menu_button(RichText::new(name).size(15.), |ui| {
                            if name == "文件" && !self.file_menu_open {
                                self.recent = crate::recent::load();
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
                    if let Some(e) = &self.editor {
                        ui.separator();
                        let name = if let Some(draft) = &e.untitled {
                            draft.project_name.as_deref().unwrap_or("未命名稿件")
                        } else {
                            e.root
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("工程")
                        };
                        ui.label(RichText::new(name).size(14.))
                            .on_hover_text(e.root.display().to_string());
                    }
                });
            });
        if let Some(cmd) = cmd {
            let r = self.run(cmd, ctx);
            self.record(r);
        }
    }
    pub fn dialogs(&mut self, ctx: &Gui) {
        if let Some(e) = &mut self.editor {
            if let Some(f) = &mut self.form {
                match f.show(ctx, e) {
                    Ok((true, inserted)) => {
                        self.form = None;
                        if inserted {
                            self.blank_start = false;
                            self.proof_history =
                                e.paper_cursor.then(|| (e.file.clone(), e.draft.clone()));
                        }
                        if !inserted {
                            ctx.memory_mut(|m| {
                                m.request_focus(insert::widget_id(e, self.blank_start))
                            });
                        }
                        self.focus = !e.paper_cursor;
                    }
                    Ok(_) => {}
                    Err(err) => f.error = Some(err.to_string()),
                }
            }
            if let Some(dialog) = &mut self.convert {
                match dialog.show(ctx, e) {
                    Ok(true) => self.convert = None,
                    Ok(false) => {}
                    Err(err) => {
                        self.convert = None;
                        self.message = Some(format!("{err:#}"));
                    }
                }
            }
            if let Some(settings) = &mut self.settings {
                match settings.show(ctx, e, &mut self.prefs, &mut self.zoom) {
                    Ok(true) => self.settings = None,
                    Ok(false) => {}
                    Err(err) => settings.error = Some(err.to_string()),
                }
            }
            if let Some(info) = &self.info {
                let mut close = false;
                let modal = egui::Modal::new("manuscript-info".into()).show(ctx, |ui| {
                    ui.set_width(380.);
                    match info {
                        Info::Properties(engine) => {
                            ui.heading("文件属性");
                            egui::Grid::new("file-properties")
                                .spacing(egui::vec2(16., 7.))
                                .show(ui, |ui| {
                                    ui.label("文件");
                                    ui.label(e.file.display().to_string());
                                    ui.end_row();
                                    ui.label("工程位置");
                                    if e.untitled.is_some() {
                                        ui.label("尚未保存");
                                    } else {
                                        ui.label(crate::project::display_path(&e.root));
                                    }
                                    ui.end_row();
                                    ui.label("编译主文件");
                                    ui.label(e.main.display().to_string());
                                    ui.end_row();
                                    ui.label("排版引擎");
                                    ui.label(*engine);
                                    ui.end_row();
                                    ui.label("当前文本");
                                    ui.label(format!("UTF-8 · {} 字节", e.draft.len()));
                                    ui.end_row();
                                });
                        }
                        Info::Count(p, w, h) => {
                            ui.heading("字数统计");
                            ui.label(format!("{p} 页    {h} 个汉字    {w} 个其他词项"));
                            ui.small("按最新排版 PDF 的可见文字统计，含标题、页码和参考文献。");
                        }
                        Info::Shortcuts => {
                            ui.heading("键盘快捷键");
                            egui::ScrollArea::vertical()
                                .max_height(ctx.screen_rect().height() * 0.55)
                                .show(ui, |ui| {
                                    for &(name, items) in MENUS {
                                        ui.strong(name);
                                        for i in menu_commands(items) {
                                            if let Some((m, k)) = i.2.or(match i.1 {
                                                Command::Text(k) => Some((CTRL, k)),
                                                _ => None,
                                            }) {
                                                ui.horizontal(|ui| {
                                                    ui.label(i.0);
                                                    ui.with_layout(
                                                        egui::Layout::right_to_left(
                                                            egui::Align::Center,
                                                        ),
                                                        |ui| {
                                                            ui.monospace(ctx.format_shortcut(
                                                                &egui::KeyboardShortcut::new(m, k),
                                                            ));
                                                        },
                                                    );
                                                });
                                            }
                                        }
                                        ui.separator();
                                    }
                                });
                        }
                    }
                    close = ui.button("关闭").clicked();
                });
                if close || modal.should_close() {
                    self.info = None;
                }
            }
            if let Err(err) = self.nav.dialogs(ctx, e, &mut self.view) {
                self.message = Some(err.to_string());
            }
            if let Err(err) = self.versions.dialogs(ctx, e) {
                self.message = Some(err.to_string());
            }
        }
        if self.gallery {
            let mut choice = None;
            let mut import = false;
            let modal = dialog(ctx, "templates").show(ctx, |ui| {
                ui.set_width(420.);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("从模板新建").size(22.).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("关闭").clicked() {
                            self.gallery = false;
                        }
                    });
                });
                ui.add_space(12.);
                for (t, label, info) in [
                    (Template::Blank, "空白文稿", "直接开始写正文"),
                    (Template::Article, "学术文章", "标题、摘要与章节"),
                    (Template::Notes, "研究笔记", "研究问题与观察记录"),
                ] {
                    if ui
                        .add_sized(
                            [ui.available_width(), 40.],
                            egui::Button::new(RichText::new(label).strong())
                                .frame(false)
                                .shortcut_text(info),
                        )
                        .clicked()
                    {
                        choice = Some(t);
                    }
                }
                ui.add_space(8.);
                ui.separator();
                ui.label("从 Overleaf 下载的源文件 ZIP 可直接作为本地模板。");
                ui.horizontal(|ui| {
                    import = ui.button("导入模板 ZIP…").clicked();
                    ui.hyperlink_to("模板库 ↗", "https://www.overleaf.com/latex/templates");
                    ui.hyperlink_to("登录 Overleaf ↗", "https://www.overleaf.com/login");
                });
            });
            if modal.should_close() {
                self.gallery = false;
            }
            if !self.gallery {
                self.focus = true;
            }
            if import {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("模板 ZIP", &["zip"])
                    .pick_file()
                {
                    self.gallery = false;
                    let r = self.request(Next::Import(path), ctx);
                    self.record(r);
                }
            } else if let Some(t) = choice {
                self.gallery = false;
                let r = self.request(Next::New(t), ctx);
                self.record(r);
            }
        }
        if self.next.is_some() {
            let mut decision = None;
            let modal = dialog(ctx, "unsaved").show(ctx, |ui| {
                ui.set_width(330.);
                ui.heading("保存这份未命名稿件？");
                ui.label("保存后可以从磁盘继续编辑。");
                ui.add_space(9.);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("保存…").color(egui::Color32::WHITE))
                                .fill(super::ui::GREEN),
                        )
                        .clicked()
                    {
                        decision = Some(true);
                    }
                    if ui.button("放弃草稿").clicked() {
                        decision = Some(false);
                    }
                    if ui.button("取消").clicked() {
                        self.next = None;
                        self.focus = true;
                    }
                });
            });
            if modal.should_close() {
                self.next = None;
                self.focus = true;
            }
            if let Some(save) = decision
                && let Some(action) = self.next.take()
            {
                let r = (|| {
                    if !save || self.save(ctx, false)? {
                        self.perform(action, ctx)?;
                    }
                    Ok(())
                })();
                self.record(r);
            }
        }
        if let Some(e) = &self.editor {
            let name = if e.untitled.is_some() {
                "未命名".to_owned()
            } else {
                e.main.display().to_string()
            };
            let title = format!(
                "{}{} · Lowerleaf",
                if e.needs_name() || e.dirty() {
                    "● "
                } else {
                    ""
                },
                name
            );
            if title != self.title {
                ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
                self.title = title;
            }
        }
    }
}
fn dialog(ctx: &Gui, id: &'static str) -> egui::Modal {
    egui::Modal::new(id.into()).frame(
        egui::Frame::popup(&ctx.style())
            .inner_margin(20)
            .corner_radius(8)
            .fill(super::ui::PANEL),
    )
}
pub fn editing_id(e: &Editor, _view: View) -> egui::Id {
    egui::Id::new(("source", &e.root, &e.file, e.edit_epoch))
}
