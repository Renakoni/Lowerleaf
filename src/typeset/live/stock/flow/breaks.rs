//! Replay the vertical list across the visible columns. A break just before
//! a formula can be forbidden even if the preceding line fits on the page.
use super::{Block, Row, Sheet, Spacing};
use crate::typeset::edition::vertical::{Gap, Measure};

pub(super) fn gaps(
    columns: &[(usize, Sheet<'_>)],
    block: &Block<'_>,
    spacing: &Spacing,
    rows: &[Row],
    sources: &[Option<(usize, usize)>],
) -> Option<Vec<Gap>> {
    let first = &columns[0].1;
    let m = first.measure?;
    let mut gaps = Vec::with_capacity(rows.len() + 1);
    for (i, row) in rows.iter().enumerate() {
        let source = sources.get(i).copied().flatten();
        if let Some((n, 0)) = source
            && n > 0
            && let Some((h, d, gap)) = columns[n - 1].1.measure?.next
            && (h, d) == (row.height, row.depth)
        {
            gaps.push(gap);
        } else if let Some((n, j)) = source
            && (i == 0 || j != 0)
        {
            let mut gap = columns[n].1.measure?.rows[j].2;
            if i > 0 && sources[i - 1].is_none() && j > 0 {
                let old = columns[n].1.column.rows[j - 1];
                let before = rows[i - 1];
                gap.space += spacing.step(before.depth, row.height)
                    - before.depth
                    - (spacing.step(old.depth, row.height) - old.depth);
            }
            gaps.push(gap);
        } else if i == block.start && !block.incoming().is_empty() {
            let (h, _, mut gap) = m.rows[block.original];
            if i == 0 {
                gap.space += (m.top - row.height).max(0) - (m.top - h).max(0);
            } else {
                let d = rows[i - 1].depth;
                gap.space += spacing.step(d, row.height) - row.height - (spacing.step(d, h) - h);
            }
            gaps.push(gap);
        } else {
            let prev = rows.get(i.checked_sub(1)?)?;
            let mut gap = Gap {
                space: spacing.step(prev.depth, row.height) - prev.depth - row.height,
                ..Gap::default()
            };
            if row.end != prev.end {
                gap.space += spacing.par;
                gap.grow = m.par_grow;
                gap.shrink = m.par_shrink;
            } else {
                gap.cost = m.interline;
                if i < 2 || rows[i - 2].end != row.end {
                    gap.cost += m.club;
                }
                if rows.get(i + 1).is_none_or(|r| r.end != row.end) {
                    let display = sources
                        .get(i + 1)
                        .copied()
                        .flatten()
                        .and_then(|(n, j)| Some(columns[n].1.measure?.rows[j].2.display))
                        .unwrap_or(false);
                    gap.cost += if display { m.display_widow } else { m.widow };
                }
            }
            gaps.push(gap);
        }
    }
    // The next raster may still be in flight. We already know the
    // discarded glue and the penalty at the end of the visible material.
    let next = columns.last()?.1.measure?.next;
    gaps.push(match next {
        Some((_, _, gap)) if rows.len() == sources.len() => gap,
        _ => Gap {
            cost: -10000,
            ..Gap::default()
        },
    });
    Some(gaps)
}

// TeX's integer approximation to the cubic badness, widened before multiplying.
fn badness(amount: i64, available: i64) -> i32 {
    if amount == 0 {
        return 0;
    }
    if available <= 0 {
        return 10000;
    }
    let r = 297 * amount / available;
    if r > 1290 {
        return 10000;
    }
    ((r * r * r + 131072) / 262144) as i32
}

pub(super) fn compose(
    m: &Measure,
    top: i32,
    height: i32,
    rows: &[Row],
    gaps: &[Gap],
    first: bool,
) -> Option<Vec<i32>> {
    let mut points = Vec::new();
    let (mut y, mut grow, mut shrink) = (0i64, 0i64, 0i64);
    let mut depth = 0i32;
    let mut best = i32::MAX;
    let mut chosen = None;
    for i in 0..=rows.len() {
        let gap = if !first && i == 0 {
            Gap {
                space: (m.top - rows[0].height).max(0),
                ..Gap::default()
            }
        } else {
            gaps[i]
        };
        if i > 0 && gap.cost < 10000 {
            let [prior, plus, minus] = gap.prior;
            let used =
                y + i64::from(if gap.consumed_depth {
                    depth
                } else {
                    (depth - m.max_depth).max(0)
                }) + i64::from(prior);
            let diff = i64::from(height) - used;
            let available = if diff < 0 {
                shrink + i64::from(minus)
            } else {
                grow + i64::from(plus)
            };
            if diff < 0 && -diff > available {
                break;
            }
            let b = badness(diff.abs(), available);
            let cost = if gap.cost <= -10000 {
                gap.cost
            } else if b == 10000 {
                100000
            } else {
                b + gap.cost
            };
            if cost <= best {
                best = cost;
                let ratio = if available > 0 && (diff < 0 || !m.ragged) {
                    diff as f64 / available as f64
                } else {
                    0.
                };
                chosen = Some((i, ratio));
            }
            if gap.cost <= -10000 {
                break;
            }
        }
        let Some(row) = rows.get(i) else { break };
        y += i64::from(depth) + i64::from(gap.space) + i64::from(row.height);
        grow += i64::from(gap.grow);
        shrink += i64::from(gap.shrink);
        depth = row.depth;
        points.push((y, grow, shrink));
    }
    let (end, ratio) = chosen?;
    Some(
        points[..end]
            .iter()
            .map(|&(y, grow, shrink)| {
                let total = if ratio < 0. { shrink } else { grow };
                top + (y + (total as f64 * ratio).round() as i64) as i32
            })
            .collect(),
    )
}

#[test]
fn a_display_keeps_its_intro_when_the_pair_no_longer_fits() {
    let m = Measure {
        top: 80,
        max_depth: 20,
        ragged: true,
        ..Measure::default()
    };
    let rows = [Row {
        end: (1, 1),
        height: 60,
        depth: 20,
        y: 0,
    }; 4];
    let mut gaps = [Gap {
        space: 20,
        ..Gap::default()
    }; 5];
    gaps[2].cost = 10000;
    gaps[2].shrink = 30;
    gaps[4].cost = -10000;
    assert_eq!(compose(&m, 0, 249, &rows, &gaps, true).unwrap(), [80]);
    assert_eq!(
        compose(&m, 0, 250, &rows, &gaps, true).unwrap(),
        [80, 180, 250]
    );
    gaps[1].space = 99;
    assert_eq!(
        compose(&m, 0, 300, &rows[1..], &gaps[1..], false).unwrap(),
        [80, 180, 280]
    );
}

#[test]
fn an_unloaded_column_can_change_the_break_by_its_widow_penalty() {
    let m = Measure {
        top: 80,
        max_depth: 20,
        ragged: true,
        ..Measure::default()
    };
    let rows = [Row {
        end: (1, 1),
        height: 60,
        depth: 20,
        y: 0,
    }; 3];
    let mut gaps = [Gap {
        space: 20,
        ..Gap::default()
    }; 4];
    gaps[1].grow = 100;
    gaps[2].shrink = 20;
    gaps[3].cost = 200;
    assert_eq!(compose(&m, 0, 270, &rows, &gaps, true).unwrap(), [80, 180]);
    gaps[3].cost = 0;
    assert_eq!(
        compose(&m, 0, 270, &rows, &gaps, true).unwrap(),
        [80, 180, 270]
    );
}
