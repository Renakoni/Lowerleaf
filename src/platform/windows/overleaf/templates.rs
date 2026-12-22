//! Read the public gallery and follow its own "Open as Template" action.
//! Only the explicit creation step writes to the account. Never replay it.
use super::{Browser, Session};
use crate::i18n::Text;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::json;

const SITE: &str = "https://www.overleaf.com";

#[derive(Deserialize)]
pub(crate) struct Hit {
    pub path: String,
    pub preview: Option<String>,
    pub title: String,
    pub author: String,
    pub description: String,
}

#[derive(Deserialize)]
pub(crate) struct Page {
    pub rows: Vec<Hit>,
    pub next: bool,
}

#[derive(Deserialize)]
struct Action {
    url: String,
    main: String,
    engine: String,
}

#[derive(Clone, Deserialize, serde::Serialize)]
pub(crate) struct Created {
    pub id: String,
    pub main: String,
    pub engine: String,
}

impl Browser {
    fn gallery(
        &mut self,
        url: &str,
        op: &str,
        args: serde_json::Value,
    ) -> Result<serde_json::Value> {
        self.call("Network.enable", json!({}))?;
        self.call("Network.setBlockedURLs", json!({"urls":[
            "*://cdn.overleaf.com/*", "*.js", "*.css", "*.woff*", "*.png*", "*.jpg*", "*.jpeg*", "*.webp*"
        ]}))?;
        let frame = self.navigate(url)?;
        let world = self.world(&frame)?;
        let result = self.run(&world, op, args, false);
        self.call("Network.disable", json!({}))?;
        result
    }
}

impl Session {
    pub(crate) fn templates(&mut self, tag: &str, query: &str, page: u32) -> Result<Page> {
        let mut url = format!("{SITE}/latex/templates");
        if query.is_empty() {
            if !tag.is_empty() {
                url.push_str(&format!("/tagged/{tag}"));
            } else if page > 1 {
                url.push_str("/recent");
            }
            if page > 1 {
                url.push_str(&format!("/page/{page}"));
            }
        }
        self.read(|browser| {
            let data = browser.gallery(&url, "templates", json!({"query":query,"page":page}))?;
            Ok(serde_json::from_value(data)?)
        })
    }

    pub(crate) fn create_template(&mut self, path: &str) -> Result<Option<Created>> {
        ensure!(
            path.starts_with("/latex/templates/"),
            Text::BrowserRejected.get()
        );
        let action: Action = self.read(|browser| {
            let data =
                browser.gallery(&format!("{SITE}{path}"), "template", json!({"path":path}))?;
            Ok(serde_json::from_value(data)?)
        })?;
        let browser = self.browser()?;
        browser
            .navigate(&action.url)
            .context(Text::TemplateCloudFailed.get())?;
        let path = browser
            .project_path(true)
            .context(Text::TemplateCloudFailed.get())?;
        Ok(path.map(|path| Created {
            id: path.trim_start_matches("/project/").to_owned(),
            main: action.main,
            engine: action.engine,
        }))
    }
}
