use crate::app::{theme::GREEN, toolbar::Icon};
use crate::editor::Editor;
use anyhow::Result;
use eframe::egui::{self, Align, Color32, Layout, RichText, Stroke, Ui, vec2};

const SURFACE: Color32 = Color32::from_rgb(250, 251, 248);
const INK: Color32 = Color32::from_rgb(43, 53, 48);
const DIVIDER: Color32 = Color32::from_rgb(213, 220, 214);

fn page_control(ui: &mut Ui, page: &mut usize, pages: usize, can_nav: bool) {
    let next = ui
        .add_enabled_ui(can_nav && *page < pages, |ui| {
            Icon::Next.button(ui, "", "下一页", false)
        })
        .inner
        .clicked();
    let total = if pages == 0 {
        "—".into()
    } else {
        format!("{pages:02}")
    };
    ui.label(
        RichText::new(format!("/  {total}"))
            .size(13.)
            .color(Color32::from_rgb(89, 101, 94)),
    );
    if pages > 0 {
        let number = ui
            .add_enabled(
                can_nav,
                egui::DragValue::new(page)
                    .range(1..=pages)
                    .speed(0.1)
                    .custom_formatter(|n, _| format!("{:02}", n as usize)),
            )
            .on_hover_text("拖动或点击输入页码");
        ui.painter().hline(
            number.rect.x_range(),
            number.rect.bottom(),
            Stroke::new(1.0_f32, DIVIDER),
        );
    } else {
        ui.label("—");
    }
    if ui
        .add_enabled_ui(can_nav && *page > 1, |ui| {
            Icon::Previous.button(ui, "", "上一页", false)
        })
        .inner
        .clicked()
    {
        *page -= 1;
    } else if next {
        *page += 1;
    }
}

fn zoom_control(ui: &mut Ui, zoom: &mut f32, compact: bool) {
    let fit = (*zoom - 1.).abs() < 0.001;
    let label = if fit && !compact {
        "适合宽度".into()
    } else {
        format!("{:.0}%", *zoom * 100.)
    };
    egui::ComboBox::from_id_salt("proof-zoom")
        .selected_text(RichText::new(label).size(13.))
        .width(if compact { 62. } else { 88. })
        .height(330.)
        .show_ui(ui, |ui| {
            *ui.visuals_mut() = egui::Visuals::light();
            ui.visuals_mut().override_text_color = Some(INK);
            ui.visuals_mut().selection.bg_fill = Color32::from_rgb(213, 231, 221);
            ui.visuals_mut().widgets.hovered.weak_bg_fill = Color32::from_rgb(229, 237, 231);
            ui.spacing_mut().interact_size.y = 23.;
            ui.spacing_mut().button_padding = vec2(7., 2.);
            ui.set_min_width(100.);
            for (value, label) in [
                (1., "适合宽度"),
                (0.55, "55%"),
                (0.75, "75%"),
                (1.25, "125%"),
                (1.5, "150%"),
                (2., "200%"),
                (2.5, "250%"),
            ] {
                if ui
                    .selectable_label((*zoom - value).abs() < 0.001, label)
                    .clicked()
                {
                    *zoom = value;
                }
            }
            ui.separator();
            if ui.button("缩小 15%").clicked() {
                *zoom = (*zoom - 0.15).max(0.55);
            }
            if ui.button("放大 15%").clicked() {
                *zoom = (*zoom + 0.15).min(2.5);
            }
        })
        .response
        .on_hover_text("缩放排版页");
}

pub(in crate::app) fn proof_toolbar(
    ui: &mut Ui,
    e: &mut Editor,
    zoom: &mut f32,
    can_export: bool,
) -> Result<bool> {
    let mut page = e.reading_page + 1;
    let pages = e.edition.as_ref().map_or(0, |doc| doc.pages.len());
    let can_nav = pages > 1 && !e.composing && !e.conflict;
    let mut refresh = false;
    let mut export = false;
    let mut finish = false;
    let bar = egui::Frame::new()
        .fill(SURFACE)
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            *ui.visuals_mut() = egui::Visuals::light();
            let widgets = &mut ui.visuals_mut().widgets;
            widgets.inactive.fg_stroke.color = INK;
            widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
            widgets.inactive.bg_stroke = Stroke::NONE;
            widgets.hovered.weak_bg_fill = Color32::from_rgb(231, 236, 230);
            ui.spacing_mut().interact_size.y = 20.;
            ui.spacing_mut().button_padding = vec2(4., 1.);
            ui.spacing_mut().item_spacing.x = 2.;
            let width = ui.available_width();
            let compact = width < 385.;
            let two_rows = width < 260.;
            let actions = |ui: &mut Ui, export: &mut bool, finish: &mut bool, zoom: &mut f32| {
                let name = if e.reviewing {
                    "导出已接受稿 PDF"
                } else {
                    "导出 PDF"
                };
                *export = ui
                    .add_enabled_ui(can_export, |ui| Icon::Download.button(ui, "", name, false))
                    .inner
                    .clicked();
                if e.block.is_some() {
                    *finish = Icon::Check
                        .button(ui, if compact { "" } else { "完成编辑" }, "完成编辑", false)
                        .clicked();
                }
                ui.separator();
                zoom_control(ui, zoom, compact);
            };
            ui.allocate_ui_with_layout(
                vec2(width, 20.),
                Layout::left_to_right(Align::Center),
                |ui| {
                    let (icon, state, accent) = if e.error.is_some() || e.conflict {
                        (Icon::Retry, "重新排版", Color32::from_rgb(148, 74, 35))
                    } else if e.pending || e.dirty() || pages == 0 {
                        (Icon::Working, "正在排版", INK)
                    } else {
                        (Icon::Check, "已排版", GREEN)
                    };
                    refresh = ui
                        .scope(|ui| {
                            let widgets = &mut ui.visuals_mut().widgets;
                            widgets.inactive.weak_bg_fill = SURFACE;
                            widgets.inactive.bg_stroke = Stroke::new(1.0_f32, DIVIDER);
                            widgets.inactive.fg_stroke.color = accent;
                            widgets.inactive.corner_radius = 15.into();
                            widgets.hovered.corner_radius = 15.into();
                            widgets.active.corner_radius = 15.into();
                            icon.button(
                                ui,
                                if compact { "" } else { state },
                                &format!("{state} · 重新排版 (Ctrl+Enter)"),
                                false,
                            )
                        })
                        .inner
                        .clicked();
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if !two_rows {
                            actions(ui, &mut export, &mut finish, zoom);
                            ui.add_space(if compact { 2. } else { 12. });
                        }
                        page_control(ui, &mut page, pages, can_nav);
                    });
                },
            );
            if two_rows {
                ui.allocate_ui_with_layout(
                    vec2(width, 20.),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        actions(ui, &mut export, &mut finish, zoom);
                    },
                );
            }
        });
    ui.painter().hline(
        bar.response.rect.x_range(),
        bar.response.rect.bottom(),
        Stroke::new(1.0_f32, DIVIDER),
    );
    if finish {
        e.block = None;
    }
    if refresh {
        e.refresh()?;
    }
    if page != e.reading_page + 1 {
        e.reveal_page(page - 1, None)?;
    }
    Ok(export)
}
