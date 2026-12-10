use crate::{
    draft::{self, Draft, Template},
    editor::Editor,
    writing::{self, Format},
};
use anyhow::{Context, Result, ensure};
use eframe::egui::{self, Context as Gui, Key, Modifiers, RichText};
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum View {
    Write,
    Split,
    Proof,
}

enum Next {
    New(Template),
    Open(PathBuf),
    Import(PathBuf),
    Close,
}

#[derive(Clone, Copy)]
enum Command {
    New,
    Gallery,
    Open,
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
const FILE: &[Item] = &[
    Item("新建", Command::New, Some((CTRL, Key::N))),
    Item("从模板新建…", Command::Gallery, Some((SHIFT, Key::N))),
    Item("打开…", Command::Open, Some((CTRL, Key::O))),
    Item("保存", Command::Save, Some((CTRL, Key::S))),
    Item("另存为…", Command::SaveAs, Some((SHIFT, Key::S))),
    Item("导出 PDF…", Command::Export, None),
    Item("关闭", Command::Close, Some((CTRL, Key::W))),
];
const FORMAT: &[Item] = &[
    Item("粗体", Command::Format(Format::Bold), Some((CTRL, Key::B))),
    Item(
        "斜体",
        Command::Format(Format::Italic),
        Some((CTRL, Key::I)),
    ),
    Item(
        "一级标题",
        Command::Format(Format::Section),
        Some((SHIFT, Key::Num1)),
    ),
    Item(
        "二级标题",
        Command::Format(Format::Subsection),
        Some((SHIFT, Key::Num2)),
    ),
    Item(
        "三级标题",
        Command::Format(Format::Subsubsection),
        Some((SHIFT, Key::Num3)),
    ),
    Item(
        "转为正文",
        Command::Format(Format::Body),
        Some((SHIFT, Key::Num0)),
    ),
    Item("另起一段", Command::Format(Format::Paragraph), None),
    Item("换行", Command::Format(Format::LineBreak), None),
    Item("插入一行留白", Command::Format(Format::Space), None),
    Item("项目列表", Command::Format(Format::List), None),
    Item(
        "行内公式",
        Command::Format(Format::Math),
        Some((SHIFT, Key::M)),
    ),
    Item("独立公式", Command::Format(Format::Equation), None),
];
const VIEW: &[Item] = &[
    Item("写作", Command::View(View::Write), Some((CTRL, Key::Num1))),
    Item(
        "源码与排版",
        Command::View(View::Split),
        Some((CTRL, Key::Num2)),
    ),
    Item(
        "排版页",
        Command::View(View::Proof),
        Some((CTRL, Key::Num3)),
    ),
    Item("重新排版", Command::Compile, Some((CTRL, Key::Enter))),
];

pub struct App {
    pub editor: Option<Editor>,
    pub view: View,
    pub focus: bool,
    pub format: Option<Format>,
    pub zoom: f32,
    pub details: bool,
    pub message: Option<String>,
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
            view: View::Write,
            focus: true,
            format: None,
            zoom: 1.,
            details: false,
            message: None,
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
        if path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("zip"))
        {
            Next::Import(path)
        } else {
            Next::Open(path)
        }
    }
    fn install(&mut self, e: Editor, view: View) {
        self.editor = Some(e);
        self.view = view;
        self.focus = true;
        self.zoom = 1.;
        self.details = false;
        self.format = None;
        self.message = None;
    }
    fn perform(&mut self, action: Next, ctx: &Gui) -> Result<()> {
        match action {
            Next::New(t) => self.install(Editor::from_draft(Draft::new(t)?, ctx)?, View::Write),
            Next::Open(path) => self.install(Editor::open(&path, ctx)?, View::Write),
            Next::Import(path) => {
                if let Some(draft) = Draft::from_archive(&path)? {
                    self.install(Editor::from_draft(draft, ctx)?, View::Split);
                }
            }
            Next::Close => {
                self.closing = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        Ok(())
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
                .set_title("保存 LaTeX 源文件")
                .set_file_name(name.as_ref())
                .add_filter("LaTeX", &["tex", "ltx"])
                .save_file()
        };
        let Some(mut target) = target else {
            self.focus = true;
            return Ok(false);
        };
        let cursor = egui::TextEdit::load_state(ctx, editing_id(e, self.view));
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
                target.set_extension("tex");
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
            let text = e
                .inline
                .as_ref()
                .map_or_else(|| e.draft.clone(), |edit| edit.draft_source());
            draft::write_source(&target, &text)?;
            Editor::open(&target, ctx)?
        };
        next.status = "已保存".into();
        let view = self.view;
        self.install(next, view);
        if let (Some(state), Some(e)) = (cursor, &self.editor) {
            state.store(ctx, editing_id(e, view));
        }
        Ok(true)
    }
    fn enabled(&self, cmd: Command) -> bool {
        let Some(e) = &self.editor else {
            return matches!(
                cmd,
                Command::New | Command::Gallery | Command::Open | Command::Close
            );
        };
        match cmd {
            Command::Format(Format::Body) if self.view == View::Split && e.block.is_none() => false,
            Command::Format(_) => {
                (self.view != View::Proof || e.block.is_some()) && e.inline.is_none() && !e.conflict
            }
            Command::View(View::Write) => writing::body(&e.draft, e.file != e.main).is_some(),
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
            Command::Gallery => self.gallery = true,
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
                    e.export(&p)?;
                    e.status = format!("已导出 {}", p.display());
                }
            }
            Command::View(view) => {
                self.editor.as_mut().unwrap().apply()?;
                self.editor.as_mut().unwrap().block = None;
                self.view = view;
                self.focus = true;
            }
            Command::Compile => self.editor.as_mut().unwrap().refresh()?,
            Command::Format(f) => {
                self.format = Some(f);
                self.focus = true;
            }
        }
        Ok(())
    }
    pub fn begin(&mut self, ctx: &Gui) {
        if !self.queued_keys.is_empty()
            || self.view == View::Write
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
        if self.next.is_some() || self.gallery || self.closing {
            return;
        }
        if let Some(path) = ctx.input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone())) {
            let r = self.request(Self::open_action(path), ctx);
            self.record(r);
            return;
        }
        // Exact modifier matching keeps Save As distinct from Save.
        for item in FILE.iter().chain(FORMAT).chain(VIEW) {
            if let Some((mods, key)) = item.2
                && ctx.input_mut(|i| i.events.iter().any(|v|matches!(v,egui::Event::Key{key:k,pressed:true,modifiers,..} if *k==key && modifiers.matches_exact(mods))) && i.consume_key(mods, key))
            {
                let r = self.run(item.1, ctx);
                self.record(r);
                break;
            }
        }
    }
    pub fn header(&mut self, ctx: &Gui) {
        let mut cmd = None;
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
                    for (name, items) in [("文件", FILE), ("格式", FORMAT), ("视图", VIEW)] {
                        ui.menu_button(RichText::new(name).size(15.), |ui| {
                            ui.set_min_width(203.);
                            ui.spacing_mut().button_padding = egui::vec2(10., 5.);
                            for item in items {
                                if matches!(
                                    item.1,
                                    Command::Save
                                        | Command::Close
                                        | Command::Compile
                                        | Command::Format(Format::Section | Format::Math)
                                ) {
                                    ui.separator();
                                }
                                let label = match item.1 {
                                    Command::SaveAs
                                        if self
                                            .editor
                                            .as_ref()
                                            .is_some_and(|e| e.untitled.is_none()) =>
                                    {
                                        "当前源文件另存为…"
                                    }
                                    _ => item.0,
                                };
                                let mut btn = egui::Button::new(label)
                                    .frame(false)
                                    .selected(matches!(item.1,Command::View(v) if v==self.view));
                                if let Some((mods, key)) = item.2 {
                                    btn =
                                        btn.shortcut_text(ctx.format_shortcut(
                                            &egui::KeyboardShortcut::new(mods, key),
                                        ));
                                }
                                let response=ui.add_enabled(self.enabled(item.1),btn);
                                let response=match item.1 {
                                    Command::Format(Format::Section|Format::Subsection|Format::Subsubsection)=>response.on_hover_text("标题末尾按 Enter 续同级编号，Shift+Enter 写正文。空编号上再按 Enter 退出。"),
                                    Command::Format(Format::LineBreak)=>response.on_hover_text("Shift+Enter 在正文中换行，在标题中进入正文"),
                                    Command::Format(Format::Space)=>response.on_hover_text("在最终排版中留出一行高度"),
                                    _=>response,
                                };
                                if response.clicked() {
                                    cmd = Some(item.1);
                                    ui.close_menu();
                                }
                            }
                        });
                    }
                    ui.separator();
                    for (v, label, hint) in [
                        (View::Write, "写作", "专注正文 · Ctrl+1"),
                        (View::Split, "对照", "源码与排版 · Ctrl+2"),
                        (View::Proof, "排版页", "在排版页上编辑 · Ctrl+3"),
                    ] {
                        let mut button = egui::Button::new(label)
                            .frame(false)
                            .min_size(egui::vec2(46., 25.))
                            .corner_radius(5);
                        if v == self.view {
                            button = button.fill(egui::Color32::from_rgb(222, 235, 225));
                        }
                        if ui
                            .add_enabled(self.enabled(Command::View(v)), button)
                            .on_hover_text(hint)
                            .clicked()
                        {
                            cmd = Some(Command::View(v));
                        }
                    }
                });
            });
        if let Some(cmd) = cmd {
            let r = self.run(cmd, ctx);
            self.record(r);
        }
    }
    pub fn dialogs(&mut self, ctx: &Gui) {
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
pub fn editing_id(e: &Editor, view: View) -> egui::Id {
    egui::Id::new((
        if view == View::Write {
            "writing"
        } else {
            "source"
        },
        &e.root,
        &e.file,
    ))
}
