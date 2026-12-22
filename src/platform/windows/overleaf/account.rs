use super::{DASHBOARD, Project, Session};
use crate::i18n::Text;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    time::{Duration, Instant},
};

// Shared between editor and Projects processes. This is only display data.
// The dedicated browser profile remains the sole authority for access.
#[derive(Clone, Default, PartialEq, Deserialize, Serialize)]
pub(crate) struct Account {
    pub signed_in: bool,
    pub name: String,
    pub email: String,
}

impl Account {
    fn directory() -> Option<PathBuf> {
        crate::platform::cache_dir().map(|dir| dir.join("Overleaf"))
    }

    pub(crate) fn cached() -> Option<Self> {
        serde_json::from_slice(&fs::read(Self::directory()?.join("account.json")).ok()?).ok()
    }

    pub(crate) fn has_profile() -> bool {
        Self::directory().is_some_and(|dir| dir.join("Browser").is_dir())
    }

    pub(crate) fn label(&self) -> &str {
        if !self.name.is_empty() {
            &self.name
        } else if !self.email.is_empty() {
            &self.email
        } else {
            Text::Overleaf.get()
        }
    }

    fn remember(&self) -> Result<()> {
        if Self::cached().as_ref() == Some(self) {
            return Ok(());
        }
        let dir = Self::directory().context(Text::SettingsFolderMissing.get())?;
        let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
        tmp.write_all(&serde_json::to_vec(self)?)?;
        tmp.persist(dir.join("account.json"))?;
        Ok(())
    }

    pub(super) fn signed_out() {
        let mut previous = Self::cached().unwrap_or_default();
        if previous.name.is_empty()
            && let Some((name, _)) = previous.email.split_once('@')
        {
            previous.name = name.to_owned();
        }
        previous.signed_in = false;
        previous.email.clear();
        let _ = previous.remember();
    }
}

#[derive(Deserialize)]
struct Dashboard {
    rows: Vec<Project>,
    account: Account,
}

impl Session {
    fn dashboard(&mut self, op: &str) -> Result<Option<Dashboard>> {
        self.read(|browser| {
            let frame = browser.navigate(DASHBOARD)?;
            let Some(world) = browser.ready(&frame, false)? else {
                return Ok(None);
            };
            let data = browser.run(&world, op, Value::Null, false)?;
            let dashboard: Dashboard =
                serde_json::from_value(data).context(Text::BrowserRejected.get())?;
            Ok(Some(dashboard))
        })
    }

    pub(crate) fn list(&mut self) -> Result<Option<Vec<Project>>> {
        Ok(self.dashboard("list")?.map(|page| {
            // A display cache error must not block access to a manuscript.
            let _ = page.account.remember();
            page.rows
        }))
    }

    pub(crate) fn refresh_account(&mut self) -> Result<()> {
        if let Some(page) = self.dashboard("account")? {
            page.account.remember()?;
        }
        Ok(())
    }

    pub(crate) fn sign_out(&mut self) -> Result<()> {
        let browser = self.browser()?;
        let frame = browser.navigate(DASHBOARD)?;
        let Some(world) = browser.ready(&frame, false)? else {
            return Ok(());
        };
        browser.run(&world, "logout", Value::Null, false)?;
        // Wait for the website's redirect before rechecking the session.
        let until = Instant::now() + Duration::from_secs(15);
        loop {
            std::thread::sleep(Duration::from_millis(150));
            let result = browser.call("Runtime.evaluate", json!({
                "expression":"location.origin === 'https://www.overleaf.com' && !location.pathname.startsWith('/project')",
                "returnByValue":true,
            }))?;
            if result["result"]["value"] == true {
                break;
            }
            ensure!(Instant::now() < until, Text::SignOutFailed.get());
        }
        ensure!(
            self.dashboard("account")?.is_none(),
            Text::SignOutFailed.get()
        );
        Ok(())
    }
}
