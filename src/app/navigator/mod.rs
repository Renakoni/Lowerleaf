mod dialogs;
mod index;
mod outline;

use crate::{
    app::{editing::View, versions::Versions},
    editor::Editor,
    project::{self, Inputs},
    tex::tex_group,
};
use anyhow::{Context, Result, ensure};
use eframe::egui::{self, RichText};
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

impl Tab {
    fn icon(self, painter: &egui::Painter, center: egui::Pos2, color: egui::Color32) {
        let p = |x, y| center + egui::vec2(x, y);
        let stroke = egui::Stroke::new(1.6_f32, color);
        let line = |points: &[egui::Pos2]| painter.add(egui::Shape::line(points.to_vec(), stroke));
        match self {
            Self::Files => {
                line(&[p(-6., -6.), p(-8., -6.), p(-8., 8.), p(3., 8.)]);
                line(&[
                    p(-4., -9.),
                    p(3., -9.),
                    p(8., -4.),
                    p(8., 5.),
                    p(-4., 5.),
                    p(-4., -9.),
                ]);
                line(&[p(3., -9.), p(3., -4.), p(8., -4.)]);
            }
            Self::Search => {
                painter.circle_stroke(p(-2., -2.), 6.2, stroke);
                painter.line_segment([p(2.5, 2.5), p(8., 8.)], stroke);
            }
            Self::History => {
                painter.circle_stroke(center, 8., stroke);
                line(&[p(0., -5.), center, p(4., 2.5)]);
            }
            Self::Review => {
                line(&[
                    p(-8., -7.),
                    p(8., -7.),
                    p(8., 4.),
                    p(-1., 4.),
                    p(-6., 8.),
                    p(-6., 4.),
                    p(-8., 4.),
                    p(-8., -7.),
                ]);
                painter.line_segment([p(-4., -2.), p(4., -2.)], stroke);
            }
        }
    }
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
    fn show(&self, ui: &mut egui::Ui, e: &Editor, parent: &Path, open: &mut Option<PathBuf>) {
        for (name, dir) in &self.dirs {
            let p = parent.join(name);
            egui::CollapsingHeader::new(name)
                .id_salt((&e.root, &p))
                .default_open(true)
                .show(ui, |ui| dir.show(ui, e, &p, open));
        }
        for path in &self.files {
            let (rect, resp) =
                ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.), egui::Sense::click());
            let chosen = path == &e.file;
            if chosen || resp.hovered() {
                ui.painter().rect_filled(
                    rect,
                    3.,
                    if chosen {
                        ui.visuals().selection.bg_fill
                    } else {
                        ui.visuals().widgets.hovered.bg_fill
                    },
                );
            }
            let icon = egui::Rect::from_center_size(
                egui::pos2(rect.left() + 11., rect.center().y),
                egui::vec2(9., 12.),
            );
            let ext = path.extension().and_then(|x| x.to_str()).unwrap_or("");
            let color = match ext {
                "bib" => egui::Color32::from_rgb(219, 184, 128),
                "cls" | "sty" => egui::Color32::from_rgb(184, 163, 216),
                _ if project::asset(path) => egui::Color32::from_rgb(149, 204, 177),
                _ => egui::Color32::from_rgb(152, 191, 224),
            };
            ui.painter().rect_stroke(
                icon,
                1.,
                egui::Stroke::new(1_f32, color),
                egui::StrokeKind::Inside,
            );
            ui.painter().line_segment(
                [
                    icon.left_top() + egui::vec2(2., 4.),
                    icon.right_top() + egui::vec2(-2., 4.),
                ],
                egui::Stroke::new(1_f32, color),
            );
            let text = path.file_name().unwrap_or_default().to_string_lossy();
            ui.painter()
                .with_clip_rect(rect.intersect(ui.clip_rect()))
                .text(
                    egui::pos2(icon.right() + 7., rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    text,
                    egui::FontId::proportional(14.),
                    ui.visuals().text_color(),
                );
            if resp.on_hover_text(path.display().to_string()).clicked() {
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
    Asset(PathBuf, Option<egui::TextureHandle>),
    Folder(String),
    Master(PathBuf),
}
#[derive(Default)]
pub struct Navigator {
    tab: Tab,
    pub reviews: crate::app::review::Review,
    query: String,
    search_file: Option<PathBuf>,
    focus_query: bool,
    dialog: Option<Dialog>,
    refs: Vec<Reference>,
    snapshot: Option<Arc<Inputs>>,
    tree: Folder,
    outline: Outline,
    structure: [usize; 4],
    outline_jump: Option<(egui::Id, View, usize)>,
    active: PathBuf,
    last_text: String,
}

impl Navigator {
    pub fn focus_panel(&mut self) {
        self.focus_query = self.tab == Tab::Search;
    }

    pub fn rail(
        &mut self,
        ctx: &egui::Context,
        expanded: bool,
        tools: &mut super::tools::Tools,
    ) -> Option<bool> {
        egui::SidePanel::left("activity-bar")
            .exact_width(crate::app::theme::RAIL_WIDTH)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(crate::app::theme::CHROME)
                    .inner_margin(egui::Margin::symmetric(4, 5)),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 3.;
                let button = |ui: &mut egui::Ui, label: &str, selected: bool| {
                    let (rect, response) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 34.),
                        egui::Sense::click(),
                    );
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, label)
                    });
                    let visuals = ui.style().interact(&response);
                    if selected || response.hovered() || response.has_focus() {
                        ui.painter().rect_filled(
                            rect,
                            5.,
                            if selected {
                                ui.visuals().selection.bg_fill
                            } else {
                                visuals.weak_bg_fill
                            },
                        );
                    }
                    if response.has_focus() {
                        ui.painter().rect_stroke(
                            rect.shrink(0.5),
                            5.,
                            visuals.fg_stroke,
                            egui::StrokeKind::Inside,
                        );
                    }
                    let color = if selected {
                        ui.visuals().hyperlink_color
                    } else if response.hovered() || response.has_focus() {
                        visuals.fg_stroke.color
                    } else {
                        ui.visuals().weak_text_color()
                    };
                    (
                        rect.center(),
                        color,
                        response.on_hover_text(label).clicked(),
                    )
                };
                let mut visibility = None;
                for (tab, label) in [
                    (Tab::Files, "工程文件"),
                    (Tab::Search, "搜索"),
                    (Tab::History, "版本历史"),
                    (Tab::Review, "批注"),
                ] {
                    let selected = expanded && self.tab == tab;
                    let (center, color, clicked) = button(ui, label, selected);
                    tab.icon(ui.painter(), center, color);
                    if clicked {
                        self.tab = tab;
                        visibility = Some(!selected);
                    }
                }
                ui.add_space(5.);
                ui.separator();
                ui.add_space(5.);
                let (center, color, clicked) = button(ui, "信息与日志", tools.open);
                for x in [-4.5, 4.5] {
                    for y in [-4.5, 4.5] {
                        ui.painter().rect_stroke(
                            egui::Rect::from_center_size(
                                center + egui::vec2(x, y),
                                egui::Vec2::splat(7.),
                            ),
                            1.5,
                            (1.4, color),
                            egui::StrokeKind::Inside,
                        );
                    }
                }
                if clicked {
                    tools.open = !tools.open;
                }
                visibility
            })
            .inner
    }

    pub fn modal_open(&self) -> bool {
        self.dialog.is_some()
    }
    pub fn search(&mut self, file: Option<PathBuf>) {
        self.search_file = file;
        self.tab = Tab::Search;
        self.focus_query = true;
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
        if changed {
            self.tree = Folder::default();
            for p in &inputs.dirs {
                self.tree.directory(p);
            }
            for p in inputs.paths() {
                self.tree.add(p);
            }
            self.snapshot = Some(inputs.clone());
        }
        if changed || self.active != e.file || self.last_text != e.draft {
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
            ctx.memory_mut(|m| m.request_focus(crate::app::editing::editing_id(e)));
            if *view == View::Proof {
                *view = View::Split;
            }
        } else {
            let tex = if file.extension().is_some_and(|s| {
                ["png", "jpeg", "jpg", "ico"]
                    .iter()
                    .any(|v| s.eq_ignore_ascii_case(v))
            }) {
                Some(
                    image::open(e.root.join(file))?
                        .thumbnail(900, 680)
                        .to_rgba8(),
                )
            } else {
                None
            };
            self.dialog = Some(Dialog::Asset(file.into(), None));
            if let Some(im) = tex
                && let Some(Dialog::Asset(_, slot)) = &mut self.dialog
            {
                *slot = Some(ctx.load_texture(
                    "project-asset",
                    egui::ColorImage::from_rgba_unmultiplied(
                        [im.width() as usize, im.height() as usize],
                        &im,
                    ),
                    Default::default(),
                ));
            }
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
    ) -> Result<()> {
        self.update(e);
        match self.tab {
            Tab::Review => self.reviews.pane(ui, e, view)?,
            Tab::History => versions.pane(ui, e)?,
            Tab::Search => {
                ui.strong("搜索");
                if let Some(p) = &self.search_file {
                    ui.small(p.display().to_string());
                    if ui.small_button("搜索整个工程").clicked() {
                        self.search_file = None;
                    }
                }
                let hint = if self.search_file.is_some() {
                    "搜索当前文件"
                } else {
                    "搜索工程文本"
                };
                let search = ui.add(
                    egui::TextEdit::singleline(&mut self.query)
                        .hint_text(hint)
                        .desired_width(f32::INFINITY),
                );
                if self.focus_query {
                    search.request_focus();
                    self.focus_query = false;
                }
                let mut hit = None;
                if !self.query.is_empty()
                    && let Some(inputs) = &e.inputs
                {
                    egui::ScrollArea::vertical()
                        .id_salt("results")
                        .show(ui, |ui| {
                            let mut found = 0;
                            'files: for (file, saved) in &inputs.texts {
                                if self.search_file.as_ref().is_some_and(|p| p != file) {
                                    continue;
                                }
                                let src = if file == &e.file { &e.draft } else { saved };
                                let mut start = 0;
                                for (n, line) in src.split_inclusive('\n').enumerate() {
                                    for (offset, _) in line.match_indices(&self.query) {
                                        if found == 150 {
                                            ui.small("已显示前 150 项，请缩小搜索范围。");
                                            break 'files;
                                        }
                                        found += 1;
                                        if ui
                                            .selectable_label(
                                                false,
                                                format!("{} · {}", file.display(), n + 1),
                                            )
                                            .clicked()
                                        {
                                            hit = Some((file.clone(), start + offset));
                                        }
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(line.trim()).small().weak(),
                                            )
                                            .truncate(),
                                        );
                                        ui.separator();
                                    }
                                    start += line.len();
                                }
                            }
                            if found == 0 {
                                ui.label("没有匹配的文本");
                            }
                        });
                }
                if let Some((file, start)) = hit {
                    self.open(ui.ctx(), e, view, &file, None)?;
                    if e.draft.get(start..start + self.query.len()) == Some(&self.query) {
                        e.jump = Some(start..start + self.query.len());
                    } else {
                        anyhow::bail!("文件内容已更新，请重新选择搜索结果");
                    }
                }
            }
            Tab::Files => {
                ui.horizontal(|ui| {
                    ui.strong("工程文件");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.menu_button("＋", |ui| {
                            if ui.button("新建文件…").clicked() {
                                self.new_file();
                                ui.close_kind(egui::UiKind::Menu);
                            }
                            if ui.button("新建文件夹…").clicked() {
                                self.new_folder();
                                ui.close_kind(egui::UiKind::Menu);
                            }
                            if ui.button("导入文件…").clicked() {
                                ui.close_kind(egui::UiKind::Menu);
                                self.import_file();
                            }
                            if ui
                                .add_enabled(
                                    e.file != e.main && project::is_tex(&e.file),
                                    egui::Button::new("设为编译主文件…"),
                                )
                                .clicked()
                            {
                                self.dialog = Some(Dialog::Master(e.file.clone()));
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
                        if self.snapshot.is_none() {
                            ui.label(e.main.display().to_string());
                        } else {
                            self.tree.show(ui, e, Path::new(""), &mut open);
                        }
                    });
                if let Some(p) = open {
                    self.open(ui.ctx(), e, view, &p, None)?;
                }
                if let Some(mut body) = outline
                    && let Some((id, file)) = self.outline.rows(&mut body, &e.root)
                {
                    ensure!(
                        !e.composing && !e.inline.as_ref().is_some_and(|edit| edit.composing),
                        "请先完成当前输入"
                    );
                    e.flush()?;
                    e.block = None;
                    e.switch(file)?;
                    self.update(e);
                    let h = self.outline.heading(id).context("章节已更新，请重新选择")?;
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
        let h = self.outline.heading(id).context("章节已更新，请重新选择")?;
        if h.file != e.file {
            return Ok(());
        }
        let doc = e
            .edition
            .as_ref()
            .filter(|_| e.error.is_none())
            .context("当前稿件尚未成功排版，无法定位章节")?;
        ensure!(
            doc.inputs.texts.get(&h.file) == Some(&e.draft) && *doc.inputs == e.current_inputs()?,
            "工程已更新，请在排版完成后重新选择章节"
        );
        let line = e.draft[..h.at].bytes().filter(|b| *b == b'\n').count() + 1;
        let (page, bounds) = doc.forward_heading(&h.file, line, &h.title)?;
        e.reveal_page(page, Some(bounds))
    }
}
