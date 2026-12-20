use super::Edition;
use lopdf::{Dictionary, Document, Object};
use std::collections::{HashMap, HashSet};

pub struct Link {
    pub bounds: [f32; 4],
    pub target: Target,
}

pub enum Target {
    Page(usize, [f32; 2]),
    Url(String),
}

fn key(o: &Object) -> Option<&[u8]> {
    o.as_str().or_else(|_| o.as_name()).ok()
}

fn names(doc: &Document) -> HashMap<&[u8], &Object> {
    let mut names = HashMap::new();
    let Ok(root) = doc.catalog() else {
        return names;
    };
    if let Ok(old) = doc.get_dict_in_dict(root, b"Dests") {
        names.extend(old.iter().map(|(k, v)| (k.as_slice(), v)));
    }
    let Ok(tree) = doc
        .get_dict_in_dict(root, b"Names")
        .and_then(|d| doc.get_dict_in_dict(d, b"Dests"))
    else {
        return names;
    };
    let mut stack = vec![tree];
    let mut seen = HashSet::new();
    while let Some(node) = stack.pop() {
        if let Ok(children) = node.get(b"Kids").and_then(Object::as_array) {
            for child in children {
                if let Ok(id) = child.as_reference()
                    && seen.insert(id)
                    && let Ok(kid) = doc.get_dictionary(id)
                {
                    stack.push(kid);
                }
            }
        }
        if let Ok(items) = node.get(b"Names").and_then(Object::as_array) {
            for pair in items.chunks_exact(2) {
                if let Some(id) = key(&pair[0]) {
                    names.insert(id, &pair[1]);
                }
            }
        }
    }
    names
}

fn web_link(uri: &str) -> Option<Target> {
    let (scheme, body) = uri.split_once(':')?;
    let allowed = match scheme.to_ascii_lowercase().as_str() {
        "http" | "https" => body
            .strip_prefix("//")
            .is_some_and(|s| !s.is_empty() && !s.starts_with('/')),
        "mailto" => !body.is_empty(),
        _ => false,
    };
    (allowed
        && !uri
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '\\'))
    .then(|| Target::Url(uri.to_owned()))
}

impl Edition {
    // Resolve just navigation actions. Never run PDF scripts, open local files
    // or dispatch arbitrary URI schemes supplied by a project.
    fn read_links(&self) -> Option<Vec<Vec<Link>>> {
        Edition::check_pdf_memory(&self.pdf).ok()?;
        let started = std::time::Instant::now();
        let doc = Document::load(&self.pdf).ok()?;
        let _ = self.load_time.set(started.elapsed());
        let pages: Vec<_> = doc.page_iter().collect();
        if pages.len() != self.pages.len() {
            return None;
        }
        // Share the loaded document with preview planning. Keep only
        // object numbers and dimensions once this pass finishes.
        if !self.recorded_png.is_empty() {
            self.index_pictures(&doc, &pages);
        }
        let indices: HashMap<_, _> = pages.iter().enumerate().map(|(i, &id)| (id, i)).collect();
        let named = names(&doc);
        let target = |a: &Dictionary| -> Option<Target> {
            let mut dest = if let Ok(d) = a.get(b"Dest") {
                d
            } else {
                let action = doc.get_dict_in_dict(a, b"A").ok()?;
                match action.get(b"S").ok()?.as_name().ok()? {
                    b"URI" => {
                        return web_link(
                            std::str::from_utf8(action.get(b"URI").ok()?.as_str().ok()?).ok()?,
                        );
                    }
                    b"GoTo" => action.get(b"D").ok()?,
                    _ => return None,
                }
            };
            if let Some(k) = key(dest) {
                dest = named.get(k)?;
            }
            dest = doc.dereference(dest).ok()?.1;
            if let Ok(dict) = dest.as_dict() {
                dest = doc.dereference(dict.get(b"D").ok()?).ok()?.1;
            }
            let args = dest.as_array().ok()?;
            let page = *indices.get(&args.first()?.as_reference().ok()?)?;
            let [w, h] = self.pages[page].size;
            let number = |i: usize| args.get(i).and_then(|o| o.as_float().ok());
            let (x, y) = match args.get(1)?.as_name().ok()? {
                b"XYZ" => (number(2), number(3)),
                b"FitH" | b"FitBH" => (None, number(2)),
                b"FitR" => (number(2), number(5)),
                _ => (None, None),
            };
            Some(Target::Page(
                page,
                [
                    x.unwrap_or(w / 2.).clamp(0., w),
                    (h - y.unwrap_or(h)).clamp(0., h),
                ],
            ))
        };
        Some(
            pages
                .into_iter()
                .enumerate()
                .map(|(i, id)| {
                    let h = self.pages[i].size[1];
                    doc.get_page_annotations(id)
                        .unwrap_or_default()
                        .into_iter()
                        .filter_map(|a| {
                            if a.get(b"Subtype").ok()?.as_name().ok()? != b"Link" {
                                return None;
                            }
                            let [x, y, r, b] = doc
                                .dereference(a.get(b"Rect").ok()?)
                                .ok()?
                                .1
                                .as_array()
                                .ok()?
                                .as_slice()
                            else {
                                return None;
                            };
                            let (x, y, r, b) = (
                                x.as_float().ok()?,
                                y.as_float().ok()?,
                                r.as_float().ok()?,
                                b.as_float().ok()?,
                            );
                            Some(Link {
                                bounds: [x.min(r), h - y.max(b), x.max(r), h - y.min(b)],
                                target: target(a)?,
                            })
                        })
                        .collect()
                })
                .collect(),
        )
    }

    pub fn links(&self) -> &[Vec<Link>] {
        self.links
            .get_or_init(|| self.read_links().unwrap_or_default())
    }
}

#[test]
fn only_web_and_mail_links_are_external() {
    for url in [
        "https://example.org/page",
        "http://example.org",
        "mailto:me@example.org",
    ] {
        assert!(web_link(url).is_some());
    }
    for url in [
        "file:///private",
        "javascript:alert(1)",
        "data:text/plain,n",
        "https://a\nb",
        "custom:open",
    ] {
        assert!(web_link(url).is_none());
    }
}
