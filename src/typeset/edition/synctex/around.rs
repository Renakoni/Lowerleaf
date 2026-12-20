use super::{Edition, LineContext, Path};

// One wrapfigure immediately followed by a literal paragraph.
// Keep the picture outside both text rectangles even when their union covers it.
pub(in crate::typeset) struct Wrap {
    pub context: LineContext,
    pub count: usize,
    pub command: String,
    pub band: [f32; 3],
}

impl Edition {
    pub(in crate::typeset) fn around(&self, file: &Path, start: usize, end: usize) -> Option<Wrap> {
        let prefix = if start == 0 {
            if file.parent()? != Path::new("") || self.inputs.texts.len() != 2 {
                return None;
            }
            let name = file.file_stem()?.to_str()?;
            let call = format!("\\input{{{name}}}");
            let mut parents = self.inputs.texts.values().filter(|s| s.contains(&call));
            let (prefix, rest) = parents.next()?.split_once(&call)?;
            if parents.next().is_some() || rest.contains(&call) {
                return None;
            }
            prefix
        } else {
            self.inputs.texts.get(file)?.get(..start)?
        };
        if !prefix.trim_end().ends_with(r"\end{wrapfigure}")
            || !(prefix.contains(r"\usepackage{wrapfig}")
                || prefix.contains(r"\usepackage{wrapfig,")
                || prefix.contains(",wrapfig}"))
            || prefix.contains(r"\tolerance")
            || prefix.contains(r"\parshape")
            || prefix.contains(r"\emergencystretch")
            || prefix.matches(r"\begin{wrapfigure}").count() != 1
        {
            return None;
        }
        let (_, spec) = prefix.rsplit_once(r"\begin{wrapfigure}")?;
        let boxes = self.sync.boxes.get(&1)?;
        let lines: Vec<_> = boxes
            .iter()
            .filter(|b| {
                b.line == end
                    && b.height > 0
                    && b.width > 0
                    && self
                        .sync
                        .aliases
                        .get(&b.tag)
                        .is_some_and(|(_, p)| p == file)
            })
            .collect();
        let first = *lines.first()?;
        // wrapfig derives the number of narrow lines from the actual box
        // height when the optional count is absent. Read it at shipout.
        let n = lines.iter().position(|l| l.width != first.width)?;
        if !(1..=48).contains(&n) {
            return None;
        }
        let side = match spec.trim_start().strip_prefix('[') {
            Some(s) => {
                let (rows, side) = s.split_once(']')?;
                if rows.parse::<usize>().ok()? != n {
                    return None;
                }
                side.trim_start()
            }
            None => spec.trim_start(),
        };
        let normal = *lines.get(n)?;
        let last = *lines.last()?;
        let gap = normal.width.checked_sub(first.width)?;
        let offset = if side.starts_with("{l}") {
            gap
        } else if side.starts_with("{r}") {
            0
        } else {
            return None;
        };
        if lines.len() < n + 2
            || gap <= 0
            || first.raw != normal.raw.checked_add(offset)?
            || lines
                .windows(2)
                .any(|p| p[1].y <= p[0].y || p[1].indent != 0)
            || lines.iter().enumerate().any(|(i, l)| {
                let base = if i < n { first } else { normal };
                (base.raw, base.width) != (l.raw, l.width)
            })
        {
            return None;
        }
        let top = lines[n - 1].y + lines[n - 1].depth;
        let bottom = normal.y - normal.height;
        if bottom <= top {
            return None;
        }
        let mut context = LineContext::between(boxes, first, last);
        context.width = normal.width;
        let mut command = format!("\\tolerance=9999\\relax\\parshape={} ", n + 1);
        command.push_str(&format!("{}sp {}sp ", offset, first.width).repeat(n));
        command.push_str(&format!("0sp {}sp\\relax ", normal.width));
        let band = [
            first.x,
            first.x + first.width as f32,
            (top + bottom) as f32 * 0.5,
        ]
        .map(|x| x / 65781.76);
        Some(Wrap {
            context,
            count: lines.len(),
            command,
            band,
        })
    }
}
