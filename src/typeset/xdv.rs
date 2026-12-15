//! Recover the previous line origin in the XDV driver and in the PDF.
//! Captions may share a text object with other labels. Each Td rounds
//! separately, so converting just the sum back to sp loses information.
use std::path::Path;

#[derive(Clone, Copy)]
pub(super) struct Origin {
    pub sp: i64,
    pub milli: i64,
}

pub(super) fn to_sp(milli: i64) -> i64 {
    (milli * 205568 + 1562).div_euclid(3125)
}

fn milli(n: &lopdf::Object) -> Option<i64> {
    let f = f64::from(n.as_float().ok()?) * 1000.;
    (f.abs() < 1e7 && (f - f.round()).abs() < 0.16).then_some(f.round() as i64)
}

#[derive(Default)]
pub(super) struct Lines(Vec<([i64; 2], Origin)>);

impl Lines {
    pub fn previous(&self, glyph: [f32; 2]) -> Option<Origin> {
        let at = glyph.map(|f| (f * 1000.).round() as i64);
        let mut found = self.0.iter().filter(|(p, _)| *p == at);
        let first = found.next()?.1;
        found.next().is_none().then_some(first)
    }

    pub fn read(path: &Path, page: usize) -> Option<Self> {
        // As for word map reuse, avoid loading large files.
        if std::fs::metadata(path).ok()?.len() > 16 * 1024 * 1024 {
            return None;
        }
        let doc = lopdf::Document::load(path).ok()?;
        let id = doc.page_iter().nth(page)?;
        let ops = doc.get_and_decode_page_content(id).ok()?;
        let mut lines = Vec::new();
        let mut here = None;
        let mut y = 72_000;
        for op in ops.operations {
            match op.operator.as_str() {
                "BT" => {
                    here = Some(Origin {
                        sp: 0,
                        milli: 72_000,
                    });
                    y = 72_000;
                }
                "Td" if here.is_some() => {
                    let [dx, dy] = op.operands.as_slice() else {
                        return None;
                    };
                    let q = milli(dx)?;
                    y -= milli(dy)?;
                    let before = here?;
                    let x = before.milli + q;
                    lines.push(([x, y], before));
                    // On a half-way input the driver and PDF can round differently.
                    here = (!matches!(q.rem_euclid(3125), 1562 | 1563)).then_some(Origin {
                        sp: before.sp + to_sp(q),
                        milli: x,
                    });
                }
                "ET" | "Tm" | "T*" | "TD" | "'" | "\"" => here = None,
                _ => (),
            }
        }
        Some(Self(lines))
    }
}
