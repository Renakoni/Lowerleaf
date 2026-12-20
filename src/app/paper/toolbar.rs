use crate::app::{menus, preferences::Zoom, toolbar::Icon};
use crate::editor::Editor;
use crate::i18n::Text;
use anyhow::Result;
use eframe::egui::{self, Align, Color32, Layout, RichText, Stroke, Ui, vec2};

pub(super) const SURFACE: Color32 = Color32::from_rgb(250, 251, 248);
pub(super) const INK: Color32 = Color32::from_rgb(43, 53, 48);
pub(super) const DIVIDER: Color32 = Color32::from_rgb(213, 220, 214);

fn page_control(ui: &mut Ui, page: &mut usize, e: &Editor) {
    let pages = e.pages();
    if pages == 0 && (e.first_page.is_some() || e.opening_sizes().is_some()) {
        let status = if e.first_page.is_some() {
            Text::FirstPreview.get()
        } else {
            Text::UpdatingPreview.get()
        };
        ui.add_sized(
            [100., 20.],
            egui::Label::new(RichText::new(status).size(13.).color(INK)),
        )
        .on_hover_text(Text::FirstHint.get());
        return;
    }
    let can_nav = pages > 1 && !e.composing && !e.conflict;
    let next = ui
        .add_enabled_ui(can_nav && *page < pages, |ui| {
            Icon::Next.button(ui, "", Text::NextPage.get(), false)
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
        .on_hover_text(Text::PageNumber.get());
    ui.painter().hline(
        number.rect.x_range(),
        number.rect.bottom(),
        Stroke::new(1.0_f32, DIVIDER),
    );
    if ui
        .add_enabled_ui(can_nav && *page > 1, |ui| {
            Icon::Previous.button(ui, "", Text::PreviousPage.get(), false)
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
    can_present: bool,
) -> Result<Option<menus::Command>> {
    let mut page = e.reading_page + 1;
    let pages = e.pages();
    let mut back = false;
    let mut sync = false;
    let mut command = None;
    let mut refresh = None;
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
            let compact = width < 500.;
            let two_rows = width < 350.;
            let three_rows = width < 222.;
            let mut actions = |ui: &mut Ui, zoom: &mut Zoom| {
                let name = if e.reviewing {
                    Text::ExportAccepted.get()
                } else {
                    Text::ExportPdfButton.get()
                };
                if ui
                    .add_enabled_ui(can_export, |ui| Icon::Download.button(ui, "", name, false))
                    .inner
                    .clicked()
                {
                    command = Some(menus::Command::Export);
                }
                ui.separator();
                let available = viewport
                    - vec2(
                        0.,
                        if three_rows {
                            64.
                        } else if two_rows {
                            44.
                        } else {
                            24.
                        },
                    );
                if super::zoom::control(ui, zoom, e, available, can_present) {
                    command = Some(menus::Command::Present);
                }
            };
            ui.allocate_ui_with_layout(
                vec2(width, 20.),
                Layout::left_to_right(Align::Center),
                |ui| {
                    refresh = super::compile_menu::status(ui, e);
                    back = ui
                        .add_enabled_ui(!e.paper_back.is_empty() && !e.composing, |ui| {
                            Icon::Back.button(ui, "", &menus::BACK.tooltip(ui.ctx()), false)
                        })
                        .inner
                        .clicked();
                    sync = ui
                        .add_enabled_ui(
                            pages > 0 && !e.composing && (!e.is_typst() || e.can_navigate_typst()),
                            |ui| {
                                Icon::Locate.button(
                                    ui,
                                    "",
                                    &menus::REVERSE.tooltip(ui.ctx()),
                                    false,
                                )
                            },
                        )
                        .inner
                        .clicked();
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if !two_rows {
                            actions(ui, zoom);
                            ui.add_space(if compact { 2. } else { 12. });
                        }
                        if !three_rows {
                            page_control(ui, &mut page, e);
                        }
                    });
                },
            );
            if three_rows {
                ui.allocate_ui_with_layout(
                    vec2(width, 20.),
                    Layout::right_to_left(Align::Center),
                    |ui| page_control(ui, &mut page, e),
                );
            }
            if two_rows {
                ui.allocate_ui_with_layout(
                    vec2(width, 20.),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        actions(ui, zoom);
                    },
                );
            }
        });
    ui.painter().hline(
        bar.response.rect.x_range(),
        bar.response.rect.bottom(),
        Stroke::new(1.0_f32, DIVIDER),
    );
    if back {
        e.back_to_reading()?;
        return Ok(None);
    }
    e.sync_source |= sync;
    if pages > 0 && page != e.reading_page + 1 {
        e.reveal_page(page - 1, None)?;
    }
    Ok(refresh.or(command))
}
