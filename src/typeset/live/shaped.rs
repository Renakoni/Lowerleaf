use super::{Box2, Frame};

// One mask, up to two disjoint erasures, all on the same page grid.
// The gap is relative to the page and lies outside the verified text.
// Do not accept a mask if even one partially inked pixel enters the gap.
impl Frame {
    pub fn regions(&self, area: Box2) -> impl Iterator<Item = Box2> {
        let parts = if let Some([left, right, cut]) = self.band {
            let [l, t, r, b] = area;
            [
                [l.max(left), t, r.min(right), b.min(cut)],
                [l, t.max(cut), r, b],
            ]
        } else {
            [area, [0.; 4]]
        };
        parts.into_iter().filter(|a| a[0] < a[2] && a[1] < a[3])
    }

    pub(super) fn avoid(&mut self, [a, b, y]: [f32; 3], density: f32) -> bool {
        let x0 = ((a - 1.) * density).ceil();
        let x1 = ((b + 1.) * density).floor();
        let cut = (y * density).round();
        let [x, top, _, _] = self.new.map(|v| (v * density).round());
        for (j, row) in self
            .image
            .pixels
            .chunks_exact(self.image.width())
            .enumerate()
        {
            if top + j as f32 >= cut {
                break;
            }
            for (i, pixel) in row.iter().enumerate() {
                if pixel.a() > 0 && !(x0..x1).contains(&(x + i as f32)) {
                    return false;
                }
            }
        }
        self.band = Some([x0, x1, cut].map(|x| x / density));
        true
    }
}
