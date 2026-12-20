//! Read-only project tabs. Keep rendering off the editor and TeX worker threads.
mod canvas;
mod load;
use crate::i18n::Text;
#[cfg(test)]
mod tests;

use super::{groups::Tab, theme};
use crate::editor::Editor;
use anyhow::Result;
use eframe::egui::{self, Color32, Ui, vec2};
use load::{Document, Source};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant, SystemTime},
};

#[derive(Default)]
pub(super) struct Viewer {
    tabs: HashMap<PathBuf, Pane>,
    jobs: Option<mpsc::SyncSender<Job>>,
}

type Job = Box<dyn FnOnce() + Send>;

// One worker per possible visible pane, with bounded backpressure on rapid tab changes.
fn workers() -> mpsc::SyncSender<Job> {
    let (send, receive) = mpsc::sync_channel::<Job>(2);
    let queue = Arc::new(Mutex::new(receive));
    for _ in 0..2 {
        let queue = queue.clone();
        std::thread::spawn(move || {
            loop {
                let job = queue.lock().unwrap().recv();
                match job {
                    Ok(run) => run(),
                    Err(_) => break,
                }
            }
        });
    }
    send
}

struct Pending {
    stop: Arc<AtomicBool>,
    result: mpsc::Receiver<Result<Loaded>>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

enum Loaded {
    Open(Document),
    Page(usize, u32, egui::ColorImage),
}

#[derive(Default)]
struct Pane {
    stamp: Option<(SystemTime, u64)>,
    checked: Option<Instant>,
    pending: Option<Pending>,
    document: Option<Document>,
    error: Option<String>,
    canvas: canvas::Canvas,
}

impl Viewer {
    pub fn retain(&mut self, groups: &super::groups::Groups) {
        self.tabs.retain(|path, pane| {
            let tab = Tab::Resource(path.clone());
            if !groups.panes.iter().any(|group| group.active == tab) {
                // Keep the small page index and any explicitly approved EPS output.
                pane.pending = None;
                pane.canvas.textures.clear();
                if !matches!(&pane.document, Some(Document::Graphic(g)) if matches!(g.source,Source::Pdf(..))) {
                    pane.document = None;
                }
                pane.checked = None;
                pane.error = None;
            }
            groups.owner(&tab).is_some()
        });
    }

    pub fn show(&mut self, ui: &mut Ui, e: &Editor, file: &Path) {
        let jobs = self.jobs.get_or_insert_with(workers);
        let pane = self.tabs.entry(file.to_owned()).or_default();
        let area = ui.available_rect_before_wrap();
        ui.set_clip_rect(area);
        ui.painter().rect_filled(area, 0., theme::SOURCE);
        ui.spacing_mut().item_spacing = vec2(6., 4.);
        if pane
            .checked
            .is_none_or(|time| time.elapsed() > Duration::from_millis(600))
        {
            let stamp = e
                .root
                .join(file)
                .symlink_metadata()
                .ok()
                .and_then(|m| Some((m.modified().ok()?, m.len())));
            if pane.stamp != stamp {
                pane.release();
                pane.stamp = stamp;
            }
            pane.checked = Some(Instant::now());
        }
        pane.poll(ui);
        if let Some(error) = &pane.error {
            warning(ui, error);
            return;
        }
        let limit = ui.input(|i| i.max_texture_side.min(4096)) as u32;
        match &mut pane.document {
            Some(Document::Text(text)) => source(ui, text),
            Some(Document::Graphic(graphic)) => {
                if let Some((page, edge)) = pane.canvas.show(ui, graphic, limit)
                    && pane.pending.is_none()
                {
                    let src = graphic.source.clone();
                    pane.start(ui, jobs, move |stop| {
                        Ok(Loaded::Page(page, edge, src.render(page, edge, stop)?))
                    });
                }
            }
            other => {
                let convert = other.is_some();
                let cached = (crate::project::files::Kind::of(file)
                    == crate::project::files::Kind::Eps)
                    .then(|| e.edition.as_ref()?.eps_preview(&e.root, file))
                    .flatten();
                if convert && cached.is_none() && pane.pending.is_none() {
                    let mut clicked = false;
                    ui.vertical_centered(|ui| {
                        ui.add_space((area.height() * 0.5 - 40.).max(0.));
                        ui.label(Text::EpsTrust.get());
                        clicked = ui.button(Text::ConvertPreview.get()).clicked();
                    });
                    if !clicked {
                        return;
                    }
                } else {
                    ui.centered_and_justified(|ui| ui.spinner());
                }
                if pane.pending.is_none() {
                    let root = e.root.clone();
                    let file = file.to_owned();
                    pane.start(ui, jobs, move |stop| {
                        load::open(&root, &file, cached, convert, limit, stop).map(Loaded::Open)
                    });
                }
            }
        }
    }
}

impl Pane {
    fn release(&mut self) {
        self.pending = None;
        self.document = None;
        self.error = None;
        self.canvas.textures.clear();
    }

    fn start(
        &mut self,
        ui: &Ui,
        jobs: &mpsc::SyncSender<Job>,
        run: impl FnOnce(&AtomicBool) -> Result<Loaded> + Send + 'static,
    ) {
        let (send, result) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = stop.clone();
        let ctx = ui.ctx().clone();
        let job = move || {
            if !cancel.load(Ordering::Relaxed) && send.send(run(&cancel)).is_ok() {
                ctx.request_repaint();
            }
        };
        if jobs.try_send(Box::new(job)).is_ok() {
            self.pending = Some(Pending { stop, result });
        } else {
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        }
    }

    fn poll(&mut self, ui: &Ui) {
        let Some(task) = &self.pending else { return };
        let result = match task.result.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err(anyhow::anyhow!(Text::PreviewInterrupted.get())),
            Ok(value) => value,
        };
        self.pending = None;
        match result {
            Ok(Loaded::Open(mut doc)) => {
                if let Document::Graphic(g) = &mut doc
                    && let Source::Bitmap(pixels) = &mut g.source
                    && let Some(pixels) = pixels.take()
                {
                    self.canvas.upload(ui, 0, 0, pixels);
                }
                self.document = Some(doc);
            }
            Ok(Loaded::Page(page, edge, pixels)) => self.canvas.upload(ui, page, edge, pixels),
            Err(err) => self.error = Some(err.to_string()),
        }
    }
}

fn warning(ui: &mut Ui, message: &str) {
    let area = ui.available_rect_before_wrap();
    let color = Color32::from_rgb(219, 185, 65);
    ui.vertical_centered(|ui| {
        ui.add_space((area.height() * 0.5 - 42.).max(0.));
        let (rect, _) = ui.allocate_exact_size(vec2(52., 48.), egui::Sense::hover());
        let c = rect.center();
        let stroke = egui::Stroke::new(3_f32, color);
        ui.painter().add(egui::Shape::closed_line(
            vec![c + vec2(0., -21.), c + vec2(-23., 20.), c + vec2(23., 20.)],
            stroke,
        ));
        ui.painter()
            .line_segment([c - vec2(0., 6.), c + vec2(0., 6.)], stroke);
        ui.painter().circle_filled(c + vec2(0., 12.), 2., color);
        ui.add_space(10.);
        ui.label(
            egui::RichText::new(message)
                .size(15.)
                .color(Color32::from_gray(195)),
        );
    });
}

fn source(ui: &mut Ui, source: &load::ReadOnly) {
    let height = ui.text_style_height(&egui::TextStyle::Monospace);
    egui::ScrollArea::both().id_salt("read-only").show_rows(
        ui,
        height,
        source.rows.len() - 1,
        |ui, rows| {
            for i in rows {
                let line =
                    source.text[source.rows[i]..source.rows[i + 1]].trim_end_matches(['\r', '\n']);
                ui.add(
                    egui::Label::new(egui::RichText::new(line).monospace())
                        .extend()
                        .selectable(true),
                );
            }
        },
    );
}
