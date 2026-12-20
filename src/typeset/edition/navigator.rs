//! The CLI reopens the whole SyncTeX file for each direction of a hit.
//! Keep its parser outside the editor, scoped to one immutable proof.
use crate::platform::command;
use std::{
    io::{BufRead, BufReader, Write},
    process::Stdio,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};
use tempfile::TempDir;

type Request = (String, mpsc::Sender<Vec<u8>>);

#[derive(Default)]
pub(super) struct Navigator {
    pipe: Mutex<Option<mpsc::Sender<Request>>>,
    used: AtomicBool,
}

impl Navigator {
    pub(super) fn used(&self) -> bool {
        self.used.load(Ordering::Relaxed)
    }

    pub(super) fn release(&self) {
        self.pipe.lock().unwrap().take();
    }

    pub(super) fn warm(&self, dir: &Arc<TempDir>) {
        self.connect(dir);
    }

    fn connect(&self, dir: &Arc<TempDir>) -> Option<mpsc::Sender<Request>> {
        static PROGRAM: OnceLock<Option<String>> = OnceLock::new();
        let program = PROGRAM
            .get_or_init(|| {
                let file = std::env::current_exe()
                    .ok()?
                    .parent()?
                    .join("engine/pdf/llsync.exe");
                file.is_file().then_some(file.to_str()?.to_owned())
            })
            .as_deref()?;
        let mut pipe = self.pipe.lock().unwrap();
        let channel = pipe.get_or_insert_with(|| {
            let (tx, rx) = mpsc::channel();
            let dir = dir.clone();
            thread::spawn(move || serve(program, dir, rx));
            tx
        });
        Some(channel.clone())
    }

    pub(super) fn query(&self, dir: &Arc<TempDir>, request: String) -> Option<Vec<u8>> {
        self.used.store(true, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        self.connect(dir)?.send((request, tx)).ok()?;
        rx.recv().ok()
    }
}

fn serve(program: &str, dir: Arc<TempDir>, requests: mpsc::Receiver<Request>) {
    let Ok(mut child) = command(program)
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return;
    };
    let _job = crate::platform::windows::job(&child).ok();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut input = child.stdin.take().unwrap();
    'requests: for (request, reply) in requests {
        if writeln!(input, "{request}").is_err() {
            break;
        }
        let mut data = Vec::new();
        loop {
            let start = data.len();
            if !matches!(output.read_until(b'\n', &mut data), Ok(n) if n>0) {
                break 'requests;
            }
            if matches!(&data[start..], b".\r\n" | b".\n") {
                data.truncate(start);
                let _ = reply.send(data);
                break;
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
#[ignore = "requires the packaged SyncTeX reader and TeX Live"]
fn repeated_hits_use_the_right_chapter_even_after_parking() -> anyhow::Result<()> {
    use crate::{project::Inputs, typeset::Compiler};
    use std::{fs, path::Path};
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let main = Path::new("main.tex");
    fs::write(
        root.join(main),
        r"% !TeX program = pdflatex
\documentclass{article}
\begin{document}
\input{one}
\newpage
\input{two}
\end{document}",
    )?;
    let chapters = ["one.tex", "two.tex"];
    for file in chapters {
        fs::write(root.join(file), "Amber trees in early spring.\n\n")?;
    }
    let inputs = Arc::new(Inputs::read(root, main)?);
    let doc = Compiler::new()?.compile(root, main, inputs, &AtomicBool::new(false))?;
    for page in [0, 1, 0] {
        if page == 1 {
            doc.park_navigation();
            doc.warm_navigation();
        }
        let hit = doc.hit(page, 0)?;
        assert_eq!(hit.file, Path::new(chapters[page]));
        assert_eq!(hit.range, Some(0..5));
        let (p, _) = doc.forward(&hit.file, 1)?;
        assert_eq!(p, page);
        let bounds = doc.pages[page].words[0].bounds;
        let x = (bounds[0] + bounds[2]) * 0.5;
        let y = (bounds[1] + bounds[3]) * 0.5;
        let answer = doc
            .navigator
            .query(&doc.dir, format!("E {} {x} {y}", p + 1))
            .unwrap();
        let (alias, _) = doc
            .sync
            .aliases
            .values()
            .find(|(_, file)| file == &hit.file)
            .unwrap();
        assert!(String::from_utf8(answer)?.contains(&format!("Input:{alias}")));
    }
    Ok(())
}
