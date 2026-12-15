//! Read the TFM advances used by TeX and resolve the corresponding fonts.
use super::{Font, GlyphId, fs, ink::Face};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::Path,
    sync::Arc,
};

#[derive(Default)]
pub(super) struct Fonts {
    pub names: HashMap<i32, String>,
    pub faces: HashMap<String, Face>,
    // pdfTeX can reuse one PDF font number at several sizes. The same
    // character then has a different advance in scaled points.
    widths: HashMap<String, BTreeMap<i32, [f32; 256]>>,
    pub gbsn: String,
}

// Only the distributed, known font maps are used. The same PFB can have
// different text and math encodings, so cache it by the TFM name.
fn outline(name: &str) -> Option<(String, Option<&'static str>)> {
    let family = name.trim_end_matches(|c: char| c.is_ascii_digit());
    let (file, map) = match family {
        "cmr" | "cmbx" | "cmti" | "cmcsc" | "cmmi" | "cmsy" | "cmex" | "msbm" => (name, None),
        "ptmr8r" | "rtxptmr" | "t1xr" => ("utmr8a", Some("8r.enc")),
        "lmex" => (name, Some("lm-mathex.enc")),
        "lmmi" => (name, Some("lm-mathit.enc")),
        "lmsy" => (name, Some("lm-mathsy.enc")),
        "rm-lmr" | "rm-lmbx" | "rm-lmri" | "rm-lmcsc" => (&name[3..], Some("lm-rm.enc")),
        "ec-lmr" | "ec-lmbx" | "ec-lmri" | "ec-lmcsc" => (&name[3..], Some("lm-ec.enc")),
        "ecrm" | "ecbx" | "ecti" | "eccc" => {
            return Some((format!("sf{}.pfb", &name[2..]), Some("cm-super-t1.enc")));
        }
        "lmroman7-regular.otf"
        | "lmroman8-regular.otf"
        | "lmroman9-regular.otf"
        | "lmroman10-regular.otf"
        | "lmroman12-regular.otf"
        | "lmromancaps10-regular.otf"
        | "lmroman10-bold.otf"
        | "lmroman12-bold.otf"
        | "lmroman10-italic.otf"
        | "lmroman12-italic.otf"
        | "texgyrepagella-regular.otf"
        | "texgyrepagella-bold.otf"
        | "texgyrepagella-italic.otf"
        | "texgyrepagella-math.otf"
        | "latinmodern-math.otf"
        | "texgyretermes-regular.otf"
        | "texgyretermes-bold.otf"
        | "texgyretermes-italic.otf"
        | "times.ttf"
        | "timesbd.ttf"
        | "timesi.ttf"
        | "FandolSong-Regular.otf"
        | "simsun.ttc"
        | "FandolKai-Regular.otf"
        | "FandolSong-Bold.otf"
        | "simkai.ttf"
        | "simhei.ttf" => return Some((name.into(), None)),
        _ => return None,
    };
    Some((format!("{file}.pfb"), map))
}

fn scale(sp: &str) -> Option<i32> {
    Some((sp.parse::<f64>().ok()? * 10_000. / 65781.76).round() as i32)
}

impl Fonts {
    pub fn read(
        header: &[String],
        lookup: impl FnOnce(BTreeSet<&str>) -> Option<Vec<u8>>,
    ) -> Option<Self> {
        let mut fonts = Self::default();
        let mut current = None;
        for line in header {
            if let Some(info) = line.strip_prefix("LLTFM ") {
                let (n, name) = info.split_once(',')?;
                let (sp, name) = name.split_once(',')?;
                let tf = scale(sp)?;
                let name = name.split_whitespace().next()?;
                fonts.names.insert(n.parse().ok()?, name.into());
                current = Some(
                    fonts
                        .widths
                        .entry(name.into())
                        .or_default()
                        .entry(tf)
                        .or_insert([0.; 256]),
                );
            } else if let Some(row) = line.strip_prefix("LLW ") {
                let (id, width) = row.split_once(',')?;
                *current.as_deref_mut()?.get_mut(id.parse::<usize>().ok()?)? =
                    width.parse().ok()?;
            } else if let Some(info) = line.strip_prefix("LLFONT ")
                && let Some((id, name)) = info.split_once(' ')
                && outline(name).is_some()
            {
                fonts.names.insert(id.parse().ok()?, name.into());
            }
        }
        let fonts_used: BTreeMap<_, _> = fonts
            .names
            .values()
            .chain(fonts.widths.keys())
            .filter_map(|n| Some((n, outline(n)?)))
            .collect();
        let song = header.iter().any(|s| s == "LLSONG");
        let files = fonts_used
            .values()
            .flat_map(|(file, enc)| std::iter::once(file.as_str()).chain(*enc))
            .chain(
                header
                    .iter()
                    .any(|s| s == "LLGBSN")
                    .then_some("gbsnu4e.pfb"),
            )
            .chain(song.then_some("simsun.ttc"))
            .collect::<BTreeSet<_>>();
        if files.is_empty() {
            return Some(fonts);
        }
        let out = lookup(files)?;
        let mut paths = HashMap::new();
        for path in std::str::from_utf8(&out).ok()?.lines() {
            paths.insert(Path::new(path).file_name()?.to_str()?, path);
        }
        if song {
            let font = Face::open(fs::read(paths.get("simsun.ttc")?).ok()?, 0)?;
            fonts.faces.insert("simsun.ttc".into(), font);
        }
        if let Some(base) = paths.get("gbsnu4e.pfb") {
            // Prewarm one installed glyph per bank. Only CJKutf8 uses these
            // small Type 1 files. Otherwise each first keystroke loads a font.
            for bank in (0x4e..=0x9f).chain([0x20, 0x30, 0xff]) {
                let name = format!("gbsnu{bank:02x}");
                let path = Path::new(base).with_file_name(format!("{name}.pfb"));
                let Ok(bytes) = fs::read(path) else { continue };
                let face = super::super::type1::read(&bytes)?;
                let Some(c) = face
                    .encoding
                    .iter()
                    .enumerate()
                    .filter_map(|(i, v)| (v != ".notdef").then_some(i))
                    .filter_map(|i| char::from_u32(bank * 256 + i as u32))
                    .find(|&c| super::chinese(c))
                else {
                    continue;
                };
                fonts.gbsn.push(c);
                fonts.faces.insert(name, Face::Type1(Arc::new(face)));
            }
        }
        for (name, (file, encoding)) in fonts_used {
            let bytes = fs::read(paths.get(file.as_str())?).ok()?;
            let face = if file.ends_with(".pfb") {
                let mut font = super::super::type1::read(&bytes)?;
                if let Some(enc) = encoding {
                    let text = fs::read_to_string(paths.get(enc)?).ok()?;
                    let slots: Vec<_> = text
                        .lines()
                        .flat_map(|line| {
                            line.split('%')
                                .next()
                                .unwrap_or_default()
                                .split_whitespace()
                        })
                        .filter_map(|word| word.strip_prefix('/'))
                        .skip(1)
                        .map(str::to_owned)
                        .collect();
                    if slots.len() != 256 {
                        return None;
                    }
                    font.encoding = slots;
                }
                Face::Type1(Arc::new(font))
            } else {
                Face::open(bytes, 0)?
            };
            fonts.faces.insert(name.clone(), face);
        }
        Some(fonts)
    }

    // CJKutf8 uses the low byte as a Type 1 slot. CTEX's Unicode map
    // uses the same byte inside a TrueType bank. Trust only known faces.
    pub fn cjk(&mut self, info: &str) -> Option<()> {
        let mut fields = info.split(',');
        let id = fields.next()?.parse().ok()?;
        let tf = scale(fields.next()?)?;
        let name = fields.next()?.split_whitespace().next()?;
        let code = fields.next()?.parse::<u8>().ok()?;
        let width = fields.next()?.parse().ok()?;
        if let Some(bank) = name.strip_prefix("unisong")
            && !self.faces.contains_key(name)
        {
            if bank.len() != 2 {
                return None;
            }
            u8::from_str_radix(bank, 16).ok()?;
            self.faces
                .insert(name.into(), self.faces.get("simsun.ttc")?.clone());
        }
        self.faces.get(name)?;
        self.names.entry(id).or_insert_with(|| name.into());
        self.widths
            .entry(name.into())
            .or_default()
            .entry(tf)
            .or_insert([0.; 256])[usize::from(code)] = width;
        Some(())
    }

    pub fn classic(&self, name: &str, code: u8, size: f32) -> Option<(GlyphId, f32)> {
        // XDV still names the virtual font. Accept only direct, single
        // ASCII slots shared by T1 and its physical TeX Base 1 font.
        if name == "t1xr" && !code.is_ascii_alphanumeric() && !b".,:;!?()-".contains(&code) {
            return None;
        }
        let tables = self.widths.get(name)?;
        let tf = (size * 10_000.).round() as i32;
        let width = tables.get(&tf).or_else(|| tables.get(&0))?[usize::from(code)];
        let id = if let Some(bank) = name.strip_prefix("unisong") {
            let Face::OpenType(font, ..) = self.faces.get(name)? else {
                return None;
            };
            let ch = u32::from_str_radix(bank, 16).ok()? * 256 + u32::from(code);
            font.glyph_id(char::from_u32(ch)?)
        } else {
            GlyphId(u16::from(code))
        };
        (width > 0.).then_some((id, width))
    }
}
