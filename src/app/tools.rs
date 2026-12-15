use super::{navigator::Navigator, settings::engine_name};
use crate::{editor::Editor, project, typeset::log::Level};
use eframe::egui::{self, Align2, FontId, Rect, RichText, Ui, vec2};

mod logs;

#[derive(Default)]
pub(super) struct Tools {
    pub open: bool,
    logs: bool,
    filter: Option<Level>,
}

impl Tools {
    pub fn show_logs(&mut self) {
        self.open = true;
        self.logs = true;
        self.filter = None;
    }

    pub fn pane(&mut self, ui: &mut Ui, e: &Editor, nav: &mut Navigator) {
        let width = ui.available_width();
        ui.set_width(width);
        let header = ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            ui.spacing_mut().button_padding.x = 3.;
            let tabs = (width - 30.).clamp(0., 138.);
            for (logs, label, w) in [(false, "工程信息", tabs * 0.6), (true, "日志", tabs * 0.4)]
            {
                let active = self.logs == logs;
                let text = if active {
                    RichText::new(label).strong()
                } else {
                    RichText::new(label).weak()
                };
                let tab = ui.add_sized([w, 38.], egui::Button::new(text).frame(false));
                if tab.clicked() {
                    self.logs = logs;
                }
                if active {
                    ui.painter().hline(
                        tab.rect.x_range().shrink(8.),
                        tab.rect.bottom() - 1.,
                        (2., ui.visuals().hyperlink_color),
                    );
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_sized(
                        [30., 30.],
                        egui::Button::new(RichText::new("×").size(18.)).frame(false),
                    )
                    .on_hover_text("关闭工具")
                    .clicked()
                {
                    self.open = false;
                }
            });
        });
        let rect = header.response.rect;
        ui.painter().hline(
            rect.x_range(),
            rect.bottom(),
            ui.visuals().widgets.noninteractive.bg_stroke,
        );
        let inset = if width < 300. { 9 } else { 16 };
        egui::Frame::new().inner_margin(inset).show(ui, |ui| {
            if self.logs {
                self.log_entries(ui, e);
            } else {
                egui::ScrollArea::vertical()
                    .id_salt("project-info")
                    .auto_shrink([false, false])
                    .show(ui, |ui| summary(ui, e, nav));
            }
        });
    }
}

fn summary(ui: &mut Ui, e: &Editor, nav: &mut Navigator) {
    let counts = e.edition.as_ref().map(|doc| doc.word_counts());
    let [headings, figures, tables, equations] = nav.structure(e);
    let source = e.inputs.as_ref();
    let values = [
        ("汉字", counts.map(|n| n.1)),
        ("其他词项", counts.map(|n| n.0)),
        ("页数", e.edition.as_ref().map(|doc| doc.pages.len())),
        ("章节标题", source.map(|_| headings)),
        ("插图", source.map(|_| figures)),
        ("表格", source.map(|_| tables)),
        ("行间公式", source.map(|_| equations)),
        (
            "TeX 文件",
            source.map(|s| s.texts.keys().filter(|p| project::is_tex(p)).count()),
        ),
        ("工程文件", source.map(|s| s.paths().count())),
    ];
    ui.label(RichText::new("文稿统计").size(17.).strong());
    ui.add_space(6.);
    let width = ui.available_width();
    let columns = if width >= 388. {
        3
    } else if width >= 192. {
        2
    } else {
        1
    };
    let gap = 8.;
    let card = (width + gap) / columns as f32 - gap;
    let pad = if card < 120. { 12. } else { 17. };
    for row in values.chunks(columns) {
        let (_, area) = ui.allocate_space(vec2(width, 82.));
        for (col, (title, value)) in row.iter().enumerate() {
            let origin = area.min + vec2(col as f32 * (card + gap), 0.);
            let rect = Rect::from_min_size(origin, vec2(card, area.height()));
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 8., ui.visuals().extreme_bg_color);
            painter.text(
                origin + vec2(pad, 15.),
                Align2::LEFT_TOP,
                title,
                FontId::proportional(12.),
                ui.visuals().text_color(),
            );
            let text = value.map_or_else(|| "—".to_owned(), |n| n.to_string());
            painter.text(
                origin + vec2(pad, 39.),
                Align2::LEFT_TOP,
                text,
                FontId::proportional(20.),
                ui.visuals().strong_text_color(),
            );
        }
        ui.add_space(gap - ui.spacing().item_spacing.y);
    }
    if e.pending || e.error.is_some() || e.dirty() {
        ui.weak(if counts.is_some() {
            "字数与页数来自上次成功排版。"
        } else {
            "字数与页数待排版完成后更新。"
        });
    }
    ui.add_space(14.);
    ui.label(RichText::new("工程").size(17.).strong());
    ui.add_space(4.);
    let engine = if source.is_none() {
        "—"
    } else if e.file == e.main {
        engine_name(e, &e.draft)
    } else {
        source
            .and_then(|s| s.texts.get(&e.main))
            .map_or("—", |s| engine_name(e, s))
    };
    for (name, value) in [
        ("编译主文件", e.main.display().to_string()),
        ("排版引擎", engine.to_owned()),
        (
            "工程位置",
            if e.untitled.is_some() {
                "尚未保存".to_owned()
            } else {
                project::display_path(&e.root)
            },
        ),
    ] {
        ui.label(RichText::new(name).weak().size(12.));
        ui.add(egui::Label::new(&value).truncate())
            .on_hover_text(value);
        ui.add_space(5.);
    }
}
