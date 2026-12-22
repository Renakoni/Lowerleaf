use super::catalog::{self, Origin, Row};
use crate::{i18n::Text, project::templates::Entry};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::Path,
    process::Command,
    sync::{Arc, atomic::AtomicBool},
};
use typst_syntax::package::{PackageManifest, PackageSpec};

pub(super) enum Outcome {
    Opened,
    #[cfg(windows)]
    SignIn,
}

pub(super) fn pending(key: &str) -> Result<std::path::PathBuf> {
    Ok(catalog::cache()?.join(format!("{key}.pending")))
}

fn launch(entry: &Entry, origin: Option<String>, universe: bool) -> Result<Outcome> {
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.arg("--template").arg(&entry.key);
    if universe {
        cmd.arg("--init");
    } else if let Some(id) = origin {
        cmd.arg(id);
    }
    cmd.spawn().context(Text::NewWindowFailed.get())?;
    Ok(Outcome::Opened)
}

fn universe(entry: &mut Entry, spec: &PackageSpec, cover: &Path, stop: &AtomicBool) -> Result<()> {
    // Match typst init: use the manifest's template directory, not the
    // package library or an assumed main.typ.
    let package = crate::typeset::typst::package(spec, stop)
        .context(Text::TemplateFailed.get())?
        .canonicalize()?;
    let manifest: PackageManifest =
        toml::from_str(&fs::read_to_string(package.join("typst.toml"))?)?;
    manifest
        .validate(spec)
        .map_err(|err| anyhow::anyhow!("{err}"))?;
    let template = manifest.template.context(Text::NoManuscript.get())?;
    let root = package.join(template.path.as_str()).canonicalize()?;
    ensure!(
        root.starts_with(&package) && root.is_dir(),
        Text::InvalidProjectName.get()
    );
    let main = root.join(template.entrypoint.as_str()).canonicalize()?;
    entry.main = main.strip_prefix(&root)?.to_owned();
    ensure!(
        crate::project::is_typst(&entry.main),
        Text::NoManuscript.get()
    );
    entry.save(&root, Some(cover), None)
}

pub(super) fn run(
    mut row: Row,
    stop: Arc<AtomicBool>,
    #[cfg(windows)] progress: Arc<std::sync::atomic::AtomicU64>,
) -> Result<Outcome> {
    let entry = &mut row.entry;
    if matches!(row.origin, Origin::Local) {
        ensure!(entry.stored(), Text::NoManuscript.get());
        return launch(entry, None, false);
    }

    // Other Lowerleaf windows can be looking at the same online template.
    let base = pending(&entry.key)?;
    let lock = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(base.with_extension("lock"))?;
    lock.try_lock().context(Text::TemplateInUse.get())?;
    if entry.stored() {
        return launch(entry, None, false);
    }

    let cover = catalog::cover(entry)?;
    match row.origin {
        Origin::Local => unreachable!(),
        Origin::Universe(spec) => {
            universe(entry, &spec, &cover, &stop)?;
            ensure!(
                !stop.load(std::sync::atomic::Ordering::Relaxed),
                Text::Cancel.get()
            );
            launch(entry, None, true)
        }
        #[cfg(windows)]
        Origin::Overleaf { path, .. } => {
            use crate::platform::windows::overleaf::{Session, templates::Created};
            let mut session = Session::new(stop.clone());
            // An interrupted transfer can resume without another cloud copy.
            let pending = base;
            let project: Created = if pending.try_exists()? {
                serde_json::from_slice(&fs::read(&pending)?)?
            } else {
                let Some(project) = session.create_template(&path)? else {
                    return Ok(Outcome::SignIn);
                };
                fs::write(&pending, serde_json::to_vec(&project)?)?;
                project
            };
            let folder = tempfile::tempdir()?;
            let Some(zip) = session
                .download(&project.id, &folder, |received, _| {
                    progress.store(received, std::sync::atomic::Ordering::Relaxed);
                })
                .context(Text::TemplateRetryDownload.get())?
            else {
                return Ok(Outcome::SignIn);
            };
            progress.store(0, std::sync::atomic::Ordering::Relaxed);
            ensure!(
                !stop.load(std::sync::atomic::Ordering::Relaxed),
                Text::TemplateRetryDownload.get()
            );
            entry
                .save_overleaf(&zip, &project.main, &project.engine, &cover)
                .context(Text::TemplateRetryDownload.get())?;
            let _ = fs::remove_file(pending);
            launch(entry, Some(project.id), false)
        }
    }
}
