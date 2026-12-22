//! Browser integration for explicit actions in the native Projects window.
mod account;
mod pipe;
pub(crate) mod templates;
use self::pipe::{Browser, Cancel};
use crate::{
    i18n::Text,
    project::{
        draft::Draft,
        overleaf::{self, DASHBOARD, Upload},
    },
};
pub(crate) use account::Account;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Clone, serde::Deserialize)]
pub(crate) struct Project {
    pub id: String,
    pub name: String,
    pub owner: String,
    pub modified: String,
}

#[derive(Clone, Copy)]
pub(crate) enum OpenProgress {
    Waiting,
    Downloading { received: u64, total: u64 },
    Extracting,
}

const SCRIPT: &str = include_str!("overleaf/project.js");

impl Browser {
    // Wait for the requested navigation to commit before accessing the page.
    // Only inspect the origin/path, never sign-in fields or browser storage.
    fn project_path(&mut self, created: bool) -> Result<Option<String>> {
        let until = Instant::now() + Duration::from_secs(30);
        while Instant::now() < until {
            let result=self.call("Runtime.evaluate",json!({
                "expression":"location.origin==='https://www.overleaf.com' ? location.pathname : ''",
                "returnByValue":true
            }))?;
            match result["result"]["value"].as_str() {
                Some("/login" | "/login/") => {
                    Account::signed_out();
                    return Ok(None);
                }
                Some(path)
                    if (!created && (path == "/project" || path.starts_with("/project/")))
                        || path
                            .strip_prefix("/project/")
                            .is_some_and(overleaf::valid_id) =>
                {
                    return Ok(Some(path.to_owned()));
                }
                _ => std::thread::sleep(Duration::from_millis(100)),
            }
        }
        bail!(Text::BrowserTimeout.get())
    }

    fn ready(&mut self, frame: &Value, created: bool) -> Result<Option<Value>> {
        self.project_path(created)?
            .map(|_| self.world(frame))
            .transpose()
    }

    fn world(&mut self, frame: &Value) -> Result<Value> {
        let world = self.call(
            "Page.createIsolatedWorld",
            json!({"frameId":frame,"worldName":"Lowerleaf"}),
        )?;
        Ok(world["executionContextId"].clone())
    }

    fn run(&mut self, world: &Value, op: &str, args: Value, input: bool) -> Result<Value> {
        let script = match op {
            "templates" | "template" => include_str!("overleaf/templates.js"),
            _ => SCRIPT,
        };
        let result = self.call(
            "Runtime.evaluate",
            json!({
                "contextId":world, "expression":format!("({script})('{op}',{args})"),
                "awaitPromise":true,"returnByValue":!input
            }),
        )?;
        ensure!(
            result["exceptionDetails"].is_null(),
            Text::BrowserRejected.get()
        );
        if input {
            ensure!(
                result["result"]["subtype"] == "node",
                Text::BrowserRejected.get()
            );
            Ok(result["result"]["objectId"].clone())
        } else {
            Ok(result["result"]["value"].clone())
        }
    }

    fn choose(&mut self, input: Value, files: &[PathBuf]) -> Result<()> {
        self.call(
            "DOM.setFileInputFiles",
            json!({"objectId":input,"files":files}),
        )?;
        Ok(())
    }

    fn navigate(&mut self, url: &str) -> Result<Value> {
        let answer = self.call("Page.navigate", json!({"url":url}))?;
        ensure!(answer["errorText"].is_null(), Text::ConnectionFailed.get());
        Ok(answer["frameId"].clone())
    }
}

/// One connection per active Projects window or save dialog. Only read-only
/// work can be replayed after a lost pipe. Uploads start after this boundary.
pub(crate) struct Session {
    cancel: Cancel,
    browser: Option<Browser>,
}

impl Session {
    pub(crate) fn new(cancel: Cancel) -> Self {
        Self {
            cancel,
            browser: None,
        }
    }

    pub(crate) fn sign_in(&mut self) -> Result<()> {
        self.browser.take();
        pipe::sign_in(&self.cancel)
    }

    fn browser(&mut self) -> Result<&mut Browser> {
        if self.browser.is_none() {
            self.browser = Some(Browser::start(self.cancel.clone())?);
        }
        Ok(self.browser.as_mut().unwrap())
    }

    fn read<T>(&mut self, task: impl Fn(&mut Browser) -> Result<T>) -> Result<T> {
        match self.browser().and_then(&task) {
            Err(err)
                if err
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::BrokenPipe) =>
            {
                self.browser.take();
                // The Windows launcher can exit before attaching the pipe.
                // Allow the old instance to release the dedicated profile.
                std::thread::sleep(Duration::from_millis(150));
                task(self.browser()?)
            }
            result => result,
        }
    }

    pub(crate) fn download(
        &mut self,
        project: &str,
        folder: &tempfile::TempDir,
        progress: impl Fn(u64, u64),
    ) -> Result<Option<PathBuf>> {
        ensure!(overleaf::valid_id(project), Text::InvalidOrigin.get());
        let Some(id) = self.read(|browser| {
            progress(0, 0);
            browser.call(
                "Browser.setDownloadBehavior",
                json!({
                    "behavior":"allowAndName","downloadPath":folder.path(),"eventsEnabled":true
                }),
            )?;
            let nav = browser.call(
                "Page.navigate",
                json!({
                    "url":format!("{DASHBOARD}/{project}/download/zip")
                }),
            )?;
            if nav["isDownload"] != true {
                if nav["errorText"].is_null() && browser.ready(&nav["frameId"], false)?.is_none() {
                    return Ok(None);
                }
                bail!(Text::ConnectionFailed.get());
            }
            browser.downloaded(&progress).map(Some)
        })?
        else {
            return Ok(None);
        };
        // Edge supplied a GUID, not a server-selected file name.
        Ok(Some(folder.path().join(id.to_string())))
    }

    pub(crate) fn open(
        &mut self,
        project: Project,
        report: impl Fn(OpenProgress),
    ) -> Result<Option<Box<Draft>>> {
        let folder = tempfile::tempdir()?;
        let Some(path) = self.download(&project.id, &folder, |received, total| {
            report(if received == 0 && total == 0 {
                OpenProgress::Waiting
            } else {
                OpenProgress::Downloading { received, total }
            });
        })?
        else {
            return Ok(None);
        };
        report(OpenProgress::Extracting);
        let draft = overleaf::download(&path, &project.id, &project.name)?;
        Ok(Some(Box::new(draft)))
    }

    pub(crate) fn save(&mut self, source: &Upload) -> Result<Option<String>> {
        let target = match &source.id {
            Some(id) => format!("{DASHBOARD}/{id}"),
            None => DASHBOARD.to_owned(),
        };
        let Some((frame, world)) = self.read(|browser| {
            let frame = browser.navigate(&target)?;
            Ok(browser.ready(&frame, false)?.map(|world| (frame, world)))
        })?
        else {
            return Ok(None);
        };
        self.browser()?
            .upload(source, frame, world)
            .map(Some)
            .context(Text::UploadInterrupted.get())
    }
}

impl Browser {
    fn upload(&mut self, source: &Upload, frame: Value, world: Value) -> Result<String> {
        let saved = if let Some(id) = &source.id {
            let selected = self.run(&world, "editor", json!({"id":id}), false)?;
            // An open document can raise an editor notice when replaced. Save
            // its directory last. Uploading a whole folder would delete other files.
            let mut groups = BTreeMap::new();
            for path in &source.files {
                let dir = path.parent().unwrap();
                groups
                    .entry(dir)
                    .or_insert_with(Vec::new)
                    .push(path.file_name().unwrap().to_string_lossy());
            }
            let mut groups = groups.into_iter().collect::<Vec<_>>();
            groups.sort_by_key(|(_, names)| {
                names.iter().any(|n| selected.as_str() == Some(n.as_ref()))
            });
            for (dir, names) in groups {
                let folder = dir
                    .iter()
                    .map(|part| part.to_string_lossy())
                    .collect::<Vec<_>>();
                let input = self.run(
                    &world,
                    "update",
                    json!({"id":id,"folder":folder,"files":names}),
                    true,
                )?;
                let paths = names
                    .iter()
                    .map(|name| source.stage.path().join(dir).join(name.as_ref()))
                    .collect::<Vec<_>>();
                self.choose(input, &paths)?;
                ensure!(
                    self.run(&world, "uploaded", json!({"id":id}), false)? == true,
                    Text::BrowserRejected.get()
                );
            }
            id.clone()
        } else {
            ensure!(
                overleaf::folder_name(&source.title) == source.title,
                Text::InvalidProjectName.get()
            );
            let path = source.stage.path().join(format!("{}.zip", source.title));
            let zip = source.stage.path().join("source.zip");
            if zip != path {
                fs::rename(&zip, &path)?;
            }
            let input = self.run(&world, "create", Value::Null, true)?;
            self.choose(input, &[path])?;
            let created = self
                .ready(&frame, true)?
                .context(Text::BrowserRejected.get())?;
            let result = self.run(&created, "created", json!(source.title), false)?;
            let id = result
                .as_str()
                .filter(|id| overleaf::valid_id(id))
                .context(Text::BrowserRejected.get())?;
            id.to_owned()
        };
        Ok(saved)
    }
}
