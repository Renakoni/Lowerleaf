use std::{path::PathBuf, sync::OnceLock};

pub(crate) fn free_space(path: &std::path::Path) -> Option<u64> {
    let stat = rustix::fs::statvfs(path).ok()?;
    stat.f_bavail.checked_mul(stat.f_frsize)
}

pub(crate) struct ChineseFont {
    pub file: PathBuf,
    pub index: u32,
    pub family: String,
}

pub(crate) fn chinese_font() -> Option<&'static ChineseFont> {
    static FONT: OnceLock<Option<ChineseFont>> = OnceLock::new();
    FONT.get_or_init(|| {
        // Fontconfig chooses the regional face inside a collection, including user fonts.
        let output = super::command("fc-match")
            .args([
                "-f",
                "%{file}\n%{index}\n%{family[0]}\n%{lang}",
                "sans-serif:lang=zh-cn",
            ])
            .output()
            .ok()?;
        let mut lines = std::str::from_utf8(&output.stdout).ok()?.lines();
        let font = ChineseFont {
            file: lines.next()?.into(),
            index: lines.next()?.parse().ok()?,
            family: lines.next()?.into(),
        };
        // With no Chinese fonts installed fc-match still returns a Latin face.
        lines
            .next()?
            .split('|')
            .any(|lang| lang == "zh-cn")
            .then_some(font)
    })
    .as_ref()
}
