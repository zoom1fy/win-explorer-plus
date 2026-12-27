//! Pure URL parsing for HTTP(S) update endpoints.
//!
//! WinHTTP needs the scheme, host, port and request path separately, so we
//! parse and validate them ourselves instead of letting malformed or
//! surprising URLs reach the network layer.

use std::fmt;

use anyhow::{Result, bail};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scheme {
    Http,
    Https,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Url {
    scheme: Scheme,
    host: String,
    port: u16,
    path: String,
}

impl Url {
    /// Parses an absolute `http://` or `https://` URL.
    ///
    /// Fragments are dropped (they are not sent to servers), user info is
    /// rejected, and the path defaults to `/`.
    pub(crate) fn parse(input: &str) -> Result<Self> {
        if input.is_empty() {
            bail!("URL is empty");
        }
        if input
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
        {
            bail!("URL contains whitespace or control characters: {input:?}");
        }
        if !input.is_ascii() {
            bail!("URL must be ASCII: {input:?}");
        }
        let Some((scheme_raw, rest)) = input.split_once("://") else {
            bail!("URL has no scheme: {input:?}");
        };
        let scheme = match scheme_raw.to_ascii_lowercase().as_str() {
            "http" => Scheme::Http,
            "https" => Scheme::Https,
            other => bail!("unsupported URL scheme {other:?}"),
        };

        let rest = rest.split('#').next().unwrap_or(rest);
        let (authority, path) = split_authority_path(rest);
        if authority.is_empty() {
            bail!("URL has no host: {input:?}");
        }
        if authority.contains('@') {
            bail!("URL must not contain user info: {input:?}");
        }

        let (host, port) = parse_host_port(authority, scheme)?;
        if host.is_empty() {
            bail!("URL has no host: {input:?}");
        }
        let path = if path.is_empty() {
            "/".to_owned()
        } else if path.starts_with('/') {
            path.to_owned()
        } else {
            format!("/{path}")
        };

        Ok(Self {
            scheme,
            host,
            port,
            path,
        })
    }

    pub(crate) fn is_secure(&self) -> bool {
        self.scheme == Scheme::Https
    }

    pub(crate) fn host(&self) -> &str {
        &self.host
    }

    pub(crate) fn port(&self) -> u16 {
        self.port
    }

    /// Request target (path plus optional query, always starting with `/`).
    pub(crate) fn path(&self) -> &str {
        &self.path
    }
}

impl fmt::Display for Url {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let scheme = match self.scheme {
            Scheme::Http => "http",
            Scheme::Https => "https",
        };
        write!(formatter, "{scheme}://{}:{}", self.host, self.port)?;
        if self.path != "/" {
            write!(formatter, "{}", self.path)?;
        }
        Ok(())
    }
}

fn split_authority_path(rest: &str) -> (&str, &str) {
    let path_start = rest.find(['/', '?']);
    match path_start {
        Some(index) if rest.as_bytes()[index] == b'/' => (&rest[..index], &rest[index..]),
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, "/"),
    }
}

fn parse_host_port(authority: &str, scheme: Scheme) -> Result<(String, u16)> {
    let default_port = match scheme {
        Scheme::Http => 80,
        Scheme::Https => 443,
    };
    if let Some(bracketed) = authority.strip_prefix('[') {
        let Some((host, suffix)) = bracketed.split_once(']') else {
            bail!("URL has an unterminated IPv6 host: {authority:?}");
        };
        if host.is_empty() {
            bail!("URL has an empty host: {authority:?}");
        }
        let port = if suffix.is_empty() {
            default_port
        } else if let Some(port) = suffix.strip_prefix(':') {
            parse_port(port)?
        } else {
            bail!("URL has an invalid host suffix {suffix:?}");
        };
        return Ok((host.to_owned(), port));
    }

    if authority.contains('[') || authority.contains(']') {
        bail!("URL has an invalid bracketed host: {authority:?}");
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, parse_port(port)?),
        None => (authority, default_port),
    };
    if host.contains(':') {
        bail!("URL has an invalid host {host:?}");
    }
    Ok((host.to_owned(), port))
}

fn parse_port(raw: &str) -> Result<u16> {
    if raw.is_empty() || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
        bail!("URL has an invalid port {raw:?}");
    }
    let port = raw
        .parse::<u16>()
        .map_err(|_| anyhow::anyhow!("URL has an invalid port {raw:?}"))?;
    if port == 0 {
        bail!("URL port must not be zero");
    }
    Ok(port)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_https_defaults_and_paths() {
        let url =
            Url::parse("https://api.github.com/repos/zoom1fy/win-explorer-plus/releases/latest")
                .expect("valid url");
        assert!(url.is_secure());
        assert_eq!(url.host(), "api.github.com");
        assert_eq!(url.port(), 443);
        assert_eq!(
            url.path(),
            "/repos/zoom1fy/win-explorer-plus/releases/latest"
        );

        let root = Url::parse("HTTPS://Example.TEST").expect("root url");
        assert!(root.is_secure());
        assert_eq!(root.host(), "Example.TEST");
        assert_eq!(root.port(), 443);
        assert_eq!(root.path(), "/");
    }

    #[test]
    fn parses_http_ports_queries_and_fragments() {
        let url = Url::parse("http://127.0.0.1:8080/latest?per_page=1#ignored").expect("url");
        assert!(!url.is_secure());
        assert_eq!(url.host(), "127.0.0.1");
        assert_eq!(url.port(), 8080);
        assert_eq!(url.path(), "/latest?per_page=1");
        assert_eq!(url.to_string(), "http://127.0.0.1:8080/latest?per_page=1");

        let question = Url::parse("http://localhost?x=1").expect("query without slash");
        assert_eq!(question.host(), "localhost");
        assert_eq!(question.port(), 80);
        assert_eq!(question.path(), "/?x=1");
    }

    #[test]
    fn parses_ipv6_hosts() {
        let url = Url::parse("http://[::1]:9000/latest").expect("ipv6");
        assert_eq!(url.host(), "::1");
        assert_eq!(url.port(), 9000);
        assert_eq!(url.path(), "/latest");
    }

    #[test]
    fn rejects_malformed_or_unsafe_urls() {
        for input in [
            "",
            "api.github.com/latest",
            "ftp://example.test/latest",
            "http://",
            "http:///latest",
            "http://user@example.test/latest",
            "http://example.test:0/latest",
            "http://example.test:99999/latest",
            "http://example.test:abc/latest",
            "http://exa mple.test/latest",
            "http://[::1/latest",
            "http://example.test/\u{00e9}",
        ] {
            assert!(Url::parse(input).is_err(), "{input:?} must be rejected");
        }
    }
}
