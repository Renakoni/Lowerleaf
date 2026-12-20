//! Private shipout records. A column is useful only if its complete sequence
//! of box heights and depths agrees with the SyncTeX rows on that page.
use super::Column;
use std::{collections::HashMap, fs, path::Path};

#[derive(Clone, Copy, Default, Debug)]
pub(in crate::typeset) struct Gap {
    pub space: i32,
    pub grow: i32,
    pub shrink: i32,
    pub cost: i32,
    pub prior: [i32; 3],
    pub consumed_depth: bool,
    pub display: bool,
}

#[cfg_attr(test, derive(Default))]
pub(in crate::typeset) struct Measure {
    pub max_depth: i32,
    pub top: i32,
    pub par_grow: i32,
    pub par_shrink: i32,
    pub club: i32,
    pub widow: i32,
    pub display_widow: i32,
    pub interline: i32,
    pub ragged: bool,
    pub forced: bool,
    pub next: Option<(i32, i32, Gap)>,
    pub rows: Vec<(i32, i32, Gap)>,
}

#[derive(Default)]
pub(in crate::typeset) struct Vertical(HashMap<(usize, i32, i32), Vec<Measure>>);

fn take<const N: usize>(data: &mut &[u8]) -> Option<[i32; N]> {
    let bytes = data.split_off(..N * 4)?;
    Some(std::array::from_fn(|i| {
        i32::from_le_bytes(bytes[4 * i..4 * i + 4].try_into().unwrap())
    }))
}

impl Vertical {
    pub fn read(pdf: &Path) -> Self {
        fs::read(pdf.with_file_name(".ll-vertical"))
            .ok()
            .and_then(|data| Self::decode(&data))
            .unwrap_or_default()
    }

    fn decode(mut data: &[u8]) -> Option<Self> {
        let mut records = Self::default();
        while !data.is_empty() {
            let [
                page,
                width,
                height,
                max_depth,
                top,
                par_grow,
                par_shrink,
                club,
                widow,
                display_widow,
                interline,
                mode,
                count,
            ] = take(&mut data)?;
            let mut row = || {
                let [h, d, space, grow, shrink, cost, a, b, c, flags] = take(&mut data)?;
                Some((
                    h,
                    d,
                    Gap {
                        space,
                        grow,
                        shrink,
                        cost,
                        prior: [a, b, c],
                        consumed_depth: flags & 1 != 0,
                        display: flags & 2 != 0,
                    },
                ))
            };
            let rows = (0..count).map(|_| row()).collect::<Option<Vec<_>>>()?;
            let next = if mode & 2 != 0 { Some(row()?) } else { None };
            records
                .0
                .entry((page as usize, width, height))
                .or_default()
                .push(Measure {
                    max_depth,
                    top,
                    par_grow,
                    par_shrink,
                    club,
                    widow,
                    display_widow,
                    interline,
                    ragged: mode & 1 != 0,
                    forced: mode & 4 != 0,
                    next,
                    rows,
                });
        }
        Some(records)
    }
    pub fn has(&self, page: usize, width: i32, height: i32) -> bool {
        self.0.contains_key(&(page + 1, width, height))
    }
    pub fn get(&self, page: usize, column: &Column) -> Option<&Measure> {
        self.0
            .get(&(page + 1, column.width, column.height))?
            .iter()
            .find(|record| {
                record.rows.len() == column.rows.len()
                    && record
                        .rows
                        .iter()
                        .zip(&column.rows)
                        .all(|(&(h, d, _), r)| (h, d) == (r.height, r.depth))
            })
    }
}
