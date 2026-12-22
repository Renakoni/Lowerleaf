use super::{Action, Activity, Project, Projects, Screen, Upload, browser::OpenProgress, overleaf};
use crate::{
    app::{
        theme,
        toolbar::{self, Glyph, Icon},
    },
    i18n::{Language, Text},
};
use eframe::egui::{self, Align, Align2, FontId, Key, Layout, Ui, vec2};

fn search_id() -> egui::Id {
    egui::Id::new("overleaf-search")
}

fn person(name: &str) -> &str {
    if name == "You" {
        Text::SelfAccount.get()
    } else {
        name
    }
}

fn modified(raw: &str, lang: Language, detail: bool) -> String {
    if raw.is_empty() {
        return Text::ChangeUnknown.get().into();
    }
    if lang != Language::Chinese {
        return if detail {
            format!("Last modified {raw}")
        } else {
            raw.into()
        };
    }
    let (when, who) = raw.split_once(" by ").unwrap_or((raw, ""));
    let when = match when {
        "just now" | "a few seconds ago" => "刚刚".into(),
        _ => when
            .strip_suffix(" ago")
            .and_then(|s| s.split_once(' '))
            .and_then(|(n, unit)| {
                let unit = match unit.trim_end_matches('s') {
                    "second" => "秒",
                    "minute" => "分钟",
                    "hour" => "小时",
                    "day" => "天",
                    "week" => "周",
                    "month" => "个月",
                    "year" => "年",
                    _ => return None,
                };
                let count = if n == "a" || n == "an" { "1" } else { n };
                Some(format!("{count} {unit}前"))
            })
            .unwrap_or_else(|| when.into()),
    };
    if who.is_empty() {
        return when;
    }
    if detail {
        let who = person(who);
        if when == "刚刚" {
            format!("{who}刚刚修改了这个项目。")
        } else {
            format!("{who}在 {when}修改了这个项目。")
        }
    } else {
        format!("{when} · {}", person(who))
    }
}

fn primary(ui: &mut Ui, label: Text) -> bool {
    theme::primary(ui, label.get(), 122.).clicked()
}

fn confirm(
    ui: &mut Ui,
    upload: &mut Upload,
    target: Option<&Project>,
    lang: Language,
) -> Option<Action> {
    let updating = target.is_some();
    if let Some(p) = target {
        ui.label(theme::title(&p.name, 17.));
        ui.weak(modified(&p.modified, lang, true));
        ui.add_space(8.);
        ui.label(Text::ReplaceHint.get());
    } else {
        ui.label(Text::CloudTitle.get());
        ui.add(
            egui::TextEdit::singleline(&mut upload.title)
                .desired_width(f32::INFINITY)
                .char_limit(100),
        );
    }
    ui.add_space(7.);
    ui.collapsing(
        format!("{} ({})", Text::UploadContents.get(), upload.files.len()),
        |ui| {
            egui::ScrollArea::vertical()
                .max_height(126.)
                .show(ui, |ui| {
                    for file in &upload.files {
                        ui.label(file.to_string_lossy());
                    }
                });
        },
    );
    ui.add_space(14.);
    theme::actions(ui, |ui| {
        let valid = updating || overleaf::folder_name(&upload.title) == upload.title;
        if ui
            .add_enabled_ui(valid, |ui| {
                primary(
                    ui,
                    if updating {
                        Text::ReplaceFiles
                    } else {
                        Text::CreateProject
                    },
                )
            })
            .inner
        {
            return Some(Action::Save);
        }
        ui.add_sized([86., 34.], egui::Button::new(Text::Cancel.get()))
            .clicked()
            .then_some(Action::Close)
    })
    .inner
}

// Owner and last change stay aligned as long titles are truncated.
fn row(ui: &mut Ui, cells: [&str; 3], selected: Option<bool>, scroll: bool) -> bool {
    let item = selected.is_some();
    let (rect, r) = ui.allocate_exact_size(
        vec2(ui.available_width(), if item { 46. } else { 32. }),
        if item {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    if scroll {
        r.scroll_to_me(None);
    }
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let ink = if selected == Some(true) {
        theme::colors(ui).green
    } else {
        theme::colors(ui).ink
    };
    let weak = ui.visuals().weak_text_color();
    let active = item && (r.hovered() || r.has_focus() || selected == Some(true));
    if active {
        ui.painter().rect_filled(
            rect,
            7.,
            if selected == Some(true) {
                theme::colors(ui).tint
            } else {
                theme::colors(ui).hover
            },
        );
    }
    let w = rect.width();
    let edges = [12., w * 0.53, w * 0.71, w - 4.];
    let mut clipped = false;
    for (n, value) in cells.into_iter().enumerate() {
        let font = if n == 0 && item { 15. } else { 13. };
        let width = edges[n + 1] - edges[n] - 10.;
        let color = if n == 0 && item { ink } else { weak };
        let mut layout = egui::text::LayoutJob::simple_singleline(
            value.replace(['\r', '\n'], " "),
            FontId::proportional(font),
            color,
        );
        layout.wrap.max_width = width;
        layout.wrap.max_rows = 1;
        layout.wrap.break_anywhere = true;
        let galley = ui.painter().layout_job(layout);
        clipped |= galley.elided;
        let at = rect.left_center() + vec2(edges[n], -galley.size().y / 2.);
        ui.painter().galley(at, galley, color);
    }
    if item {
        r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, cells[0]));
        let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
        if clipped && r.hovered() {
            r.clone().on_hover_text(cells.join("\n"));
        }
        return r.clicked();
    }
    false
}

fn list(
    ui: &mut Ui,
    projects: &[Project],
    search: &mut String,
    selected: &mut usize,
    lang: Language,
    key: Option<Key>,
) -> Option<Action> {
    let mut action = None;
    // This is the only text field in the picker. Keep typing and IME
    // confirmation in it even after Escape or an unsuccessful search.
    ui.memory_mut(|m| {
        if m.focused().is_none() {
            m.request_focus(search_id());
        }
    });
    let changed = ui
        .horizontal(|ui| {
            let field = ui.add_sized(
                [ui.available_width() - 103., 34.],
                egui::TextEdit::singleline(search)
                    .id(search_id())
                    .return_key(None)
                    .margin(egui::Margin {
                        left: 34,
                        right: 10,
                        top: 7,
                        bottom: 7,
                    })
                    .hint_text(Text::SearchCloud.get()),
            );
            toolbar::paint(
                ui,
                Glyph::Search,
                field.rect.left_center() + vec2(17., 0.),
                17.,
                theme::colors(ui).muted,
            );
            if field.changed() {
                *selected = 0;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let refresh = ui.add_sized(
                    [94., 34.],
                    egui::Button::new((toolbar::glyph(Glyph::RefreshCw, 15.), Text::Refresh.get())),
                );
                if refresh.clicked() {
                    action = Some(Action::Refresh);
                }
            });
            field.changed()
        })
        .inner;
    let query = search.trim().to_lowercase();
    let visible = projects
        .iter()
        .filter(|p| query.is_empty() || p.name.to_lowercase().contains(&query))
        .collect::<Vec<_>>();
    ui.add_space(11.);
    ui.spacing_mut().item_spacing.y = 1.;
    row(
        ui,
        [
            Text::CloudTitle.get(),
            Text::CloudOwner.get(),
            Text::CloudModified.get(),
        ],
        None,
        false,
    );
    ui.separator();
    if visible.is_empty() {
        let empty = if projects.is_empty() {
            Text::EmptyProjects
        } else {
            Text::NoProjectsFound
        };
        ui.painter().text(
            ui.available_rect_before_wrap().center(),
            Align2::CENTER_CENTER,
            empty.get(),
            FontId::proportional(15.),
            ui.visuals().weak_text_color(),
        );
        return action;
    }
    let arrow = matches!(key, Some(Key::ArrowDown | Key::ArrowUp));
    if key == Some(Key::ArrowDown) {
        *selected = (*selected + 1).min(visible.len() - 1);
    }
    if key == Some(Key::ArrowUp) {
        *selected = selected.saturating_sub(1);
    }
    if key == Some(Key::Enter)
        && let Some(p) = visible.get(*selected)
    {
        action = Some(Action::Open((*p).clone()));
    }
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (i, p) in visible.into_iter().enumerate() {
                let date = modified(&p.modified, lang, false);
                if row(
                    ui,
                    [&p.name, person(&p.owner), &date],
                    Some(*selected == i),
                    *selected == i && (arrow || changed),
                ) {
                    action = Some(Action::Open(p.clone()));
                }
            }
        });
    action
}

fn download_size(bytes: u64) -> String {
    match bytes {
        0..1000 => format!("{bytes} B"),
        1000..1_000_000 => format!("{:.1} KB", bytes as f64 / 1000.),
        _ => format!("{:.2} MB", bytes as f64 / 1_000_000.),
    }
}

fn opening(ui: &mut Ui, name: &str, progress: OpenProgress) {
    let colors = theme::colors(ui);
    ui.add_sized(
        [432., 24.],
        egui::Label::new(theme::title(name, 17.)).truncate(),
    );
    let (status, fraction) = match progress {
        OpenProgress::Waiting => (Text::WaitingForProject.get().to_owned(), None),
        OpenProgress::Extracting => (Text::ExtractingProject.get().to_owned(), None),
        OpenProgress::Downloading { received, total } if total > 0 && received <= total => {
            let fraction = received as f64 / total as f64;
            let percent = if received == total {
                100
            } else {
                ((fraction * 100.).round() as u64).min(99)
            };
            let amount = format!("{} / {}", download_size(received), download_size(total));
            let label = crate::i18n::project_downloaded(amount);
            (format!("{label}   ·   {percent}%"), Some(fraction as f32))
        }
        OpenProgress::Downloading { received, .. } => (
            crate::i18n::project_downloaded(download_size(received)),
            None,
        ),
    };
    ui.label(egui::RichText::new(status).size(14.).color(colors.muted));
    if let Some(fraction) = fraction {
        ui.add_space(6.);
        ui.visuals_mut().extreme_bg_color = colors.rule;
        ui.add(
            egui::ProgressBar::new(fraction)
                .desired_width(288.)
                .desired_height(6.)
                .fill(if fraction > 0. {
                    colors.green
                } else {
                    colors.rule
                }),
        );
    }
}

impl Projects {
    pub(super) fn show(&mut self, ui: &mut Ui, lang: Language) -> Option<Action> {
        let colors = theme::colors(ui);
        let picker = self.source.is_none();
        // Candidate selection can span several frames with no IME events.
        crate::editor::update_composition(ui.ctx(), &mut self.composing);
        let navigating = ui.memory(|m| m.focused().is_none_or(|id| id == search_id()));
        let key = ui.input(|i| {
            if !picker
                || self.composing
                || i.events.iter().any(|e| matches!(e, egui::Event::Ime(_)))
            {
                return None;
            }
            [Key::Escape, Key::ArrowUp, Key::ArrowDown, Key::Enter]
                .into_iter()
                .find(|k| (*k == Key::Escape || navigating) && i.key_pressed(*k))
        });
        if key == Some(Key::Escape) {
            if self.search.is_empty() {
                return Some(Action::Close);
            }
            self.search.clear();
            self.selected = 0;
        }
        let mut action = None;
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(22., 30.), egui::Sense::hover());
            Icon::Overleaf.paint(ui, rect.center(), colors.green);
            let title = if picker {
                Text::OverleafProjects
            } else {
                Text::SaveOverleafTitle
            };
            ui.label(theme::title(title.get(), 20.));
            if matches!(self.screen, Screen::List(_) | Screen::Error(_)) {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some(account) = self.account.current.as_ref().filter(|a| a.signed_in) {
                        let button = egui::Button::new(account.label()).truncate();
                        egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
                            ui.set_max_width(310.);
                            if !account.email.is_empty() && !account.name.is_empty() {
                                ui.add(egui::Label::new(&account.email).wrap());
                                ui.separator();
                            }
                            if ui.button(Text::ManageOverleaf.get()).clicked() {
                                action = Some(Action::SignIn);
                            }
                            if ui.button(Text::SignOutOverleaf.get()).clicked() {
                                action = Some(Action::SignOut);
                            }
                            if action.is_some() {
                                ui.close();
                            }
                        });
                    } else if ui.button(Text::ManageOverleaf.get()).clicked() {
                        action = Some(Action::SignIn);
                    }
                });
            }
        });
        ui.add_space(15.);
        if action.is_some() {
            return action;
        }
        match &mut self.screen {
            Screen::List(rows) => {
                return list(ui, rows, &mut self.search, &mut self.selected, lang, key);
            }
            Screen::Confirm(upload, target) => return confirm(ui, upload, target.as_ref(), lang),
            _ => (),
        }
        ui.vertical_centered(|ui| {
            if picker {
                ui.add_space((ui.available_height() / 2. - 72.).max(0.));
            }
            match &self.screen {
                Screen::Working(job) => {
                    ui.spinner();
                    ui.add_space(6.);
                    match &job.activity {
                        Activity::Message(label) => {
                            ui.label(label.get());
                        }
                        Activity::Opening { name, progress } => {
                            let current = *progress.lock().unwrap();
                            opening(ui, name, current);
                        }
                    }
                }
                Screen::SignIn => {
                    let (logo, _) = ui.allocate_exact_size(vec2(54., 54.), egui::Sense::hover());
                    ui.painter().rect_filled(logo, 14., colors.tint);
                    toolbar::paint(ui, Glyph::Cloud, logo.center(), 28., colors.green);
                    ui.add_space(9.);
                    if let Some(a) = self.account.current.as_ref().filter(|a| !a.name.is_empty()) {
                        ui.label(crate::i18n::last_account(&a.name));
                    } else {
                        ui.label(Text::SignInHint.get());
                    }
                    ui.add_space(8.);
                    if primary(ui, Text::SignInOverleaf) {
                        action = Some(Action::SignIn);
                    }
                }
                Screen::Error(message) => {
                    ui.label(message);
                    ui.add_space(8.);
                    if primary(ui, Text::Retry) {
                        action = Some(Action::Refresh);
                    }
                }
                _ => (),
            }
            if !picker && !self.uploading() {
                ui.add_space(12.);
                if ui
                    .add_sized([86., 34.], egui::Button::new(Text::Cancel.get()))
                    .clicked()
                {
                    action = Some(Action::Close);
                }
            }
        });
        action
    }
}
