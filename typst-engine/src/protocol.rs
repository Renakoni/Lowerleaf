//! One JSON header per message. A successful build or raster is followed by
//! exactly the declared number of binary bytes. Both programs use this module.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize)]
pub enum Input {
    Asset,
    Text(String),
    Unchanged,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct View {
    pub index: usize,
    pub edge: usize,
    pub base: Option<u64>,
}

#[derive(Serialize, Deserialize)]
pub enum Request {
    Build {
        files: Vec<(PathBuf, Input)>,
        download: bool,
        preview: Option<View>,
    },
    Finish,
    Page {
        index: usize,
        edge: usize,
        active: bool,
        cached_pdf: Option<PathBuf>,
    },
    Locate {
        file: PathBuf,
        byte: usize,
    },
    Hit {
        index: usize,
        point: [f32; 2],
    },
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Diagnostic {
    pub error: bool,
    pub message: String,
    pub location: Option<(PathBuf, usize)>,
}

#[derive(Serialize, Deserialize, Debug)]
pub enum Reply {
    Layout {
        frame: Option<u64>,
        sizes: Vec<[f32; 2]>,
        #[serde(default)]
        words: Option<usize>,
        sources: Vec<PathBuf>,
        diagnostics: Vec<Diagnostic>,
        missing_package: bool,
        bytes: usize,
    },
    Preview {
        id: u64,
        pos: Option<[usize; 2]>,
        width: usize,
        height: usize,
    },
    Pixels {
        frame: Option<u64>,
        width: usize,
        height: usize,
    },
    Source {
        file: PathBuf,
        byte: usize,
    },
    Position {
        index: usize,
        point: [f32; 2],
    },
    Error(String),
}
