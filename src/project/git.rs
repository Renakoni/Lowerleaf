use crate::platform::command;
use anyhow::{Context, Result, ensure};
use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
};

fn git(root: &Path, args: &[&OsStr]) -> Result<String> {
    let out = command("git")
        .arg("--no-pager")
        .arg("--literal-pathspecs")
        .args(args)
        .current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "Never")
        .env("GIT_HTTP_LOW_SPEED_LIMIT", "1")
        .env("GIT_HTTP_LOW_SPEED_TIME", "45")
        .output()
        .context("无法启动 Git，请检查 PATH")?;
    ensure!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(if out.stderr.is_empty() {
            &out.stdout
        } else {
            &out.stderr
        })
        .trim()
    );
    String::from_utf8(out.stdout).context("Git 输出不是 UTF-8")
}
pub fn remote_url(value: &str) -> Result<String> {
    let url = value.trim();
    let authority = url
        .strip_prefix("https://")
        .and_then(|v| v.split_once('/'))
        .filter(|(_, p)| !p.is_empty())
        .map(|(host, _)| host)
        .context("请输入完整的 HTTPS Git 仓库地址")?;
    let host = authority.strip_prefix("git@").unwrap_or(authority);
    ensure!(
        !host.is_empty()
            && !host.contains('@')
            && !url.contains(['?', '#', '\\'])
            && !url.chars().any(char::is_whitespace),
        "请输入仓库地址，访问令牌由系统 Git 凭据管理器保存"
    );
    Ok(url.into())
}
fn repository(root: &Path) -> Result<bool> {
    if !root.join(".git").exists() {
        return Ok(false);
    }
    let top = git(root, &["rev-parse".as_ref(), "--show-toplevel".as_ref()])?;
    Ok(Path::new(top.trim()).canonicalize()? == root)
}
pub struct Revision {
    pub hash: String,
    pub date: String,
    pub title: String,
}
#[derive(Default)]
pub struct History {
    pub repo: bool,
    pub branch: String,
    pub remote: bool,
    pub commits: Vec<Revision>,
}
pub fn history(root: &Path, file: &Path, limit: u16) -> Result<History> {
    if !repository(root)? {
        return Ok(History::default());
    }
    let branch = git(
        root,
        &[
            "rev-parse".as_ref(),
            "--abbrev-ref".as_ref(),
            "HEAD".as_ref(),
        ],
    )
    .or_else(|_| {
        git(
            root,
            &["symbolic-ref".as_ref(), "--short".as_ref(), "HEAD".as_ref()],
        )
    })?;
    let remote = !git(root, &["remote".as_ref()])?.trim().is_empty();
    let commits = if git(
        root,
        &["rev-parse".as_ref(), "--verify".as_ref(), "HEAD".as_ref()],
    )
    .is_ok()
    {
        git(
            root,
            &[
                "log".as_ref(),
                format!("-{limit}").as_ref(),
                "--format=%H%x09%as%x09%s".as_ref(),
                "--".as_ref(),
                file.as_os_str(),
            ],
        )?
        .lines()
        .filter_map(|l| {
            let mut fields = l.splitn(3, '\t');
            Some(Revision {
                hash: fields.next()?.into(),
                date: fields.next()?.into(),
                title: fields.next()?.into(),
            })
        })
        .collect()
    } else {
        Vec::new()
    };
    Ok(History {
        repo: true,
        branch: branch.trim().into(),
        remote,
        commits,
    })
}

pub fn init(root: &Path) -> Result<()> {
    git(root, &["init".as_ref()])?;
    Ok(())
}

pub fn connect(root: &Path, url: &str) -> Result<()> {
    git(
        root,
        &[
            "remote".as_ref(),
            "add".as_ref(),
            "origin".as_ref(),
            url.as_ref(),
        ],
    )?;
    Ok(())
}

pub fn clone(url: &str, path: &Path) -> Result<()> {
    let parent = path.parent().context("缺少保存目录")?;
    let staging = tempfile::tempdir_in(parent)?;
    let dest = staging.path().join("checkout");
    git(
        parent,
        &[
            "clone".as_ref(),
            "--".as_ref(),
            url.as_ref(),
            dest.as_os_str(),
        ],
    )?;
    fs::rename(dest, path)?;
    Ok(())
}

pub fn commit(root: &Path, paths: &[PathBuf], message: &str) -> Result<()> {
    let mut add = vec!["add".as_ref(), "--".as_ref()];
    add.extend(paths.iter().map(|p| p.as_os_str()));
    git(root, &add)?;
    let mut commit = vec![
        "commit".as_ref(),
        "--only".as_ref(),
        "-m".as_ref(),
        message.as_ref(),
        "--".as_ref(),
    ];
    commit.extend(paths.iter().map(|p| p.as_os_str()));
    git(root, &commit)?;
    Ok(())
}

pub fn sync(root: &Path, pull: bool) -> Result<()> {
    if git(
        root,
        &[
            "rev-parse".as_ref(),
            "--verify".as_ref(),
            "@{upstream}".as_ref(),
        ],
    )
    .is_ok()
    {
        if pull {
            git(root, &["pull".as_ref(), "--ff-only".as_ref()])?;
        } else {
            git(root, &["push".as_ref()])?;
        }
    } else {
        let remotes = git(root, &["remote".as_ref()])?;
        let mut names = remotes.lines();
        let remote = names.next().context("工程尚未连接到 Git 远端")?;
        ensure!(
            names.next().is_none(),
            "存在多个远端，请先在 Git 中设置此分支的上游"
        );
        let branch = git(
            root,
            &["symbolic-ref".as_ref(), "--short".as_ref(), "HEAD".as_ref()],
        )?;
        if pull {
            git(
                root,
                &[
                    "pull".as_ref(),
                    "--ff-only".as_ref(),
                    "--".as_ref(),
                    remote.as_ref(),
                    branch.trim().as_ref(),
                ],
            )?;
        } else {
            git(
                root,
                &[
                    "push".as_ref(),
                    "-u".as_ref(),
                    "--".as_ref(),
                    remote.as_ref(),
                    "HEAD".as_ref(),
                ],
            )?;
        }
    }
    Ok(())
}

pub fn diff(root: &Path, file: &Path, hash: &str) -> Result<String> {
    git(
        root,
        &[
            "diff".as_ref(),
            "--no-ext-diff".as_ref(),
            "--ignore-cr-at-eol".as_ref(),
            "--no-color".as_ref(),
            hash.as_ref(),
            "--".as_ref(),
            file.as_os_str(),
        ],
    )
}

pub fn file_at(root: &Path, file: &Path, hash: &str) -> Result<String> {
    let spec = format!("{}:{}", hash, file.to_string_lossy().replace('\\', "/"));

    git(root, &["show".as_ref(), spec.as_ref()])
}
