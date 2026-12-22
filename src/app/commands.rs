use super::{
    App, Info, Next,
    editing::{View, active_widget_id, editing_id},
    insert::{self, Kind, Target},
    menus::Command,
    settings::Settings,
};
use crate::i18n::{self, Text};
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
                    | Command::NewTypst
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
        if matches!(
            cmd,
            Command::Compile
                | Command::RefreshProof
                | Command::CleanCompile
                | Command::AutoCompile
                | Command::Forward
                | Command::Reverse
        ) && e.external_pending()
        {
            return false;
        }
        if e.file.as_os_str().is_empty()
            && matches!(
                cmd,
                Command::SaveAs
                    | Command::FindFile
                    | Command::Replace
                    | Command::Text(_)
                    | Command::Properties
            )
        {
            return false;
        }
        if (!e.has_target() || e.is_typst())
            && matches!(
                cmd,
                Command::ToggleReview
                    | Command::ImportReview
                    | Command::Review
                    | Command::Convert(_)
            )
        {
            return false;
        }
        if e.typst_source()
            && matches!(
                cmd,
                Command::Format(Format::Nest | Format::Unnest | Format::Indent | Format::Outdent)
                    | Command::Symbols
                    | Command::InsertSymbol(_)
            )
        {
            return false;
        }
        if self.groups.resource.is_some()
            && matches!(
                cmd,
                Command::Format(_)
                    | Command::Insert(_)
                    | Command::Symbols
                    | Command::InsertSymbol(_)
                    | Command::Image
                    | Command::TableMenu
                    | Command::InsertTable { .. }
                    | Command::Review
                    | Command::Text(_)
                    | Command::FindFile
                    | Command::Replace
                    | Command::Forward
                    | Command::SaveAs
                    | Command::Properties
                    | Command::FinishEditing
            )
        {
            return false;
        }
        match cmd {
            Command::SaveTemplate => {
                e.has_target()
                    && !e.composing
                    && !e.conflict
                    && !e.external_pending()
                    && !e.reviewing
            }
            Command::Save | Command::SaveAs => !e.composing,
            #[cfg(windows)]
            Command::SaveOverleaf => {
                e.has_target()
                    && crate::project::is_tex(&e.main)
                    && !e.composing
                    && !e.reviewing
                    && !e.conflict
                    && !e.external_pending()
            }
            Command::RefreshProof => e.has_target() && !e.composing && !e.conflict,
            Command::Compile | Command::AutoCompile | Command::CleanCompile => {
                !e.conflict
                    && !e.composing
                    && (e.has_target() || crate::project::targets::manuscript(&e.file))
            }
            Command::Reveal => e.untitled.is_none(),
            Command::QuickOpen => e.inputs.is_some() && !e.composing,
            Command::FinishEditing => e.block.is_some() && !e.composing,
            Command::PageImage => {
                e.raster_ready && e.texture.is_some() && e.edition.is_some() && e.proof_ready()
            }
            Command::Format(Format::Indent | Format::Outdent)
                if Target::on_paper(e, self.view, self.blank_start) =>
            {
                false
            }
            Command::Reverse => {
                e.pages() > 0
                    && self.view != View::Source
                    && !e.conflict
                    && !e.composing
                    && (!e.is_typst() || e.can_navigate_typst())
            }
            Command::Back => !e.paper_back.is_empty() && self.view != View::Source,
            Command::Present => {
                self.view != View::Source
                    && e.edition.is_some()
                    && e.proof_ready()
                    && e.block.is_none()
                    && self.paper_table.is_none()
            }
            Command::Forward => {
                self.view != View::Proof
                    && (!e.is_typst() || e.can_navigate_typst())
                    && e.manuscript_source()
                    && e.is_typst() == e.typst_source()
                    && e.pages() > 0
                    && e.paper_matches_source()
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
                e.manuscript_source()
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
                    || (matches!(key, Key::C | Key::V | Key::X) && e.paper_selection.is_some())
                    || matches!(key, Key::Y | Key::Z)
                        && self
                            .proof_history
                            .as_ref()
                            .is_some_and(|(f, s)| f == &e.file && s == &e.draft)
            }
            Command::ToggleReview => !e.composing && !e.conflict,
            Command::Count => e.proof_ready() && (e.edition.is_some() || e.word_count().is_some()),
            #[cfg(windows)]
            Command::Print => !e.is_typst() && self.enabled(Command::Export),
            Command::Export if e.reviewing => {
                self.pdf_task.is_none() && !e.external_pending() && !e.composing
            }
            Command::Export => self.pdf_task.is_none() && e.proof_ready(),
            _ => true,
        }
    }
    pub(super) fn compile(&mut self, cmd: Command, source: Option<&std::path::Path>) -> Result<()> {
        let e = self.editor.as_mut().unwrap();
        ensure!(!e.external_pending(), Text::LoadExternalFirst.get());
        if let Some(target) = source {
            ensure!(
                !e.composing && !e.conflict && self.paper_table.is_none(),
                Text::FinishEdit.get()
            );
            ensure!(!target.as_os_str().is_empty(), Text::ChooseDocument.get());
            e.select_target(target)?;
            self.groups.reveal(&e.file, target);
            self.view = View::Split;
            self.tools.open = false;
            e.paper_cursor = false;
        }
        match cmd {
            Command::AutoCompile => e.set_automatic(!e.automatic()),
            Command::CleanCompile => e.rebuild(),
            // A newly opened automatic session already submitted a build.
            _ if e.compiling() => Ok(()),
            _ => e.refresh(),
        }
    }

    pub(super) fn run(&mut self, cmd: Command, ctx: &Gui) -> Result<()> {
        if !self.enabled(cmd) {
            return Ok(());
        }
        match cmd {
            Command::NewTypst => self.request(Next::New(Template::Typst), ctx)?,
            Command::New => self.request(Next::New(Template::Blank), ctx)?,
            Command::NewWindow => {
                std::process::Command::new(std::env::current_exe()?)
                    .spawn()
                    .context(Text::NewWindowFailed.get())?;
            }
            Command::OpenRecent(i) => {
                let path = self
                    .recent
                    .get(i)
                    .context(Text::RecentChanged.get())?
                    .clone();
                ensure!(path.try_exists()?, i18n::moved(path.display()));
                self.request(Self::open_action(path), ctx)?;
            }
            Command::ClearRecent => self.recent = crate::app::recent::update(None)?,
            Command::QuickOpen => self.nav.quick_open(),
            Command::FinishEditing => self.editor.as_mut().unwrap().block = None,
            Command::Reveal => {
                let e = self.editor.as_ref().unwrap();
                crate::project::reveal(
                    &e.root
                        .join(self.groups.resource.as_ref().unwrap_or(&e.file)),
                )?;
            }
            Command::Properties => {
                let e = self.editor.as_ref().unwrap();
                self.info = Some(Info::Properties(crate::app::settings::engine_name(
                    e,
                    &e.current_text(&e.main)?,
                )));
            }
            Command::ImportZip => {
                if let Some(zip) = rfd::FileDialog::new()
                    .set_title(Text::OpenProjectZip.get())
                    .add_filter(Text::ProjectZip.get(), &["zip"])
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
            #[cfg(windows)]
            Command::Overleaf => self.overleaf = Some(super::overleaf::Projects::default()),
            #[cfg(windows)]
            Command::SaveOverleaf => self.save_to_overleaf()?,
            Command::Gallery | Command::SaveTemplate => {
                self.show_templates(matches!(cmd, Command::SaveTemplate))
            }
            Command::OpenFolder => {
                if let Some(p) = rfd::FileDialog::new()
                    .set_title(Text::OpenProject.get())
                    .pick_folder()
                {
                    self.request(Next::Folder(p), ctx)?;
                }
            }
            Command::Clone => self.versions.clone_form(),
            Command::Reverse => {
                self.tools.open = false;
                self.editor.as_mut().unwrap().sync_source = true;
            }
            Command::Back => self.editor.as_mut().unwrap().back_to_reading()?,
            Command::Present => {
                self.presentation = Some(super::paper::Presentation::start(ctx));
            }
            Command::Find => {
                self.prefs.sidebar = true;
                self.nav.search();
                self.focus = false;
            }
            Command::FindFile | Command::Replace => {
                let e = self.editor.as_mut().unwrap();
                ensure!(!e.composing, Text::FinishInput.get());
                if e.paper_cursor || e.block.is_some() || e.inline.is_some() {
                    e.apply()?;
                    e.block = None;
                    e.paper_cursor = false;
                }
                if self.view == View::Proof {
                    self.view = View::Split;
                }
                self.focus = false;
                self.nav.local.open(ctx, e, matches!(cmd, Command::Replace));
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
                    .set_title(Text::ReviewZip.get())
                    .add_filter(Text::ProjectZip.get(), &["zip"])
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
            Command::Settings(section) => {
                let e = self.editor.as_mut().unwrap();
                self.settings = Some(Settings::new(&self.prefs, e, section));
            }
            Command::Insert(kind) => {
                let e = self.editor.as_mut().unwrap();
                let target = Target::capture(ctx, e, self.view, self.blank_start)?;
                if target.paper {
                    let input = kind.paper().context(Text::LabelsInSource.get())?;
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
                let e = self.editor.as_ref().unwrap();
                self.info = e.word_count().map(|words| Info::Count(e.pages(), words));
            }
            Command::Guide => ctx.open_url(egui::OpenUrl::new_tab(
                if self.editor.as_ref().is_some_and(|e| e.is_typst()) {
                    "https://typst.app/docs/"
                } else {
                    "https://www.overleaf.com/learn/latex"
                },
            )),
            Command::Text(key) => {
                let e = self.editor.as_mut().unwrap();
                if (self.view == View::Proof || e.paper_cursor)
                    && !self.blank_start
                    && e.block.is_none()
                    && e.inline.is_none()
                {
                    if matches!(key, Key::V | Key::X) {
                        ctx.send_viewport_cmd(if key == Key::V {
                            egui::ViewportCommand::RequestPaste
                        } else {
                            egui::ViewportCommand::RequestCut
                        });
                        return Ok(());
                    }
                    if key == Key::C {
                        if let Some(text) = &e.paper_selection {
                            ctx.copy_text(text.clone());
                        }
                        return Ok(());
                    }
                    let id = editing_id(e);
                    let mut state =
                        egui::TextEdit::load_state(ctx, id).context(Text::NoUndo.get())?;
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
                            Text::FileChanged.get()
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
                if e.is_typst() {
                    let byte =
                        super::editing::disk_offset(&e.draft, tex::byte_index(&displayed, pos));
                    e.locate_typst(byte)?;
                    self.tools.open = false;
                    self.groups.reveal(&e.file, &e.main);
                    self.view = View::Split;
                    return Ok(());
                }
                let line = displayed[..tex::byte_index(&displayed, pos)]
                    .bytes()
                    .filter(|b| *b == b'\n')
                    .count()
                    + 1;
                let doc = e.edition.as_ref().context(Text::Waiting.get())?;
                ensure!(
                    e.current_inputs()? == *doc.inputs
                        && doc.inputs.texts.get(&e.file) == Some(&e.draft),
                    Text::ProjectChanged.get()
                );
                let (page, bounds) = doc.forward(&e.file, line)?;
                e.reveal_page(page, Some(bounds))?;
                self.tools.open = false;
                self.groups.reveal(&e.file, &e.main);
                self.view = View::Split;
            }
            Command::Open => {
                self.focus = true;
                if let Some(p) = rfd::FileDialog::new()
                    .add_filter(Text::DocumentFilter.get(), &["tex", "ltx", "typ", "zip"])
                    .pick_file()
                {
                    self.request(Self::open_action(p), ctx)?;
                }
            }
            Command::Save | Command::SaveAs => {
                self.save(ctx, matches!(cmd, Command::SaveAs))?;
            }
            Command::Close => self.request(Next::Close, ctx)?,
            Command::Export => self.save_pdf(ctx)?,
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
                e.paper_cursor = view == View::Proof;
                self.groups.preset(view, &e.file, &e.main);
                self.view = view;
                self.focus = true;
            }
            Command::Compile | Command::AutoCompile | Command::CleanCompile => {
                let e = self.editor.as_ref().unwrap();
                let target =
                    (!e.paper_cursor && self.view != View::Proof && self.groups.resource.is_none())
                        .then(|| e.source_target(&e.file));
                self.compile(cmd, target.as_deref())?;
            }
            Command::RefreshProof => self.editor.as_mut().unwrap().refresh()?,
            Command::Format(f) => {
                let e = self.editor.as_mut().unwrap();
                let block = self.blank_start || e.block.is_some();
                if block && matches!(f, Format::Paragraph | Format::Space | Format::LineBreak) {
                    self.format = Some(f);
                    self.focus = true;
                } else {
                    let target = Target::capture(ctx, e, self.view, self.blank_start)?;
                    if e.typst_source() {
                        target.typst_format(ctx, e, f)?;
                    } else if f.is_heading() {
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
}
