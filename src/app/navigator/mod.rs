mod dialogs;
mod index;
mod outline;
mod search;

use crate::i18n::Text;
use crate::{
    app::{
        editing::View,
        theme,
        toolbar::{self, Glyph},
        versions::Versions,
    },
    editor::Editor,
    project::{self, Inputs},
    tex::tex_group,
};
use anyhow::{Context, Result, ensure};
use eframe::egui;
use index::{Reference, outline, references};
use outline::Outline;
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Copy, Default, PartialEq)]
enum Tab {
    #[default]
    Files,
    Search,
    History,
    Review,
}

#[derive(Default)]
struct Folder {
    dirs: BTreeMap<String, Folder>,
    files: Vec<PathBuf>,
}
impl Folder {
    fn directory(&mut self, path: &Path) -> &mut Folder {
        let mut dir = self;
        for name in path {
            dir = dir
                .dirs
                .entry(name.to_string_lossy().into_owned())
                .or_default();
        }
        dir
    }
    fn add(&mut self, path: &Path) {
        let dir = self.directory(path.parent().unwrap_or(Path::new("")));
        dir.files.push(path.into());
    }
    fn show(
        &self,
        ui: &mut egui::Ui,
        e: &Editor,
        selected: &Path,
        parent: &Path,
        open: &mut Option<PathBuf>,
    ) {
        let colors = theme::colors(ui);
        for (name, dir) in &self.dirs {
            let p = parent.join(name);
            // CollapsingHeader normally expands to fit the full directory name.
            let room = ui.available_width() - ui.spacing().indent - ui.spacing().button_padding.x;
            egui::CollapsingHeader::new(toolbar::file_label(ui, name, room))
                .id_salt((&e.root, &p))
                .default_open(true)
                .icon(|ui, open, response| {
                    outline::chevron(
                        ui,
                        response.rect.center(),
                        open,
                        ui.style().interact(response).text_color(),
                    );
                })
                .show(ui, |ui| dir.show(ui, e, selected, &p, open))
                .header_response
                .on_hover_text(p.display().to_string());
        }
        for path in &self.files {
            let (rect, resp) =
                ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.), egui::Sense::click());
            let chosen = path == selected;
            if chosen || resp.hovered() || resp.has_focus() {
                ui.painter().rect(
                    rect,
                    6.,
                    if chosen { colors.tint } else { colors.hover },
                    if resp.has_focus() {
                        egui::Stroke::new(1_f32, colors.green)
                    } else {
                        egui::Stroke::NONE
                    },
                    egui::StrokeKind::Inside,
                );
            }
            let (file, color) = toolbar::file_icon(ui, path);
            toolbar::paint(
                ui,
                file,
                rect.left_center() + egui::vec2(16., 0.),
                16.,
                color,
            );
            let text = path.file_name().unwrap_or_default().to_string_lossy();
            let ink = if chosen { colors.green } else { colors.ink };
            let name = toolbar::file_label(ui, &text, rect.width() - 39.);
            ui.painter().galley(
                rect.left_center() + egui::vec2(31., -name.size().y / 2.),
                name,
                ink,
            );
            resp.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, chosen, &*text)
            });
            if resp
                .on_hover_text(path.to_string_lossy().as_ref())
                .clicked()
            {
                *open = Some(path.clone());
            }
        }
    }
}

enum Dialog {
    QuickOpen {
        query: String,
        selected: usize,
        focus: bool,
    },
    New(String),
    Import(PathBuf, String),
    Folder(String),
    Replace(search::ProjectReplace),
}
#[derive(Default)]
pub struct Navigator {
    tab: Tab,
    pub reviews: crate::app::review::Review,
    search: search::Search,
    project_replace: bool,
    pub(super) local: search::FileFind,
    dialog: Option<Dialog>,
    refs: Vec<Reference>,
    snapshot: Option<Arc<Inputs>>,
    numbered: std::sync::Weak<crate::typeset::Edition>,
    tree: Folder,
    extra: Vec<PathBuf>,
    scanning: Option<std::thread::JoinHandle<std::io::Result<Vec<PathBuf>>>>,
    last_scan: Option<std::time::Instant>,
    pub(super) requested: Option<super::groups::Tab>,
    outline: Outline,
    structure: [usize; 4],
    outline_jump: Option<(egui::Id, View, usize)>,
    active: PathBuf,
    last_text: String,
}

pub(super) enum RailAction {
    Sidebar(bool),
    Templates,
    Tools,
    Settings,
}

impl Navigator {
    pub fn focus_panel(&mut self) {
        self.search.focus = self.tab == Tab::Search;
    }

    pub fn rail(
        &mut self,
        ctx: &egui::Context,
        expanded: bool,
        tools_open: bool,
        templates_open: bool,
    ) -> Option<RailAction> {
        let colors = theme::current(ctx);
        let right = if expanded { 0 } else { theme::PANEL_RADIUS };
        let painter = ctx.layer_painter(egui::LayerId::background());
        let mut rail = ctx.available_rect();
        painter.rect_filled(rail, 0., colors.chrome);
        // SidePanel clips frame outer margins at its fixed width. Keep the
        // gutter inside the layout so the rail meets the explorer exactly.
        rail.min.x += f32::from(theme::GUTTER);
        rail.max.x = rail.left() + theme::RAIL_WIDTH;
        painter.rect_filled(
            rail,
            egui::CornerRadius {
                nw: theme::PANEL_RADIUS,
                sw: theme::PANEL_RADIUS,
                ne: right,
                se: right,
            },
            colors.rail,
        );
        egui::SidePanel::left("activity-bar")
            .show_separator_line(false)
            .exact_width(theme::RAIL_WIDTH + f32::from(theme::GUTTER))
            .resizable(false)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                left: 7 + theme::GUTTER,
                top: 5,
                ..egui::Margin::symmetric(7, 7)
            }))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 5.;
                let button = |ui: &mut egui::Ui, icon, label: &str, selected| {
                    let (rect, response) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 38.),
                        egui::Sense::click(),
                    );
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, label)
                    });
                    let hovered = response.hovered() || response.has_focus();
                    let color = if selected {
                        colors.green
                    } else if hovered {
                        colors.ink
                    } else {
                        colors.muted
                    };
                    if selected || hovered {
                        ui.painter().rect(
                            rect,
                            9.,
                            if selected { colors.tint } else { colors.hover },
                            if response.has_focus() {
                                egui::Stroke::new(1_f32, colors.green)
                            } else {
                                egui::Stroke::NONE
                            },
                            egui::StrokeKind::Inside,
                        );
                    }
                    toolbar::paint(ui, icon, rect.center(), 20., color);
                    response.on_hover_text(label).clicked()
                };
                let mut action = None;
                for (tab, icon, label) in [
                    (Tab::Files, Glyph::Files, Text::ProjectFiles),
                    (Tab::Search, Glyph::Search, Text::ProjectSearchHint),
                    (Tab::History, Glyph::History, Text::History),
                    (Tab::Review, Glyph::MessagesSquare, Text::Comment),
                ] {
                    let selected = expanded && self.tab == tab;
                    if button(ui, icon, label.get(), selected) {
                        self.tab = tab;
                        action = Some(RailAction::Sidebar(!selected));
                    }
                }
                ui.add_space(12.);
                if button(
                    ui,
                    Glyph::LayoutGrid,
                    &super::menus::TEMPLATES.tooltip(ctx),
                    templates_open,
                ) {
                    action = Some(RailAction::Templates);
                }
                if button(ui, Glyph::Info, Text::InfoLogs.get(), tools_open) {
                    action = Some(RailAction::Tools);
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                    if button(ui, Glyph::Settings, Text::Settings.get(), false) {
                        action = Some(RailAction::Settings);
                    }
                });
                action
            })
            .inner
    }

    pub fn modal_open(&self) -> bool {
        self.dialog.is_some()
    }
    pub fn search(&mut self) {
        self.tab = Tab::Search;
        self.search.focus = true;
    }
    pub fn files(&mut self) {
        self.tab = Tab::Files;
    }
    pub fn history(&mut self) {
        self.tab = Tab::History;
    }
    pub fn import_notes(&mut self, e: &mut Editor, root: &Path) -> Result<usize> {
        self.reviews.import(e, root)
    }
    pub fn capture_note(&mut self, e: &mut Editor, range: std::ops::Range<usize>) -> Result<()> {
        self.reviews.capture(e, range)
    }
    pub fn review(&mut self) {
        self.tab = Tab::Review;
    }
    pub fn new_file(&mut self) {
        self.dialog = Some(Dialog::New(String::new()));
    }
    pub fn quick_open(&mut self) {
        self.dialog = Some(Dialog::QuickOpen {
            query: String::new(),
            selected: 0,
            focus: true,
        });
    }
    pub fn new_folder(&mut self) {
        self.dialog = Some(Dialog::Folder(String::new()));
    }
    pub fn import_file(&mut self) {
        if let Some(p) = rfd::FileDialog::new().pick_file() {
            let name = p
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            self.dialog = Some(Dialog::Import(p, name));
        }
    }
    pub fn citations(&mut self, e: &Editor) -> Vec<(String, String)> {
        self.update(e);
        let mut entries: BTreeMap<_, _> = self
            .refs
            .iter()
            .map(|r| (r.key.clone(), format!("{} · {}", r.title, r.file.display())))
            .collect();
        if let Some(inputs) = &e.inputs {
            for (file, text) in &inputs.texts {
                if !project::is_tex(file) {
                    continue;
                }
                let text = if file == &e.file { &e.draft } else { text };
                let mut bibliography = false;
                for line in text.lines().map(str::trim_start) {
                    if line.starts_with(r"\begin{thebibliography}") {
                        bibliography = true;
                    }
                    if line.starts_with(r"\end{thebibliography}") {
                        bibliography = false;
                    }
                    if bibliography && let Some(args) = line.strip_prefix(r"\bibitem") {
                        let args = tex_group(args, true).map_or(args, |(_, tail)| tail);
                        if let Some((key, description)) = tex_group(args, false) {
                            entries.entry(key.to_owned()).or_insert_with(|| {
                                format!("{} · {}", description.trim(), file.display())
                            });
                        }
                    }
                }
            }
        }
        entries.into_iter().collect()
    }

    pub(super) fn structure(&mut self, e: &Editor) -> [usize; 4] {
        self.update(e);
        self.structure
    }

    fn update(&mut self, e: &Editor) {
        let Some(inputs) = &e.inputs else { return };
        let changed = self
            .snapshot
            .as_ref()
            .is_none_or(|old| !Arc::ptr_eq(old, inputs));
        // Supplementary files don't invalidate the compiler snapshot. Discover
        // them independently, without walking the project on the UI thread.
        let mut refresh_tree = changed;
        if self
            .scanning
            .as_ref()
            .is_some_and(|scan| scan.is_finished())
            && let Ok(Ok(files)) = self.scanning.take().unwrap().join()
        {
            refresh_tree |= files != self.extra;
            self.extra = files;
        }
        if self.scanning.is_none()
            && (changed || self.last_scan.is_none_or(|t| t.elapsed().as_secs() >= 3))
        {
            let (root, main, snapshot) = (e.root.clone(), e.main.clone(), inputs.clone());
            self.scanning = Some(std::thread::spawn(move || {
                project::files::extra(&root, &main, &snapshot)
            }));
            self.last_scan = Some(std::time::Instant::now());
        }
        if refresh_tree {
            self.tree = Folder::default();
            for p in &inputs.dirs {
                self.tree.directory(p);
            }
            for p in inputs.paths().chain(&self.extra) {
                self.tree.add(p);
            }
            self.snapshot = Some(inputs.clone());
        }
        let edition = e
            .edition
            .as_ref()
            .filter(|doc| Arc::ptr_eq(inputs, &doc.inputs));
        let numbered = edition.map(Arc::downgrade).unwrap_or_default();
        if changed
            || self.active != e.file
            || self.last_text != e.draft
            || !self.numbered.ptr_eq(&numbered)
        {
            self.numbered = numbered;
            self.active = e.file.clone();
            self.last_text.clone_from(&e.draft);
            let mut index = index::Structure::default();
            outline(
                &e.main,
                &inputs.texts,
                &e.file,
                &e.draft,
                &mut HashSet::new(),
                &mut index,
            );
            self.structure = [
                index.headings.len(),
                index.figures,
                index.tables,
                index.equations,
            ];
            if let Some(aux) = edition.and_then(|d| d.auxiliary.as_ref()) {
                index::number_headings(&mut index.headings, aux);
            }
            self.outline.replace(index.headings, &e.root, &e.main);
            self.refs.clear();
            for (p, s) in &inputs.texts {
                if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("bib")) {
                    self.refs
                        .extend(references(p, if p == &e.file { &e.draft } else { s }));
                }
            }
        }
    }
    fn open(
        &mut self,
        ctx: &egui::Context,
        e: &mut Editor,
        view: &mut View,
        file: &Path,
        range: Option<std::ops::Range<usize>>,
    ) -> Result<()> {
        self.outline_jump = None;
        if e.inputs
            .as_ref()
            .is_some_and(|i| i.texts.contains_key(file))
            || file == e.file
        {
            e.flush()?;
            e.block = None;
            e.switch(file)?;
            e.paper_cursor = false;
            e.jump = range;
            self.requested = Some(super::groups::Tab::File(file.into()));
            ctx.memory_mut(|m| m.request_focus(crate::app::editing::editing_id(e)));
            if *view == View::Proof {
                *view = View::Split;
            }
        } else {
            self.requested = Some(super::groups::Tab::Resource(file.into()));
        }
        Ok(())
    }
    pub fn pane(
        &mut self,
        ui: &mut egui::Ui,
        e: &mut Editor,
        view: &mut View,
        versions: &mut Versions,
        prefs: &mut super::preferences::Preferences,
        resource: Option<&Path>,
    ) -> Result<()> {
        self.update(e);
        match self.tab {
            Tab::Review => self.reviews.pane(ui, e, view)?,
            Tab::History => versions.pane(ui, e, prefs.history_limit)?,
            Tab::Search => self.find(ui, e, view)?,
            Tab::Files => {
                ui.horizontal(|ui| {
                    ui.label(theme::title(Text::ProjectFiles.get(), 14.));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().button_padding = egui::vec2(5., 4.);
                        ui.visuals_mut().widgets.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
                        ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::NONE;
                        ui.menu_button(toolbar::glyph(Glyph::Plus, 16.), |ui| {
                            if ui.button(Text::NewFileMenu.get()).clicked() {
                                self.new_file();
                                ui.close_kind(egui::UiKind::Menu);
                            }
                            if ui.button(Text::NewFolder.get()).clicked() {
                                self.new_folder();
                                ui.close_kind(egui::UiKind::Menu);
                            }
                            if ui.button(Text::ImportFileMenu.get()).clicked() {
                                ui.close_kind(egui::UiKind::Menu);
                                self.import_file();
                            }
                            if ui
                                .add_enabled(
                                    e.file != e.main
                                        && (project::is_tex(&e.file) || project::is_typst(&e.file)),
                                    egui::Button::new(Text::PreviewCurrent.get()),
                                )
                                .clicked()
                            {
                                self.requested =
                                    Some(super::groups::Tab::Proof(e.source_target(&e.file)));
                                ui.close_kind(egui::UiKind::Menu);
                            }
                        });
                    });
                });
                let mut open = None;
                let (mut files, outline) = self.outline.panes(ui, prefs)?;
                egui::ScrollArea::vertical()
                    .id_salt(("files", &e.root))
                    .auto_shrink([false, false])
                    .show(&mut files, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.;
                        let over_tree = ui.rect_contains_pointer(ui.clip_rect());
                        let guides = ui.ctx().animate_bool_with_time(
                            ui.id().with("guides"),
                            over_tree,
                            0.12,
                        );
                        ui.visuals_mut().widgets.noninteractive.bg_stroke.color =
                            theme::colors(ui).border.gamma_multiply(guides);
                        if self.snapshot.is_none() {
                            if e.has_target() {
                                ui.label(e.main.to_string_lossy().as_ref());
                            }
                        } else {
                            self.tree.show(
                                ui,
                                e,
                                resource.unwrap_or(&e.file),
                                Path::new(""),
                                &mut open,
                            );
                        }
                    });
                if let Some(p) = open {
                    self.open(ui.ctx(), e, view, &p, None)?;
                }
                if let Some(mut body) = outline
                    && let Some((id, file)) = self.outline.rows(&mut body, &e.root)
                {
                    ensure!(!e.composing, Text::FinishCurrentInput.get());
                    e.flush()?;
                    e.block = None;
                    e.switch(file)?;
                    self.update(e);
                    let h = self
                        .outline
                        .heading(id)
                        .context(Text::ReselectSection.get())?;
                    e.paper_cursor = *view == View::Proof;
                    if *view != View::Proof {
                        e.jump = Some(h.at..h.at);
                    }
                    self.outline.select(id);
                    self.outline_jump =
                        (*view != View::Source).then_some((id, *view, e.reading_page));
                }
            }
        }
        Ok(())
    }

    pub fn follow_outline(&mut self, e: &mut Editor, view: View) -> Result<()> {
        let Some((id, requested_view, page)) = self.outline_jump else {
            return Ok(());
        };
        if view != requested_view
            || self.tab != Tab::Files
            || e.reading_page != page
            || e.dirty()
            || e.conflict
        {
            self.outline_jump = None;
            return Ok(());
        }
        if e.pending && e.error.is_none() {
            return Ok(());
        }
        self.outline_jump = None;
        self.update(e);
        let h = self
            .outline
            .heading(id)
            .context(Text::ReselectSection.get())?;
        if h.file != e.file {
            return Ok(());
        }
        if e.is_typst() {
            let at = h.at;
            return e.locate_typst(at);
        }
        let doc = e
            .edition
            .as_ref()
            .filter(|_| e.error.is_none())
            .context(Text::NoSectionPreview.get())?;
        ensure!(
            doc.inputs.texts.get(&h.file) == Some(&e.draft) && *doc.inputs == e.current_inputs()?,
            Text::WaitForSection.get()
        );
        let line = e.draft[..h.at].bytes().filter(|b| *b == b'\n').count() + 1;
        let (page, bounds) = doc.forward_heading(&h.file, line, &h.title)?;
        e.reveal_page(page, Some(bounds))
    }
}
