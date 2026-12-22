mod compiler;
mod edition;
mod engine;
pub mod live;
pub mod log;
pub mod mapping;
mod paint;
mod picture;
pub(crate) mod preview;
mod process;
#[cfg(windows)]
mod texlive;
pub(crate) mod typst;
mod worker;
mod xdv;

#[cfg(not(windows))]
use crate::platform::command as preview_command;
#[cfg(windows)]
pub(crate) use texlive::lookup;
#[cfg(windows)]
use texlive::preview_command;

pub use compiler::Compiler;
pub(crate) use compiler::{PageRaster, PageSpan, ReadPage};
#[cfg(windows)]
pub(crate) use edition::reader::PageReader;
pub use edition::{Edition, Hit, ReviewMark};
pub(crate) use edition::{caption, digits, han, links, standby};
pub use engine::engine;
pub(crate) use engine::{Selection, directive, project_selection};
pub(crate) use process::capture;
pub(crate) use worker::Repaint;
pub use worker::{Event, Worker};
