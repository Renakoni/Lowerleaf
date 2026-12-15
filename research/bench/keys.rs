// Exercise the source TextEdit and the proof together. No direct draft edits in the trace.
#[test]
#[ignore = "run via research/bench/editor.py --scenario keys with a book"]
fn keys() -> Result<()> {
    exercise("keys")
}

#[test]
#[ignore = "run via research/bench/editor.py --scenario keys_crlf with a book"]
fn keys_crlf() -> Result<()> {
    exercise("keys_crlf")
}

#[test]
#[ignore = "run via research/bench/editor.py --scenario composition_crlf with chinese"]
fn composition_crlf() -> Result<()> {
    exercise("composition_crlf")
}

fn split(ctx: &Gui, e: &mut Editor, events: Vec<egui::Event>) -> Result<(f64, Frame)> {
    let mut source_ms = 0.;
    let mut result = Ok(());
    let output = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280., 768.),
            )),
            events,
            ..Default::default()
        },
        |ctx| {
            let start = Instant::now();
            egui::SidePanel::left("source-pane")
                .default_width(1280. * 0.46)
                .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 0)))
                .show(ctx, |ui| {
                    super::source::pane(
                        ui,
                        e,
                        false,
                        None,
                        &Default::default(),
                        &mut Review::default(),
                    );
                });
            source_ms += ms(start);
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    result = paper::page_view(
                        ui,
                        e,
                        &mut Zoom::Width,
                        &mut View::Split,
                        None,
                        &mut Review::default(),
                    );
                });
        },
    );
    result?;
    let f = inspect(output, ctx, e)?;
    ensure!(f.paper.is_some(), "proof absent during a split-pane frame");
    Ok((source_ms, f))
}

fn keypresses(e: &mut Editor, ctx: &Gui) -> Result<Value> {
    let base = e.draft.clone();
    let before = e.edition.clone().unwrap();
    let at = base.find("Amber").context("selection anchor")?;
    e.jump = Some(at..at + 1);
    let first = Instant::now();
    split(ctx, e, vec![])?;
    let initial = ms(first);
    let mut records = Vec::new();
    for c in "BCDEFGHIJKLMNOP".chars() {
        // Same one-character selection at the visible target. Measure the selection
        // frame separately so expensive cloning of the selected galley is observable.
        let mut expected = base.clone();
        expected.replace_range(at..at + 1, &c.to_string());
        e.jump = Some(at..at + 1);
        split(ctx, e, vec![])?;
        let start = Instant::now();
        split(ctx, e, vec![])?;
        let selection_ms = ms(start);
        let event = egui::Event::Text(c.to_string());
        let start = Instant::now();
        let (source_ms, frame) = split(ctx, e, vec![event])?;
        let key_ms = ms(start);
        ensure!(
            e.draft == expected && e.dirty(),
            "wrong selection or dropped key {c}"
        );
        ensure!(
            e.live_image.is_none() && !frame.local,
            "reported a stale overlay"
        );
        let mut fresh = None;
        let mut ready_ms = None;
        // Don't allow a save or a full build to substitute for the local response.
        while ms(start) < 250. {
            e.tick(ctx);
            checked(e, start)?;
            if e.live_image.is_some() {
                ready_ms = Some(ms(start));
                ensure!(
                    split(ctx, e, vec![])?.1.local,
                    "overlay absent in new split frame"
                );
                fresh = Some(ms(start));
                break;
            }
            thread::sleep(Duration::from_micros(500));
        }
        ensure!(
            Arc::ptr_eq(&before, e.edition.as_ref().unwrap()) && e.dirty() && e.draft == expected
        );
        let idle = Instant::now();
        split(ctx, e, vec![])?;
        let idle_ms = ms(idle);
        records.push(json!({"selection_ms":selection_ms, "source_ms":source_ms,
            "key_ms":key_ms, "ready_ms":ready_ms, "draw_ms":fresh, "idle_ms":idle_ms}));
    }
    Ok(json!({"bytes":base.len(),"first_frame_ms":initial,"keys":records}))
}

#[test]
#[ignore = "run via research/bench/editor.py --scenario app with a book"]
fn app() -> Result<()> {
    exercise("app")
}

// Full eframe::App update, editor menus and project outline included. A nominal
// 60 Hz input clock queues events during missed frames. Never credit a skipped
// intermediate draft with the next draft's local image.
fn foreground(a: &mut super::App, ctx: &Gui) -> Result<Value> {
    a.prefs.sidebar = true;
    let e = a.editor.as_mut().unwrap();
    let base = e.draft.clone();
    let at = base.find("Amber").context("keypress anchor")?;
    e.jump = Some(at..at + 1);
    let mut frame = eframe::Frame::_new_kittest();
    let mut draw = |app: &mut super::App, events: Vec<egui::Event>| -> Result<Frame> {
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1440., 900.),
                )),
                events,
                ..Default::default()
            },
            |ctx| eframe::App::update(app, ctx, &mut frame),
        );
        let e = app.editor.as_ref().unwrap();
        ensure!(
            app.message.is_none() && !e.conflict && e.error.is_none(),
            "update: {:?} {:?}",
            app.message,
            e.error
        );
        ensure!(
            output
                .shapes
                .iter()
                .any(|s| matches!(&s.shape,egui::Shape::Text(t) if t.galley.text()==e.draft)),
            "missing source"
        );
        let f = inspect(output, ctx, e)?;
        ensure!(f.paper.is_some(), "absent proof");
        Ok(f)
    };
    let cold = Instant::now();
    draw(a, vec![])?;
    let first = ms(cold);
    for _ in 0..3 {
        draw(a, vec![])?;
    }
    const FRAME: u64 = 16_667;
    const SPACING: u64 = FRAME * 5;
    const COUNT: usize = 24;
    let mut captures = Vec::<Value>::new();
    let mut sequence = Vec::<Value>::new();
    let mut expected = base;
    let mut caret = at + 1;
    if env::var_os("LOWERLEAF_READBACK").is_some() {
        fs::write(bench_path("LOWERLEAF_RESULTS")?.join("keypress"), [])?;
    }
    let start = Instant::now();
    let mut last = start;
    let mut deadline = 0;
    loop {
        thread::sleep(Duration::from_micros(deadline).saturating_sub(start.elapsed()));
        let now = ms(start);
        let mut events = Vec::new();
        let from = sequence.len();
        while sequence.len() < COUNT && sequence.len() as f64 * SPACING as f64 <= now * 1000. {
            let i = sequence.len();
            let due = (i as u64 * SPACING) as f64 / 1000.;
            if i.is_multiple_of(2) {
                let letter = char::from(b'B' + (i / 2) as u8).to_string();
                expected.replace_range(at..caret, &letter);
                caret = at + 1;
                events.push(egui::Event::Text(letter));
            } else {
                expected.replace_range(at..caret, "");
                caret = at;
                for pressed in [true, false] {
                    events.push(egui::Event::Key {
                        key: egui::Key::Backspace,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    });
                }
            }
            sequence.push(json!({"due_ms":due,"queue_ms":now-due,"key_ms":null,"draw_ms":null}));
        }
        let input = sequence.len() - from;
        let f = draw(a, events)?;
        let elapsed = ms(start);
        ensure!(
            a.editor.as_ref().unwrap().draft == expected,
            "source diverged after {} inputs",
            sequence.len()
        );
        let event = sequence.last_mut().unwrap();
        let age = elapsed - event["due_ms"].as_f64().unwrap();
        if input > 0 {
            event["key_ms"] = json!(age);
            last = Instant::now();
        }
        if f.local && event["draw_ms"].is_null() {
            event["draw_ms"] = json!(age);
        }
        captures.push(json!({"start_ms":now,"cpu_ms":elapsed-now,"input":input,"local":f.local,"echo":f.echo}));
        if sequence.len() == COUNT && last.elapsed() >= Duration::from_millis(105) {
            break;
        }
        deadline = (start.elapsed().as_micros() as u64 / FRAME + 1) * FRAME;
    }
    Ok(json!({"first_frame_ms":first,"frames":captures,"keys":sequence}))
}

#[test]
#[ignore = "run via research/bench/editor.py --scenario composition with chinese"]
fn composition() -> Result<()> {
    exercise("composition")
}

fn compose(app: &mut super::App, ctx: &Gui) -> Result<Value> {
    use egui::{Event, ImeEvent, Key, Modifiers};
    let editor = app.editor.as_mut().unwrap();
    let base = editor.draft.clone();
    let path = editor.root.join(&editor.file);
    let at = base.find("稳定").context("IME anchor")?;
    editor.jump = Some(at..at);
    let mut frame = eframe::Frame::_new_kittest();
    let mut draw = |events: Vec<Event>| -> Result<(String, bool, bool)> {
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1440., 900.),
                )),
                events,
                ..Default::default()
            },
            |ctx| eframe::App::update(app, ctx, &mut frame),
        );
        let e = app.editor.as_ref().unwrap();
        ensure!(app.message.is_none() && !e.conflict && e.error.is_none());
        let visible = output
            .shapes
            .iter()
            .filter_map(|s| {
                if let egui::Shape::Text(t) = &s.shape {
                    t.galley
                        .text()
                        .contains("清晨")
                        .then(|| t.galley.text().to_owned())
                } else {
                    None
                }
            })
            .max_by_key(String::len)
            .context("missing source during composition")?;
        let f = inspect(output, ctx, e)?;
        ensure!(f.paper.is_some());
        ensure!(
            !e.composing || (e.draft == base && !e.dirty()),
            "preedit leaked into the manuscript"
        );
        let visible = if base.contains("\r\n") {
            visible.replace('\n', "\r\n")
        } else {
            visible
        };
        Ok((visible, e.composing, f.local || f.echo))
    };
    draw(vec![])?;
    draw(vec![])?;
    let inserted = |s: &str| {
        let mut draft = base.clone();
        draft.insert_str(at, s);
        draft
    };
    let ime = |s: &str| Event::Ime(ImeEvent::Preedit(s.into()));
    draw(vec![Event::Ime(ImeEvent::Enabled)])?;
    let (draft, pending, _) = draw(vec![ime("pin")])?;
    ensure!(draft == inserted("pin") && pending, "IME did not start");
    draw(vec![ime("ping")])?;
    thread::sleep(Duration::from_millis(405));
    let (draft, pending, premature) = draw(vec![])?;
    ensure!(pending && draft == inserted("ping") && fs::read_to_string(&path)? == base);
    let (draft, pending, _) = draw(vec![ime(""), Event::Ime(ImeEvent::Commit("平".into()))])?;
    ensure!(!pending && draft == inserted("平"), "lost the commit");
    let written = fs::read_to_string(&path)?;
    ensure!(
        written == base,
        "preedit saved at commit: {:?}, premature frame={premature}",
        written
    );
    ensure!(!premature, "uncommitted pinyin appeared in the proof");
    draw(vec![Event::Ime(ImeEvent::Disabled)])?;
    let shortcut = |key| {
        [true, false]
            .into_iter()
            .map(|pressed| Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers {
                    command: true,
                    ctrl: true,
                    ..Default::default()
                },
            })
            .collect()
    };
    ensure!(
        draw(shortcut(Key::Z))?.0 == base,
        "preedit entered undo history"
    );
    ensure!(
        draw(shortcut(Key::Y))?.0 == inserted("平"),
        "redo lost composition"
    );
    ensure!(draw(shortcut(Key::Z))?.0 == base);
    let (draft, _, _) = draw(vec![Event::Ime(ImeEvent::Enabled), ime("an")])?;
    ensure!(draft == inserted("an"), "caret moved after undo: {draft:?}");
    let (draft, pending, _) = draw(vec![ime(""), Event::Ime(ImeEvent::Disabled)])?;
    ensure!(draft == base && !pending && fs::read_to_string(&path)? == base);
    let select = [true, false]
        .into_iter()
        .map(|pressed| Event::Key {
            key: Key::ArrowRight,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::SHIFT,
        })
        .collect();
    draw(select)?;
    let replace = |s: &str| base.replacen("稳", s, 1);
    // An IME may send an empty preedit before it has any candidates.
    let (draft, _, _) = draw(vec![Event::Ime(ImeEvent::Enabled), ime("")])?;
    ensure!(draft == base, "an empty candidate deleted the selection");
    let (draft, _, _) = draw(vec![ime("wen")])?;
    ensure!(
        draft == replace("wen"),
        "selection was not shown in the candidate buffer"
    );
    let (draft, pending, _) = draw(vec![Event::WindowFocused(false)])?;
    ensure!(
        draft == base && !pending,
        "focus loss committed the selection"
    );
    draw(vec![Event::WindowFocused(true)])?;
    let (draft, _, _) = draw(vec![Event::Ime(ImeEvent::Enabled), ime("ping")])?;
    ensure!(draft == replace("ping"), "focus loss lost selection");
    let (draft, pending, _) = draw(vec![ime("")])?;
    ensure!(!pending && draft == base, "empty preedit changed selection");
    let (draft, _, _) = draw(vec![Event::Ime(ImeEvent::Commit("平".into()))])?;
    ensure!(
        draft == replace("平"),
        "separate commit failed to replace selection"
    );
    ensure!(
        draw(shortcut(Key::Z))?.0 == base,
        "selection undo after composition failed"
    );
    let commit = |s: &str| Event::Ime(ImeEvent::Commit(s.into()));
    let (draft, _, _) = draw(vec![commit("平"), ime("an")])?;
    ensure!(
        draft == replace("平"),
        "next candidate swallowed the prior commit"
    );
    let (draft, _, _) = draw(vec![commit("安")])?;
    ensure!(draft == replace("平安"), "next commit lost its caret");
    ensure!(draw(shortcut(Key::Z))?.0 == replace("平"));
    ensure!(draw(shortcut(Key::Z))?.0 == base);
    let (draft, _, _) = draw(vec![commit("平"), commit("安")])?;
    ensure!(
        draft == replace("平安"),
        "second commit in one frame was lost"
    );
    ensure!(
        draw(shortcut(Key::Z))?.0 == base,
        "batched commit undo failed"
    );
    ensure!(fs::read_to_string(path)? == base);
    Ok(
        json!({"hold_ms":405,"commit":true,"undo":true,"redo":true,"cancel":true,
        "focus_loss":true,"selection":true,"separate_commit":true,"overlap":true,"double_commit":true}),
    )
}
