//! `track()`: events of signed-in users, sent from a site's server with the project's secret key.

use std::collections::hash_map::RandomState;
use std::env;
use std::fmt;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::json::{self, Json};
use crate::{
    Error, SECRET_KEY_VARIABLE, check_secret_key, clean_user_id, is_javascript_whitespace,
};

/// The environment variable that [`track`] reads the instance's address from.
const HOST_VARIABLE: &str = "OTTERTRAIL_HOST";
const MAX_EVENTS: usize = 50;
const MAX_EVENT_NAME: usize = 200;
const MAX_PATH: usize = 2_048;
const MAX_PROPERTIES: usize = 30;
const MAX_PROPERTY_NAME: usize = 100;
const MAX_PROPERTY_TEXT: usize = 500;
const MAX_PROPERTIES_BYTES: usize = 8_192;
const MAX_RELEASE: usize = 200;
const MAX_ENVIRONMENT: usize = 64;
/// The latest time that the instance takes, in milliseconds: JavaScript's latest date.
const MAX_OCCURRED_AT: u64 = 8_640_000_000_000_000;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
const ATTEMPTS: usize = 3;
/// The waits before the second and third attempts, when the instance sends no `Retry-After`.
const BACKOFF: [Duration; ATTEMPTS - 1] = [Duration::from_secs(1), Duration::from_secs(2)];
const MAX_RETRY_AFTER: u64 = 30;
/// More than any answer of the instance.
const MAX_ANSWER_BYTES: u64 = 64 * 1024;

/// The names of the tracker's own events, which the instance refuses from a server.
pub const RESERVED_EVENT_NAMES: [&str; 8] = [
    "pageview",
    "engagement",
    "experiment",
    "error",
    "outbound_link",
    "file_download",
    "not_found",
    "vitals",
];

/// An event of a signed-in user, for [`track`].
///
/// ```
/// use std::time::SystemTime;
///
/// let event = ottertrail::Event::new("subscription_started", 42)
///     .property("plan", "team")
///     .property("seats", 5)
///     .path("/checkout")
///     .occurred_at(SystemTime::now());
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    name: String,
    user_id: String,
    properties: Vec<(String, Value)>,
    path: Option<String>,
    occurred_at: Option<Moment>,
    id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Moment {
    Time(SystemTime),
    Millis(u64),
}

impl Event {
    /// An event named `name`, of the user whose ID is `user_id`.
    ///
    /// The ID is text or an integer, such as `"42"`, `42`, or `user.id`. It is trimmed and checked
    /// as [`sign_user_id`](crate::sign_user_id) trims and checks it. The checks run in [`track`].
    pub fn new(name: impl Into<String>, user_id: impl ToString) -> Self {
        Self {
            name: name.into(),
            user_id: user_id.to_string(),
            properties: Vec::new(),
            path: None,
            occurred_at: None,
            id: None,
        }
    }

    /// Adds a property, or replaces the one with the same name.
    ///
    /// A value is text, a number, a boolean, or [`Value::NULL`]. `None` is null too.
    #[must_use]
    pub fn property(mut self, name: impl Into<String>, value: impl Into<Value>) -> Self {
        let name = name.into();
        let value = value.into();
        match self.properties.iter_mut().find(|(known, _)| *known == name) {
            Some((_, old)) => *old = value,
            None => self.properties.push((name, value)),
        }
        self
    }

    /// The path of the page that the event belongs to, such as `/checkout`. The instance keeps
    /// only the path: it drops a query and a fragment.
    #[must_use]
    pub fn path(mut self, path: impl Into<String>) -> Self {
        self.path = Some(path.into());
        self
    }

    /// When the event happened. Without it, the time of the call to [`track`].
    #[must_use]
    pub fn occurred_at(mut self, time: SystemTime) -> Self {
        self.occurred_at = Some(Moment::Time(time));
        self
    }

    /// When the event happened, in milliseconds since 1 January 1970 UTC.
    #[must_use]
    pub fn occurred_at_millis(mut self, millis: u64) -> Self {
        self.occurred_at = Some(Moment::Millis(millis));
        self
    }

    /// The event's ID, a UUID such as `"9b2c1f5e-8d4a-4c3b-a1e2-7f6d5c4b3a29"`. Without it,
    /// [`track`] makes a random UUID v4 on each call.
    ///
    /// The instance stores an event once for each ID. Give your own ID when you might send the
    /// same event again in a later call, such as from a job that can run twice.
    #[must_use]
    pub fn id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }
}

/// The value of an event's property: text, a number, a boolean, or null.
///
/// Made with `From`: `"team".into()`, `5.into()`, `true.into()`, or `None::<&str>.into()`.
#[derive(Debug, Clone, PartialEq)]
pub struct Value(Inner);

#[derive(Debug, Clone, PartialEq)]
enum Inner {
    Null,
    Bool(bool),
    Integer(i128),
    Float(f64),
    Text(String),
}

impl Value {
    /// The JSON `null`.
    pub const NULL: Self = Self(Inner::Null);
}

impl From<&str> for Value {
    fn from(text: &str) -> Self {
        Self(Inner::Text(text.to_owned()))
    }
}

impl From<String> for Value {
    fn from(text: String) -> Self {
        Self(Inner::Text(text))
    }
}

impl From<&String> for Value {
    fn from(text: &String) -> Self {
        Self(Inner::Text(text.clone()))
    }
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Self(Inner::Bool(value))
    }
}

impl From<f64> for Value {
    fn from(value: f64) -> Self {
        Self(Inner::Float(value))
    }
}

impl From<f32> for Value {
    /// Through its shortest text, so that `0.1_f32` is sent as `0.1`.
    fn from(value: f32) -> Self {
        Self(Inner::Float(
            value.to_string().parse().unwrap_or(f64::from(value)),
        ))
    }
}

macro_rules! integer_values {
    ($($integer:ty),*) => {$(
        impl From<$integer> for Value {
            fn from(value: $integer) -> Self {
                Self(Inner::Integer(i128::from(value)))
            }
        }
    )*};
}

integer_values!(i8, i16, i32, i64, u8, u16, u32, u64);

impl From<isize> for Value {
    fn from(value: isize) -> Self {
        Self(Inner::Integer(value as i128))
    }
}

impl From<usize> for Value {
    fn from(value: usize) -> Self {
        Self(Inner::Integer(value as i128))
    }
}

impl<T: Into<Value>> From<Option<T>> for Value {
    fn from(value: Option<T>) -> Self {
        value.map_or(Self::NULL, Into::into)
    }
}

/// Where to send events, and how. Every option has a default.
///
/// ```
/// use std::time::Duration;
///
/// let options = ottertrail::Options::new()
///     .host("https://name.ottertrail.app")
///     .environment("staging")
///     .release("api@2.3.0")
///     .timeout(Duration::from_secs(5));
/// ```
///
/// Its debug output never shows the secret key.
#[derive(Clone, Default)]
pub struct Options {
    host: Option<String>,
    secret_key: Option<String>,
    environment: Option<String>,
    release: Option<String>,
    timeout: Option<Duration>,
}

impl Options {
    /// The defaults: the address and the key from the environment, production, no release, and
    /// 10 seconds for each attempt.
    pub fn new() -> Self {
        Self::default()
    }

    /// The instance's address, where its dashboard opens, such as `https://name.ottertrail.app`.
    /// Without it, `OTTERTRAIL_HOST`.
    ///
    /// It is https, or http for `localhost`, `127.0.0.1`, or `[::1]`, with no path. A slash at
    /// the end is fine.
    #[must_use]
    pub fn host(mut self, host: impl Into<String>) -> Self {
        self.host = Some(host.into());
        self
    }

    /// The project's secret key. Without it, `OTTERTRAIL_SECRET_KEY`. An empty key is no key:
    /// it does not fall back to the environment.
    #[must_use]
    pub fn secret_key(mut self, secret_key: impl Into<String>) -> Self {
        self.secret_key = Some(secret_key.into());
        self
    }

    /// The environment, such as `staging`: 1 to 64 letters, digits, `.`, `_`, or `-`, starting
    /// with a letter or a digit. Without it, production.
    #[must_use]
    pub fn environment(mut self, environment: impl Into<String>) -> Self {
        self.environment = Some(environment.into());
        self
    }

    /// The release, such as `api@2.3.0`: 1 to 200 characters, without spaces or control
    /// characters.
    #[must_use]
    pub fn release(mut self, release: impl Into<String>) -> Self {
        self.release = Some(release.into());
        self
    }

    /// How long one attempt may take, from connecting to reading the answer. Without it,
    /// 10 seconds.
    #[must_use]
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }
}

impl fmt::Debug for Options {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Options")
            .field("host", &self.host)
            .field("secret_key", &self.secret_key.as_ref().map(|_| "(hidden)"))
            .field("environment", &self.environment)
            .field("release", &self.release)
            .field("timeout", &self.timeout)
            .finish()
    }
}

/// What the instance did with the events that [`track`] sent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct TrackResult {
    /// Stored, including events that a retry sent again and that were stored once.
    pub stored: u64,
    /// Not stored, because they happened more than 24 hours before they arrived.
    pub too_old: u64,
    /// Not stored, because of the instance's plan: above its events of the month or its disk
    /// limit, or after its subscription ended.
    pub ignored: u64,
}

/// Sends 1 to 50 events of signed-in users in one request, and waits for the answer.
///
/// The events show in the project's Users, Retention, and Custom events pages. They are not in
/// Web analytics, which counts visitors: an event from a server has none.
///
/// Every check runs before the request. On a network error, a timeout, or the answers 429 and
/// 503, it sends the same request again, up to 3 attempts in all. It waits as long as the
/// instance's `Retry-After` says, at most 30 seconds, or else 1 second, then 2. The events keep
/// their IDs, so the instance stores each one once.
///
/// It blocks the thread. In async code, call it in `tokio::task::spawn_blocking` or the like.
///
/// # Errors
///
/// A bad event or option returns its error and sends nothing. An answer other than 202 returns
/// [`Error::Http`] with the instance's status, code, and message. When every attempt failed to
/// reach the instance, it returns [`Error::Network`] or [`Error::TimedOut`]. See [`Error`].
///
/// # Examples
///
/// ```no_run
/// use ottertrail::{Event, Options};
///
/// // Reads OTTERTRAIL_HOST and OTTERTRAIL_SECRET_KEY.
/// let result = ottertrail::track(
///     &[Event::new("subscription_started", 42).property("plan", "team")],
///     &Options::new().release("api@2.3.0"),
/// )?;
/// println!("{} stored", result.stored);
/// # Ok::<(), ottertrail::Error>(())
/// ```
pub fn track(events: &[Event], options: &Options) -> Result<TrackResult, Error> {
    let body = batch_json(events, options, now_millis())?;
    let timeout = options.timeout.unwrap_or(DEFAULT_TIMEOUT);
    if timeout.is_zero() {
        return Err(Error::ZeroTimeout);
    }
    let origin = origin(options)?;
    let secret_key = match &options.secret_key {
        Some(secret_key) => secret_key.clone(),
        // A value that is not Unicode cannot be a valid key.
        None => env::var_os(SECRET_KEY_VARIABLE)
            .unwrap_or_default()
            .into_string()
            .map_err(|_| Error::InvalidSecretKey)?,
    };
    check_secret_key(&secret_key)?;
    send(
        &format!("{origin}/api/server-events"),
        &secret_key,
        &body,
        timeout,
    )
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis().try_into().unwrap_or(u64::MAX))
}

/// The request's body, after every check of the events, the environment, and the release.
fn batch_json(events: &[Event], options: &Options, now: u64) -> Result<String, Error> {
    if events.is_empty() || events.len() > MAX_EVENTS {
        return Err(Error::EventCount);
    }
    let mut out = String::from(r#"{"v":1"#);
    if let Some(environment) = &options.environment {
        check_environment(environment)?;
        out.push_str(r#","environment":"#);
        json::write_string(&mut out, environment);
    }
    if let Some(release) = &options.release {
        check_release(release)?;
        out.push_str(r#","release":"#);
        json::write_string(&mut out, release);
    }
    out.push_str(r#","events":["#);
    for (index, event) in events.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        write_event(&mut out, event, now)?;
    }
    out.push_str("]}");
    Ok(out)
}

fn write_event(out: &mut String, event: &Event, now: u64) -> Result<(), Error> {
    check_event_name(&event.name)?;
    let user_id = clean_user_id(&event.user_id)?;
    let id = match &event.id {
        Some(id) if is_uuid(id) => id.clone(),
        Some(_) => return Err(Error::EventId),
        None => new_event_id(),
    };
    let occurred_at = match event.occurred_at {
        None => now,
        Some(Moment::Millis(millis)) => millis,
        Some(Moment::Time(time)) => time
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::OccurredAt)?
            .as_millis()
            .try_into()
            .map_err(|_| Error::OccurredAt)?,
    };
    if occurred_at > MAX_OCCURRED_AT {
        return Err(Error::OccurredAt);
    }
    if let Some(path) = &event.path {
        check_path(path)?;
    }
    let properties = properties_json(&event.properties)?;

    out.push_str(r#"{"id":"#);
    json::write_string(out, &id);
    out.push_str(r#","name":"#);
    json::write_string(out, &event.name);
    out.push_str(&format!(r#","occurredAt":{occurred_at},"userId":"#));
    json::write_string(out, user_id);
    if let Some(path) = &event.path {
        out.push_str(r#","path":"#);
        json::write_string(out, path);
    }
    if let Some(properties) = properties {
        out.push_str(r#","properties":"#);
        out.push_str(&properties);
    }
    out.push('}');
    Ok(())
}

fn check_event_name(name: &str) -> Result<(), Error> {
    // The instance counts a name's length in code points.
    let length = name.chars().take(MAX_EVENT_NAME + 1).count();
    if length == 0 || length > MAX_EVENT_NAME || name.chars().any(char::is_control) {
        return Err(Error::EventName);
    }
    if RESERVED_EVENT_NAMES.contains(&name) {
        return Err(Error::ReservedEventName);
    }
    Ok(())
}

/// The length that JavaScript's `.length` gives, which the instance checks for paths and
/// properties.
fn utf16_length(text: &str, most: usize) -> usize {
    text.encode_utf16().take(most + 1).count()
}

fn check_path(path: &str) -> Result<(), Error> {
    let one_slash = path.starts_with('/') && !path.starts_with("//");
    if !one_slash || utf16_length(path, MAX_PATH) > MAX_PATH {
        return Err(Error::Path);
    }
    Ok(())
}

/// The properties as a JSON object, or nothing when there are none.
fn properties_json(properties: &[(String, Value)]) -> Result<Option<String>, Error> {
    if properties.is_empty() {
        return Ok(None);
    }
    if properties.len() > MAX_PROPERTIES {
        return Err(Error::TooManyProperties);
    }
    let mut out = String::from("{");
    for (index, (name, Value(value))) in properties.iter().enumerate() {
        let length = utf16_length(name, MAX_PROPERTY_NAME);
        // PostgreSQL takes no NUL.
        if length == 0 || length > MAX_PROPERTY_NAME || name.contains('\0') {
            return Err(Error::PropertyName);
        }
        if index > 0 {
            out.push(',');
        }
        json::write_string(&mut out, name);
        out.push(':');
        match value {
            Inner::Null => out.push_str("null"),
            Inner::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
            Inner::Integer(value) => out.push_str(&value.to_string()),
            // Rust writes no exponent, so its text is never shorter than JavaScript's, and the
            // limit in bytes below never lets through what the instance refuses.
            Inner::Float(value) if value.is_finite() => out.push_str(&value.to_string()),
            Inner::Float(_) => return Err(Error::PropertyValue),
            Inner::Text(text) => {
                if utf16_length(text, MAX_PROPERTY_TEXT) > MAX_PROPERTY_TEXT || text.contains('\0')
                {
                    return Err(Error::PropertyValue);
                }
                json::write_string(&mut out, text);
            }
        }
    }
    out.push('}');
    if out.len() > MAX_PROPERTIES_BYTES {
        return Err(Error::PropertiesSize);
    }
    Ok(Some(out))
}

fn check_environment(environment: &str) -> Result<(), Error> {
    let valid = environment.len() <= MAX_ENVIRONMENT
        && environment
            .bytes()
            .next()
            .is_some_and(|first| first.is_ascii_alphanumeric())
        && environment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'));
    if valid {
        Ok(())
    } else {
        Err(Error::Environment)
    }
}

fn check_release(release: &str) -> Result<(), Error> {
    // As the tracker's `data-release`, in code points.
    let length = release.chars().take(MAX_RELEASE + 1).count();
    let valid = length > 0
        && length <= MAX_RELEASE
        && !release
            .chars()
            .any(|c| c.is_control() || is_javascript_whitespace(c));
    if valid { Ok(()) } else { Err(Error::Release) }
}

fn is_uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

/// A random UUID v4.
///
/// The standard library has no random numbers on Rust 1.88. `RandomState` takes its keys from the
/// system's random source, once a thread, and changes them for each new one. An event's ID only
/// has to be unique, not secret, so this is enough, and needs no dependency.
fn new_event_id() -> String {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let half = |which: u8| {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u64(count);
        hasher.write_u128(nanos);
        hasher.write_u8(which);
        hasher.finish().to_le_bytes()
    };
    let mut bytes = [0_u8; 16];
    bytes[..8].copy_from_slice(&half(0));
    bytes[8..].copy_from_slice(&half(1));
    bytes[6] = (bytes[6] & 0x0f) | 0x40; // version 4
    bytes[8] = (bytes[8] & 0x3f) | 0x80; // the RFC 9562 variant
    let hex = crate::to_hex(&bytes);
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

/// The instance's origin, from the option or `OTTERTRAIL_HOST`, such as `https://name.ottertrail.app`.
fn origin(options: &Options) -> Result<String, Error> {
    let host = match &options.host {
        Some(host) => host.clone(),
        None => env::var_os(HOST_VARIABLE)
            .unwrap_or_default()
            .into_string()
            .map_err(|_| Error::InvalidHost)?,
    };
    if host.is_empty() {
        return Err(Error::MissingHost);
    }
    parse_origin(&host).ok_or(Error::InvalidHost)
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

/// Sends the body, with retries, and reads the answer.
fn send(url: &str, secret_key: &str, body: &str, timeout: Duration) -> Result<TrackResult, Error> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        // Every status is read here, as an answer of the instance.
        .http_status_as_error(false)
        // The instance never redirects. A redirect is answered with an error, not followed.
        .max_redirects(0)
        .user_agent(concat!("ottertrail-rust/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let authorization = format!("Bearer {secret_key}");
    let mut attempt = 1;
    loop {
        let failure = match attempt_once(&agent, url, &authorization, body) {
            Attempt::Done(result) => return result,
            Attempt::Retry(failure) => failure,
        };
        if attempt == ATTEMPTS {
            return Err(failure.error);
        }
        let wait = failure.retry_after.unwrap_or(BACKOFF[attempt - 1]);
        thread::sleep(wait);
        attempt += 1;
    }
}

enum Attempt {
    Done(Result<TrackResult, Error>),
    Retry(Failure),
}

struct Failure {
    error: Error,
    retry_after: Option<Duration>,
}

fn attempt_once(agent: &ureq::Agent, url: &str, authorization: &str, body: &str) -> Attempt {
    let response = agent
        .post(url)
        .header("Authorization", authorization)
        .content_type("application/json")
        .send(body);
    let mut response = match response {
        Ok(response) => response,
        Err(error) => return Attempt::Retry(network_failure(error)),
    };
    let status = response.status().as_u16();
    let retry_after = response
        .headers()
        .get("retry-after")
        .and_then(|value| value.to_str().ok())
        .and_then(retry_after);
    let text = response
        .body_mut()
        .with_config()
        .limit(MAX_ANSWER_BYTES)
        .read_to_string();
    let text = match text {
        Ok(text) => text,
        // A 202 whose body did not arrive is sent again: the events keep their IDs.
        Err(error) if status == 202 => return Attempt::Retry(network_failure(error)),
        // An error without its body is still the instance's answer.
        Err(_) => String::new(),
    };
    let answer = json::parse(&text);
    if status == 202 {
        return Attempt::Done(counts(answer.as_ref()).ok_or(Error::Http {
            status,
            code: None,
            message: Some("The answer has no counts.".to_owned()),
        }));
    }
    let error = Error::Http {
        status,
        code: member(answer.as_ref(), "error"),
        message: member(answer.as_ref(), "message"),
    };
    if status == 429 || status == 503 {
        Attempt::Retry(Failure { error, retry_after })
    } else {
        Attempt::Done(Err(error))
    }
}

fn network_failure(error: ureq::Error) -> Failure {
    let error = match error {
        ureq::Error::Timeout(_) => Error::TimedOut,
        // ureq's messages name the host, never the request's headers.
        error => Error::Network(error.to_string()),
    };
    Failure {
        error,
        retry_after: None,
    }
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

fn counts(answer: Option<&Json>) -> Option<TrackResult> {
    let Some(Json::Object(members)) = answer else {
        return None;
    };
    let count = |name: &str| match members.get(name) {
        Some(Json::Number(n)) if *n >= 0.0 && n.fract() == 0.0 && *n <= 9e15 => Some(*n as u64),
        _ => None,
    };
    Some(TrackResult {
        stored: count("stored")?,
        too_old: count("tooOld")?,
        ignored: count("ignored")?,
    })
}

fn member(answer: Option<&Json>, name: &str) -> Option<String> {
    match answer {
        Some(Json::Object(members)) => match members.get(name) {
            Some(Json::String(text)) => Some(text.clone()),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_random_uuids_v4() {
        let ids: Vec<String> = (0..1000).map(|_| new_event_id()).collect();
        for id in &ids {
            assert!(is_uuid(id), "{id}");
            assert_eq!(&id[14..15], "4", "{id}");
            assert!(matches!(&id[19..20], "8" | "9" | "a" | "b"), "{id}");
            assert_eq!(id.to_lowercase(), *id);
        }
        let unique: std::collections::HashSet<&String> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len());
    }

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
