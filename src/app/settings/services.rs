#[cfg(windows)]
use super::controls::hint;
use super::{Preferences, controls::row};
#[cfg(windows)]
use crate::{
    app::overleaf::{AccountDisplay, open_projects},
    editor::Editor,
    platform::windows::overleaf::{Account, Session},
    project,
};
use crate::{
    app::{
        theme,
        toolbar::{self, Glyph},
    },
    i18n::{self, Text},
    platform,
};
use anyhow::{Context, Result};
use eframe::egui::{self, RichText, Ui, vec2};
use std::sync::{atomic::AtomicBool, mpsc};

const VERSION: &str = env!("CARGO_PKG_VERSION");
#[cfg(target_os = "macos")]
const PREVIEW: Option<&str> = option_env!("LOWERLEAF_MACOS_PREVIEW");
const SITE: &str = "https://github.com/Renakoni/Lowerleaf";

#[derive(Default)]
struct Request<T = String> {
    pending: Option<mpsc::Receiver<Result<T>>>,
    result: Option<Result<T>>,
}

impl<T: Send + 'static> Request<T> {
    fn start(&mut self, ui: &Ui, task: impl FnOnce() -> Result<T> + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        self.result = None;
        let ctx = ui.ctx().clone();
        std::thread::spawn(move || {
            let _ = tx.send(task());
            ctx.request_repaint();
        });
    }

    fn poll(&mut self) -> bool {
        let Some(rx) = &self.pending else {
            return false;
        };
        self.result = Some(match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(_) => Err(anyhow::anyhow!(Text::WorkerStopped.get())),
        });
        self.pending = None;
        true
    }
}

impl Request {
    fn message(&self, ui: &mut Ui) {
        match &self.result {
            Some(Ok(text)) if !text.is_empty() => {
                ui.colored_label(theme::colors(ui).green, text);
            }
            Some(Err(error)) => {
                ui.colored_label(ui.visuals().error_fg_color, error.to_string());
            }
            _ => {}
        }
    }
}

#[derive(Default)]
struct Installation {
    version: String,
    location: Option<String>,
}

impl Request<Installation> {
    fn check(&mut self, ui: &mut Ui, task: impl FnOnce() -> Result<Installation> + Send + 'static) {
        self.poll();
        let idle = self.pending.is_none();
        let retry = ui
            .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let button = egui::Button::new((
                    toolbar::glyph(Glyph::RefreshCw, 15.),
                    Text::CheckAgain.get(),
                ))
                .frame_when_inactive(false);
                ui.add_enabled(idle, button).clicked()
            })
            .inner;
        if idle && (self.result.is_none() || retry) {
            self.start(ui, task);
        }
    }

    fn status(&self, ui: &mut Ui) {
        let colors = theme::colors(ui);
        ui.horizontal(|ui| match &self.result {
            None => {
                ui.add(egui::Spinner::new().size(15.));
                ui.label(RichText::new(Text::CheckingTool.get()).color(colors.muted));
            }
            Some(Err(error)) => {
                ui.label(toolbar::glyph(Glyph::TriangleAlert, 16.).color(colors.warning));
                ui.colored_label(colors.ink, error.to_string());
            }
            Some(Ok(info)) => {
                ui.spacing_mut().item_spacing.x = 5.;
                ui.label(toolbar::glyph(Glyph::Check, 16.).color(colors.green));
                ui.colored_label(colors.green, Text::ToolReady.get());
                ui.add_space(8.);
                ui.label(RichText::new(&info.version).color(colors.muted));
            }
        });
        if let Some(Ok(Installation {
            location: Some(path),
            ..
        })) = &self.result
        {
            ui.horizontal(|ui| {
                ui.colored_label(colors.muted, Text::InstallLocation.get());
                ui.add(egui::Label::new(path).truncate());
            });
        }
    }
}

fn git_installation() -> Result<Installation> {
    let version = tool_output("git", "--version", Text::GitMissing)?;
    anyhow::ensure!(version.starts_with("git version "), Text::GitMissing.get());
    Ok(Installation {
        version,
        location: None,
    })
}

fn tex_live_installation(engine: &str) -> Result<Installation> {
    let missing = Text::TexLiveMissing.get();
    let root = tool_output("kpsewhich", "-var-value=TEXMFROOT", Text::TexLiveMissing)?;
    let path = std::path::Path::new(&root);
    anyhow::ensure!(path.is_absolute() && path.is_dir(), missing);
    let banner = tool_output(engine, "--version", Text::TexLiveMissing)?;
    let version = tex_live_year(&banner).context(missing)?;
    Ok(Installation {
        version: format!("{} {version}", Text::ToolVersion.get()),
        location: Some(root),
    })
}

fn tex_live_year(banner: &str) -> Option<&str> {
    let year = banner.lines().next()?.split_once("TeX Live ")?.1;
    let year = year.split(|ch: char| !ch.is_ascii_digit()).next()?;
    (year.len() == 4).then_some(year)
}

fn tool_output(program: &str, argument: &str, missing: Text) -> Result<String> {
    let mut cmd = platform::command(program);
    cmd.arg(argument);
    let output =
        crate::typeset::capture(cmd, std::process::Stdio::null(), &AtomicBool::new(false), 6)
            .map_err(|error| {
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                {
                    error.context(missing.get())
                } else {
                    error.context(Text::ToolCheckFailed.get())
                }
            })?;
    Ok(String::from_utf8(output)
        .context(Text::ToolCheckFailed.get())?
        .trim()
        .to_owned())
}

#[derive(Default)]
pub(super) struct Services {
    git: Request<Installation>,
    tex_live: Request<Installation>,
    checked_engine: &'static str,
    update: Request,
    copied: bool,
    #[cfg(windows)]
    account: AccountDisplay,
    #[cfg(windows)]
    connection: Request,
    #[cfg(windows)]
    status: Option<Text>,
    #[cfg(windows)]
    destination: Option<Text>,
}

impl Services {
    pub(super) fn git(&mut self, ui: &mut Ui, prefs: &mut Preferences) {
        self.git.status(ui);
        row(
            ui,
            Text::GitHistoryLimit,
            Text::GitHistoryHint.get(),
            90.,
            |ui| {
                ui.add(egui::DragValue::new(&mut prefs.history_limit).range(10..=500));
            },
        );
    }

    pub(super) fn git_check(&mut self, ui: &mut Ui) {
        self.git.check(ui, git_installation);
    }

    pub(super) fn tex_live(&mut self, ui: &mut Ui, engine: &str) {
        let program = match engine {
            "LuaLaTeX" => "lualatex",
            "XeLaTeX" => "xelatex",
            "pdfLaTeX" => "pdflatex",
            _ => return,
        };
        if self.checked_engine != program {
            self.checked_engine = program;
            self.tex_live = Request::default();
        }
        ui.add_space(10.);
        ui.horizontal(|ui| {
            ui.label(theme::title(Text::TexLive.get(), 16.));
            self.tex_live
                .check(ui, move || tex_live_installation(program));
        });
        // Reserve the location row while checking so jumps to later sections stay put.
        ui.scope(|ui| {
            ui.set_min_height(ui.spacing().interact_size.y * 2. + ui.spacing().item_spacing.y);
            self.tex_live.status(ui);
        });
    }

    #[cfg(windows)]
    fn connect(&mut self, ui: &Ui, action: Text) {
        self.status = Some(action);
        self.connection.start(ui, move || {
            let mut session = Session::new(Default::default());
            if action == Text::SigningOut {
                session.sign_out()?;
            } else {
                if action == Text::SignInWindow {
                    session.sign_in()?;
                }
                session.refresh_account()?;
            }
            Ok(String::new())
        });
    }

    #[cfg(windows)]
    pub(super) fn overleaf(&mut self, ui: &mut Ui, e: &Editor) {
        let visible = ui.is_rect_visible(egui::Rect::from_min_size(
            ui.next_widget_position(),
            vec2(10., 60.),
        ));
        if self.connection.poll() {
            self.account.refresh();
        } else if visible && self.connection.pending.is_none() {
            if self.account.changed(ui.ctx()) {
                self.connection.result = None;
            }
            // A profile from a previous version may already be signed in.
            if self.account.current.is_none() && self.status.is_none() && Account::has_profile() {
                self.connect(ui, Text::CheckingAccount);
            }
        }
        let mut action = None;
        if self.connection.pending.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(self.status.unwrap().get());
            });
        } else if let Some(account) = self.account.current.as_ref().filter(|a| a.signed_in) {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width() - 232.);
                    ui.add(egui::Label::new(theme::title(account.label(), 16.)).truncate())
                        .on_hover_text(account.label());
                    if !account.name.is_empty() && !account.email.is_empty() {
                        hint(ui, &account.email);
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(Text::SignOutOverleaf.get()).clicked() {
                        action = Some(Text::SigningOut);
                    }
                    if ui.button(Text::ManageOverleaf.get()).clicked() {
                        action = Some(Text::SignInWindow);
                    }
                });
            });
        } else {
            let detail = self
                .account
                .current
                .as_ref()
                .filter(|a| !a.name.is_empty())
                .map(|a| i18n::last_account(&a.name));
            row(
                ui,
                Text::CloudAccount,
                detail.as_deref().unwrap_or(Text::CloudAccountHint.get()),
                158.,
                |ui| {
                    if ui.button(Text::SignInOverleaf.get()).clicked() {
                        action = Some(Text::SignInWindow);
                    }
                },
            );
        }
        self.connection.message(ui);
        if self.connection.result.as_ref().is_some_and(Result::is_err)
            && ui
                .add(egui::Button::new((
                    toolbar::glyph(Glyph::RefreshCw, 15.),
                    Text::RefreshAccount.get(),
                )))
                .clicked()
        {
            action = Some(Text::CheckingAccount);
        }
        if let Some(action) = action {
            self.connect(ui, action);
        }
        row(
            ui,
            Text::OverleafProjects,
            Text::CloudProjectsHint.get(),
            148.,
            |ui| {
                if ui
                    .add_enabled(
                        self.connection.pending.is_none(),
                        egui::Button::new(Text::OpenProjects.get()),
                    )
                    .clicked()
                    && let Err(error) = open_projects()
                {
                    self.connection.result = Some(Err(error));
                }
            },
        );
        let destination = self.destination.get_or_insert_with(|| {
            if !project::is_tex(&e.main) {
                Text::CloudTexOnly
            } else {
                match project::overleaf::origin(&e.root) {
                    Ok(Some(_)) => Text::CloudLinked,
                    Ok(None) => Text::CloudNew,
                    Err(_) => Text::InvalidOrigin,
                }
            }
        });
        ui.add_space(10.);
        ui.label(theme::title(Text::CloudDestination.get(), 14.));
        ui.add(
            egui::Label::new(RichText::new(destination.get()).color(theme::colors(ui).muted))
                .wrap(),
        );
    }

    pub(super) fn about(&mut self, ui: &mut Ui) {
        let colors = theme::colors(ui);
        #[cfg(windows)]
        let platform = "Windows x64";
        #[cfg(target_os = "macos")]
        let platform = if cfg!(target_arch = "aarch64") {
            "macOS arm64"
        } else {
            "macOS"
        };
        #[cfg(not(any(windows, target_os = "macos")))]
        let platform = std::env::consts::OS;
        #[cfg(target_os = "macos")]
        let version =
            PREVIEW.map_or_else(|| VERSION.to_owned(), |n| format!("{VERSION} Preview {n}"));
        #[cfg(not(target_os = "macos"))]
        let version = VERSION;
        let signature = format!("Lowerleaf {version} · {platform}");
        let compact = ui.clip_rect().height() < 500.;
        if !compact {
            ui.add_space(8.);
        }
        ui.horizontal(|ui| {
            let id = egui::Id::new("lowerleaf-logo");
            let texture = ui
                .data(|d| d.get_temp::<egui::TextureHandle>(id))
                .unwrap_or_else(|| {
                    let icon =
                        image::load_from_memory(include_bytes!("../../../assets/lowerleaf.ico"))
                            .expect("bundled icon")
                            .into_rgba8();
                    let pixels = egui::ColorImage::from_rgba_unmultiplied(
                        [icon.width() as usize, icon.height() as usize],
                        &icon,
                    );
                    let texture =
                        ui.ctx()
                            .load_texture("lowerleaf-logo", pixels, Default::default());
                    ui.data_mut(|d| d.insert_temp(id, texture.clone()));
                    texture
                });
            let size = if compact { 46. } else { 58. };
            ui.image((texture.id(), vec2(size, size)));
            ui.add_space(6.);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                ui.label(theme::title("Lowerleaf", 21.));
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("{version}  ·  {platform}")).color(colors.muted),
                    );
                    let (glyph, hint) = if self.copied {
                        (Glyph::Check, Text::Copied)
                    } else {
                        (Glyph::Copy, Text::CopyVersion)
                    };
                    if toolbar::icon_button(ui, glyph, hint.get()).clicked() {
                        ui.ctx().copy_text(signature);
                        self.copied = true;
                    }
                });
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(egui::Button::new((
                        toolbar::glyph(Glyph::FolderOpen, 16.),
                        Text::ProgramLocation.get(),
                    )))
                    .clicked()
                    && let Err(error) = platform::program_location()
                        .map_err(anyhow::Error::from)
                        .and_then(|path| crate::project::reveal(&path))
                {
                    self.update.result = Some(Err(error));
                }
            });
        });
        ui.add_space(if compact { 4. } else { 16. });
        self.update.poll();
        row(ui, Text::Updates, Text::UpdateHint.get(), 164., |ui| {
            if self.update.pending.is_some() {
                ui.spinner();
            } else if ui
                .add(egui::Button::new((
                    toolbar::glyph(Glyph::RefreshCw, 15.),
                    Text::CheckUpdates.get(),
                )))
                .clicked()
            {
                self.update.start(ui, check_update);
            }
        });
        self.update.message(ui);
        ui.add_space(if compact { 8. } else { 19. });
        ui.label(theme::title(Text::Support.get(), 16.));
        if !compact {
            ui.add_space(5.);
        }
        let height = if compact { 32. } else { 42. };
        for (label, glyph, suffix, value) in [
            (Text::ReleaseNotes, Glyph::ScrollText, "/releases", ""),
            (Text::ProjectPage, Glyph::Globe, "", "GitHub"),
            (Text::Feedback, Glyph::MessagesSquare, "/issues", ""),
            (
                Text::License,
                Glyph::Scale,
                "/blob/HEAD/LICENSE",
                "GNU AGPL v3",
            ),
            (
                Text::Credits,
                Glyph::BookOpenText,
                "/blob/HEAD/THIRD_PARTY.md",
                "",
            ),
        ] {
            let url = format!("{SITE}{suffix}");
            let (rect, response) =
                ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::click());
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label.get())
            });
            let active = response.hovered() || response.has_focus();
            if active {
                ui.painter().rect_filled(rect, 7., colors.hover);
            }
            let ink = if active { colors.green } else { colors.ink };
            toolbar::paint(ui, glyph, rect.left_center() + vec2(17., 0.), 17., ink);
            ui.painter().text(
                rect.left_center() + vec2(36., 0.),
                egui::Align2::LEFT_CENTER,
                label.get(),
                egui::FontId::proportional(14.),
                ink,
            );
            ui.painter().text(
                rect.right_center() - vec2(12., 0.),
                egui::Align2::RIGHT_CENTER,
                value,
                egui::FontId::proportional(14.),
                colors.muted,
            );
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(&url)
                .clicked()
            {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
        }
    }
}

fn check_update() -> Result<String> {
    // GitHub's latest endpoint omits previews and may lead to Windows-only
    // binaries. Match a published download for this Mac before reporting it.
    #[cfg(target_os = "macos")]
    let url = "https://api.github.com/repos/Renakoni/Lowerleaf/releases?per_page=100";
    #[cfg(not(target_os = "macos"))]
    let url = "https://api.github.com/repos/Renakoni/Lowerleaf/releases/latest";
    let output = platform::curl()
        .context(Text::UpdateFailed.get())?
        .args([
            "--disable",
            "--fail",
            "--silent",
            "--max-time",
            "12",
            "--user-agent",
            "Lowerleaf",
            url,
        ])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .context(Text::UpdateFailed.get())?;
    let response: serde_json::Value =
        serde_json::from_slice(&output.stdout).context(Text::UpdateFailed.get())?;
    #[cfg(not(target_os = "macos"))]
    let (tag, installed) = (
        response["tag_name"]
            .as_str()
            .context(Text::UpdateFailed.get())?,
        VERSION,
    );
    #[cfg(target_os = "macos")]
    let (tag, installed) = {
        let releases = response.as_array().context(Text::UpdateFailed.get())?;
        let Some(tag) = mac_release(releases) else {
            return Ok(Text::NoMacRelease.get().into());
        };
        let installed =
            PREVIEW.map_or_else(|| VERSION.to_owned(), |n| format!("{VERSION}-macos.{n}"));
        (tag, installed)
    };
    Ok(if tag.trim_start_matches('v') == installed {
        Text::AppUpToDate.get().to_owned()
    } else {
        i18n::latest_release(tag)
    })
}

#[cfg(target_os = "macos")]
fn mac_release(releases: &[serde_json::Value]) -> Option<&str> {
    let arch = if cfg!(target_arch = "aarch64") {
        "-macos-arm64"
    } else {
        "-macos-x86_64"
    };
    releases
        .iter()
        .filter_map(|release| {
            let published = release["published_at"].as_str()?;
            let tag = release["tag_name"].as_str()?;
            release["assets"]
                .as_array()?
                .iter()
                .any(|asset| {
                    asset["name"].as_str().is_some_and(|name| {
                        (name.contains(arch) || name.contains("-macos-universal"))
                            && (name.ends_with(".dmg") || name.ends_with(".zip"))
                    })
                })
                .then_some((published, tag))
        })
        .max()
        .map(|(_, tag)| tag)
}
