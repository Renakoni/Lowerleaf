//! Knuth–Plass on measured words. Keep the best path for each of TeX's
//! four fitness classes, including the actual glue ratio needed for paint.
use super::{Bank, Word};

#[derive(Clone, Copy, Default)]
pub(super) struct Step {
    cost: f32,
    previous: usize,
    pub from: usize,
    pub ratio: f32,
    pub scale: f32,
}

// TeX rounds the ratio before cubing it. A single point can change the
// fitness class, and therefore the cheapest path through the paragraph.
fn badness(amount: f32, glue: f32) -> i32 {
    if amount == 0. {
        return 0;
    }
    if glue <= 0. {
        return 10000;
    }
    let ratio = (297. * amount / glue) as i32;
    if ratio > 1290 {
        10000
    } else {
        (ratio.pow(3) + 131072) / 262144
    }
}

impl Bank {
    pub(super) fn lines(
        &self,
        words: &[Word],
        width: i32,
        indent: i32,
    ) -> Option<Vec<(usize, Step)>> {
        let [pre, tolerance, ..] = self.settings;
        // The initial pass may use interword glue but no automatic hyphens.
        [(false, pre), (true, tolerance)]
            .into_iter()
            .filter(|&(_, limit)| limit >= 0)
            .find_map(|(split, limit)| self.pass(words, width, indent, split, limit))
    }

    fn pass(
        &self,
        words: &[Word],
        width: i32,
        indent: i32,
        split: bool,
        threshold: i32,
    ) -> Option<Vec<(usize, Step)>> {
        let [_, _, adjacent, penalty, hyphen, _, double, final_hyphen] = self.settings;
        let [up, down, quantum] = self.expand.map(|v| v as f32);
        let dash = self.map.get("-")?.width as f32;
        let mut states = vec![[None; 4]; words.len() + 1];
        states[0][1] = Some(Step::default());
        let mut furthest = 0;
        for start in 0..words.len() {
            let prior = states[start];
            if prior.iter().all(Option::is_none) {
                continue;
            }
            let previous_hyphen = start > 0 && words[start - 1].hyphen;
            // The indentation box precedes the first glyph, preventing protrusion.
            let left = if start == 0 && indent > 0 {
                -indent as f32
            } else {
                words[start].edge[0]
            };
            let mut natural = 0.;
            let mut fragments = 0.;
            let (mut stretch, mut shrink, mut ink) = (0f32, 0f32, 0f32);
            for (i, w) in words.iter().enumerate().skip(start) {
                if i > start && !words[i - 1].hyphen {
                    let [space, a, b] = words[i - 1].glue(self.spaces);
                    natural += space;
                    stretch += a;
                    shrink += b;
                }
                natural += w.width as f32;
                if split {
                    fragments += w.fragment as f32;
                }
                if w.text {
                    ink += w.width as f32;
                }
                if w.penalty >= 10000 || w.hyphen && !split {
                    continue;
                }
                let (right, end) = if w.hyphen {
                    (self.edge.get(&'-').map_or(0., |p| p[1]), dash)
                } else {
                    (w.edge[1], 0.)
                };
                let adjust = (ink + end - left.max(0.) - right).max(0.);
                let delta = width as f32 + left + right - natural - end - fragments;
                let cap = if delta > 0. { up } else { down };
                let offer = adjust * cap / 1000.;
                let last = i + 1 == words.len();
                let overflow = delta < -shrink - offer;
                // On the final pass the last active path has to make progress.
                let forced = overflow && !w.hyphen && split && furthest == start;
                if overflow && !forced {
                    if w.hyphen {
                        continue;
                    }
                    break;
                }
                let slack = last && delta >= 0.;
                let residual = if slack {
                    0.
                } else if delta.abs() > offer {
                    delta.abs() - offer
                } else {
                    adjust * quantum / 2000.
                };
                let glue = if delta < 0. { shrink } else { stretch };
                let bad = badness(residual, glue);
                if bad > threshold && !forced {
                    continue;
                }
                let class = match bad {
                    0..=12 => 1,
                    _ if delta < 0. => 0,
                    13..=99 => 2,
                    _ => 3,
                };
                let delta = delta + fragments;
                let slack = last && delta >= 0.;
                let glue = if delta < 0. { shrink } else { stretch };
                let growth = if slack || adjust == 0. {
                    0.
                } else {
                    ((delta * 1000. / adjust / quantum).round() * quantum).clamp(-down, up) / 1000.
                };
                let ratio = if slack {
                    0.
                } else {
                    ((delta - adjust * growth) / glue.max(1.)).max(-1.)
                };

                let mut cost = ((bad + penalty) as f32).powi(2);
                cost += (w.penalty as f32) * (w.penalty as f32).abs();
                if w.hyphen {
                    cost += (hyphen as f32).powi(2);
                    if previous_hyphen {
                        cost += double as f32;
                    }
                } else if last && previous_hyphen {
                    cost += final_hyphen as f32;
                }
                furthest = furthest.max(i + 1);
                let slot = &mut states[i + 1][class];
                for (previous, step) in prior.iter().enumerate() {
                    let Some(step) = step else { continue };
                    let jump = if previous.abs_diff(class) > 1 {
                        adjacent
                    } else {
                        0
                    };
                    let total = step.cost + cost + jump as f32;
                    // TeX retains the later path on equal demerits.
                    if slot.is_none_or(|s| total <= s.cost) {
                        *slot = Some(Step {
                            from: start,
                            previous,
                            cost: total,
                            ratio,
                            scale: 1. + growth,
                        });
                    }
                }
            }
        }
        let mut i = words.len();
        let mut step = states[i]
            .iter()
            .flatten()
            .min_by(|a, b| a.cost.total_cmp(&b.cost))?;
        let mut breaks = Vec::new();
        while i > 0 {
            breaks.push((i, *step));
            i = step.from;
            step = states[i][step.previous].as_ref()?;
        }
        breaks.reverse();
        Some(breaks)
    }
}

#[test]
fn equal_demerits_prefer_the_later_break() {
    let mut bank = Bank {
        settings: [100, 200, 10000, 10, 50, 0, 10000, 5000],
        expand: [0, 0, 1],
        ..Bank::default()
    };
    bank.map.insert("-".into(), Word::default());
    let mut words = [50, 49, 2, 51].map(|width| Word {
        width,
        gap: Some([0., 10., 10.]),
        ..Word::default()
    });
    assert_eq!(bank.lines(&words, 100, 0).unwrap()[0].0, 3);
    words[2].penalty = 500;
    assert_eq!(bank.lines(&words, 100, 0).unwrap()[0].0, 2);
}

#[test]
fn a_penultimate_hyphen_changes_the_best_path() {
    let word = |width| Word {
        width,
        sf: 1000,
        ..Word::default()
    };
    let mut words = [39, 38, 10, 50, 28].map(word);
    words[2].hyphen = true;
    let mut bank = Bank {
        body: None,
        settings: [-1, 200, 10000, 10, 50, 0, 10000, 5000],
        spaces: [6, 20, 4, 0],
        expand: [0, 0, 1],
        ..Bank::default()
    };
    bank.map.insert("-".into(), word(1));
    let first = |bank: &Bank| bank.lines(&words, 100, 0).unwrap()[0].0;
    assert_eq!(first(&bank), 2);
    bank.settings[7] = 0;
    assert_eq!(first(&bank), 3);
    bank.settings[0] = 100;
    assert_eq!(first(&bank), 2);
}
