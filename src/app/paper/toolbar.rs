use crate::app::{preferences::Zoom, theme::GREEN, toolbar::Icon};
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
    ui.add_sized(
        [32., 20.],
        egui::Label::new(
            RichText::new(format!("/  {total}"))
                .size(13.)
                .color(Color32::from_rgb(89, 101, 94)),
        )
        .extend(),
    );
    let number = ui
        .add_enabled(
            can_nav,
            egui::DragValue::new(page)
                .range(1..=pages.max(1))
                .speed(0.1)
                .custom_formatter(move |n, _| {
                    if pages == 0 {
                        "—".into()
                    } else {
                        format!("{:02}", n as usize)
                    }
                }),
        )
        .on_hover_text("拖动或点击输入页码");
    ui.painter().hline(
        number.rect.x_range(),
        number.rect.bottom(),
        Stroke::new(1.0_f32, DIVIDER),
    );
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

pub(in crate::app) fn proof_toolbar(
    ui: &mut Ui,
    e: &mut Editor,
    zoom: &mut Zoom,
    can_export: bool,
) -> Result<bool> {
    let mut page = e.reading_page + 1;
    let pages = e.edition.as_ref().map_or(0, |doc| doc.pages.len());
    let can_nav = pages > 1 && !e.composing && !e.conflict;
    let mut refresh = false;
    let mut export = false;
    let viewport = ui.available_size();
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
            let compact = width < 380.;
            let two_rows = width < 290.;
            let actions = |ui: &mut Ui, export: &mut bool, zoom: &mut Zoom| {
                let name = if e.reviewing {
                    "导出已接受稿 PDF"
                } else {
                    "导出 PDF"
                };
                *export = ui
                    .add_enabled_ui(can_export, |ui| Icon::Download.button(ui, "", name, false))
                    .inner
                    .clicked();
                ui.separator();
                let available = viewport - vec2(0., if two_rows { 44. } else { 24. });
                super::zoom::control(ui, zoom, e, available, compact);
            };
            ui.allocate_ui_with_layout(
                vec2(width, 20.),
                Layout::left_to_right(Align::Center),
                |ui| {
                    let (icon, state, accent) = if e.error.is_some() || e.conflict {
                        (Icon::Retry, "重新排版", Color32::from_rgb(148, 74, 35))
                    } else if e.pending || e.dirty() || pages == 0 {
                        (Icon::Working, "排版中", INK)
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
                            actions(ui, &mut export, zoom);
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
                        actions(ui, &mut export, zoom);
                    },
                );
            }
        });
    ui.painter().hline(
        bar.response.rect.x_range(),
        bar.response.rect.bottom(),
        Stroke::new(1.0_f32, DIVIDER),
    );
    if refresh {
        e.refresh()?;
    }
    if pages > 0 && page != e.reading_page + 1 {
        e.reveal_page(page - 1, None)?;
    }
    Ok(export)
}
