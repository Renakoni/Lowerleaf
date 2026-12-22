use crate::app::{menus, preferences::Zoom, theme, toolbar::Icon};
use crate::editor::Editor;
use crate::i18n::Text;
use anyhow::Result;
use eframe::egui::{self, Align, Layout, RichText, Ui, vec2};

// Keep the paper at the same height while pages load or the manuscript grows.
const ROW_WIDTH: f32 = 370.;

fn page_control(ui: &mut Ui, page: &mut usize, e: &Editor) {
    let colors = theme::colors(ui);
    let pages = e.pages();
    if pages == 0 && (e.first_page.is_some() || e.opening_sizes().is_some()) {
        let status = if e.first_page.is_some() {
            Text::FirstPreview.get()
        } else {
            Text::UpdatingPreview.get()
        };
        ui.add_sized(
            [100., 20.],
            egui::Label::new(RichText::new(status).size(13.).color(colors.ink)),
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
        [36., 20.],
        egui::Label::new(
            RichText::new(format!("/  {total}"))
                .size(13.)
                .color(colors.muted),
        )
        .extend(),
    );
    ui.spacing_mut().interact_size.x = 34.;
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
        (1., colors.border),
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
    let colors = theme::colors(ui);
    let mut page = e.reading_page + 1;
    let pages = e.pages();
    let mut back = false;
    let mut sync = false;
    let mut command = None;
    let mut refresh = None;
    let width = ui.available_width();
    let two_rows = width < ROW_WIDTH;
    let three_rows = width < 232.;
    let rows = if three_rows {
        3.
    } else if two_rows {
        2.
    } else {
        1.
    };
    let bar = ui
        .allocate_exact_size(vec2(width, rows * 30. + 2.), egui::Sense::hover())
        .0;
    ui.painter().rect_filled(bar, 0., colors.source);
    ui.painter()
        .hline(bar.x_range(), bar.bottom() - 0.5, (1., colors.rule));
    let viewport = ui.available_size();
    {
        let ui = &mut ui.new_child(
            egui::UiBuilder::new()
                .id_salt("proof-tools")
                .max_rect(bar.shrink2(vec2(6., (bar.height() - rows * 30.) / 2.))),
        );
        ui.set_clip_rect(bar);
        ui.spacing_mut().interact_size = vec2(26., 27.);
        ui.spacing_mut().button_padding = vec2(3., 2.);
        ui.spacing_mut().item_spacing = vec2(0., 0.);
        ui.visuals_mut().widgets.inactive.weak_bg_fill = colors.source;
        ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::NONE;
        let width = ui.available_width();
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
            if super::zoom::control(ui, zoom, e, viewport, can_present) {
                command = Some(menus::Command::Present);
            }
        };
        ui.allocate_ui_with_layout(
            vec2(width, 30.),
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
                        |ui| Icon::Locate.button(ui, "", &menus::REVERSE.tooltip(ui.ctx()), false),
                    )
                    .inner
                    .clicked();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !two_rows {
                        actions(ui, zoom);
                        ui.add_space(if width < 400. { 2. } else { 12. });
                    }
                    if !three_rows {
                        page_control(ui, &mut page, e);
                    }
                });
            },
        );
        if three_rows {
            ui.allocate_ui_with_layout(
                vec2(width, 30.),
                Layout::right_to_left(Align::Center),
                |ui| page_control(ui, &mut page, e),
            );
        }
        if two_rows {
            ui.allocate_ui_with_layout(
                vec2(width, 30.),
                Layout::right_to_left(Align::Center),
                |ui| {
                    actions(ui, zoom);
                },
            );
        }
    }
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
