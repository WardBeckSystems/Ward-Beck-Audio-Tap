// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The release on GitHub that carries the site: the Tap's own release (release.yml `publish` uploads `site.zip`,
//! `site.zip.sha256`, `site.zip.sig` and `site-version.json` beside the packages).
//!
//! Why a separate file: to read the release is one job. The XTM (Ward-Beck XTM console) repository has no releases of its own; the Tap's release
//! carries the XTM that its `XTM_REF` pins.

use serde_json::Value;
use std::time::Duration;

use crate::choice::Channel;

/// The repository whose releases carry the site. Why: the one place of the name.
const REPOSITORY: &str = "WardBeckSystems/Ward-Beck-Audio-Tap";

/// The time a request of the check may take. Why: offline, the check gives up fast and quietly.
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(5);

/// A release that carries a site. Why: the check finds it, and the update downloads from it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    /// the `xtm_version` of its site-version.json
    pub version: String,
    /// the tag ("v26.12.12" or "nightly")
    pub tag: String,
    pub zip_url: String,
    pub sum_url: String,
    pub signature_url: String,
    /// the release page
    pub notes_url: String,
}

/// The download links of the site assets of a release. Why: `assets` finds them in the API (Application Programming Interface) answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assets {
    pub tag: String,
    pub zip_url: String,
    pub sum_url: String,
    pub signature_url: Option<String>,
    pub version_url: String,
    pub notes_url: String,
}

/// Gives the API address of the release of `channel`. Why: `latest` and `nightly` are two different addresses.
pub fn api_url(channel: Channel) -> String {
    match channel {
        Channel::Latest => format!("https://api.github.com/repos/{REPOSITORY}/releases/latest"),
        Channel::Nightly => format!("https://api.github.com/repos/{REPOSITORY}/releases/tags/nightly"),
    }
}

/// Finds site.zip, site.zip.sha256 and site-version.json in the API answer of a release. None when one is missing
/// (an older release, from before the site assets). Why: the check needs all three. `site.zip.sig` is noted when
/// it is there; `read` refuses a release without it.
pub fn assets(release: &Value) -> Option<Assets> {
    let list = release["assets"].as_array()?;
    let url = |name: &str| {
        list.iter().find(|asset| asset["name"].as_str() == Some(name)).and_then(|asset| asset["browser_download_url"].as_str()).map(str::to_string)
    };
    Some(Assets {
        tag: release["tag_name"].as_str().unwrap_or_default().to_string(),
        zip_url: url("site.zip")?,
        sum_url: url("site.zip.sha256")?,
        signature_url: url("site.zip.sig"),
        version_url: url("site-version.json")?,
        notes_url: release["html_url"].as_str().unwrap_or_default().to_string(),
    })
}

/// Gives an agent that waits at most `timeout` for each request. Why: the check and the download.
pub fn agent(timeout: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new().timeout_connect(CHECK_TIMEOUT).timeout(timeout).user_agent(concat!("ward-beck-audio-tap/", env!("CARGO_PKG_VERSION"))).build()
}

/// Reads the release of `channel`. Why: the daily check compares it with the site of this Tap.
pub fn fetch(channel: Channel) -> Result<Release, String> {
    read(&api_url(channel))
}

/// Reads the release at `address` and the site version it carries. Err offline, on a release with no site or no signature,
/// or on any other fault. Why apart from `fetch`: the tests give a release of their own.
pub fn read(address: &str) -> Result<Release, String> {
    let http_agent = agent(CHECK_TIMEOUT);
    let get = |url: &str| -> Result<Value, String> {
        let response = http_agent.get(url).set("Accept", "application/vnd.github+json").call().map_err(|error| error.to_string())?;
        serde_json::from_str(&response.into_string().map_err(|error| error.to_string())?).map_err(|error| error.to_string())
    };
    let assets = assets(&get(address)?).ok_or("the release carries no site")?;
    let signature_url = assets.signature_url.ok_or("the release carries no signed site")?;
    let version = wbs_common::site::parse_version(&get(&assets.version_url)?.to_string()).and_then(|parsed| parsed.xtm_version).ok_or("site-version.json names no xtm_version")?;
    Ok(Release { version, tag: assets.tag, zip_url: assets.zip_url, sum_url: assets.sum_url, signature_url, notes_url: assets.notes_url })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn finds_the_three_site_assets() {
        let asset = |name: &str| json!({"name": name, "browser_download_url": format!("https://dl/{name}")});
        let release = json!({"tag_name": "v26.12.13", "html_url": "https://rel", "assets": [asset("ward-beck-audio-tap-linux.tar.gz"), asset("site.zip"), asset("site.zip.sha256"), asset("site-version.json")]});
        let got = assets(&release).unwrap();
        assert_eq!(got.zip_url, "https://dl/site.zip");
        assert_eq!(got.sum_url, "https://dl/site.zip.sha256");
        assert_eq!(got.version_url, "https://dl/site-version.json");
        assert_eq!(got.tag, "v26.12.13");
        assert_eq!(got.signature_url, None, "a release with no signature");
        let mut signed = release.clone();
        signed["assets"].as_array_mut().unwrap().push(asset("site.zip.sig"));
        assert_eq!(assets(&signed).unwrap().signature_url.as_deref(), Some("https://dl/site.zip.sig"));
        let old = json!({"tag_name": "v26.12.12", "assets": [asset("ward-beck-audio-tap-linux.tar.gz"), asset("site.zip")]});
        assert_eq!(assets(&old), None, "a release from before the site assets");
        assert!(api_url(Channel::Nightly).ends_with("/releases/tags/nightly"));
    }
}
