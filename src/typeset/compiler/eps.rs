//! User-selected EPS files are converted in the compiler's private copy.
use super::*;
use crate::typeset::process::check_progress;
use std::io;

impl Compiler {
    pub(in crate::typeset) fn prepare_eps(
        &mut self,
        root: &Path,
        inputs: &Inputs,
        request: Option<(Vec<PathBuf>, Arc<Inputs>)>,
        stop: &AtomicBool,
        current: &(impl Fn() -> bool + Sync),
        progress: impl Fn(Option<(usize, usize)>),
    ) -> Result<()> {
        // Keep unrelated approvals when adding a source file or editing
        // the bibliography. A real companion in the project always wins.
        for i in (0..self.generated.len()).rev() {
            let (source, path, _) = &self.generated[i];
            let output = path.strip_prefix(&self.mirror)?;
            if self
                .previous
                .as_ref()
                .is_some_and(|old| inputs.same_asset(old, source))
                && !inputs
                    .paths()
                    .any(|p| p.as_os_str().eq_ignore_ascii_case(output.as_os_str()))
            {
                continue;
            }
            self.state = Output::Unchecked;
            if path.try_exists()? {
                ensure!(
                    path.parent()
                        .context("缺少插图目录")?
                        .canonicalize()?
                        .starts_with(&self.mirror),
                    "无效的插图目录"
                );
                fs::remove_file(path)?;
            }
            self.generated.swap_remove(i);
        }
        let Some((sources, snapshot)) = request else {
            return Ok(());
        };
        ensure!(
            self.previous.as_deref() == Some(inputs) && snapshot.as_ref() == inputs,
            "工程已更新，请重新检查插图"
        );
        let sources: Vec<_> = sources
            .into_iter()
            .filter(|s| !self.generated.iter().any(|(p, _, _)| p == s))
            .collect();
        // Each conversion starts an independent Ghostscript process.
        // Grow batches sublinearly even on machines with many cores.
        let width = (sources.len().saturating_sub(1).isqrt() + 1)
            .min(crate::platform::background_parallelism());
        let mut converted = Vec::new();
        for chunk in sources.chunks(width) {
            ensure!(
                current() && !stop.load(std::sync::atomic::Ordering::Relaxed),
                "工程已更新"
            );
            if sources.len() > 1 {
                progress(Some((converted.len(), sources.len())));
            }
            let run = |source: &Path| {
                self.convert_eps(root, inputs, source, stop, current)
                    .with_context(|| format!("无法转换 {}", source.display()))
            };
            if chunk.len() == 1 {
                converted.push(run(&chunk[0])?);
            } else {
                std::thread::scope(|scope| -> Result<()> {
                    let handles: Vec<_> = chunk
                        .iter()
                        .map(|source| scope.spawn(move || run(source)))
                        .collect();
                    for handle in handles {
                        converted.push(
                            handle
                                .join()
                                .map_err(|_| anyhow::anyhow!("插图转换中断"))??,
                        );
                    }
                    Ok(())
                })?;
            }
        }
        // No output goes into the mirror until every selected conversion succeeds.
        for (source, dest, tmp) in converted {
            ensure!(
                current()
                    && !stop.load(std::sync::atomic::Ordering::Relaxed)
                    && inputs.asset_current(&source, root)?,
                "插图已更新"
            );
            let mut pdf = fs::File::open(tmp.path().join("figure.pdf"))?;
            let parent = dest.parent().context("缺少插图目录")?.canonicalize()?;
            ensure!(parent.starts_with(&self.mirror), "无效的插图目录");
            let mut output = tempfile::NamedTempFile::new_in(&parent)?;
            io::copy(&mut pdf, &mut output)?;
            output.persist_noclobber(&dest)?;
            self.generated.push((source, dest, Arc::new(tmp)));
            self.state = Output::Unchecked;
        }
        if sources.len() > 1 {
            progress(None);
        }
        Ok(())
    }

    fn convert_eps(
        &self,
        root: &Path,
        inputs: &Inputs,
        source: &Path,
        stop: &AtomicBool,
        current: &impl Fn() -> bool,
    ) -> Result<(PathBuf, PathBuf, TempDir)> {
        ensure!(
            inputs.has_asset(source)
                && source
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("eps")),
            "找不到 EPS 插图"
        );
        // Resolve paths from the input inventory, never pass text from a
        // compiler diagnostic, project path or figure name to a command.
        let origin = root.join(source).canonicalize()?;
        ensure!(
            origin.starts_with(root) && origin.is_file(),
            "插图不在当前工程内"
        );
        let copied = self.mirror.join(source);
        let parent = copied.parent().context("缺少插图目录")?.canonicalize()?;
        ensure!(parent.starts_with(&self.mirror), "无效的插图目录");
        let mut name = source.file_stem().context("缺少文件名")?.to_os_string();
        name.push("-eps-converted-to.pdf");
        let dest = parent.join(name);
        ensure!(!dest.try_exists()?, "已有同名文件，请检查插图");
        let tmp = tempdir()?;
        let size = fs::copy(origin, tmp.path().join("figure.eps"))?;
        ensure!(
            Some(size) == inputs.asset_size(source) && inputs.asset_current(source, root)?,
            "插图已更新"
        );
        Self::render_eps(&tmp, stop, current)?;
        Ok((source.to_owned(), dest, tmp))
    }

    pub(crate) fn render_eps(
        tmp: &TempDir,
        stop: &AtomicBool,
        current: &impl Fn() -> bool,
    ) -> Result<()> {
        let mut cmd = command("epstopdf");
        cmd.current_dir(tmp.path()).env_remove("GS_OPTIONS").args([
            "--restricted",
            "--outfile=figure.pdf",
            "figure.eps",
        ]);
        check_progress(cmd, stop, 45, None, current)
            .context("EPS 转换失败，请检查 epstopdf 与 Ghostscript")?;
        ensure!(
            fs::metadata(tmp.path().join("figure.pdf"))?.len() > 0,
            "没有生成 PDF 插图"
        );
        Ok(())
    }
}
