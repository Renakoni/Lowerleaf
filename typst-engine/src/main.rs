//! Private child process. Keep Typst caches and the latest layout here,
//! separate from the editor's event loop and the TeX pipeline.
mod band;
#[path = "../../src/count.rs"]
mod count;
#[cfg(target_os = "macos")]
#[path = "../../src/platform/mac_font.rs"]
mod mac_font;
mod protocol;
mod warm;
mod world;

use anyhow::{Context, Result, ensure};
use protocol::{Diagnostic, Reply, Request, View};
use std::{
    io::{self, BufRead, Write},
    path::PathBuf,
};
use typst::{
    World, WorldExt,
    diag::{Severity, SourceDiagnostic},
    introspection::PagedPosition,
    layout::{Abs, Frame, FrameItem, Point},
    syntax::VirtualRoot,
    utils::Scalar,
};
use typst_ide::{Jump, jump_from_click, jump_from_cursor};
use typst_layout::{Page, PagedDocument};
use world::{Project, file_id};

fn word_count(frame: &Frame) -> usize {
    frame
        .items()
        .map(|(_, item)| match item {
            FrameItem::Group(group) => word_count(&group.frame),
            FrameItem::Text(run) => count::words(&run.text),
            _ => 0,
        })
        .sum()
}

fn diagnostic(project: &Project, d: &SourceDiagnostic) -> Diagnostic {
    let mut message = d.message.to_string();
    let location = d.span.id().and_then(|id| {
        if let VirtualRoot::Package(package) = id.root() {
            message = format!("{package} · {message}");
            return None;
        }
        let at = project.range(d.span)?.start;
        let line = project.source(id).ok()?.lines().byte_to_line(at)?;
        Some((PathBuf::from(id.vpath().get_without_slash()), line + 1))
    });
    for hint in &d.hints {
        message.push_str(&format!("\n{}", hint.v))
    }
    Diagnostic {
        error: d.severity == Severity::Error,
        message,
        location,
    }
}

#[derive(Clone, PartialEq)]
struct Raster {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

impl Raster {
    fn page(self, frame: Option<u64>) -> (Reply, Vec<u8>) {
        (
            Reply::Pixels {
                frame,
                width: self.width,
                height: self.height,
            },
            self.pixels,
        )
    }

    // A saved layout can be replaced between two requests. Compute a
    // rectangle only against pixels the editor has actually presented.
    fn preview(&self, id: u64, base: Option<&Self>) -> (Reply, Vec<u8>) {
        let Some(old) = base.filter(|c| (c.width, c.height) == (self.width, self.height)) else {
            return (
                Reply::Preview {
                    id,
                    pos: None,
                    width: self.width,
                    height: self.height,
                },
                self.pixels.clone(),
            );
        };
        self.diff(id, old, 0..self.height)
    }

    fn replace_rows(
        &mut self,
        id: u64,
        patch: &Self,
        rows: std::ops::Range<usize>,
    ) -> (Reply, Vec<u8>) {
        let update = patch.diff(id, self, rows.clone());
        let stride = self.width * 4;
        let bytes = rows.start * stride..rows.end * stride;
        self.pixels[bytes.clone()].copy_from_slice(&patch.pixels[bytes]);
        update
    }

    fn diff(&self, id: u64, old: &Self, rows: std::ops::Range<usize>) -> (Reply, Vec<u8>) {
        let stride = self.width * 4;
        let mut left = self.width;
        let mut right = 0;
        let mut top = self.height;
        let mut bottom = 0;
        for y in rows {
            let line = y * stride..(y + 1) * stride;
            let a = &old.pixels[line.clone()];
            let b = &self.pixels[line];
            if a == b {
                continue;
            }
            top = top.min(y);
            bottom = y + 1;
            let delta = || a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0);
            left = left.min(delta().position(|(x, y)| x != y).unwrap());
            right = right.max(self.width - delta().rev().position(|(x, y)| x != y).unwrap());
        }
        if top >= bottom {
            return (
                Reply::Preview {
                    id,
                    pos: Some([0, 0]),
                    width: 0,
                    height: 0,
                },
                Vec::new(),
            );
        }
        let (width, height) = (right - left, bottom - top);
        let mut bytes = Vec::with_capacity(width * height * 4);
        for y in top..bottom {
            let start = y * stride + left * 4;
            bytes.extend_from_slice(&self.pixels[start..start + width * 4]);
        }
        (
            Reply::Preview {
                id,
                pos: Some([left, top]),
                width,
                height,
            },
            bytes,
        )
    }
}

struct Screen {
    page: Page,
    edge: usize,
    raster: Raster,
}

struct Session {
    world: Project,
    document: Option<PagedDocument>,
    draft: Option<(PagedDocument, View)>,
    screen: Option<Screen>,
    frame: u64,
    cached: Option<(PathBuf, hayro::hayro_syntax::Pdf)>,
}
fn position(p: PagedPosition) -> Reply {
    Reply::Position {
        index: p.page.get() - 1,
        point: [p.point.x.to_pt() as f32, p.point.y.to_pt() as f32],
    }
}
impl Session {
    fn new(world: Project) -> Self {
        Self {
            world,
            document: None,
            cached: None,
            draft: None,
            screen: None,
            frame: 0,
        }
    }

    fn show(&mut self, doc: PagedDocument, view: View) -> Result<(Reply, Vec<u8>)> {
        let View { index, edge, base } = view;
        let page = doc.pages().get(index).context("页码无效")?;
        let prior = self.screen.take().filter(|_| base == Some(self.frame));
        self.frame += 1;
        let scale = Self::scale(page, edge);
        let strip = prior
            .as_ref()
            .filter(|s| s.edge == edge)
            .and_then(|s| band::redraw(&s.page, page, scale as f32, s.raster.height));
        let raster = Self::paint(strip.as_ref().map(|p| &p.0).unwrap_or(page), scale);
        let (raster, update) = match (prior, strip) {
            (Some(mut prev), Some((_, rows))) => {
                let update = prev.raster.replace_rows(self.frame, &raster, rows);
                (prev.raster, update)
            }
            (old, _) => {
                let update = raster.preview(self.frame, old.as_ref().map(|s| &s.raster));
                (raster, update)
            }
        };
        self.screen = Some(Screen {
            page: page.clone(),
            edge,
            raster,
        });
        self.draft = Some((doc, view));
        Ok(update)
    }

    fn compile(
        &mut self,
        preview: Option<View>,
        confirm: Option<View>,
    ) -> Result<(Reply, Vec<u8>)> {
        let built = typst::compile::<PagedDocument>(&self.world);
        let visible = preview.filter(|v| {
            built
                .output
                .as_ref()
                .is_ok_and(|doc| v.index < doc.pages().len())
        });
        if preview.is_some() && visible.is_none() && self.world.refresh_packages() {
            return self.compile(None, None);
        }
        let warnings = built.warnings.iter().map(|d| diagnostic(&self.world, d));
        match built.output {
            Ok(doc) => {
                if let Some(view) = visible {
                    return self.show(doc, view);
                }
                let notes = warnings.collect();
                // Old query answers may select a different fixed point.
                // Only the canonical pass may authorize a saved frame.
                let frame = if let Some(view) = confirm
                    && view.index < doc.pages().len()
                    && let Some(screen) = self.screen.as_ref()
                    && Self::render(&doc, view.index, view.edge)? == screen.raster
                {
                    Some(self.frame)
                } else {
                    self.screen = None;
                    None
                };
                self.finish(doc, notes, frame)
            }
            Err(errors) => {
                self.screen = None;
                let notes = errors
                    .iter()
                    .map(|d| diagnostic(&self.world, d))
                    .chain(warnings)
                    .collect();
                Ok(self.layout(Vec::new(), notes, Vec::new(), None))
            }
        }
    }

    fn render(doc: &PagedDocument, index: usize, edge: usize) -> Result<Raster> {
        let page = doc.pages().get(index).context("页码无效")?;
        Ok(Self::paint(page, Self::scale(page, edge)))
    }

    fn scale(page: &Page, edge: usize) -> f64 {
        let size = page.frame.size();
        edge.clamp(32, 4096) as f64 / size.x.max(size.y).to_pt()
    }

    fn paint(page: &Page, scale: f64) -> Raster {
        let pixels = typst_render::render(
            page,
            &typst_render::RenderOptions {
                pixel_per_pt: Scalar::new(scale),
                ..Default::default()
            },
        );
        Raster {
            width: pixels.width() as usize,
            height: pixels.height() as usize,
            pixels: pixels.take(),
        }
    }

    // A draft must not displace the last PDF or its uncached pages.
    fn finish(
        &mut self,
        doc: PagedDocument,
        mut notes: Vec<Diagnostic>,
        frame: Option<u64>,
    ) -> Result<(Reply, Vec<u8>)> {
        ensure!(!doc.pages().is_empty(), "Typst 未生成页面");
        let bytes = match typst_pdf::pdf(&doc, &Default::default()) {
            Ok(pdf) => pdf,
            Err(errors) => {
                let mut failed: Vec<_> =
                    errors.iter().map(|d| diagnostic(&self.world, d)).collect();
                failed.append(&mut notes);
                return Ok(self.layout(Vec::new(), failed, Vec::new(), None));
            }
        };
        let mut sizes = Vec::new();
        for page in doc.pages() {
            let sz = page.frame.size();
            let size = [sz.x.to_pt() as f32, sz.y.to_pt() as f32];
            ensure!(
                size.iter().all(|x| x.is_finite() && *x > 0.),
                "页面尺寸无效"
            );
            sizes.push(size);
        }
        self.cached = None;
        self.document = Some(doc);
        Ok(self.layout(sizes, notes, bytes, frame))
    }

    fn layout(
        &mut self,
        sizes: Vec<[f32; 2]>,
        notes: Vec<Diagnostic>,
        bytes: Vec<u8>,
        frame: Option<u64>,
    ) -> (Reply, Vec<u8>) {
        (
            Reply::Layout {
                frame,
                sizes,
                words: self
                    .document
                    .as_ref()
                    .filter(|_| !bytes.is_empty())
                    .map(|doc| doc.pages().iter().map(|p| word_count(&p.frame)).sum()),
                diagnostics: notes,
                sources: self.world.sources(),
                missing_package: self.world.missing(),
                bytes: bytes.len(),
            },
            bytes,
        )
    }

    fn respond(&mut self, request: Request) -> Result<(Reply, Vec<u8>)> {
        if let Request::Build {
            files,
            download,
            preview,
        } = request
        {
            let previous = self.draft.take();
            let edit = preview.and_then(|_| warm::edit(&self.world, &files));
            self.world.reset(files, download, preview.is_some());
            if let (Some(view), Some(edit)) = (preview, edit)
                && let Some(prior) = previous.as_ref().map(|p| &p.0).or(self.document.as_ref())
            {
                if let Some(doc) = warm::layout(&self.world, prior, edit)
                    && view.index < doc.pages().len()
                {
                    return self.show(doc, view);
                }
                self.world.restart(false);
            }
            return self.compile(preview, None);
        }
        if let Request::Finish = request {
            let view = self.draft.take().context("草稿排版已更新")?.1;
            self.world.restart(true);
            return self.compile(None, Some(view));
        }
        // A restored manual proof outlives its original compiler process. Render
        // the saved PDF without evaluating any of the current project sources.
        if let Request::Page {
            index,
            edge,
            cached_pdf: Some(path),
            ..
        } = request
        {
            if self.cached.as_ref().is_none_or(|(saved, _)| saved != &path) {
                let pdf = hayro::hayro_syntax::Pdf::new(std::fs::read(&path)?)
                    .map_err(|_| anyhow::anyhow!("无法读取上次的 PDF"))?;
                self.cached = Some((path, pdf));
            }
            let (_, pdf) = self.cached.as_ref().unwrap();
            let page = pdf.pages().get(index).context("页码无效")?;
            let (w, h) = page.render_dimensions();
            let scale = edge.clamp(32, 4096) as f32 / w.max(h);
            let settings = hayro::RenderSettings {
                x_scale: scale,
                y_scale: scale,
                width: Some((w * scale).max(1.) as u16),
                height: Some((h * scale).max(1.) as u16),
                bg_color: hayro::vello_cpu::color::palette::css::WHITE,
            };
            let image = hayro::render(page, &Default::default(), &Default::default(), &settings);
            return Ok((
                Reply::Pixels {
                    frame: None,
                    width: image.width().into(),
                    height: image.height().into(),
                },
                image.data_as_u8_slice().to_vec(),
            ));
        }
        let doc = self.document.as_ref().context("还没有可用的排版结果")?;
        let reply = match request {
            Request::Page {
                index,
                edge,
                active,
                ..
            } => {
                let raster = Self::render(doc, index, edge)?;
                // A prefetch or a jump during an edit must not replace
                // the acknowledged base of a draft.
                let frame = (active && self.draft.is_none()).then(|| {
                    self.frame += 1;
                    self.screen = Some(Screen {
                        page: doc.pages()[index].clone(),
                        edge,
                        raster: raster.clone(),
                    });
                    self.frame
                });
                return Ok(raster.page(frame));
            }
            Request::Locate { file, byte } => {
                let src = self
                    .world
                    .source(file_id(&file))
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                ensure!(src.text().is_char_boundary(byte), "源码位置已变化");
                let targets = jump_from_cursor(doc, &src, byte);
                position(
                    targets
                        .into_iter()
                        .next()
                        .context("此处没有可定位的排版文字")?,
                )
            }
            Request::Hit {
                index,
                point: [x, y],
            } => {
                let at = PagedPosition {
                    page: (index + 1).try_into()?,
                    point: Point::new(Abs::pt(x as f64), Abs::pt(y as f64)),
                };
                match jump_from_click(&self.world, doc, &at) {
                    Some(Jump::File(id, byte)) if matches!(id.root(), VirtualRoot::Project) => {
                        Reply::Source {
                            file: id.vpath().get_without_slash().into(),
                            byte,
                        }
                    }
                    Some(Jump::Position(pos)) => position(pos),
                    _ => Reply::Error("未找到对应的工程源码，请点击正文".into()),
                }
            }
            Request::Build { .. } | Request::Finish => unreachable!(),
        };
        Ok((reply, Vec::new()))
    }
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let root = args.next().context("missing project root")?;
    let entry = args.next().context("missing main file")?;
    if root.as_os_str() == "--package" {
        let spec = entry
            .to_str()
            .context("invalid package")?
            .parse::<typst::syntax::package::PackageSpec>()
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        ensure!(spec.namespace == "preview", "expected a Universe package");
        let packages = world::packages(typst_kit::downloader::SystemDownloader::new(
            "Lowerleaf/Typst",
        ));
        let package = packages.obtain(&spec)?;
        serde_json::to_writer(io::stdout(), package.path())?;
        return Ok(());
    }
    let root = root.canonicalize()?;
    let mut session = Session::new(Project::new(root, &entry));
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let request = serde_json::from_str(&line?)?;
        let build = matches!(request, Request::Build { .. });
        let (reply, payload) = session
            .respond(request)
            .unwrap_or_else(|err| (Reply::Error(err.to_string()), vec![]));
        serde_json::to_writer(&mut out, &reply)?;
        out.write_all(b"\n")?;
        out.write_all(&payload)?;
        out.flush()?;
        // Load fallbacks only after the first active page has left the pipe.
        if matches!(reply, Reply::Pixels { frame: Some(1), .. })
            && let Some(screen) = &session.screen
        {
            warm::fonts(&session.world, &screen.page.frame);
        }
        if build {
            comemo::evict(2);
        }
    }
    Ok(())
}

#[test]
fn finish_rebuilds_self_referential_page_counts() -> Result<()> {
    use protocol::Input;
    let entry = PathBuf::from("main.typ");
    let mut session = Session::new(Project::new(std::env::temp_dir(), &entry));
    // Both one and two pages can be stable after the field changes to "no".
    let build = |flag: &str, preview| {
        let text = format!(
            r#"#let info = (value: "{flag}")
Start.
#context if info.value == "yes" or counter(page).final().first() > 1 [
  Extra. #pagebreak() More.
]"#
        );
        Request::Build {
            files: vec![(entry.clone(), Input::Text(text))],
            download: false,
            preview,
        }
    };
    let (first, _) = session.respond(build("yes", None))?;
    assert!(matches!(first, Reply::Layout { sizes, words: Some(3), .. } if sizes.len() == 2));
    let page = |index, active| Request::Page {
        index,
        edge: 480,
        active,
        cached_pdf: None,
    };
    let (image, _) = session.respond(page(0, true))?;
    let Reply::Pixels {
        frame: Some(base), ..
    } = image
    else {
        panic!()
    };
    assert!(matches!(
        session.respond(page(1, false))?.0,
        Reply::Pixels { frame: None, .. }
    ));
    let view = View {
        index: 0,
        edge: 480,
        base: Some(base),
    };
    let (draft, _) = session.respond(build("no", Some(view)))?;
    assert!(matches!(draft, Reply::Preview { pos: Some(_), .. }));
    let pixels = session.screen.as_ref().unwrap().raster.clone();
    let (saved, pdf) = session.respond(Request::Finish)?;
    let Reply::Layout { frame, sizes, .. } = saved else {
        panic!()
    };
    assert_eq!(sizes.len(), 1);
    assert!(!pdf.is_empty());
    assert_eq!(
        frame.is_some(),
        pixels.pixels == session.respond(page(0, false))?.1
    );
    assert_eq!(pdf, session.respond(build("no", None))?.1);
    Ok(())
}

#[test]
fn preview_covers_all_changed_rgba_channels() {
    let old = Raster {
        width: 5,
        height: 4,
        pixels: vec![0; 80],
    };
    let mut current = Raster {
        width: 5,
        height: 4,
        pixels: old.pixels.clone(),
    };
    let (reply, bytes) = current.preview(1, Some(&old));
    assert!(matches!(reply, Reply::Preview { width: 0, .. }) && bytes.is_empty());
    current.pixels[27] = 10;
    current.pixels[72] = 20;
    let (reply, bytes) = current.preview(2, Some(&old));
    assert!(matches!(
        reply,
        Reply::Preview {
            pos: Some([1, 1]),
            width: 3,
            height: 3,
            ..
        }
    ));
    assert_eq!((bytes.len(), bytes[3], bytes[32]), (36, 10, 20));
    let resized = Raster {
        width: 4,
        height: 5,
        pixels: old.pixels.clone(),
    };
    let (reply, bytes) = resized.preview(3, Some(&old));
    assert!(matches!(reply, Reply::Preview { pos: None, .. }));
    assert_eq!(bytes, resized.pixels);
}
