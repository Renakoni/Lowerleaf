use super::{Page, read_pages, reuse};
use anyhow::Result;
use std::{fs, sync::atomic::AtomicBool};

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
