//! HTTPS downloads restricted to the hosts a pet source is known to use.

use std::{io::Read, thread, time::Duration};

use anyhow::{Context, Result, bail, ensure};
use ureq::{Agent, http::Uri};

const ATTEMPTS: u32 = 4;
const MAX_REDIRECTS: u32 = 4;

/// An allow-listed HTTP client. Every hop of a redirect chain is checked, so a
/// catalog entry cannot send us to an arbitrary or local address.
pub struct Client {
    agent: Agent,
    hosts: &'static [&'static str],
}

impl Client {
    pub fn new(hosts: &'static [&'static str]) -> Self {
        let agent = Agent::config_builder()
            .https_only(true)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(Some(Duration::from_secs(60)))
            .user_agent("desktop-pet-client/0.1")
            .build()
            .into();
        Self { agent, hosts }
    }

    fn check(&self, url: &str) -> Result<()> {
        let uri: Uri = url.parse().with_context(|| format!("invalid URL {url:?}"))?;
        ensure!(uri.scheme_str() == Some("https"), "refusing non-HTTPS URL {url:?}");
        ensure!(uri.port_u16().is_none_or(|p| p == 443), "refusing unusual port in {url:?}");
        let host = uri.host().unwrap_or_default();
        ensure!(self.hosts.contains(&host), "refusing to download from unexpected host {host:?}");
        Ok(())
    }

    /// Downloads at most `max_bytes`; anything larger is an error.
    pub fn get(&self, url: &str, max_bytes: u64) -> Result<Vec<u8>> {
        let mut attempt = 1;
        loop {
            match self.follow(url, max_bytes) {
                Ok(Outcome::Body(body)) => return Ok(body),
                Ok(Outcome::Retry(reason)) if attempt >= ATTEMPTS => bail!("{reason}"),
                Ok(Outcome::Retry(_)) => {
                    thread::sleep(Duration::from_millis(300 * (1 << attempt)));
                    attempt += 1;
                }
                Err(e) => return Err(e),
            }
        }
    }

    fn follow(&self, url: &str, max_bytes: u64) -> Result<Outcome> {
        let mut url = url.to_owned();
        for _ in 0..=MAX_REDIRECTS {
            self.check(&url)?;
            let mut response = match self.agent.get(&url).call() {
                Ok(response) => response,
                Err(e) => return Ok(Outcome::Retry(format!("cannot reach {url}: {e}"))),
            };
            let status = response.status().as_u16();
            match status {
                200 => {
                    let mut body = Vec::new();
                    let read =
                        response.body_mut().as_reader().take(max_bytes + 1).read_to_end(&mut body);
                    if let Err(e) = read {
                        return Ok(Outcome::Retry(format!("download of {url} was cut short: {e}")));
                    }
                    ensure!(
                        body.len() as u64 <= max_bytes,
                        "{url} is larger than {max_bytes} bytes"
                    );
                    return Ok(Outcome::Body(body));
                }
                301 | 302 | 303 | 307 | 308 => {
                    let location = response
                        .headers()
                        .get("location")
                        .and_then(|l| l.to_str().ok())
                        .context("redirect without a location")?;
                    url = join(&url, location)?;
                }
                429 | 500..=599 => {
                    return Ok(Outcome::Retry(format!("{url} returned HTTP {status}")));
                }
                _ => bail!("{url} returned HTTP {status}"),
            }
        }
        bail!("too many redirects")
    }
}

enum Outcome {
    Body(Vec<u8>),
    Retry(String),
}

fn join(base: &str, location: &str) -> Result<String> {
    if location.starts_with("https://") || location.starts_with("http://") {
        return Ok(location.to_owned());
    }
    ensure!(
        location.starts_with('/') && !location.starts_with("//"),
        "unsupported redirect {location:?}"
    );
    let uri: Uri = base.parse()?;
    Ok(format!("https://{}{location}", uri.host().unwrap_or_default()))
}

/// Percent-encodes a query value or path segment.
pub fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_allow_listed_https_hosts_pass() {
        let client = Client::new(&["assets.example.com"]);
        assert!(client.check("https://assets.example.com/a.webp").is_ok());
        for bad in [
            "http://assets.example.com/a.webp",
            "https://evil.com/a.webp",
            "https://assets.example.com.evil.com/a.webp",
            "https://assets.example.com@evil.com/a.webp",
            "https://assets.example.com:8443/a.webp",
            "https://127.0.0.1/a.webp",
            "file:///etc/passwd",
        ] {
            assert!(client.check(bad).is_err(), "{bad} should be refused");
        }
    }

    #[test]
    fn redirects_are_resolved_before_the_host_check() {
        assert_eq!(join("https://a.com/x", "/y").unwrap(), "https://a.com/y");
        assert_eq!(join("https://a.com/x", "https://b.com/y").unwrap(), "https://b.com/y");
        assert!(join("https://a.com/x", "//b.com/y").is_err());
    }

    #[test]
    fn encodes_queries() {
        assert_eq!(encode("a b&c/é"), "a%20b%26c%2F%C3%A9");
    }
}
