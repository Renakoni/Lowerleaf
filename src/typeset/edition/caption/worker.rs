//! The live process streams complete text objects. A finished copy of its
//! first two pages supplies the same font resources for every later pair.
use super::*;
use lopdf::{Document, Object, ObjectId, content::Content};
use std::{
    io::{BufRead, BufReader, Read},
    process::{Child, Stdio},
    time::Instant,
};

pub(super) struct Pair {
    pub pdf: Vec<u8>,
    pub height: i32,
    pub depth: i32,
}

struct Request {
    source: String,
    rows: usize,
    size: [f32; 2],
    stop: Arc<AtomicBool>,
    result: mpsc::Sender<Result<Pair>>,
}

#[derive(Clone, Default)]
pub(crate) struct Warm(Arc<Mutex<Option<Printer>>>);

struct Printer {
    style: Style,
    tx: mpsc::SyncSender<Request>,
    worker: thread::JoinHandle<()>,
}

impl Warm {
    pub(crate) fn focus(&self, doc: &Edition, main: &Path, page: usize) {
        // Many papers have figures. Defer the general-purpose printer
        // until a matching label is actually on the page being edited.
        if doc.driver == "-pdf"
            && doc.roman_fonts.1
            && let Some(p) = doc.pages.get(page)
            && p.words
                .windows(2)
                .any(|w| w[0].text == "Figure" && numbered(&w[1].text, false))
        {
            self.prepare(&doc.inputs, main, true);
        }
    }

    pub(crate) fn prepare(&self, inputs: &Inputs, main: &Path, focused: bool) {
        if let Some(style) = Style::hint(&inputs.texts[main], inputs.driver(main))
            && (style == Style::Article) == focused
            && inputs.texts.iter().any(|(path, text)| {
                crate::project::is_tex(path)
                    && text.contains(r"\begin{figure")
                    && text.contains(r"\caption{")
            })
        {
            self.printer(style);
        }
    }

    fn printer(&self, style: Style) -> mpsc::SyncSender<Request> {
        let mut slot = self.0.lock().unwrap();
        if let Some(printer) = &*slot
            && printer.style == style
            && !printer.worker.is_finished()
        {
            return printer.tx.clone();
        }
        // A printer is only an optimization. Never queue an edit behind
        // font loading or a previous request while a native pass is ready.
        let (tx, rx) = mpsc::sync_channel(0);
        let worker = thread::spawn(move || {
            if let Err(_error) = Self::serve(style, rx) {
                #[cfg(test)]
                eprintln!("caption session stopped: {_error:#}");
            }
        });
        *slot = Some(Printer {
            style,
            tx: tx.clone(),
            worker,
        });
        tx
    }

    fn serve(style: Style, rx: mpsc::Receiver<Request>) -> Result<()> {
        let mut printer = Session::open(style)?;
        while let Ok(request) = rx.recv_timeout(Duration::from_secs(90)) {
            if request.stop.load(Ordering::Relaxed) {
                continue;
            }
            let (lines, pages) = match printer.layout(request.source) {
                Ok(pair) => pair,
                Err(e) => {
                    // A timeout can leave unread pages. Never reuse this stream.
                    let _ = request.result.send(Err(e));
                    break;
                }
            };
            if !request.stop.load(Ordering::Relaxed) {
                let _ =
                    request
                        .result
                        .send(printer.proof(&lines, pages, request.rows, request.size));
            }
            // Each pair appends to one private output file.
            if printer.count >= 1024 {
                break;
            }
        }
        Ok(())
    }

    pub(super) fn pair(
        &self,
        style: Style,
        source: String,
        rows: usize,
        size: [f32; 2],
        stop: &Arc<AtomicBool>,
    ) -> Result<Pair> {
        let (result, rx) = mpsc::channel();
        self.printer(style)
            .try_send(Request {
                source,
                rows,
                size,
                stop: stop.clone(),
                result,
            })
            .ok()
            .context("caption printer not ready")?;
        loop {
            ensure!(!stop.load(Ordering::Relaxed));
            match rx.recv_timeout(Duration::from_millis(25)) {
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                other => return other?,
            }
        }
    }
}

struct Session {
    child: Child,
    #[cfg(windows)]
    _job: Option<std::os::windows::io::OwnedHandle>,
    lines: mpsc::Receiver<Vec<u8>>,
    stream: fs::File,
    dir: TempDir,
    form: Document,
    pages: [ObjectId; 2],
    count: usize,
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn header(style: Style) -> String {
    let letters = r"abcd efgh ijkl mnop qrs tuvw xyz ABC DEF GHI JKL MNO PQR STU VWX YZ 01234 56789 ffi ffl ff fi fl -- --- \& .-,;:!?()[]'/";
    let sample = format!(r"{letters} \textbf{{{letters}}} \textit{{{letters}}}");
    let extra = match style {
        Style::Article => format!(r" \par{}{sample}", style.prefix("0123456789.")),
        Style::Tufte => format!(r" $n$ \emph{{{letters}}}"),
        Style::Acm => r" \url{https://example.org/A1}".into(),
        _ => String::new(),
    };
    let text = style.prefix("0123456789:");
    let line = format!("\\LLone{{4736286}}{{7056390}}{{21000000}}{{{text}{sample}{extra}}}\n");
    let raw = if style == Style::Apa {
        r"\pdfvariable compresslevel=0\pdfvariable objcompresslevel=0"
    } else {
        r"\pdfcompresslevel=0\pdfobjcompresslevel=0"
    };
    format!(
        "{raw}\n{}\n{}\n{line}{line}",
        style.header(),
        include_str!("../caption.tex")
    )
}

impl Session {
    fn open(style: Style) -> Result<Self> {
        let dir = tempdir()?;
        let header = header(style);
        let program = |file: &str| {
            let mut cmd = crate::typeset::preview_command(if style == Style::Apa {
                "lualatex"
            } else {
                "pdflatex"
            });
            cmd.current_dir(dir.path()).args([
                "-no-shell-escape",
                "-halt-on-error",
                "-interaction=scrollmode",
                file,
            ]);
            cmd
        };
        fs::write(
            dir.path().join("form.tex"),
            format!("{header}\\end{{document}}\n"),
        )?;
        drain(
            program("form.tex"),
            Stdio::null(),
            &AtomicBool::new(false),
            15,
        )?;
        let form = Document::load(dir.path().join("form.pdf"))?;
        let pages = form
            .page_iter()
            .collect::<Vec<_>>()
            .try_into()
            .ok()
            .context("caption form")?;
        fs::write(dir.path().join("cap.tex"), format!("{header}\\LLloop\n"))?;
        let mut child = program("cap.tex")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        #[cfg(windows)]
        let job = crate::platform::windows::job(&child).ok();
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        thread::spawn(move || {
            for raw in BufReader::new(stdout).split(b'\n').map_while(Result::ok) {
                if (raw.starts_with(b"LL")
                    || raw.starts_with(b"Missing character:")
                    || raw.starts_with(br"Overfull \hbox"))
                    && tx.send(raw).is_err()
                {
                    break;
                }
            }
        });
        let result =
            Self::read(&lines, 15).and_then(|_| Ok(fs::File::open(dir.path().join("cap.pdf"))?));
        let stream = match result {
            Ok(f) => f,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        };
        let mut worker = Self {
            child,
            #[cfg(windows)]
            _job: job,
            lines,
            stream,
            dir,
            form,
            pages,
            count: 0,
        };
        // The complete and the open printer must agree on every command
        // and font selection for the seed pages.
        let pair = worker.contents()?;
        for (id, bytes) in worker.pages.iter().zip(pair) {
            ensure!(
                worker.form.get_page_content(*id)?.trim_ascii_end() == bytes.trim_ascii_end(),
                "caption resources"
            );
        }
        Ok(worker)
    }

    fn read(rx: &mpsc::Receiver<Vec<u8>>, seconds: u64) -> Result<Vec<String>> {
        let mut rows = Vec::new();
        let end = Instant::now() + Duration::from_secs(seconds);
        loop {
            let raw = rx.recv_timeout(end.saturating_duration_since(Instant::now()))?;
            let s = String::from_utf8_lossy(&raw);
            if s.trim() == "LLREADY" {
                return Ok(rows);
            }
            rows.push(s.trim().to_string());
        }
    }

    fn contents(&mut self) -> Result<[Vec<u8>; 2]> {
        let mut data = Vec::new();
        self.stream.read_to_end(&mut data)?;
        let mut pair = [Vec::new(), Vec::new()];
        let start = b"\nstream\n";
        let mut bytes = &data[..];
        for page in &mut pair {
            self.count += 1;
            let end = format!("\n%LLEND{}\nET\n", self.count);
            let to = bytes
                .windows(end.len())
                .position(|s| s == end.as_bytes())
                .context("page end")?
                + end.len();
            let at = bytes[..to]
                .windows(start.len())
                .rposition(|s| s == start)
                .context("page start")?
                + start.len();
            page.extend_from_slice(&bytes[at..to]);
            bytes = &bytes[to..];
        }
        Ok(pair)
    }

    fn layout(&mut self, body: String) -> Result<(Vec<String>, [Vec<u8>; 2])> {
        fs::write(self.dir.path().join("pair.tex"), body)?;
        writeln!(self.child.stdin.as_mut().context("input")?, "1")?;
        let lines = Self::read(&self.lines, 5)?;
        Ok((lines, self.contents()?))
    }

    fn proof(
        &self,
        lines: &[String],
        pair: [Vec<u8>; 2],
        rows: usize,
        [w, h]: [f32; 2],
    ) -> Result<Pair> {
        ensure!(
            matches!(lines,[a,b] if a==b && a.starts_with("LLSIZE ") && a.ends_with(&format!(",{rows}"))),
            "caption size {lines:?}"
        );
        let mut bounds = lines[0]["LLSIZE ".len()..].split(',');
        let height = bounds.next().context("height")?.parse()?;
        let depth = bounds.next().context("depth")?.parse()?;
        ensure!(height > 0 && depth >= 0);
        let mut form = self.form.clone();
        for (id, bytes) in self.pages.into_iter().zip(pair) {
            validate(&form, id, &bytes)?;
            form.change_page_content(id, bytes)?;
            // The printer measures from the upper left of a Letter sheet.
            // Keep that origin while matching the manuscript's scale.
            let media = [0., 792. - h, w, 792.].map(Object::Real);
            form.get_object_mut(id)?
                .as_dict_mut()?
                .set("MediaBox", media.to_vec());
        }
        let mut data = Vec::new();
        form.save_to(&mut data)?;
        Ok(Pair {
            pdf: data,
            height,
            depth,
        })
    }
}

// The private printer can request a character outside the embedded
// subset even if the old line was correct. Check each selected width.
fn validate(pdf: &Document, id: ObjectId, bytes: &[u8]) -> Result<()> {
    let fonts = pdf.get_page_fonts(id)?;
    let (mut first, mut widths) = (0, &[][..]);
    for op in Content::decode(bytes)?.operations {
        match op.operator.as_str() {
            "Tf" => {
                let font = fonts
                    .get(op.operands.first().context("font name")?.as_name()?)
                    .context("caption font")?;
                first = font.get(b"FirstChar")?.as_i64()?;
                widths = font.get_deref(b"Widths", pdf)?.as_array()?.as_slice();
            }
            "TJ" => {
                for obj in op.operands.first().context("glyphs")?.as_array()? {
                    if let Object::String(text, _) = obj {
                        for b in text {
                            let i = usize::try_from(i64::from(*b) - first)?;
                            ensure!(widths.get(i).context("width")?.as_float()? > 0.);
                        }
                    }
                }
            }
            "BT" | "ET" | "Td" | "Tm" | "K" | "k" | "G" | "g" | "rg" | "RG" => {}
            other => anyhow::bail!("caption command {other}"),
        }
    }
    Ok(())
}
