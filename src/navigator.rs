use crate::{
    editor::Editor,
    project::{self, Inputs},
    versions::Versions,
    workspace::View,
    writing::tex_group,
};
use anyhow::{Context, Result, ensure};
use eframe::egui::{self, RichText};
use std::{
    collections::{BTreeMap, HashSet},
    fs, io,
    path::{Component, Path, PathBuf},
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
#[derive(Clone)]
struct Heading {
    file: PathBuf,
    level: usize,
    title: String,
    at: usize,
}
fn group(s: &str, open: char, close: char) -> Option<(&str, &str)> {
    let s = s.trim_start().strip_prefix(open)?;
    let mut depth = 1;
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if c == '\\' {
            escaped = true;
        } else if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return Some((&s[..i], &s[i + c.len_utf8()..]));
            }
        }
    }
    None
}
fn outline(
    file: &Path,
    texts: &BTreeMap<PathBuf, String>,
    active: &Path,
    draft: &str,
    seen: &mut HashSet<PathBuf>,
    out: &mut Vec<Heading>,
) {
    if !seen.insert(file.into()) {
        return;
    }
    let Some(src) = texts
        .get(file)
        .map(|v| if file == active { draft } else { v.as_str() })
    else {
        return;
    };
    let mut pos = 0;
    while let Some(i) = src[pos..].find(['\\', '%']) {
        let at = pos + i;
        let rest = &src[at..];
        if rest.starts_with('%') {
            pos = at + rest.find('\n').unwrap_or(rest.len());
            continue;
        }
        let n = rest[1..]
            .bytes()
            .take_while(u8::is_ascii_alphabetic)
            .count();
        if n == 0 {
            pos = at + 1 + rest[1..].chars().next().map_or(0, char::len_utf8);
            continue;
        }
        let name = &rest[1..1 + n];
        pos = at + 1 + n;
        let args = src[pos..].trim_start().trim_start_matches('*');
        if name == "verb" {
            if let Some(c) = args.chars().next()
                && let Some(end) = args[c.len_utf8()..].find(c)
            {
                pos = src.len() - args.len() + end + 2 * c.len_utf8();
            }
            continue;
        }
        let args = tex_group(args, true).map_or(args, |(_, tail)| tail);
        let Some((value, tail)) = tex_group(args, false) else {
            continue;
        };
        if name == "begin"
            && matches!(
                value,
                "verbatim" | "verbatim*" | "lstlisting" | "minted" | "comment"
            )
        {
            let end = format!("\\end{{{value}}}");
            pos = tail
                .find(&end)
                .map_or(src.len(), |i| src.len() - tail.len() + i + end.len());
            continue;
        }
        if let Some(level) = [
            "part",
            "chapter",
            "section",
            "subsection",
            "subsubsection",
            "paragraph",
            "subparagraph",
        ]
        .iter()
        .position(|&s| s == name)
        {
            out.push(Heading {
                file: file.into(),
                level,
                title: value.split_whitespace().collect::<Vec<_>>().join(" "),
                at,
            });
            pos = src.len() - tail.len();
        } else if matches!(name, "input" | "include") {
            let path = Path::new(value.trim());
            for base in [Path::new(""), file.parent().unwrap_or(Path::new(""))] {
                let mut path = base.join(path);
                if path.extension().is_none() {
                    path.set_extension("tex");
                }
                if texts.contains_key(&path) {
                    outline(&path, texts, active, draft, seen, out);
                    break;
                }
            }
            pos = src.len() - tail.len();
        }
    }
}

struct Reference {
    key: String,
    title: String,
    file: PathBuf,
}
fn references(file: &Path, src: &str) -> Vec<Reference> {
    let mut refs = Vec::new();
    let mut at = 0;
    while let Some(i) = src[at..].find('@') {
        at += i + 1;
        let rest = &src[at..];
        let n = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
        let kind = &rest[..n];
        let arg = rest[n..].trim_start();
        let entry = if arg.starts_with('{') {
            group(arg, '{', '}')
        } else {
            group(arg, '(', ')')
        };
        let Some((body, tail)) = entry else { continue };
        at = src.len() - tail.len();
        if matches!(
            kind.to_ascii_lowercase().as_str(),
            "comment" | "string" | "preamble"
        ) {
            continue;
        }
        let Some((key, fields)) = body.split_once(',') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty()
            || key.contains(['{', '}', '\\', '%'])
            || key.chars().any(char::is_whitespace)
        {
            continue;
        }
        let mut fields = fields.trim_start();
        let mut title = String::new();
        while let Some((field, rest)) = fields.split_once('=') {
            let rest = rest.trim_start();
            let (val, tail) = if let Some(v) = group(rest, '{', '}') {
                v
            } else if let Some(s) = rest.strip_prefix('"') {
                let Some(v) = s.split_once('"') else { break };
                v
            } else {
                rest.split_once(',').unwrap_or((rest, ""))
            };
            if field.trim().eq_ignore_ascii_case("title") {
                title = val
                    .replace(['{', '}'], "")
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                break;
            }
            fields = tail.trim_start().trim_start_matches(',').trim_start();
        }
        refs.push(Reference {
            key: key.into(),
            title,
            file: file.into(),
        });
    }
    refs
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
    pub reviews: crate::review::Review,
    query: String,
    search_file: Option<PathBuf>,
    focus_query: bool,
    dialog: Option<Dialog>,
    refs: Vec<Reference>,
    snapshot: Option<Arc<Inputs>>,
    tree: Folder,
    headings: Vec<Heading>,
    active: PathBuf,
    last_text: String,
}
fn destination(root: &Path, name: &str) -> Result<PathBuf> {
    let p = Path::new(name.trim());
    ensure!(
        !p.as_os_str().is_empty()
            && p.components().all(|c| matches!(c, Component::Normal(_)))
            && !p
                .components()
                .any(|c| c.as_os_str().to_str().is_some_and(|s| [
                    ".git",
                    ".lowerleaf",
                    "target",
                    "node_modules"
                ]
                .iter()
                .any(|v| s.eq_ignore_ascii_case(v))))
            && !name.contains([':', '*', '?', '"', '<', '>', '|']),
        "请输入工程内的相对文件名"
    );
    let target = root.join(p);
    let parent = target.parent().context("缺少文件夹")?;
    let existing = parent
        .ancestors()
        .find(|p| p.exists())
        .context("找不到工程目录")?;
    ensure!(
        existing.canonicalize()?.starts_with(root),
        "目标文件夹位于工程外"
    );
    fs::create_dir_all(parent)?;
    ensure!(
        parent.canonicalize()?.starts_with(root),
        "目标文件夹位于工程外"
    );
    Ok(target)
}
impl Navigator {
    pub fn focus_panel(&mut self) {
        self.focus_query = self.tab == Tab::Search;
    }

    pub fn rail(&mut self, ctx: &egui::Context, expanded: bool) -> Option<bool> {
        egui::SidePanel::left("activity-bar")
            .exact_width(42.)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(crate::ui::CHROME)
                    .inner_margin(egui::Margin::symmetric(4, 5)),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 3.;
                let mut visibility = None;
                for (tab, label) in [
                    (Tab::Files, "工程文件"),
                    (Tab::Search, "搜索"),
                    (Tab::History, "版本历史"),
                    (Tab::Review, "批注"),
                ] {
                    let selected = expanded && self.tab == tab;
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(34., 34.), egui::Sense::click());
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
                    tab.icon(
                        ui.painter(),
                        rect.center(),
                        if selected {
                            ui.visuals().hyperlink_color
                        } else if response.hovered() || response.has_focus() {
                            visuals.fg_stroke.color
                        } else {
                            ui.visuals().weak_text_color()
                        },
                    );
                    if response.on_hover_text(label).clicked() {
                        self.tab = tab;
                        visibility = Some(!selected);
                    }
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
            self.headings.clear();
            outline(
                &e.main,
                &inputs.texts,
                &e.file,
                &e.draft,
                &mut HashSet::new(),
                &mut self.headings,
            );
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
            ctx.memory_mut(|m| m.request_focus(crate::workspace::editing_id(e, View::Source)));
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
                                ui.close_menu();
                            }
                            if ui.button("新建文件夹…").clicked() {
                                self.new_folder();
                                ui.close_menu();
                            }
                            if ui.button("导入文件…").clicked() {
                                ui.close_menu();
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
                                ui.close_menu();
                            }
                        });
                    });
                });
                let mut open = None;
                let h = ui.available_height();
                egui::ScrollArea::vertical()
                    .id_salt("files")
                    .max_height((h * 0.55).max(65.))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        if self.snapshot.is_none() {
                            ui.label(e.main.display().to_string());
                        } else {
                            self.tree.show(ui, e, Path::new(""), &mut open);
                        }
                    });
                if let Some(p) = open {
                    self.open(ui.ctx(), e, view, &p, None)?;
                }
                ui.separator();
                ui.label(RichText::new("文档大纲").strong());
                let mut dest = None;
                let level = self.headings.iter().map(|h| h.level).min().unwrap_or(2);
                egui::ScrollArea::vertical()
                    .id_salt("outline")
                    .show(ui, |ui| {
                        for h in &self.headings {
                            ui.horizontal(|ui| {
                                ui.add_space((h.level - level) as f32 * 11.);
                                if ui
                                    .add(egui::Button::new(&h.title).frame(false).truncate())
                                    .on_hover_text(format!("{}  ·  {}", h.file.display(), h.title))
                                    .clicked()
                                {
                                    dest = Some(h.clone());
                                }
                            });
                        }
                        if self.headings.is_empty() {
                            ui.small("尚无章节标题");
                        }
                    });
                if let Some(h) = dest {
                    self.open(ui.ctx(), e, view, &h.file, None)?;
                    if e.draft.get(h.at..).is_some_and(|s| s.starts_with('\\')) {
                        e.jump = Some(h.at..h.at);
                    }
                }
            }
        }
        Ok(())
    }

    pub fn dialogs(&mut self, ctx: &egui::Context, e: &mut Editor, view: &mut View) -> Result<()> {
        let Some(dialog) = &mut self.dialog else {
            return Ok(());
        };
        let mut ok = false;
        let mut close = false;
        let mut picked = None;
        let modal = egui::Modal::new("project-action".into()).show(ctx, |ui| {
            ui.set_width(420.);
            match dialog {
                Dialog::QuickOpen {
                    query,
                    selected,
                    focus,
                } => {
                    ui.heading("快速打开工程文件");
                    let field = ui.add(
                        egui::TextEdit::singleline(query)
                            .desired_width(f32::INFINITY)
                            .hint_text("输入文件名或相对路径"),
                    );
                    if std::mem::take(focus) {
                        field.request_focus();
                    }
                    if field.changed() {
                        *selected = 0;
                    }
                    let needle = query.trim().replace('\\', "/").to_lowercase();
                    let files: Vec<_> = e
                        .inputs
                        .iter()
                        .flat_map(|i| i.paths())
                        .filter(|p| {
                            p.to_string_lossy()
                                .replace('\\', "/")
                                .to_lowercase()
                                .contains(&needle)
                        })
                        .collect();
                    *selected = (*selected).min(files.len().saturating_sub(1));
                    let mut moved = field.changed();
                    if !e.composing
                        && !ui.input(|i| i.events.iter().any(|v| matches!(v, egui::Event::Ime(_))))
                    {
                        ui.input_mut(|i| {
                            if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                                *selected = (*selected + 1).min(files.len().saturating_sub(1));
                                moved = true;
                            }
                            if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                                *selected = selected.saturating_sub(1);
                                moved = true;
                            }
                            if i.key_pressed(egui::Key::Enter) {
                                picked = files.get(*selected).map(|p| (*p).clone());
                            }
                        });
                    }
                    if files.is_empty() {
                        ui.weak("没有匹配的工程文件");
                    }
                    egui::ScrollArea::vertical()
                        .max_height(260.)
                        .show(ui, |ui| {
                            for (i, p) in files.iter().enumerate() {
                                let row =
                                    ui.selectable_label(i == *selected, p.display().to_string());
                                if i == *selected && moved {
                                    row.scroll_to_me(None);
                                }
                                if row.clicked() {
                                    picked = Some((*p).clone());
                                }
                            }
                        });
                }
                Dialog::New(name) | Dialog::Import(_, name) => {
                    ui.heading("添加工程文件");
                    ui.label("相对路径");
                    ui.add(egui::TextEdit::singleline(name).hint_text("sections/methods.tex"));
                    ok = ui.button("添加").clicked();
                }
                Dialog::Asset(p, img) => {
                    ui.heading(p.file_name().unwrap_or_default().to_string_lossy());
                    ui.label(p.display().to_string());
                    if let Some(im) = img {
                        ui.add(
                            egui::Image::new(&*im)
                                .max_width(410.)
                                .max_height(320.)
                                .maintain_aspect_ratio(true),
                        );
                    }
                    if ui.button("在文件夹中显示").clicked() {
                        ok = true;
                    }
                }
                Dialog::Folder(name) => {
                    ui.heading("新建工程文件夹");
                    ui.label("相对路径");
                    ui.text_edit_singleline(name);
                    ok = ui.button("创建").clicked();
                }
                Dialog::Master(p) => {
                    ui.heading("更改编译主文件");
                    ui.label(p.display().to_string());
                    ok = ui.button("使用此文件重新排版").clicked();
                }
            }
            if ui.button("关闭").clicked() {
                close = true;
            }
        });
        if let Some(p) = picked {
            self.dialog = None;
            return self.open(ctx, e, view, &p, None);
        }
        if ok {
            match self.dialog.as_ref().unwrap() {
                Dialog::Asset(p, _) => {
                    project::reveal(&e.root.join(p))?;
                    return Ok(());
                }
                Dialog::New(name) | Dialog::Import(_, name) => {
                    let rel = Path::new(name.trim());
                    let import = matches!(self.dialog, Some(Dialog::Import(..)));
                    ensure!(
                        project::editable(rel) || import && project::asset(rel),
                        "请选择支持的工程源文件或资源类型"
                    );
                    e.flush()?;
                    let target = destination(&e.root, name)?;
                    ensure!(!target.exists(), "同名文件已存在");
                    let mut temp = tempfile::NamedTempFile::new_in(target.parent().unwrap())?;
                    if let Some(Dialog::Import(src, _)) = &self.dialog {
                        io::copy(&mut fs::File::open(src)?, &mut temp)?;
                    }
                    temp.persist_noclobber(&target)?;
                    if let Some(d) = &mut e.untitled {
                        d.project_name.get_or_insert_with(|| "manuscript".into());
                        d.blank = false;
                    }
                    let file = target.strip_prefix(&e.root)?;
                    if project::editable(file) && fs::read_to_string(&target).is_ok() {
                        e.flush()?;
                        e.block = None;
                        e.switch(file)?;
                        if *view == View::Proof {
                            *view = View::Split;
                        }
                    }
                    e.refresh()?;
                }
                Dialog::Folder(name) => {
                    let p = destination(&e.root, name)?;
                    fs::create_dir(&p)?;
                    if let Some(d) = &mut e.untitled {
                        d.project_name.get_or_insert_with(|| "manuscript".into());
                        d.blank = false;
                    }
                    e.refresh()?;
                    self.tab = Tab::Files;
                }
                Dialog::Master(file) => {
                    e.flush()?;
                    let entry = e.root.join(file);
                    let mut next = Editor::open_in(&entry, Some(&e.root), ctx)?;
                    ensure!(next.main == *file, "此文件指向另一个编译主文件");
                    crate::draft::remember_main(&e.root, file)?;
                    next.untitled = e.untitled.take();
                    if let Some(d) = &mut next.untitled {
                        d.entry = entry;
                    }
                    if e.reviewing {
                        next.set_review(true)?;
                    }
                    *e = next;
                    *self = Self::default();
                }
                _ => {}
            }
        }
        if ok || close || modal.should_close() {
            self.dialog = None;
        }
        Ok(())
    }
}
