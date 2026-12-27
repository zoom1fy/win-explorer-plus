//! Update configuration and environment overrides.

use anyhow::{Context, Result, bail};

use crate::url::Url;

/// Default release API endpoint (GitHub "latest release").
pub const DEFAULT_API_URL: &str =
    "https://api.github.com/repos/zoom1fy/win-explorer-plus/releases/latest";

/// Environment variable overriding the release API URL.
pub const API_URL_ENV: &str = "WXP_UPDATE_API_URL";

/// Environment variable explicitly allowing plain HTTP update URLs.
pub const ALLOW_HTTP_ENV: &str = "WXP_UPDATE_ALLOW_HTTP";

/// Environment variable disabling desktop background update checks.
pub const DISABLE_ENV: &str = "WXP_UPDATE_DISABLE";

/// Configuration for update checks and downloads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateConfig {
    api_url: String,
    allow_insecure_http: bool,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            api_url: DEFAULT_API_URL.to_owned(),
            allow_insecure_http: false,
        }
    }
}

impl UpdateConfig {
    /// Builds a configuration from an explicit API URL.
    ///
    /// Plain `http://` URLs are rejected unless `allow_insecure_http` is `true`.
    /// Only `http` and `https` schemes are accepted.
    pub fn from_url(api_url: impl Into<String>, allow_insecure_http: bool) -> Result<Self> {
        let api_url = api_url.into();
        let trimmed = api_url.trim();
        let url =
            Url::parse(trimmed).with_context(|| format!("invalid update API URL {trimmed:?}"))?;
        if !url.is_secure() && !allow_insecure_http {
            bail!(
                "update API URL must use https (set {ALLOW_HTTP_ENV}=1 to allow http): {trimmed}"
            );
        }
        Ok(Self {
            api_url: trimmed.to_owned(),
            allow_insecure_http,
        })
    }

    /// Resolves the configuration from the process environment.
    ///
    /// `WXP_UPDATE_API_URL` overrides the API endpoint. A plain `http://`
    /// override is accepted because it is explicit; `WXP_UPDATE_ALLOW_HTTP=1`
    /// likewise allows insecure URLs.
    pub fn from_env() -> Result<Self> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// Configured release API URL.
    pub fn api_url(&self) -> &str {
        &self.api_url
    }

    /// Whether plain HTTP URLs are allowed by this configuration.
    pub fn allow_insecure_http(&self) -> bool {
        self.allow_insecure_http
    }

    fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let allow_flag = get(ALLOW_HTTP_ENV).is_some_and(|value| env_truthy(&value));
        match get(API_URL_ENV)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
        {
            Some(url) => {
                let explicit_http = url
                    .get(..7)
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case("http://"));
                Self::from_url(url, allow_flag || explicit_http)
            }
            None => Self::from_url(DEFAULT_API_URL, allow_flag),
        }
    }

    pub(crate) fn parse_api_url(&self) -> Result<Url> {
        let url = Url::parse(&self.api_url)
            .with_context(|| format!("invalid update API URL {:?}", self.api_url))?;
        if !url.is_secure() && !self.allow_insecure_http {
            bail!("update API URL must use https: {}", self.api_url);
        }
        Ok(url)
    }
}

/// Returns `true` when desktop background checks are disabled via
/// `WXP_UPDATE_DISABLE=1` (or another truthy value).
pub fn updates_disabled() -> bool {
    disabled_from_lookup(|name| std::env::var(name).ok())
}

fn disabled_from_lookup(get: impl Fn(&str) -> Option<String>) -> bool {
    get(DISABLE_ENV).is_some_and(|value| env_truthy(&value))
}

fn env_truthy(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn lookup(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect();
        move |name: &str| map.get(name).cloned()
    }

    #[test]
    fn defaults_to_the_https_github_endpoint() {
        let config = UpdateConfig::from_lookup(lookup(&[])).expect("default config");
        assert_eq!(config.api_url(), DEFAULT_API_URL);
        assert!(!config.allow_insecure_http());
        assert_eq!(config, UpdateConfig::default());
    }

    #[test]
    fn honors_an_https_api_override() {
        let url = "https://updates.example.test/latest";
        let config =
            UpdateConfig::from_lookup(lookup(&[(API_URL_ENV, url)])).expect("override config");
        assert_eq!(config.api_url(), url);
        assert!(!config.allow_insecure_http());
    }

    #[test]
    fn accepts_an_explicit_http_override() {
        let url = "http://127.0.0.1:8080/latest";
        let config =
            UpdateConfig::from_lookup(lookup(&[(API_URL_ENV, url)])).expect("http override");
        assert_eq!(config.api_url(), url);
        assert!(config.allow_insecure_http());
    }

    #[test]
    fn allows_http_when_the_flag_is_set() {
        let url = "http://127.0.0.1:8080/latest";
        let config =
            UpdateConfig::from_lookup(lookup(&[(API_URL_ENV, url), (ALLOW_HTTP_ENV, "1")]))
                .expect("allowed http");
        assert_eq!(config.api_url(), url);
        assert!(config.allow_insecure_http());

        let config = UpdateConfig::from_lookup(lookup(&[(ALLOW_HTTP_ENV, "true")]))
            .expect("default url with flag");
        assert_eq!(config.api_url(), DEFAULT_API_URL);
        assert!(config.allow_insecure_http());
    }

    #[test]
    fn rejects_non_http_schemes_and_unflagged_plain_http() {
        assert!(UpdateConfig::from_url("ftp://example.test/latest", true).is_err());
        assert!(UpdateConfig::from_url("http://example.test/latest", false).is_err());
        assert!(UpdateConfig::from_url("not a url", true).is_err());
        assert!(UpdateConfig::from_lookup(lookup(&[(API_URL_ENV, "file:///latest")])).is_err());
    }

    #[test]
    fn disable_flag_accepts_truthy_values_only() {
        for value in ["1", "true", "TRUE", " yes ", "On"] {
            assert!(disabled_from_lookup(lookup(&[(DISABLE_ENV, value)])));
        }
        for value in ["", "0", "false", "no", "off", "maybe"] {
            assert!(!disabled_from_lookup(lookup(&[(DISABLE_ENV, value)])));
        }
        assert!(!disabled_from_lookup(lookup(&[])));
    }
}
