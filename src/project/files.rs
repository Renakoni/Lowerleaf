//! Files shown by the project browser need not enter TeX's working directory.
use super::Inputs;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Source,
    Pdf,
    Eps,
    Svg,
    Raster,
    Artwork,
    Font,
    Plugin,
    Text,
    Other,
}

impl Kind {
    pub fn in_project(path: &Path, main: &Path) -> Self {
        if (super::is_typst(main) || main.as_os_str().is_empty()) && !hidden(path) {
            match path
                .extension()
                .and_then(|x| x.to_str())
                .unwrap_or("")
                .to_ascii_lowercase()
                .as_str()
            {
                "toml" | "yaml" | "yml" | "csl" | "xml" | "tsv" => return Self::Source,
                "wasm" => return Self::Plugin,
                _ => {}
            }
        }
        Self::of(path)
    }

    pub fn of(path: &Path) -> Self {
        let ext = path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        match ext.as_str() {
            "json" | "typ" if !hidden(path) => Self::Source,
            "tex" | "ltx" | "eps_tex" | "pdf_tex" | "bib" | "bst" | "cls" | "sty" | "clo"
            | "cfg" | "def" | "fd" | "ldf" | "bbx" | "cbx" | "lbx" | "lua" | "dtx" | "ins"
            | "csv" | "dat" | "tikz" | "pgf" | "txt" | "bbl" | "md" | "ist" | "glsdefs" | "asy" => {
                Self::Source
            }
            "pdf" => Self::Pdf,
            "eps" => Self::Eps,
            "svg" => Self::Svg,
            "png" | "jpg" | "jpeg" | "webp" | "gif" => Self::Raster,
            "tif" | "tiff" | "bmp" | "ico" if !hidden(path) => Self::Artwork,
            "otf" | "ttf" | "ttc" | "tfm" | "pfb" | "map" => Self::Font,
            "yaml" | "yml" | "toml" | "xml" | "tsv" | "py" | "r" | "m" | "jl" | "log" => Self::Text,
            _ => Self::Other,
        }
    }

    pub fn is_input(self) -> bool {
        matches!(
            self,
            Self::Pdf | Self::Eps | Self::Svg | Self::Raster | Self::Font | Self::Plugin
        )
    }
}

pub(crate) fn read_source(path: &Path) -> io::Result<String> {
    let text = fs::read_to_string(path)?;
    if !super::is_tex(path) && text.contains('\0') {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "二进制文件"));
    }
    Ok(text)
}

fn hidden(path: &Path) -> bool {
    path.components()
        .any(|c| c.as_os_str().to_string_lossy().starts_with('.'))
}

pub(super) fn is_output(path: &Path, output: &Path) -> bool {
    path == output || cfg!(windows) && path.as_os_str().eq_ignore_ascii_case(output.as_os_str())
}

// Windows reserves device names even when followed by a file extension.
pub(crate) fn valid_name(name: &str) -> bool {
    if name.is_empty()
        || name.ends_with(['.', ' '])
        || name.contains([':', '*', '?', '"', '<', '>', '|'])
        || name.chars().any(|c| c < ' ')
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap()
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return false;
    }
    !matches!(
        stem.strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT")),
        Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
    )
}

#[test]
fn project_names_distinguish_device_numbers_from_letters() {
    for name in ["comp.tex", "LPTA", "comp", "COM10.csv", "章节.typ"] {
        assert!(valid_name(name), "{name}");
    }
    for name in [
        "con.txt",
        "prn .txt",
        "COM2.tex",
        "lpt³.tex",
        "name.",
        "a:b",
    ] {
        assert!(!valid_name(name), "{name}");
    }
}

// Use the same directories as the compiler. Never follow links or include hidden
// configuration, build intermediates or the main document's generated PDF.
pub(crate) fn extra(root: &Path, main: &Path, inputs: &Inputs) -> io::Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    let output = main.with_extension("pdf");
    for dir in std::iter::once(Path::new("")).chain(inputs.dirs.iter().map(PathBuf::as_path)) {
        if hidden(dir) {
            continue;
        }
        let folder = root.join(dir);
        if !folder.symlink_metadata()?.is_dir() {
            continue;
        }
        for item in fs::read_dir(folder)? {
            let item = item?;
            let name = item.file_name();
            let path = dir.join(&name);
            if name.to_string_lossy().starts_with('.')
                || is_output(&path, &output)
                || inputs.texts.contains_key(&path)
                || inputs.has_asset(&path)
                || !item.file_type()?.is_file()
            {
                continue;
            }
            let extension = path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            if matches!(
                extension,
                "aux" | "out" | "fls" | "toc" | "blg" | "synctex" | "tmp"
            ) || extension.starts_with("fdb_")
                || name.to_string_lossy().ends_with(".synctex.gz")
            {
                continue;
            }
            paths.push(path);
        }
    }
    paths.sort();
    Ok(paths)
}
