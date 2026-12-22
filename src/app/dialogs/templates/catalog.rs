use crate::{i18n::Text, platform, project::templates::Entry};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tempfile::NamedTempFile;
use typst_syntax::package::{PackageSpec, PackageVersion, VersionBound};

#[derive(Clone)]
pub(super) enum Origin {
    Local,
    #[cfg(windows)]
    Overleaf {
        path: String,
        preview: Option<String>,
    },
    Universe(PackageSpec),
}

#[derive(Clone)]
pub(super) struct Row {
    pub entry: Entry,
    pub origin: Origin,
    pub categories: Vec<String>,
    pub search: String,
}

impl Row {
    pub fn new(entry: Entry, origin: Origin) -> Self {
        let search =
            format!("{} {} {}", entry.title, entry.author, entry.description).to_lowercase();
        Self {
            entry,
            origin,
            categories: Vec::new(),
            search,
        }
    }
}

pub(super) struct Page {
    pub rows: Vec<Row>,
    pub next: bool,
}

pub(super) fn cache() -> Result<PathBuf> {
    let path = platform::cache_dir()
        .context(Text::SettingsFolderMissing.get())?
        .join("TemplateCache");
    fs::create_dir_all(&path)?;
    Ok(path)
}

pub(super) fn cover(entry: &Entry) -> Result<PathBuf> {
    Ok(cache()?.join(format!("{}.png", entry.key)))
}

// Public catalog and preview requests have no access to the sign-in profile.
pub(super) fn fetch(url: &str, limit: u32, stop: &AtomicBool) -> Result<NamedTempFile> {
    use std::{io::Write, process::Stdio};
    ensure!(!stop.load(Ordering::Relaxed), Text::Cancel.get());
    let file = NamedTempFile::new_in(cache()?)?;
    let mut child = platform::curl()
        .context(Text::TemplateFailed.get())?
        .args([
            "--disable",
            "--silent",
            "--fail",
            "--location",
            "--globoff",
            "--proto",
            "=https",
            "--compressed",
            "--connect-timeout",
            "12",
            "--max-time",
            "50",
            "--user-agent",
            "Lowerleaf",
            "--max-filesize",
        ])
        .arg(limit.to_string())
        .args(["--config", "-"])
        .stdin(Stdio::piped())
        .stdout(file.as_file().try_clone()?)
        .spawn()?;
    // Gallery thumbnails can carry a temporary query string. Keep it off
    // the command line and out of the on-disk template metadata.
    writeln!(
        child.stdin.take().unwrap(),
        "url = {}",
        serde_json::to_string(url)?
    )?;
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(
                status.success() && file.as_file().metadata()?.len() <= u64::from(limit),
                Text::TemplateFailed.get()
            );
            return Ok(file);
        }
        if stop.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!(Text::Cancel.get());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(windows)]
pub(super) fn overleaf(
    tag: &str,
    query: &str,
    page: u32,
    stop: std::sync::Arc<AtomicBool>,
) -> Result<Page> {
    use crate::platform::windows::overleaf::Session;
    let result = Session::new(stop).templates(tag, query, page)?;
    let rows = result
        .rows
        .into_iter()
        .map(|hit| {
            let key = format!(
                "overleaf-{}",
                hit.path.rsplit('/').next().unwrap_or_default()
            );
            Row::new(
                Entry {
                    key,
                    title: hit.title,
                    author: hit.author,
                    description: hit.description,
                    ..Default::default()
                },
                Origin::Overleaf {
                    path: hit.path,
                    preview: hit.preview,
                },
            )
        })
        .collect();
    Ok(Page {
        rows,
        next: result.next,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Package {
    name: String,
    version: String,
    compiler: Option<VersionBound>,
    description: String,
    authors: Vec<String>,
    #[serde(default)]
    categories: Vec<String>,
    #[serde(default)]
    keywords: Vec<String>,
    #[serde(default)]
    updated_at: u64,
    template: Option<serde::de::IgnoredAny>,
}

fn parse_index(bytes: &[u8]) -> Result<Page> {
    let index: Vec<serde_json::Value> = serde_json::from_slice(bytes)?;
    let mut latest = BTreeMap::new();
    let compiler = PackageVersion::compiler();
    for value in index {
        if value.get("template").is_none() {
            continue;
        }
        let Ok(package) = serde_json::from_value::<Package>(value) else {
            continue;
        };
        if package.template.is_none() || package.compiler.is_some_and(|v| !compiler.matches_ge(&v))
        {
            continue;
        }
        let Ok(spec) =
            format!("@preview/{}:{}", package.name, package.version).parse::<PackageSpec>()
        else {
            continue;
        };
        if latest
            .get(&package.name)
            .is_some_and(|(old, _): &(PackageSpec, Package)| old.version >= spec.version)
        {
            continue;
        }
        latest.insert(package.name.clone(), (spec, package));
    }
    ensure!(!latest.is_empty(), Text::TemplateFailed.get());
    let mut packages: Vec<_> = latest.into_values().collect();
    packages.sort_by_key(|(_, p)| std::cmp::Reverse(p.updated_at));
    let rows = packages
        .into_iter()
        .map(|(spec, p)| {
            let author = p
                .authors
                .iter()
                .map(|s| s.split('<').next().unwrap_or_default().trim())
                .collect::<Vec<_>>()
                .join(", ");
            let mut row = Row::new(
                Entry {
                    key: format!("typst-{}-{}", spec.name, spec.version),
                    title: p.name,
                    author,
                    description: p.description,
                    ..Default::default()
                },
                Origin::Universe(spec),
            );
            row.categories = p.categories;
            row.search.push(' ');
            row.search.push_str(&p.keywords.join(" ").to_lowercase());
            row
        })
        .collect();
    Ok(Page { rows, next: false })
}

pub(super) fn universe(refresh: bool, stop: &AtomicBool) -> Result<Page> {
    let index = cache()?.join("universe.json");
    if !refresh
        && fs::metadata(&index)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|d| d < Duration::from_secs(86400))
        && let Ok(data) = fs::read(&index)
        && let Ok(page) = parse_index(&data)
    {
        return Ok(page);
    }
    let tmp = fetch(
        "https://packages.typst.org/preview/index.json",
        16 << 20,
        stop,
    )?;
    let page = parse_index(&fs::read(tmp.path())?)?;
    let _ = tmp.persist(index);
    Ok(page)
}
