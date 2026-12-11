use super::{
    App, Info, Next,
    editing::{View, active_widget_id, editing_id},
    insert::{self, Kind, Target},
    menus::Command,
    settings::Settings,
};
use crate::{
    project::draft::Template,
    tex::{self, Format},
};
use anyhow::{Context, Result, ensure};
use eframe::egui::{self, Context as Gui, Key};

impl App {
    pub(super) fn enabled(&self, cmd: Command) -> bool {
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
    pub(super) fn run(&mut self, cmd: Command, ctx: &Gui) -> Result<()> {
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
            Command::ClearRecent => self.recent = crate::app::recent::update(None)?,
            Command::QuickOpen => self.nav.quick_open(),
            Command::Reveal => {
                let e = self.editor.as_ref().unwrap();
                crate::project::reveal(&e.root.join(&e.file))?;
            }
            Command::Properties => {
                let e = self.editor.as_ref().unwrap();
                self.info = Some(Info::Properties(crate::app::settings::engine_name(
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
                self.set_sidebar(ctx, !self.prefs.sidebar)?;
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
                    ctx.memory_mut(|m| m.request_focus(active_widget_id(e, self.blank_start)));
                    return Ok(());
                }
                self.blank_start = false;
                self.proof_history = e.paper_cursor.then(|| (e.file.clone(), e.draft.clone()));
                self.focus = !e.paper_cursor;
            }
            Command::Convert(format) => {
                self.convert = crate::app::convert::Convert::start(
                    ctx,
                    self.editor.as_mut().unwrap(),
                    format,
                )?;
            }
            Command::PageImage => self.save_page_image()?,
            #[cfg(windows)]
            Command::Print => self.print_document(ctx)?,
            Command::CopyProject | Command::Archive => {
                self.copy_project(matches!(cmd, Command::Archive))?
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
                    let id = editing_id(e);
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
                    self.edit_key = Some((active_widget_id(e, self.blank_start), key));
                }
            }
            Command::Forward => {
                let e = self.editor.as_mut().unwrap();
                let pos = egui::TextEdit::load_state(ctx, editing_id(e))
                    .and_then(|s| s.cursor.char_range())
                    .map_or(0, |c| c.primary.index);
                let displayed = e.draft.replace("\r\n", "\n");
                let line = displayed[..tex::byte_index(&displayed, pos)]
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
            Command::Export => self.save_pdf()?,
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
    pub fn locate(&mut self, ctx: &Gui) {
        let r = self.run(Command::Forward, ctx);
        self.record(r);
    }
    pub fn export_pdf(&mut self, ctx: &Gui) {
        let r = self.run(Command::Export, ctx);
        self.record(r);
    }
}
