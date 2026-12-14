//! What [`track`](crate::track) and the API's [`Client`](crate::api::Client) share: the instance's
//! address, the HTTP agent, `Retry-After`, and the body of a refusal.

use std::env;
use std::time::Duration;

use serde::Deserialize;

/// The environment variable that holds the instance's address.
pub(crate) const HOST_VARIABLE: &str = "OTTERTRAIL_HOST";
pub(crate) const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const ATTEMPTS: usize = 3;
/// The waits before the second and third attempts, when the instance sends no `Retry-After`.
pub(crate) const BACKOFF: [Duration; ATTEMPTS - 1] =
    [Duration::from_secs(1), Duration::from_secs(2)];
const MAX_RETRY_AFTER: u64 = 30;

/// Why the instance's address cannot be used.
pub(crate) enum HostProblem {
    Missing,
    Invalid,
}

/// The instance's origin, from `host` or `OTTERTRAIL_HOST`, such as `https://name.ottertrail.app`.
/// An empty `host` is no address: it does not fall back to the environment.
pub(crate) fn origin(host: Option<&str>) -> Result<String, HostProblem> {
    let host = match host {
        Some(host) => host.to_owned(),
        None => env::var_os(HOST_VARIABLE)
            .unwrap_or_default()
            .into_string()
            .map_err(|_| HostProblem::Invalid)?,
    };
    if host.is_empty() {
        return Err(HostProblem::Missing);
    }
    parse_origin(&host).ok_or(HostProblem::Invalid)
}

/// The origin of an http or https address with no path, query, fragment, or user, or nothing.
fn parse_origin(text: &str) -> Option<String> {
    let (scheme, rest) = text.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let authority = rest.strip_suffix('/').unwrap_or(rest);
    let (host, port) = if let Some(after) = authority.strip_prefix('[') {
        let (address, port) = after.split_once(']')?;
        if address.is_empty() || !address.bytes().all(|b| b.is_ascii_hexdigit() || b == b':') {
            return None;
        }
        (format!("[{}]", address.to_ascii_lowercase()), port)
    } else {
        let end = authority.find(':').unwrap_or(authority.len());
        let (name, port) = authority.split_at(end);
        let valid_name = !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'));
        if !valid_name {
            return None;
        }
        (name.to_ascii_lowercase(), port)
    };
    if !port.is_empty() {
        let digits = port.strip_prefix(':')?;
        if digits.is_empty() || digits.len() > 5 || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if digits.parse::<u32>().ok()? > 65_535 {
            return None;
        }
    }
    let local = matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]");
    match scheme.as_str() {
        "https" => {}
        "http" if local => {}
        _ => return None,
    }
    Some(format!("{scheme}://{host}{port}"))
}

/// An agent whose every attempt ends after `timeout`, and which follows no redirect.
pub(crate) fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        // Every status is read by the caller, as an answer of the instance.
        .http_status_as_error(false)
        // The instance never redirects, but for a moved domain. A redirect is answered with an
        // error, not followed, so the key goes only to the address that the caller chose.
        .max_redirects(0)
        .user_agent(concat!("ottertrail-rust/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

/// The `Retry-After` of an answer: seconds, at most 30.
pub(crate) fn retry_after_header<B>(response: &ureq::http::Response<B>) -> Option<Duration> {
    response
        .headers()
        .get("retry-after")
        .and_then(|value| value.to_str().ok())
        .and_then(retry_after)
}

/// Seconds, at most 30. A date is not read: the usual waits are used then.
fn retry_after(value: &str) -> Option<Duration> {
    let value = value.trim();
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let seconds = value.parse().unwrap_or(u64::MAX).min(MAX_RETRY_AFTER);
    Some(Duration::from_secs(seconds))
}

/// The body of a refusal of the instance: `{ "error": "<code>", "message": "<text>" }`.
#[derive(Deserialize, Default)]
pub(crate) struct Problem {
    pub(crate) error: Option<String>,
    pub(crate) message: Option<String>,
}

impl Problem {
    /// A proxy's page, or a body that did not arrive, is a refusal without a code or a message.
    pub(crate) fn read(body: &[u8]) -> Self {
        serde_json::from_slice(body).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_origins() {
        for (text, origin) in [
            ("https://name.ottertrail.app", "https://name.ottertrail.app"),
            (
                "https://name.ottertrail.app/",
                "https://name.ottertrail.app",
            ),
            (
                "HTTPS://Name.Ottertrail.App:8443/",
                "https://name.ottertrail.app:8443",
            ),
            ("http://localhost:3011", "http://localhost:3011"),
            ("http://LOCALHOST", "http://localhost"),
            ("http://127.0.0.1:3011/", "http://127.0.0.1:3011"),
            ("http://[::1]:3011", "http://[::1]:3011"),
            ("https://[2001:DB8::1]", "https://[2001:db8::1]"),
        ] {
            assert_eq!(parse_origin(text).as_deref(), Some(origin), "{text}");
        }
        for text in [
            "name.ottertrail.app",
            "http://name.ottertrail.app",
            "http://127.0.0.2",
            "http://localhost.example.com",
            "ftp://name.ottertrail.app",
            "https://",
            "https:///",
            "https://name.ottertrail.app/api",
            "https://name.ottertrail.app//",
            "https://name.ottertrail.app?x=1",
            "https://name.ottertrail.app/#x",
            "https://user:password@name.ottertrail.app",
            "https://name.ottertrail.app:",
            "https://name.ottertrail.app:99999",
            "https://name.ottertrail.app:80a",
            "https://name ottertrail.app",
            "https://[::1",
            "https://[]",
            " https://name.ottertrail.app",
            "https://name.ottertrail.app\n",
        ] {
            assert_eq!(parse_origin(text), None, "{text}");
        }
    }

    #[test]
    fn reads_retry_after() {
        assert_eq!(retry_after("5"), Some(Duration::from_secs(5)));
        assert_eq!(retry_after(" 0 "), Some(Duration::ZERO));
        assert_eq!(retry_after("31"), Some(Duration::from_secs(30)));
        assert_eq!(
            retry_after("99999999999999999999999"),
            Some(Duration::from_secs(30))
        );
        assert_eq!(retry_after("Wed, 21 Oct 2026 07:28:00 GMT"), None);
        assert_eq!(retry_after("-1"), None);
        assert_eq!(retry_after("1.5"), None);
        assert_eq!(retry_after(""), None);
    }
}
