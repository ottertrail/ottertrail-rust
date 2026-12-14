//! A client of the instance's API v1, at `/api/v1`, with a person's API key.
//!
//! Create a key on API keys, in the account's menu of the dashboard. Each method of [`Client`]
//! is one operation of the API, named as its `operationId` in the
//! [OpenAPI file](https://ottertrail.dev/openapi.json). The reference is at
//! <https://ottertrail.dev/docs/api>.
//!
//! ```no_run
//! use ottertrail::api::Client;
//!
//! // Reads OTTERTRAIL_HOST and OTTERTRAIL_API_KEY.
//! let client = Client::new()?;
//! let projects = client.list_projects()?;
//! let project_id = projects["projects"][0]["id"].as_str().unwrap_or_default();
//! let report = client.web_analytics(project_id, &[("period", "30d"), ("country", "MY")])?;
//! println!("{}", report["current"]);
//! # Ok::<(), ottertrail::api::Error>(())
//! ```
//!
//! An answer is a [`serde_json::Value`]. A new version of the API can add fields to an answer,
//! and a `Value` keeps them, so a new field never breaks a caller. To read an answer into a type
//! of your own, use [`decode`].

mod operations;

use std::env;
use std::fmt;
use std::thread;
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::http::{self, ATTEMPTS, BACKOFF, DEFAULT_TIMEOUT, HostProblem, Problem};

/// The environment variable that [`Client::new`] reads the API key from.
const API_KEY_VARIABLE: &str = "OTTERTRAIL_API_KEY";
/// More than the largest answer of the API, a list of 10,000 rows.
const MAX_ANSWER_BYTES: u64 = 64 * 1024 * 1024;

/// A client of one instance's API, with one API key.
///
/// It blocks the thread on each call. In async code, call it in `tokio::task::spawn_blocking` or
/// the like. A clone shares the connections of the original.
///
/// Its debug output never shows the API key.
#[derive(Clone)]
pub struct Client {
    origin: String,
    authorization: String,
    timeout: Duration,
    agent: ureq::Agent,
}

/// Sets up a [`Client`]. Every setting has a default.
///
/// ```
/// use std::time::Duration;
///
/// # let api_key = format!("otk_{}", "0123456789abcdef".repeat(4));
/// let client = ottertrail::api::Client::builder()
///     .host("https://name.ottertrail.app")
///     .api_key(api_key)
///     .timeout(Duration::from_secs(30))
///     .build()?;
/// # Ok::<(), ottertrail::api::Error>(())
/// ```
///
/// Its debug output never shows the API key.
#[derive(Clone, Default)]
pub struct ClientBuilder {
    host: Option<String>,
    api_key: Option<String>,
    timeout: Option<Duration>,
}

impl ClientBuilder {
    /// The instance's address, where its dashboard opens, such as `https://name.ottertrail.app`.
    /// Without it, `OTTERTRAIL_HOST`.
    ///
    /// It is https, or http for `localhost`, `127.0.0.1`, or `[::1]`, with no path. A slash at
    /// the end is fine. After the instance moves to a domain of its own, use that domain.
    #[must_use]
    pub fn host(mut self, host: impl Into<String>) -> Self {
        self.host = Some(host.into());
        self
    }

    /// The API key, `otk_` followed by 64 lower-case hex characters. Without it,
    /// `OTTERTRAIL_API_KEY`. An empty key is no key: it does not fall back to the environment.
    #[must_use]
    pub fn api_key(mut self, api_key: impl Into<String>) -> Self {
        self.api_key = Some(api_key.into());
        self
    }

    /// How long one attempt may take, from connecting to reading the answer. Without it,
    /// 10 seconds.
    #[must_use]
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Checks the settings, and makes the client. It does not send a request.
    ///
    /// # Errors
    ///
    /// [`Error::ZeroTimeout`], [`Error::MissingHost`], [`Error::InvalidHost`],
    /// [`Error::MissingApiKey`], or [`Error::InvalidApiKey`].
    pub fn build(self) -> Result<Client, Error> {
        let timeout = self.timeout.unwrap_or(DEFAULT_TIMEOUT);
        if timeout.is_zero() {
            return Err(Error::ZeroTimeout);
        }
        let origin = http::origin(self.host.as_deref()).map_err(|problem| match problem {
            HostProblem::Missing => Error::MissingHost,
            HostProblem::Invalid => Error::InvalidHost,
        })?;
        let api_key = match self.api_key {
            Some(api_key) => api_key,
            // A value that is not Unicode cannot be a valid key.
            None => env::var_os(API_KEY_VARIABLE)
                .unwrap_or_default()
                .into_string()
                .map_err(|_| Error::InvalidApiKey)?,
        };
        check_api_key(&api_key)?;
        Ok(Client {
            origin,
            authorization: format!("Bearer {api_key}"),
            timeout,
            agent: http::agent(timeout),
        })
    }
}

impl fmt::Debug for ClientBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientBuilder")
            .field("host", &self.host)
            .field("api_key", &self.api_key.as_ref().map(|_| "(hidden)"))
            .field("timeout", &self.timeout)
            .finish()
    }
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("origin", &self.origin)
            .field("api_key", &"(hidden)")
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

// The errors never include the value: it is a secret.
fn check_api_key(api_key: &str) -> Result<(), Error> {
    if api_key.is_empty() {
        return Err(Error::MissingApiKey);
    }
    let valid = api_key.strip_prefix("otk_").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    });
    if valid {
        Ok(())
    } else {
        Err(Error::InvalidApiKey)
    }
}

/// Reads an answer into a type of your own, such as a struct that derives `Deserialize`.
///
/// Serde ignores the fields that the type does not name, unless the type has
/// `#[serde(deny_unknown_fields)]`. Leave that out, because a new version of the API can add
/// fields.
///
/// ```
/// #[derive(serde::Deserialize)]
/// struct Projects {
///     projects: Vec<Project>,
/// }
///
/// #[derive(serde::Deserialize)]
/// struct Project {
///     id: String,
///     name: String,
/// }
///
/// let answer = serde_json::json!({
///     "projects": [{ "id": "p1", "name": "Shop", "timeZone": "UTC", "hostnames": [] }],
/// });
/// let projects: Projects = ottertrail::api::decode(answer)?;
/// assert_eq!(projects.projects[0].name, "Shop");
/// # Ok::<(), ottertrail::api::Error>(())
/// ```
///
/// # Errors
///
/// [`Error::Decode`] when the answer does not fit the type.
pub fn decode<T: DeserializeOwned>(answer: Value) -> Result<T, Error> {
    serde_json::from_value(answer).map_err(|error| Error::Decode(error.to_string()))
}

/// Why a request of the API failed.
///
/// No variant holds the API key, so neither the message nor the debug output can show it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Error {
    /// There is no API key: the setting is empty, or `OTTERTRAIL_API_KEY` is not set or is empty.
    MissingApiKey,
    /// The API key is not `otk_` followed by 64 lower-case hex characters.
    InvalidApiKey,
    /// There is no instance address: the setting is empty, or `OTTERTRAIL_HOST` is not set or is
    /// empty.
    MissingHost,
    /// The instance address is not an https origin, or an http one for `localhost`, `127.0.0.1`,
    /// or `[::1]`.
    InvalidHost,
    /// The timeout is zero.
    ZeroTimeout,
    /// The body could not be written as JSON. It holds serde_json's reason.
    Body(String),
    /// The instance refused the request, with a status other than 2xx. When a retry was allowed,
    /// this is the answer to the last attempt.
    Http {
        /// The HTTP status, such as 403.
        status: u16,
        /// The instance's code for the refusal, such as `read_only`, when the answer has one.
        code: Option<String>,
        /// The instance's message, when the answer has one.
        message: Option<String>,
    },
    /// The instance answered 2xx, and the body is not JSON.
    NotJson {
        /// The HTTP status, such as 200.
        status: u16,
    },
    /// The last attempt could not reach the instance, or lost the connection.
    Network {
        /// The number of attempts, 1 to 3.
        attempts: u8,
        /// The cause, as text.
        cause: String,
    },
    /// The last attempt took longer than the timeout.
    TimedOut {
        /// The number of attempts, 1 to 3.
        attempts: u8,
    },
    /// [`decode`] could not read the answer into the type. It holds serde_json's reason.
    Decode(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::MissingApiKey => "Ottertrail: no API key; pass it, or set OTTERTRAIL_API_KEY",
            Self::InvalidApiKey => {
                "Ottertrail: the API key is not valid; use a key from API keys in the account's menu: otk_ followed by 64 lower-case hex characters"
            }
            Self::MissingHost => {
                "Ottertrail: no instance address; pass it, or set OTTERTRAIL_HOST to the address where the instance's dashboard opens, such as https://name.ottertrail.app"
            }
            Self::InvalidHost => {
                "Ottertrail: the instance address must be https://, or http:// for localhost, with no path, such as https://name.ottertrail.app"
            }
            Self::ZeroTimeout => "Ottertrail: the timeout must be more than zero",
            Self::Body(cause) => {
                return write!(
                    f,
                    "Ottertrail: the body could not be written as JSON: {cause}"
                );
            }
            Self::Http {
                status,
                code,
                message,
            } => {
                write!(f, "Ottertrail: the instance answered {status}")?;
                if let Some(code) = code {
                    write!(f, " {code}")?;
                }
                if let Some(message) = message {
                    write!(f, ": {message}")?;
                }
                return Ok(());
            }
            Self::NotJson { status } => {
                return write!(
                    f,
                    "Ottertrail: the instance answered {status}, and the answer is not JSON"
                );
            }
            Self::Network { attempts, cause } => {
                return write!(
                    f,
                    "Ottertrail: the instance could not be reached after {attempts} {}: {cause}",
                    attempts_word(*attempts)
                );
            }
            Self::TimedOut { attempts } => {
                return write!(
                    f,
                    "Ottertrail: the instance did not answer in time, after {attempts} {}",
                    attempts_word(*attempts)
                );
            }
            Self::Decode(cause) => {
                return write!(f, "Ottertrail: the answer does not fit the type: {cause}");
            }
        };
        f.write_str(message)
    }
}

fn attempts_word(attempts: u8) -> &'static str {
    if attempts == 1 { "attempt" } else { "attempts" }
}

impl std::error::Error for Error {}

/// The HTTP methods of the API. A key never deletes, so the API has no DELETE.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Method {
    Get,
    Post,
    Put,
    Patch,
}

impl Method {
    /// GET, PUT, and PATCH give the same result when they run twice. A POST that failed in the
    /// network may have been done, so it is sent again only after 429, which the instance answers
    /// before any work.
    fn retries(self, status: u16) -> bool {
        match self {
            Self::Get | Self::Put | Self::Patch => matches!(status, 429 | 502 | 503 | 504),
            Self::Post => status == 429,
        }
    }

    fn retries_network_failures(self) -> bool {
        self != Self::Post
    }
}

impl Client {
    /// A client with the address in `OTTERTRAIL_HOST`, the key in `OTTERTRAIL_API_KEY`, and a
    /// timeout of 10 seconds for each attempt. The same as `Client::builder().build()`.
    ///
    /// # Errors
    ///
    /// See [`ClientBuilder::build`].
    pub fn new() -> Result<Self, Error> {
        Self::builder().build()
    }

    /// A [`ClientBuilder`], to set the address, the key, or the timeout.
    pub fn builder() -> ClientBuilder {
        ClientBuilder::default()
    }

    /// Sends one request, with retries, and reads its answer.
    ///
    /// It sends the request again, up to 3 attempts in all, after 429, and also after 502, 503,
    /// 504, a network failure, or a timeout when the method is not POST. It waits as long as
    /// `Retry-After` says, at most 30 seconds, or else 1 second, then 2.
    fn send(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<Vec<u8>>,
    ) -> Result<Value, Error> {
        let url = format!("{}{path}{}", self.origin, query_string(query));
        let mut attempt = 1;
        loop {
            let failure = match self.attempt_once(method, &url, body.as_deref(), attempt) {
                Ok(answer) => return Ok(answer),
                Err(failure) => failure,
            };
            match failure.retry_after {
                Some(wait) if usize::from(attempt) < ATTEMPTS => {
                    thread::sleep(wait.unwrap_or(BACKOFF[usize::from(attempt) - 1]));
                    attempt += 1;
                }
                _ => return Err(failure.error),
            }
        }
    }

    fn attempt_once(
        &self,
        method: Method,
        url: &str,
        body: Option<&[u8]>,
        attempt: u8,
    ) -> Result<Value, Failure> {
        let response = match method {
            Method::Get => self.with_headers(self.agent.get(url)).call(),
            Method::Post => self.send_body(self.agent.post(url), body),
            Method::Put => self.send_body(self.agent.put(url), body),
            Method::Patch => self.send_body(self.agent.patch(url), body),
        };
        let network = |error: ureq::Error| {
            let error = match error {
                ureq::Error::Timeout(_) => Error::TimedOut { attempts: attempt },
                // ureq's messages name the address, which never holds the key.
                error => Error::Network {
                    attempts: attempt,
                    cause: error.to_string(),
                },
            };
            Failure::new(error, method.retries_network_failures(), None)
        };
        let mut response = response.map_err(network)?;
        let status = response.status().as_u16();
        let retry_after = http::retry_after_header(&response);
        let text = response
            .body_mut()
            .with_config()
            .limit(MAX_ANSWER_BYTES)
            .read_to_vec();
        if (200..300).contains(&status) {
            // A 2xx whose body did not arrive is sent again only when it can run twice.
            let text = text.map_err(network)?;
            if text.is_empty() {
                return Ok(Value::Null);
            }
            return serde_json::from_slice(&text)
                .map_err(|_| Failure::new(Error::NotJson { status }, false, None));
        }
        // A refusal without its body is still the instance's answer.
        let problem = Problem::read(&text.unwrap_or_default());
        let error = Error::Http {
            status,
            code: problem.error,
            message: problem.message,
        };
        Err(Failure::new(error, method.retries(status), retry_after))
    }

    fn with_headers<B>(&self, request: ureq::RequestBuilder<B>) -> ureq::RequestBuilder<B> {
        request
            .header("Authorization", &self.authorization)
            .header("Accept", "application/json")
    }

    fn send_body(
        &self,
        request: ureq::RequestBuilder<ureq::typestate::WithBody>,
        body: Option<&[u8]>,
    ) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
        self.with_headers(request)
            .content_type("application/json")
            .send(body.unwrap_or(b"{}"))
    }
}

/// Why an attempt failed, and whether, and how long, to wait before the next.
struct Failure {
    error: Error,
    /// `None` when the request is not sent again. Inside, the wait of `Retry-After`, if any.
    retry_after: Option<Option<Duration>>,
}

impl Failure {
    fn new(error: Error, retry: bool, retry_after: Option<Duration>) -> Self {
        Self {
            error,
            retry_after: retry.then_some(retry_after),
        }
    }
}

/// The body of a request, as JSON.
fn json(body: &(impl Serialize + ?Sized)) -> Result<Vec<u8>, Error> {
    serde_json::to_vec(body).map_err(|error| Error::Body(error.to_string()))
}

/// A value in a path, with every character but the unreserved ones percent-encoded, `/` too.
fn segment(value: &str) -> String {
    encode(value)
}

/// `?name=value&...`, or nothing. A name can repeat, as `country=MY&country=SG`.
fn query_string(query: &[(&str, &str)]) -> String {
    let mut text = String::new();
    for (index, (name, value)) in query.iter().enumerate() {
        text.push(if index == 0 { '?' } else { '&' });
        text.push_str(&encode(name));
        text.push('=');
        text.push_str(&encode(value));
    }
    text
}

fn encode(text: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut encoded = String::with_capacity(text.len());
    for &byte in text.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push('%');
            encoded.push(char::from(HEX[usize::from(byte >> 4)]));
            encoded.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_paths_and_queries() {
        assert_eq!(segment("a/b c%é"), "a%2Fb%20c%25%C3%A9");
        assert_eq!(segment("Az09-._~"), "Az09-._~");
        assert_eq!(query_string(&[]), "");
        assert_eq!(
            query_string(&[
                ("country", "MY"),
                ("country", "SG"),
                ("page.contains", "/a&b=c")
            ]),
            "?country=MY&country=SG&page.contains=%2Fa%26b%3Dc"
        );
    }

    #[test]
    fn checks_api_keys() {
        let hex = "0123456789abcdef".repeat(4);
        assert_eq!(check_api_key(&format!("otk_{hex}")), Ok(()));
        assert_eq!(check_api_key(""), Err(Error::MissingApiKey));
        for key in [
            format!("otk_{}", hex.to_uppercase()),
            format!("otk_{}", &hex[1..]),
            format!("otk_{hex}0"),
            format!("sk_{hex}"),
            format!(" otk_{hex}"),
        ] {
            assert_eq!(check_api_key(&key), Err(Error::InvalidApiKey), "{key}");
        }
    }
}
