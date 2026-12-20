//! Reproduce each coordinate extraction twice on the very same native PDF.
use super::{Page, read_pages, reuse};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{env, fs, path::PathBuf, sync::atomic::AtomicBool, time::Instant};

fn same(a: &[Page], b: &[Page]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| {
            x.size == y.size
                && x.words.len() == y.words.len()
                && x.words.iter().zip(y.words.iter()).all(|(p, q)| {
                    p.text == q.text && p.block == q.block && p.row == q.row && p.bounds == q.bounds
                })
        })
}

#[test]
#[ignore = "requires LOWERLEAF_MAP_INPUT with cold.pdf and warm.pdf"]
fn reuse_pages() -> Result<()> {
    let key = env::var("LOWERLEAF_MAP_CASE")?;
    let src = PathBuf::from(env::var_os("LOWERLEAF_MAP_INPUT").unwrap());
    let runs = env::var("LOWERLEAF_MAP_ROUNDS")?.parse::<usize>()?;
    let before = src.join("cold.pdf");
    let after = src.join("warm.pdf");
    let stop = AtomicBool::new(false);
    // Zero sheets routes through a single unpartitioned Poppler process.
    let old = read_pages(&before, 0, &stop, None, None)?;
    let oracle = read_pages(&after, 0, &stop, None, None)?;
    let count = oracle.len();
    ensure!(count == old.len() && count >= 48);
    let changes = reuse::changed(
        &before,
        &after,
        count,
        old.iter().map(|p| p.words.len()).sum(),
    )
    .ok();
    let mut changed = None;
    let mut records: Vec<Value> = Vec::new();
    for i in 0..=runs {
        for cached in [i % 2 == 0, i % 2 != 0] {
            let start = Instant::now();
            let previous = cached.then_some((before.as_path(), old.as_slice()));
            let pages = read_pages(&after, count, &stop, previous, None)?;
            let ms = start.elapsed().as_secs_f64() * 1000.;
            ensure!(
                same(&pages, &oracle),
                "{} differs in round {} with cache={}",
                key,
                i,
                cached
            );
            if cached {
                let read: Vec<_> = pages
                    .iter()
                    .zip(&old)
                    .enumerate()
                    .filter_map(|(j, (a, b))| {
                        (!std::sync::Arc::ptr_eq(&a.words, &b.words)).then_some(j)
                    })
                    .collect();
                let selection = (read.len() != count).then_some(read);
                ensure!(selection.is_none() || selection == changes);
                if i == 0 {
                    changed = selection;
                } else {
                    ensure!(changed == selection);
                }
            }
            if i > 0 {
                records.push(json!({"round":i,"cached":cached,"ms":ms}));
            }
        }
    }
    // Isolate the cost of copying the unchanged text after all extraction
    // timings. The payload excludes allocator overhead, capacity and the Page.
    let mut bytes = None;
    if let Some(indices) = &changed {
        let unchanged = || {
            old.iter()
                .enumerate()
                .filter_map(|(i, p)| (!indices.contains(&i)).then_some(&p.words))
        };
        bytes = Some(
            unchanged()
                .flat_map(|s| s.iter())
                .map(|w| std::mem::size_of_val(w) + w.text.len())
                .sum::<usize>(),
        );
        for r in &mut records {
            let cached = r["cached"] == true;
            let start = Instant::now();
            let copy = if cached {
                let v = unchanged().cloned().collect::<Vec<_>>();
                std::hint::black_box(&v);
                start.elapsed()
            } else {
                let v = unchanged().map(|s| s.to_vec()).collect::<Vec<_>>();
                std::hint::black_box(&v);
                start.elapsed()
            };
            r["copy_ms"] = json!(copy.as_secs_f64() * 1000.);
        }
    }
    let links = if env::var_os("LOWERLEAF_COMMENT_CASE").is_some() {
        comment_links(&oracle)?
    } else {
        Value::Null
    };
    let hash = |pdf| fs::read(pdf).map(|data| format!("{:x}", Sha256::digest(data)));
    let out = PathBuf::from(env::var_os("LOWERLEAF_MAP_REPORT").unwrap());
    fs::write(
        out,
        serde_json::to_vec(&json!({
            "case":key,"pages":count,"links":links,"remapped":changed.map(|ids|ids.iter().map(|i|i+1).collect::<Vec<_>>()),"unchanged_bytes":bytes,
            "before":hash(before)?,"after":hash(after)?,"trials":records,
        }))?,
    )?;
    Ok(())
}

// A source-only change can keep the entire word map, but never the
// inverse links. Check the actual editor compiler and both SyncTeX directions.
fn comment_links(oracle: &[Page]) -> Result<Value> {
    use crate::{
        project::Inputs,
        typeset::{Compiler, compiler::Preview},
    };
    use std::{path::Path, sync::Arc};
    let src = PathBuf::from(env::var_os("LOWERLEAF_COMMENT_CASE").unwrap());
    let dir = tempfile::tempdir()?;
    let file = Path::new("main.tex");
    let root = dir.path();
    for f in fs::read_dir(src.join("before"))? {
        let f = f?;
        fs::copy(f.path(), root.join(f.file_name()))?;
    }
    let mut c = Compiler::new()?;
    let read = || Inputs::read(root, file).map(Arc::new);
    let stop = AtomicBool::new(false);
    let old = c.compile(root, file, read()?, &stop)?;
    fs::copy(src.join("after").join(file), root.join(file))?;
    let new = c.compile_with_preview(
        root,
        file,
        read()?,
        &stop,
        Some(Preview::Previous(&old)),
        || true,
    )?;
    ensure!(same(&old.pages, oracle) && same(&new.pages, oracle));
    let mut links = vec![];
    for (i, page) in old.pages.iter().enumerate() {
        ensure!(
            Arc::ptr_eq(&page.words, &new.pages[i].words),
            "unexpected remap on page {}",
            i + 1
        );
        for (j, _) in page
            .words
            .iter()
            .enumerate()
            .filter(|(_, w)| w.text == "Amber")
        {
            let a = old.hit(i, j)?;
            let b = new.hit(i, j)?;
            ensure!(
                a.file == file && b.file == file && a.line + 1 == b.line,
                "hit {} {} {}",
                i + 1,
                a.line,
                b.line
            );
            let from = old.forward(file, a.line)?;
            let to = new.forward(file, b.line)?;
            ensure!(
                from == to && to.0 == i,
                "forward {} {:?} {:?}",
                i + 1,
                from,
                to
            );
            links.push(json!({"page":i+1,"old_line":a.line,"new_line":b.line,"forward":to.1}));
        }
    }
    ensure!(links.len() == 3);
    Ok(json!(links))
}

#[test]
fn require_private_content_and_unchanged_resources() -> Result<()> {
    use lopdf::{Document, Object, Stream, dictionary};
    let tmp = tempfile::tempdir()?;
    let a = tmp.path().join("a.pdf");
    let b = tmp.path().join("b.pdf");
    let write =
        |file: &std::path::Path, edited: usize, shared: bool, changed_font: bool| -> Result<()> {
            let mut doc = Document::with_version("1.5");
            let info =
                doc.add_object(dictionary! {"Title"=>Object::string_literal("long document")});
            let root = doc.new_object_id();
            let stream = doc.add_object(Stream::new(
                dictionary! {},
                if edited >= 1 {
                    b"BT (new) Tj ET".to_vec()
                } else {
                    b"BT (old) Tj ET".to_vec()
                },
            ));
            let second = doc.add_object(Stream::new(
                dictionary! {},
                if edited == 2 {
                    b"BT (also changed) Tj ET".to_vec()
                } else {
                    b"BT (fixed) Tj ET".to_vec()
                },
            ));
            let face = if changed_font { "Courier" } else { "Helvetica" };
            let font =
                doc.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>face});
            let mut kids = Vec::new();
            for id in [stream, if shared { stream } else { second }] {
                kids.push(Object::Reference(doc.add_object(dictionary! {
                    "Type"=>"Page","Parent"=>root, "Contents"=>id
                })));
            }
            doc.set_object(
                root,
                dictionary! {
                    "Type"=>"Pages","Kids"=>kids,"Count"=>2,
                    "MediaBox"=>vec![0.into(),0.into(),500.into(),700.into()],
                    "Resources"=>dictionary!{"Font"=>dictionary!{"F"=>font}}
                },
            );
            let catalog = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>root});
            doc.trailer.set("Root", catalog);
            doc.trailer.set("Info", info);
            doc.save(file)?;
            Ok(())
        };
    write(&a, 0, false, false)?;
    write(&b, 1, false, false)?;
    let compare = |other: &std::path::Path, count| reuse::changed(&a, other, count, usize::MAX);
    assert_eq!(compare(&b, 2)?, [0]);
    assert!(compare(&a, 2)?.is_empty());
    assert!(compare(&b, 3).is_err());
    write(&b, 2, false, false)?;
    assert_eq!(compare(&b, 2)?, [0, 1]);
    write(&b, 1, false, true)?;
    assert!(compare(&b, 2).is_err());
    write(&a, 0, true, false)?;
    write(&b, 1, true, false)?;
    assert!(compare(&b, 2).is_err());
    fs::write(&b, b"%PDF-1.6\n")?;
    assert!(compare(&b, 2).is_err());
    Ok(())
}

#[test]
fn compressed_annotations_follow_their_page() -> Result<()> {
    use lopdf::{Document, Object, SaveOptions, Stream, dictionary};
    let tmp = tempfile::tempdir()?;
    let a = tmp.path().join("old.pdf");
    let b = tmp.path().join("new.pdf");
    let stop = AtomicBool::new(false);
    let write = |file: &std::path::Path, edit: bool, shared: bool, alias: bool| -> Result<()> {
        let mut doc = Document::with_version("1.5");
        let root = doc.new_object_id();
        let pages = (0..5).map(|_| doc.new_object_id()).collect::<Vec<_>>();
        let font =
            doc.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica"});
        let res = doc.add_object(dictionary! {"Font"=>dictionary!{"F"=>font}});
        let x = if edit { 100 } else { 20 };
        let dest = doc.add_object(dictionary! {"D"=>vec![pages[0].into(),Object::Name(b"XYZ".to_vec()),x.into(),100.into(),Object::Null]});
        let names = doc.add_object(dictionary! {"Dests"=>dictionary!{"Names"=>vec![Object::string_literal("x"),dest.into()]}});
        let stamp = doc.add_object(Stream::new(
            dictionary! {"Type"=>"XObject", "Subtype"=>"Form", "BBox"=>vec![0.into(),0.into(),80.into(),40.into()], "Resources"=>res},
            b"BT /F 12 Tf 0 10 Td (Annotation) Tj ET".to_vec(),
        ));
        let note = doc.add_object(dictionary! {
            "Type"=>"Annot","Subtype"=>"Stamp","Rect"=>vec![x.into(),20.into(),(x+80).into(),60.into()],
            "AP"=>dictionary!{"N"=>stamp}
        });
        for (i, &id) in pages.iter().enumerate() {
            let word = if i == 0 && edit { "New" } else { "Old" };
            let text = doc.add_object(Stream::new(
                dictionary! {},
                format!("BT /F 12 Tf 25 180 Td ({word} text on sample page {i}) Tj ET")
                    .into_bytes(),
            ));
            let mut page =
                dictionary! {"Type"=>"Page","Parent"=>root,"Resources"=>res,"Contents"=>text};
            if i == 0 || (shared && i == 1) {
                page.set("Annots", vec![Object::Reference(note)]);
            }
            if i == 2 && alias {
                page.set("PieceInfo", dictionary! {"Other"=>dest});
            }
            doc.set_object(id, page);
        }
        doc.set_object(
            root,
            dictionary! {"Type"=>"Pages","Count"=>5,
            "Kids"=>pages.into_iter().map(Object::Reference).collect::<Vec<_>>(),
            "MediaBox"=>vec![0.into(),0.into(),340.into(),260.into()]},
        );
        let catalog = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>root,"Names"=>names});
        let info = doc.add_object(dictionary! {"Title"=>Object::string_literal("Note")});
        doc.trailer.set("Root", catalog);
        doc.trailer.set("Info", info);
        // Isolate /Info as in pdfTeX. Force the annotations into an object stream.
        let mut options = SaveOptions {
            use_object_streams: true,
            use_xref_streams: true,
            ..Default::default()
        };
        options.object_stream_config.max_objects_per_stream = 3;
        doc.save_with_options(&mut fs::File::create(file)?, options)?;
        Ok(())
    };
    for (shared, alias) in [(true, false), (false, true), (false, false)] {
        write(&a, false, shared, alias)?;
        write(&b, true, shared, alias)?;
        let old = read_pages(&a, 5, &stop, None, None)?;
        let oracle = read_pages(&b, 5, &stop, None, None)?;
        assert!(same(&read_pages(&b, 0, &stop, None, None)?, &oracle));
        let result = read_pages(&b, 5, &stop, Some((&a, &old)), None)?;
        let reused = std::sync::Arc::ptr_eq(&result[1].words, &old[1].words);
        assert_eq!(!same(&old[1..], &oracle[1..]), shared);
        assert!(same(&result, &oracle));
        assert_eq!(reused, !shared && !alias);
    }
    Ok(())
}
