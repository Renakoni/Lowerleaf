use super::{
    App, Next,
    editing::{View, active_widget_id, block_id},
    groups::{Action, Tab},
    menus::{CTRL, Command, SHIFT, shortcut},
    paper::{
        BLANK_FONT, BLANK_MARGIN, blank_page, compile_menu, page_view, toolbar::proof_toolbar,
    },
    theme,
    toolbar::{self, Glyph},
    writing::cut_or_paste,
};
use crate::i18n::{self, Text};
use crate::{editor::Editor, tex};
use eframe::egui::{self, Context as Gui, Key};
#[cfg(test)]
use {egui::Modifiers, std::fs};

fn draft_destination(file: &std::path::Path) -> Option<std::path::PathBuf> {
    let extension = file.extension().unwrap_or_default();
    let name = std::path::Path::new("draft").with_extension(extension);
    let picker = rfd::FileDialog::new().set_file_name(name.to_string_lossy());
    // NSSavePanel treats the extension as editable text without a type filter.
    #[cfg(target_os = "macos")]
    let picker = if let Some(ext) = extension.to_str().filter(|s| !s.is_empty()) {
        picker.add_filter(ext, &[ext])
    } else {
        picker
    };
    picker.save_file()
}

// A project has a single writable buffer. Commit it before transferring
// keyboard ownership, so two panes never write through the same file path.
fn activate(e: &mut Editor, file: &std::path::Path) -> anyhow::Result<()> {
    e.flush()?;
    e.block = None;
    e.switch(file)?;
    e.paper_cursor = false;
    Ok(())
}

// Scroll areas clip to rectangles. Mask only the four outside corners and
// stroke each group once, keeping the internal splitter square.
fn outline(ctx: &Gui, rect: egui::Rect) {
    if !rect.is_positive() {
        return;
    }
    let painter = ctx
        .layer_painter(egui::LayerId::background())
        .with_clip_rect(rect);
    painter.rect_stroke(
        rect,
        theme::PANEL_RADIUS,
        (5., theme::current(ctx).chrome),
        egui::StrokeKind::Outside,
    );
    painter.rect_stroke(
        rect,
        theme::PANEL_RADIUS,
        theme::current(ctx).edge(),
        egui::StrokeKind::Inside,
    );
}

#[derive(Clone, Copy)]
enum Divider {
    Sidebar,
    Source,
    Tools,
}

impl Divider {
    fn id(self) -> egui::Id {
        egui::Id::new(match self {
            Self::Sidebar => "project-navigation",
            Self::Source => "source-pane",
            Self::Tools => "tools",
        })
    }

    fn panel(self, ctx: &Gui, prefs: &super::Preferences) -> egui::SidePanel {
        let id = self.id();
        // egui otherwise restores a pixel width even after a window resize.
        ctx.data_mut(|d| d.remove::<egui::containers::panel::PanelState>(id));
        let width = ctx.available_rect().width();
        let [sidebar, middle, right] = prefs.three_columns;
        let [left, right] = if prefs.sidebar {
            [middle, right]
        } else {
            prefs.two_columns
        };
        let min = 190_f32.min(width * 0.5);
        match self {
            Self::Sidebar => egui::SidePanel::left(id)
                .default_width(width * sidebar)
                .width_range(160.0..=(width * 0.4).max(160.)),
            Self::Source => egui::SidePanel::left(id)
                .default_width(width * left / (left + right))
                .width_range(min..=width - min),
            Self::Tools => egui::SidePanel::right(id)
                .default_width(width * right / (left + right))
                .width_range(min..=width - min),
        }
    }

    // Only user drags change the stored layout. Never persist a temporary
    // minimum width imposed by a narrow window.
    fn update(self, ctx: &Gui, prefs: &mut super::Preferences, width: f32, available: f32) -> bool {
        let resize = self.id().with("__resize");
        if ctx.dragged_id() == Some(resize) && available > 0. {
            let fraction = width / available;
            let [sidebar, middle, right] = prefs.three_columns;
            let left = match self {
                Self::Sidebar => middle / (middle + right),
                Self::Source => fraction,
                Self::Tools => 1. - fraction,
            };
            if prefs.sidebar {
                let sidebar = if matches!(self, Self::Sidebar) {
                    fraction
                } else {
                    sidebar
                };
                prefs.three_columns =
                    [sidebar, (1. - sidebar) * left, (1. - sidebar) * (1. - left)];
            } else {
                prefs.two_columns = [left, 1. - left];
            }
        }
        ctx.drag_stopped_id() == Some(resize)
    }
}

impl App {
    pub(super) fn change_tabs(&mut self, action: Action) -> anyhow::Result<()> {
        let e = self.editor.as_mut().unwrap();
        anyhow::ensure!(
            !e.composing && self.paper_table.is_none(),
            Text::FinishCurrentInput.get()
        );
        let mut next = self.groups.clone();
        let tab = next.apply(action);
        let target = tab.proof().or_else(|| {
            let mut visible = next.visible_proofs();
            let first = visible.next()?;
            (first != e.main && visible.all(|p| p != e.main)).then_some(first)
        });
        if let Some(path) = target
            && path != e.main
        {
            e.select_target(path)?;
        }
        if matches!(tab, Tab::Resource(_)) {
            e.apply()?;
            e.block = None;
            e.jump = None;
            e.paper_selection = None;
            e.paper_cursor = false;
            self.focus = false;
            self.edit_key = None;
        } else if let Tab::File(file) = &tab {
            if *file != e.file || e.paper_cursor {
                activate(e, file)?;
            }
            self.focus = true;
        } else {
            if next.source != e.file {
                activate(e, &next.source)?;
            }
            e.paper_cursor = true;
            self.focus = false;
        }
        self.groups = next;
        self.view = self.groups.view();
        self.tools.open = false;
        Ok(())
    }

    pub fn launch(
        entry: Option<Next>,
        prefs: super::Preferences,
    ) -> impl FnOnce(&eframe::CreationContext<'_>) -> Self {
        #[cfg(target_os = "macos")]
        {
            move |cc| {
                let entry = entry
                    .or_else(|| crate::platform::macos::initial_document().map(Self::open_action));
                Self::with_preferences(entry, prefs)(&cc.egui_ctx)
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let attach = Self::with_preferences(entry, prefs);
            move |cc| attach(&cc.egui_ctx)
        }
    }

    fn input_pending(&self, ctx: &Gui) -> bool {
        self.edit_key.is_some()
            || !self.queued_keys.is_empty()
            || ctx.input(|i| {
                i.events.iter().any(|ev| {
                    cut_or_paste(ev)
                        || matches!(
                            ev,
                            egui::Event::Text(_)
                                | egui::Event::Ime(_)
                                | egui::Event::Key { pressed: true, .. }
                        )
                })
            })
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
                    self.message = Some(Text::PdfInterrupted.get().into());
                    self.pdf_task = None;
                }
                _ => {}
            }
        }
        if let Some(path) = self.editor.as_mut().and_then(|e| self.versions.poll(e)) {
            let r = self.request(Next::Folder(path), ctx);
            self.record(r);
        }

        let block = self.blank_start || self.editor.as_ref().is_some_and(|e| e.block.is_some());
        // Menu shortcuts run before TextEdit. Deliver any preceding input first.
        let command_key = |ev: &egui::Event| matches!(ev, egui::Event::Key { pressed: true, modifiers, .. } if modifiers.command);
        if block
            || !self.queued_keys.is_empty()
            || ctx.input(|i| {
                i.events.iter().any(|ev| {
                    command_key(ev) || cut_or_paste(ev) || matches!(ev, egui::Event::Ime(_))
                })
            })
        {
            ctx.input_mut(|i| {
                self.queued_keys.append(&mut i.events);
                std::mem::swap(&mut self.queued_keys, &mut i.events);
                // Execute a block command after the preceding text has updated the
                // caret. A busy frame can contain an entire title and two Returns.
                let mut edited = false;
                let mut boundary = false;
                let mut inserted = false;
                for (at, event) in i.events.iter().enumerate() {
                    // Finish the previous insertion before borrowing a new
                    // IME candidate buffer, even when both arrive in one frame.
                    if inserted && matches!(event, egui::Event::Ime(egui::ImeEvent::Preedit(text)) if !text.is_empty()) {
                        self.queued_keys = i.events.split_off(at);
                        break;
                    }
                    let clipboard = cut_or_paste(event);
                    let changes_text = clipboard || matches!(
                        event, egui::Event::Text(_) | egui::Event::Ime(egui::ImeEvent::Commit(_))
                    );
                    inserted |= changes_text;
                    // A cut or paste needs its own undo step even when adjacent
                    // keystrokes or undo arrive in the same frame.
                    let command = clipboard || command_key(event) || block && matches!(
                        event,
                        egui::Event::Key {
                            key: Key::Enter | Key::Backspace,
                            pressed: true,
                            ..
                        }
                    );
                    let input = changes_text || matches!(event, egui::Event::Key { pressed: true, .. });
                    if (edited && command) || (boundary && input) {
                        self.queued_keys = i.events.split_off(at);
                        break;
                    }
                    edited |= input;
                    boundary |= command
                        || block && matches!(event, egui::Event::Text(t) if t.ends_with([' ', '　', '、']));
                }
            });
            if !self.queued_keys.is_empty() {
                ctx.request_repaint();
            }
        }
        if let Some(e) = &mut self.editor {
            e.tick(ctx);
        }
        if !self.closing && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.close_pending = true;
        }
        if self.close_pending {
            if self
                .gallery
                .as_ref()
                .is_some_and(|library| library.writing())
            {
                return;
            }
            #[cfg(windows)]
            if self
                .overleaf
                .as_ref()
                .is_some_and(|window| window.uploading())
            {
                // Do not interrupt a confirmed upload between directories.
                return;
            }
            // The platform can deliver the last keystroke together with Close.
            if self.input_pending(ctx) {
                ctx.request_repaint();
            } else {
                self.close_pending = false;
                self.gallery = None;
                #[cfg(windows)]
                self.overleaf.take();
                let r = self.request(Next::Close, ctx);
                self.record(r);
            }
        }
        #[cfg(windows)]
        if self.overleaf.is_some() {
            return;
        }
        if self.next.is_some()
            || self.gallery.is_some()
            || self.closing
            || self.nav.modal_open()
            || self.versions.modal_open()
            || self.form.is_some()
            || self.settings.is_some()
            || self.convert.is_some()
            || self.eps.is_some()
            || self.info.is_some()
        {
            return;
        }
        #[cfg(target_os = "macos")]
        if crate::platform::macos::pending() {
            // Finder and mouse menu picks arrive outside winit's key queue.
            // Give TextEdit one frame to apply outstanding input before a
            // command can save or replace the working document.
            if self.input_pending(ctx) {
                ctx.request_repaint();
            } else if let Some(event) = crate::platform::macos::next_event() {
                let result = self.native_action(ctx, event);
                self.record(result);
                ctx.request_repaint();
                return;
            }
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
        if let Some((index, cmd)) = ctx.input(|i| shortcut(&i.events, &self.bindings)) {
            if matches!(
                cmd,
                Command::Insert(_) | Command::Format(_) | Command::Review
            ) && ctx.wants_keyboard_input()
                && self.editor.as_ref().is_some_and(|e| {
                    !ctx.memory(|m| m.has_focus(active_widget_id(e, self.blank_start)))
                })
            {
                return;
            }
            ctx.input_mut(|i| i.events.remove(index));
            let r = self.run(cmd, ctx);
            self.record(r);
        }
    }
}

impl App {
    pub(super) fn load_external(&mut self) -> anyhow::Result<()> {
        let e = self.editor.as_mut().unwrap();
        let previous = e.main.clone();
        e.load_external()?;
        self.proof_history = None;
        self.edit_key = None;
        if previous != e.main {
            let next = self.editor.take().unwrap();
            self.install(next, self.view);
        }
        Ok(())
    }

    fn document_alerts(&mut self, ctx: &Gui) {
        let mut reload = false;
        if let Some(e) = &mut self.editor {
            if e.error.is_some()
                && e.eps_progress.is_none()
                && !e.pending
                && !e.conflict
                && !e.dirty()
                && !e.reviewing
            {
                let engine = super::settings::suggested_engine(e);
                let eps = e
                    .inputs
                    .as_deref()
                    .and_then(|i| e.compile_log.missing_eps(i));
                if engine.is_some() || eps.is_some() {
                    egui::TopBottomPanel::bottom("error-actions")
                        .show_separator_line(false)
                        .frame(
                            egui::Frame::new()
                                .fill(theme::current(ctx).chrome)
                                .inner_margin(egui::Margin::symmetric(14, 4)),
                        )
                        .show(ctx, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                if let Some(engine) = engine {
                                    if ui
                                        .button(i18n::try_engine(engine))
                                        .on_hover_text(Text::SwitchHint.get())
                                        .clicked()
                                    {
                                        self.settings =
                                            Some(super::Settings::suggest(&self.prefs, e, engine));
                                    }
                                } else if let Some(eps) = eps {
                                    if ui
                                        .button(Text::ConvertEps.get())
                                        .on_hover_text(i18n::eps_hint(eps.display()))
                                        .clicked()
                                    {
                                        e.prepare_eps(eps.clone());
                                    }
                                    if let Some(inputs) = &e.inputs
                                        && super::eps::multiple(inputs)
                                        && ui.button(Text::BatchSelect.get()).clicked()
                                    {
                                        self.eps = Some(super::eps::Batch::new(inputs, &eps));
                                    }
                                    ui.weak(Text::TrustFiles.get());
                                }
                            });
                        });
                }
            }
            if e.conflict {
                egui::TopBottomPanel::top("conflict").show(ctx, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            toolbar::glyph(Glyph::TriangleAlert, 17.)
                                .color(theme::colors(ui).danger),
                        );
                        ui.label(Text::Conflict.get());
                        if ui.button(Text::SaveDraftAs.get()).clicked()
                            && let Some(path) = draft_destination(&e.file)
                        {
                            let mut draft = e.draft.clone();
                            if let Some(edit) = &e.inline {
                                draft = edit.draft_source();
                            }
                            if path
                                .canonicalize()
                                .ok()
                                .is_some_and(|p| p == e.root.join(&e.file))
                            {
                                self.message = Some(Text::RenameDraft.get().into());
                            } else if let Err(err) =
                                crate::project::draft::write_source(&path, &draft)
                            {
                                self.message = Some(err.to_string());
                            }
                        }
                        reload = ui.button(Text::UseDisk.get()).clicked();
                    });
                });
            } else if let Some(file) = e.compilation.external.file() {
                egui::TopBottomPanel::top("external-changes").show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            toolbar::glyph(Glyph::FileClock, 17.).color(theme::colors(ui).green),
                        );
                        ui.label(Text::ExternalChanges.get())
                            .on_hover_text(file.display().to_string());
                        reload = ui.button(Text::LoadChanges.get()).clicked();
                    });
                });
            }
            if e.reviewing
                && let Err(err) = self.nav.reviews.sync(e)
            {
                self.message = Some(err.to_string());
            }
        }
        if reload {
            let result = self.load_external();
            self.record(result);
        }
    }

    pub(super) fn document_panes(&mut self, ctx: &Gui, allow_page_transition: bool) {
        let colors = theme::current(ctx);
        self.document_regions.fill(egui::Rect::NOTHING);
        self.source_position = None;
        // In split view the tools replace the paper, so finish any active paper edit first.
        if self.tools.open
            && self.view == View::Split
            && let Some(e) = &self.editor
            && (e.paper_cursor || e.inline.is_some() || e.block.is_some())
        {
            if e.composing || self.paper_table.is_some() {
                self.tools.open = false;
                self.message = Some(Text::FinishEdit.get().into());
            } else {
                let e = self.editor.as_mut().unwrap();
                if let Err(err) = e.apply() {
                    self.tools.open = false;
                    self.message = Some(err.to_string());
                } else {
                    e.block = None;
                    e.paper_cursor = false;
                }
            }
        }
        if let Some((file, line)) = self.tools.jump.take() {
            let result = (|| -> anyhow::Result<()> {
                let e = self.editor.as_mut().unwrap();
                anyhow::ensure!(
                    !e.pending
                        && !e.dirty()
                        && e.inputs.as_ref().and_then(|v| v.texts.get(&file))
                            == Some(&e.current_text(&file)?),
                    Text::RecompileToJump.get()
                );
                e.flush()?;
                e.block = None;
                e.switch(&file)?;
                e.paper_cursor = false;
                let range = crate::typeset::mapping::line_range(&e.draft, line)
                    .ok_or_else(|| anyhow::anyhow!(Text::LineMissing.get()))?;
                e.jump = Some(range);
                self.focus = true;
                if self.view == View::Proof {
                    self.view = View::Split;
                }
                Ok(())
            })();
            self.record(result);
        }
        let can_export = self.enabled(Command::Export);
        let can_present = self.enabled(Command::Present);
        if let Some(e) = &mut self.editor {
            let w = ctx.available_rect().width();
            let seam = ctx.available_rect().left();
            // Keep the editor and proof at their final widths during the reveal.
            let reveal = ctx.animate_bool_with_time_and_easing(
                Divider::Sidebar.id().with("reveal"),
                self.prefs.sidebar,
                0.14,
                egui::emath::easing::cubic_out,
            );
            if self.prefs.sidebar {
                let sidebar = Divider::Sidebar
                    .panel(ctx, &self.prefs)
                    .show_separator_line(false)
                    .frame(
                        egui::Frame::new()
                            .fill(colors.navigation)
                            .corner_radius(egui::CornerRadius {
                                ne: theme::PANEL_RADIUS,
                                se: theme::PANEL_RADIUS,
                                ..Default::default()
                            })
                            .inner_margin(egui::Margin {
                                top: 4,
                                ..egui::Margin::same(9)
                            }),
                    )
                    .show(ctx, |ui| {
                        ui.set_width(ui.available_width());
                        ui.multiply_opacity(reveal);
                        if let Err(err) = self.nav.pane(
                            ui,
                            e,
                            &mut self.view,
                            &mut self.versions,
                            &mut self.prefs,
                            self.groups.resource.as_deref(),
                        ) {
                            self.message = Some(err.to_string());
                        }
                    });
                if Divider::Sidebar.update(ctx, &mut self.prefs, sidebar.response.rect.width(), w)
                    && let Err(err) = self.prefs.save_columns()
                {
                    self.message = Some(err.to_string());
                }
            }
            let mut navigation = ctx.available_rect();
            navigation.max.x = navigation.left();
            navigation.min.x = ctx.screen_rect().left() + f32::from(theme::GUTTER);
            if self.prefs.sidebar && seam > navigation.left() {
                let painter = ctx.layer_painter(egui::LayerId::background());
                painter.vline(
                    painter.round_to_pixel_center(seam),
                    navigation.shrink(1.).y_range(),
                    (1. / painter.pixels_per_point(), colors.rule),
                );
            }
            outline(ctx, navigation);
            if let Err(err) = self.nav.follow_outline(e, self.view) {
                self.message = Some(err.to_string());
            }
        }
        if let Some(tab) = self.nav.requested.take() {
            if let Tab::Proof(target) = tab {
                let result = self.compile(Command::Compile, Some(&target));
                self.record(result);
            } else {
                if self.groups.view() == View::Proof {
                    self.groups.preset(
                        View::Split,
                        &self.groups.source.clone(),
                        &self.editor.as_ref().unwrap().main,
                    );
                }
                let result = self.change_tabs(Action::Select(tab));
                if result.is_ok() && self.groups.resource.is_some() {
                    ctx.memory_mut(|m| m.stop_text_input());
                }
                self.record(result);
            }
        }
        if let Some(e) = &mut self.editor {
            if self.view != View::Proof {
                self.blank_start = false;
            }
            if self.zoom_target != e.main {
                let old = std::mem::replace(&mut self.zoom_target, e.main.clone());
                self.target_zooms.insert(old, self.zoom);
                self.zoom = self
                    .target_zooms
                    .get(&e.main)
                    .copied()
                    .unwrap_or(self.prefs.zoom);
                self.proof_history = None;
                self.paper_table = None;
                self.blank_start = false;
            }
            let workspace = ctx
                .available_rect()
                .shrink2(egui::vec2(f32::from(theme::GUTTER), 0.));
            let show_tools = self.tools.open;
            let tools_on_right = show_tools && self.view != View::Split;
            if tools_on_right {
                let width = ctx.available_rect().width();
                let tools = Divider::Tools
                    .panel(ctx, &self.prefs)
                    .frame(
                        egui::Frame::new()
                            .fill(colors.panel)
                            .outer_margin(egui::Margin {
                                right: theme::GUTTER,
                                ..Default::default()
                            }),
                    )
                    .show(ctx, |ui| self.tools.pane(ui, e, &mut self.nav));
                if Divider::Tools.update(ctx, &mut self.prefs, tools.response.rect.width(), width)
                    && let Err(err) = self.prefs.save_columns()
                {
                    self.message = Some(err.to_string());
                }
            }
            let focus = self.focus
                && self.groups.resource.is_none()
                && !self.nav.modal_open()
                && ctx.memory(|m| m.top_modal_layer().is_none());
            if focus {
                self.focus = false;
                if e.block.is_some() || e.inline.is_some() {
                    ctx.memory_mut(|m| m.request_focus(active_widget_id(e, self.blank_start)));
                }
            }
            let format = self.format.take();
            let mut toolbar = None;
            let mut source_action = None;
            let mut action = None;
            if self.groups.view() != self.view {
                self.groups.preset(self.view, &e.file, &e.main);
            } else if self.view != View::Proof
                && (e.jump.is_some() || (!e.paper_cursor && self.groups.source != e.file))
            {
                if e.paper_cursor {
                    self.groups.follow_proof(&e.file);
                } else {
                    self.groups.open(&e.file);
                }
            }
            self.resources.retain(&self.groups);
            let split = self.groups.panes.len() == 2;
            let other = self
                .groups
                .visible_proofs()
                .find(|p| *p != e.main)
                .map(|p| p.to_owned());
            e.retain_proofs(other.as_deref(), |p| self.groups.has_proof(p));
            let tool_side = self
                .groups
                .panes
                .iter()
                .position(|g| g.active.proof() == Some(e.main.as_path()))
                .unwrap_or_else(|| 1 - self.groups.owner(&Tab::File(e.file.clone())).unwrap_or(0));
            let mut draw = |ui: &mut egui::Ui, i: usize| {
                ui.spacing_mut().item_spacing.y = 0.;
                let area = ui.available_rect_before_wrap();
                ui.set_min_size(area.size());
                ui.shrink_clip_rect(area);
                if show_tools && split && i == tool_side {
                    ui.painter().rect_filled(area, 0., theme::colors(ui).panel);
                    ui.spacing_mut().item_spacing.y = 5.;
                    self.tools.pane(ui, e, &mut self.nav);
                    return;
                }
                let tab = self.groups.panes[i].active.clone();
                let reserve = if matches!(tab, Tab::File(_)) {
                    compile_menu::WIDTH
                } else {
                    0.
                };
                if let Some(next) = self.groups.strip(ui, i, reserve) {
                    action = Some(next);
                }
                if let Tab::File(file) = &tab {
                    let mut controls = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(area)
                            .id_salt(("build", file)),
                    );
                    if let Some(cmd) = compile_menu::source(&mut controls, e, file) {
                        source_action = Some((file.clone(), cmd));
                    }
                }
                let bounds = ui.available_rect_before_wrap().intersect(area);
                // The content ID follows the tab, even when it moves between panels.
                let mut content = egui::Ui::new(
                    ctx.clone(),
                    egui::Id::new(("document", &e.root, &tab)),
                    egui::UiBuilder::new()
                        .max_rect(bounds)
                        .layer_id(ui.layer_id()),
                );
                let ui = &mut content;
                ui.set_clip_rect(bounds);
                self.document_regions[i] = bounds;
                let pressed = ui.rect_contains_pointer(bounds)
                    && ui.input(|i| i.pointer.primary_pressed())
                    && !e.composing;
                if let Tab::Resource(file) = &tab {
                    if pressed && self.groups.resource.as_ref() != Some(file) {
                        action = Some(Action::Select(tab.clone()));
                    }
                    self.resources.show(ui, e, file);
                } else if let Tab::File(file) = &tab {
                    ui.painter()
                        .rect_filled(bounds, 0., theme::colors(ui).source);
                    if file.as_os_str().is_empty() {
                        ui.centered_and_justified(|ui| ui.weak(Text::OpenOrNew.get()));
                        return;
                    }
                    if pressed
                        && (e.file != *file || e.paper_cursor || self.groups.resource.is_some())
                    {
                        match activate(e, file) {
                            Ok(()) => {
                                self.groups.resource = None;
                                self.groups.source = file.clone();
                                ctx.memory_mut(|m| m.request_focus(super::editing::editing_id(e)));
                            }
                            Err(err) => self.message = Some(err.to_string()),
                        }
                    }
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(10, 9))
                        .show(ui, |ui| {
                            if let Some(position) = super::source::pane(
                                ui,
                                e,
                                file,
                                focus && e.block.is_none() && e.inline.is_none(),
                                if e.block.is_none() { format } else { None },
                                &self.prefs,
                                &mut self.nav,
                            ) {
                                self.source_position = Some(position);
                            }
                        });
                } else if let Tab::Proof(path) = &tab {
                    ui.painter()
                        .rect_filled(bounds, 0., theme::colors(ui).canvas);
                    if path != &e.main {
                        if pressed {
                            action = Some(Action::Select(tab.clone()));
                        }
                        let zoom = self
                            .target_zooms
                            .entry(path.clone())
                            .or_insert(self.prefs.zoom);
                        let result = e.comparison(path, |e| {
                            super::paper::comparison(ui, e, zoom, &mut self.nav.reviews)
                        });
                        match result {
                            Ok(Some(cmd)) => {
                                action = Some(Action::Select(tab.clone()));
                                toolbar = Some(cmd);
                            }
                            Ok(None) => {}
                            Err(err) => self.message = Some(err.to_string()),
                        }
                        return;
                    }
                    if pressed {
                        self.groups.resource = None;
                        e.paper_cursor = true;
                    }
                    let spacing = ui.spacing().item_spacing.y;
                    ui.spacing_mut().item_spacing.y = 0.;
                    match proof_toolbar(ui, e, &mut self.zoom, can_export, can_present) {
                        Ok(Some(cmd)) => toolbar = Some(cmd),
                        Ok(None) => {}
                        Err(err) => self.message = Some(err.to_string()),
                    }
                    self.document_regions[i] = ui.available_rect_before_wrap().intersect(bounds);
                    ui.spacing_mut().item_spacing.y = spacing;
                    ui.visuals_mut().text_cursor.stroke.color = theme::colors(ui).green;
                    if let Some(table) = &mut self.paper_table {
                        match table.show(ui, e) {
                            Ok((open, changed)) => {
                                if changed {
                                    self.proof_history = Some((e.file.clone(), e.draft.clone()));
                                }
                                if !open {
                                    self.paper_table = None;
                                }
                            }
                            Err(err) => {
                                self.paper_table = None;
                                self.message = Some(err.to_string());
                            }
                        }
                    }
                    let range = self
                        .blank_start
                        .then(|| tex::body(&e.draft, e.file != e.main))
                        .flatten();
                    if let Some(range) = &range
                        && allow_page_transition
                        && e.texture.is_some()
                        && e.error.is_none()
                        && !e.pending
                        && !e.composing
                    {
                        let page = &e.edition.as_ref().unwrap().pages[e.page];
                        let anchor = crate::editor::PaperBlock::body_anchor(page, BLANK_MARGIN);
                        if focus {
                            ctx.memory_mut(|m| m.request_focus(block_id(e, range.start)));
                        }
                        e.block = Some(crate::editor::PaperBlock {
                            range: range.clone(),
                            whole_body: true,
                            anchor,
                            font_size: BLANK_FONT,
                            caret: None,
                            original: e.draft.clone(),
                        });
                        self.blank_start = false;
                        e.paper_cursor = true;
                    }
                    let result = if self.blank_start
                        && let Some(range) = range
                    {
                        blank_page(ui, e, range, &mut self.zoom, focus, format)
                    } else {
                        page_view(
                            ui,
                            e,
                            &mut self.zoom,
                            &mut self.view,
                            format,
                            &mut self.nav.reviews,
                        )
                    };
                    if let Err(err) = result {
                        self.message = Some(err.to_string());
                    }
                    if std::mem::take(&mut e.paper_splice) {
                        self.blank_start = false;
                        self.proof_history = Some((e.file.clone(), e.draft.clone()));
                    }
                }
            };
            let frame = egui::Frame::new().fill(colors.chrome);
            let mut resized = None;
            if split {
                let width = ctx.available_rect().width();
                let panel = Divider::Source
                    .panel(ctx, &self.prefs)
                    .frame(frame.inner_margin(egui::Margin {
                        left: theme::GUTTER,
                        ..Default::default()
                    }))
                    .show(ctx, |ui| draw(ui, 0));
                resized = Some((panel.response.rect.width(), width));
            }
            egui::CentralPanel::default()
                .frame(frame.inner_margin(egui::Margin {
                    left: if split { 0 } else { theme::GUTTER },
                    right: if tools_on_right { 0 } else { theme::GUTTER },
                    ..Default::default()
                }))
                .show(ctx, |ui| draw(ui, usize::from(split)));
            outline(ctx, workspace);
            if let Some((actual, width)) = resized
                && Divider::Source.update(ctx, &mut self.prefs, actual, width)
                && let Err(err) = self.prefs.save_columns()
            {
                self.message = Some(err.to_string());
            }
            if let Err(err) = self.nav.reviews.popup(ctx, e) {
                self.message = Some(err.to_string());
            }
            if let Some(action) = action {
                let result = self.change_tabs(action);
                if result.is_err() {
                    toolbar = None;
                }
                if result.is_ok() && self.groups.resource.is_some() {
                    ctx.memory_mut(|m| {
                        m.surrender_focus(super::editing::editing_id(self.editor.as_ref().unwrap()))
                    });
                }
                self.record(result);
                ctx.request_repaint();
            }
            if let Some((file, cmd)) = source_action {
                let result = (|| -> anyhow::Result<()> {
                    self.change_tabs(Action::Select(Tab::File(file)))?;
                    let e = self.editor.as_mut().unwrap();
                    if let Command::Settings(section) = cmd {
                        self.settings = Some(super::Settings::for_target(
                            &self.prefs,
                            e,
                            section,
                            e.source_target(&e.file),
                        ));
                        Ok(())
                    } else {
                        self.run(cmd, ctx)
                    }
                })();
                self.record(result);
                ctx.request_repaint();
            }
            if let Some(cmd) = toolbar {
                let result = self.run(cmd, ctx);
                self.record(result);
            }
        }
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &Gui, raw: &mut egui::RawInput) {
        #[cfg(target_os = "macos")]
        crate::platform::macos::finish_mouse_commit(&raw.events);
        if self.presentation.is_none() {
            super::scroll::document_wheel(ctx, raw, &self.document_regions);
        }
    }

    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        #[cfg(windows)]
        if self.editor.is_none() && self.overleaf.is_some() {
            self.overleaf_projects(ctx);
            return;
        }
        #[cfg(target_os = "macos")]
        if crate::platform::macos::is_running() {
            self.update_menu(ctx);
        }
        if self.presentation.is_some() && !ctx.input(|i| i.viewport().close_requested()) {
            self.present(ctx);
            return;
        }
        self.begin(ctx);
        self.header(ctx);
        if let Some(msg) = self.message.clone() {
            egui::TopBottomPanel::top("message")
                .frame(
                    egui::Frame::new()
                        .fill(theme::current(ctx).chrome)
                        .inner_margin(egui::Margin::symmetric(14, 5)),
                )
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(toolbar::glyph(Glyph::Info, 17.).color(theme::colors(ui).green));
                        ui.allocate_ui(egui::vec2(ui.available_width() - 38., 28.), |ui| {
                            ui.add(egui::Label::new(&msg).wrap());
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if toolbar::icon_button(ui, Glyph::X, Text::Close.get()).clicked() {
                                self.message = None;
                            }
                        });
                    });
                });
        }
        let allow_page_transition =
            !self.inserting() && ctx.memory(|m| m.top_modal_layer().is_none());
        let status = self.editor.as_ref().map(|e| self.tools.status_bar(ctx, e));
        self.document_alerts(ctx);
        self.activity_bar(ctx);
        self.document_panes(ctx, allow_page_transition);
        if let Some(mut ui) = status {
            self.document_status(&mut ui);
        }
        self.dialogs(ctx);
        #[cfg(target_os = "macos")]
        if let Some(e) = &mut self.editor
            && let Some((file, epoch, before)) = e.applied_inline.take()
            && epoch == e.edit_epoch
        {
            // Keep undo available after Save/Return, even in proof-only view
            // where there may never have been a source TextEdit on screen.
            let id = super::editing::source_id(e, &file);
            let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
            let selection = state.cursor.char_range().unwrap_or_default();
            let mut undo = state.undoer();
            undo.add_undo(&(selection, before.replace("\r\n", "\n")));
            if file == e.file {
                undo.feed_state(
                    ctx.input(|i| i.time),
                    &(selection, e.draft.replace("\r\n", "\n")),
                );
                self.proof_history = Some((file, e.draft.clone()));
            }
            state.set_undoer(undo);
            state.store(ctx, id);
        }
        // egui-winit sends the whole widget rectangle to the input method.
        // For a multiline editor the candidate window belongs at the caret.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        ctx.output_mut(|out| {
            if let Some(ime) = &mut out.ime {
                ime.rect = ime.cursor_rect;
            }
        });
    }
}

#[test]
fn drag_tabs_and_edit_distinct_files() -> anyhow::Result<()> {
    use egui::{Event, PointerButton, Pos2, Rect, pos2, vec2};
    let tmp = tempfile::tempdir()?;
    let a = tmp.path().join("main.tex");
    let b = tmp.path().join("methods.tex");
    fs::write(
        &a,
        "\\documentclass{article}\n\\begin{document}\n\\input{methods}\n\\end{document}",
    )?;
    fs::write(&b, "Chapter")?;
    let ctx = Gui::default();
    let mut app = App::start(&ctx, None);
    app.prefs.sidebar = false;
    app.prefs.two_columns = [0.5; 2];
    let mut editor = Editor::open(&a, &ctx)?;
    editor.inputs = Some(std::sync::Arc::new(editor.current_inputs()?));
    app.install(editor, View::Split);
    let mut time = 0.;
    let mut run = |app: &mut App, events: Vec<Event>| {
        time += 0.04;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200., 760.))),
            events,
            time: Some(time),
            ..Default::default()
        };
        let out = ctx.run(input, |ctx| app.document_panes(ctx, true));
        assert!(app.message.is_none(), "{:?}", app.message);
        out.shapes
            .into_iter()
            .filter_map(|s| {
                if let egui::Shape::Text(t) = s.shape {
                    Some((t.galley.text().to_string(), t.pos + t.galley.size() * 0.5))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
    };
    let mouse = |pos, pressed| {
        vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            },
        ]
    };
    run(&mut app, vec![]);
    let e = app.editor.as_mut().unwrap();
    e.pending = false;
    e.compile_log.entries.push(crate::typeset::log::Entry {
        level: crate::typeset::log::Level::Info,
        message: "Overfull \\hbox (1pt too wide) in paragraph at lines 1--2".into(),
        location: Some(("methods.tex".into(), 1)),
    });
    app.tools.show_logs();
    run(&mut app, vec![]);
    let screen = run(&mut app, vec![]);
    let link = screen
        .iter()
        .find(|(s, _)| s.starts_with("methods.tex · "))
        .unwrap_or_else(|| panic!("{screen:?}"))
        .1;
    run(&mut app, vec![Event::PointerMoved(link)]);
    run(&mut app, mouse(link, true));
    run(&mut app, mouse(link, false));
    run(&mut app, vec![]);
    assert_eq!(
        app.editor.as_ref().unwrap().file,
        std::path::Path::new("methods.tex")
    );
    let id = super::editing::editing_id(app.editor.as_ref().unwrap());
    let [a0, b0] = egui::TextEdit::load_state(&ctx, id)
        .unwrap()
        .cursor
        .char_range()
        .unwrap()
        .sorted_cursors();
    assert_eq!(a0.index..b0.index, 0.."Chapter".len());
    app.tools.open = false;
    run(&mut app, vec![]);
    let labels = run(&mut app, vec![]);
    let start = labels
        .iter()
        .find(|(s, _)| s == "methods.tex")
        .unwrap_or_else(|| panic!("{labels:?}"))
        .1;
    assert!(start.x < 550. && start.y < 40., "{labels:?}");
    let dest = pos2(880., 240.);
    run(&mut app, vec![Event::PointerMoved(start)]);
    run(&mut app, mouse(start, true));
    run(&mut app, vec![Event::PointerMoved(start + vec2(20., 0.))]);
    run(&mut app, vec![Event::PointerMoved(dest)]);
    run(&mut app, mouse(dest, false));
    assert_eq!(app.groups.panes[1].active, Tab::File("methods.tex".into()));
    let panes = run(&mut app, vec![]);
    for (text, token) in [("documentclass", "LEFT"), ("Chapter", "RIGHT")] {
        let pos = panes
            .iter()
            .find(|(label, _)| label.contains(text))
            .unwrap()
            .1;
        run(&mut app, vec![Event::PointerMoved(pos)]);
        run(&mut app, mouse(pos, true));
        let screen = run(&mut app, mouse(pos, false));
        assert_eq!(
            ctx.memory(|m| m.focused()),
            Some(super::editing::editing_id(app.editor.as_ref().unwrap())),
            "{token} {screen:?}"
        );
        run(&mut app, vec![Event::Text(token.to_owned())]);
        assert!(
            app.editor.as_ref().unwrap().draft.contains(token),
            "{:?}",
            app.editor.as_ref().unwrap().draft
        );
    }
    let e = app.editor.as_mut().unwrap();
    e.flush()?;
    assert!(fs::read_to_string(&a)?.contains("LEFT"));
    assert!(fs::read_to_string(&b)?.contains("RIGHT"));
    assert!(!fs::read_to_string(&a)?.contains("RIGHT"));
    app.change_tabs(Action::Swap)?;
    assert_eq!(app.groups.panes[0].active, Tab::File("methods.tex".into()));
    app.groups.reveal(
        std::path::Path::new("main.tex"),
        std::path::Path::new("main.tex"),
    );
    assert_eq!(app.groups.panes[0].active, Tab::Proof("main.tex".into()));
    app.groups.follow_proof(std::path::Path::new("methods.tex"));
    assert_eq!(app.groups.panes[0].active, Tab::Proof("main.tex".into()));
    assert_eq!(app.groups.panes[1].active, Tab::File("methods.tex".into()));
    Ok(())
}

#[test]
fn close_requested_during_typing_saves_the_last_input() -> anyhow::Result<()> {
    let ctx = Gui::default();
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("paper.typ");
    fs::write(&path, "Draft")?;
    let mut app = App::start(&ctx, None);
    let mut e = Editor::open(&path, &ctx)?;
    e.jump = Some(5..5);
    app.install(e, View::Source);
    for n in 0..4 {
        let mut input = egui::RawInput::default();
        if n == 1 {
            input.events = vec![
                egui::Event::Text("稿".into()),
                egui::Event::Paste("件".into()),
            ];
            input
                .viewports
                .get_mut(&input.viewport_id)
                .unwrap()
                .events
                .push(egui::ViewportEvent::Close);
        }
        let _ = ctx.run(input, |ctx| {
            app.begin(ctx);
            app.document_panes(ctx, true);
        });
        if app.closing {
            break;
        }
    }
    assert!(app.closing);
    assert_eq!(fs::read_to_string(path)?, "Draft稿件");
    Ok(())
}

#[test]
fn paste_is_one_undo_step_between_keystrokes() {
    use egui::Event;
    let ctx = Gui::default();
    let mut app = App::start(&ctx, None);
    let mut editor = app.editor.take().unwrap();
    let original = editor.draft.clone();
    editor.jump = Some(0..0);
    app.install(editor, View::Source);
    let mut draw = |mut events| {
        for _ in 0..4 {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                app.begin(ctx);
                app.document_panes(ctx, true);
            });
            if app.queued_keys.is_empty() {
                break;
            }
            events = vec![];
        }
        assert!(app.queued_keys.is_empty());
        app.editor
            .as_ref()
            .unwrap()
            .draft
            .strip_suffix(&original)
            .unwrap()
            .to_owned()
    };
    let key = |key, modifiers| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    let undo = || key(Key::Z, CTRL);
    let paste = || Event::Paste("内容".into());
    draw(vec![]);
    assert_eq!(draw(vec![Event::Text("前".into())]), "前");
    assert_eq!(draw(vec![paste()]), "前内容");
    assert_eq!(draw(vec![undo()]), "前");
    assert_eq!(draw(vec![key(Key::Z, SHIFT)]), "前内容");
    draw(vec![key(Key::ArrowLeft, Modifiers::SHIFT)]);
    assert_eq!(draw(vec![Event::Cut]), "前内");
    assert_eq!(draw(vec![undo()]), "前内容");
    // Undo also restores the selection.
    assert_eq!(draw(vec![Event::Paste("词".into())]), "前内词");
    assert_eq!(draw(vec![undo()]), "前内容");
    assert_eq!(draw(vec![Event::Text("词".into())]), "前内词");
    // A busy frame can receive paste and undo together.
    assert_eq!(draw(vec![paste(), undo()]), "前内词");
    assert_eq!(draw(vec![key(Key::Y, CTRL)]), "前内词内容");
    assert_eq!(
        draw(vec![
            Event::Text("甲".into()),
            paste(),
            Event::Text("乙".into())
        ]),
        "前内词内容甲内容乙"
    );
    assert_eq!(draw(vec![undo()]), "前内词内容甲内容");
    assert_eq!(draw(vec![undo()]), "前内词内容甲");
}

#[test]
fn source_folding_and_pair_input_keep_the_original_offsets() -> anyhow::Result<()> {
    use egui::{
        Event,
        text::{CCursor, CCursorRange},
    };
    let ctx = Gui::default();
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("main.tex");
    let original = "\\documentclass{article}\n\\begin{document}\n\\section{First}\nText\n\\section{Next}\nOther\n\\end{document}";
    fs::write(&path, original)?;
    let mut app = App::start(&ctx, None);
    app.install(Editor::open(&path, &ctx)?, View::Source);
    app.prefs.auto_pair = true;
    let id = super::editing::editing_id(app.editor.as_ref().unwrap());
    let draw = |app: &mut App, events| {
        let out = ctx.run(
            egui::RawInput {
                events,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 700.),
                )),
                ..Default::default()
            },
            |ctx| app.document_panes(ctx, true),
        );
        let g = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text().contains("documentclass") => {
                    Some(t.galley.clone())
                }
                _ => None,
            })
            .unwrap();
        ctx.tessellate(out.shapes, out.pixels_per_point);
        g
    };
    let initial = draw(&mut app, vec![]);
    let at = original.find("Text").unwrap() + 4;
    let mut state = egui::TextEdit::load_state(&ctx, id).unwrap();
    state
        .cursor
        .set_char_range(Some(CCursorRange::one(CCursor::new(at))));
    state.store(&ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
    let key = |key| Event::Key {
        key,
        pressed: true,
        repeat: false,
        physical_key: None,
        modifiers: Default::default(),
    };
    let folded = draw(&mut app, vec![key(Key::F2)]);
    assert!(folded.rect.height() < initial.rect.height());
    assert_eq!(app.editor.as_ref().unwrap().draft, original);
    app.editor.as_mut().unwrap().jump = Some(at..at);
    let open = draw(&mut app, vec![]);
    assert_eq!(open.rect.height(), initial.rect.height());
    draw(&mut app, vec![Event::Text("{".into())]);
    assert_eq!(
        app.editor.as_ref().unwrap().draft,
        original.replace("Text", "Text{}")
    );
    draw(&mut app, vec![key(Key::Backspace)]);
    assert_eq!(app.editor.as_ref().unwrap().draft, original);
    Ok(())
}
