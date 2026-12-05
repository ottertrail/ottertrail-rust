//! `track()`: events of signed-in users, sent from a site's server with the project's secret key.

use std::env;
use std::fmt;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize, Serializer};
use uuid::Uuid;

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
    if let Some(environment) = &options.environment {
        check_environment(environment)?;
    }
    if let Some(release) = &options.release {
        check_release(release)?;
    }
    let batch = Batch {
        v: 1,
        environment: options.environment.as_deref(),
        release: options.release.as_deref(),
        events: events
            .iter()
            .map(|event| sent_event(event, now))
            .collect::<Result<_, _>>()?,
    };
    Ok(serde_json::to_string(&batch).expect("a batch has only text, finite numbers, and maps"))
}

/// The body of `POST /api/server-events`.
#[derive(Serialize)]
struct Batch<'a> {
    v: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    environment: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    release: Option<&'a str>,
    events: Vec<SentEvent<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SentEvent<'a> {
    id: String,
    name: &'a str,
    occurred_at: u64,
    user_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<&'a str>,
    #[serde(skip_serializing_if = "Properties::is_empty")]
    properties: Properties<'a>,
}

/// An event's properties, as a JSON object, in the order they were set.
struct Properties<'a>(&'a [(String, Value)]);

impl Properties<'_> {
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Serialize for Properties<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(
            self.0
                .iter()
                .map(|(name, Value(value))| (name, PropertyValue(value))),
        )
    }
}

/// Keeps serde out of the public API: [`Value`] does not implement `Serialize`.
struct PropertyValue<'a>(&'a Inner);

impl Serialize for PropertyValue<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            Inner::Null => serializer.serialize_unit(),
            Inner::Bool(value) => serializer.serialize_bool(*value),
            Inner::Integer(value) => serializer.serialize_i128(*value),
            Inner::Float(value) => serializer.serialize_f64(*value),
            Inner::Text(text) => serializer.serialize_str(text),
        }
    }
}

fn sent_event(event: &Event, now: u64) -> Result<SentEvent<'_>, Error> {
    check_event_name(&event.name)?;
    let user_id = clean_user_id(&event.user_id)?;
    let id = match &event.id {
        Some(id) if is_uuid(id) => id.clone(),
        Some(_) => return Err(Error::EventId),
        None => Uuid::new_v4().to_string(),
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
    check_properties(&event.properties)?;
    Ok(SentEvent {
        id,
        name: &event.name,
        occurred_at,
        user_id,
        path: event.path.as_deref(),
        properties: Properties(&event.properties),
    })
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

fn check_properties(properties: &[(String, Value)]) -> Result<(), Error> {
    if properties.len() > MAX_PROPERTIES {
        return Err(Error::TooManyProperties);
    }
    for (name, Value(value)) in properties {
        let length = utf16_length(name, MAX_PROPERTY_NAME);
        // PostgreSQL takes no NUL.
        if length == 0 || length > MAX_PROPERTY_NAME || name.contains('\0') {
            return Err(Error::PropertyName);
        }
        let valid = match value {
            Inner::Float(value) => value.is_finite(),
            Inner::Text(text) => {
                utf16_length(text, MAX_PROPERTY_TEXT) <= MAX_PROPERTY_TEXT && !text.contains('\0')
            }
            Inner::Null | Inner::Bool(_) | Inner::Integer(_) => true,
        };
        if !valid {
            return Err(Error::PropertyValue);
        }
    }
    if properties_size(properties) > MAX_PROPERTIES_BYTES {
        return Err(Error::PropertiesSize);
    }
    Ok(())
}

/// The bytes of finite properties as the instance measures them: as JSON.stringify() writes the
/// object that it reads, `{"name":value,...}`.
fn properties_size(properties: &[(String, Value)]) -> usize {
    let mut size = 2 + properties.len().saturating_sub(1);
    for (name, Value(value)) in properties {
        size += json_string_size(name) + 1;
        size += match value {
            Inner::Null => 4,
            Inner::Bool(true) => 4,
            Inner::Bool(false) => 5,
            // JavaScript reads every number as an f64, and writes it again from that.
            Inner::Integer(value) => javascript_number_size(*value as f64),
            Inner::Float(value) => javascript_number_size(*value),
            Inner::Text(text) => json_string_size(text),
        };
    }
    size
}

/// The bytes of a string in JSON. serde_json escapes as JSON.stringify() does: `"`, `\`, and the
/// controls below U+0020, with the same short escapes and lower-case `\u00xx`.
fn json_string_size(text: &str) -> usize {
    serde_json::to_string(text)
        .expect("a str is always JSON")
        .len()
}

/// The length of JavaScript's text of a finite number, which JSON.stringify() writes. It differs
/// from serde_json's: JavaScript writes 1e20 as 100000000000000000000, not 1e+20, and 1.0 as 1.
fn javascript_number_size(value: f64) -> usize {
    // -0 is written as 0.
    if value == 0.0 {
        return 1;
    }
    // Rust's shortest digits that read back as the same f64, as JavaScript's: d[.ddd]e<exponent>.
    let text = format!("{:e}", value.abs());
    let (mantissa, exponent) = text.split_once('e').expect("{:e} writes an exponent");
    let digits = i64::try_from(mantissa.len() - usize::from(mantissa.contains('.')))
        .expect("an f64 has at most 17 digits");
    // The value is 0.ddd times 10 to the power n, as ECMAScript's Number::toString names it.
    let n = exponent
        .parse::<i64>()
        .expect("{:e} writes a whole exponent")
        + 1;
    let size = if digits <= n && n <= 21 {
        n // ddd000
    } else if 0 < n && n <= 21 {
        digits + 1 // dd.d
    } else if -6 < n && n <= 0 {
        2 - n + digits // 0.000ddd
    } else {
        // d.ddde+x or de-x
        let exponent_digits = i64::try_from((n - 1).unsigned_abs().to_string().len())
            .expect("an exponent has at most 3 digits");
        digits + i64::from(digits > 1) + 2 + exponent_digits
    };
    usize::try_from(size).expect("a size is positive") + usize::from(value < 0.0)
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
    if status == 202 {
        let result = match serde_json::from_str::<Counts>(&text) {
            Ok(counts) => Ok(TrackResult {
                stored: counts.stored,
                too_old: counts.too_old,
                ignored: counts.ignored,
            }),
            Err(_) => Err(Error::Http {
                status,
                code: None,
                message: Some("The answer has no counts.".to_owned()),
            }),
        };
        return Attempt::Done(result);
    }
    // A proxy's page, or a body that did not arrive, is an error without a code or a message.
    let problem = serde_json::from_str::<Problem>(&text).unwrap_or_default();
    let error = Error::Http {
        status,
        code: problem.error,
        message: problem.message,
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

/// The answer 202.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Counts {
    stored: u64,
    too_old: u64,
    ignored: u64,
}

/// The body of every other answer of the instance.
#[derive(Deserialize, Default)]
struct Problem {
    error: Option<String>,
    message: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_random_uuids_v4() {
        let events = vec![Event::new("e", "42"); 50];
        let mut ids = Vec::new();
        for _ in 0..20 {
            let body = batch_json(&events, &Options::new(), 0).unwrap();
            let batch: serde_json::Value = serde_json::from_str(&body).unwrap();
            for event in batch["events"].as_array().unwrap() {
                ids.push(event["id"].as_str().unwrap().to_owned());
            }
        }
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

    #[test]
    fn serde_json_escapes_strings_as_javascript_does() {
        // What JSON.stringify() writes for each, from Node.js.
        for (text, javascript) in [
            ("plain", r#""plain""#),
            ("a\"b\\c/d", r#""a\"b\\c/d""#),
            ("\u{8}\u{C}\n\r\t\u{0}\u{1F}", r#""\b\f\n\r\t\u0000\u001f""#),
            // Only the controls below U+0020 are escaped.
            (
                "\u{7F}\u{85}\u{2028}\u{2029}é🦦",
                "\"\u{7F}\u{85}\u{2028}\u{2029}é🦦\"",
            ),
        ] {
            assert_eq!(serde_json::to_string(text).unwrap(), javascript, "{text:?}");
            assert_eq!(json_string_size(text), javascript.len(), "{text:?}");
        }
    }

    #[test]
    fn measures_numbers_as_javascript_writes_them() {
        // What String(number) gives in Node.js, which is what JSON.stringify() writes.
        for (value, javascript) in [
            (1.0, "1"),
            (-1.0, "-1"),
            (0.0, "0"),
            (-0.0, "0"),
            (9.5, "9.5"),
            (0.1, "0.1"),
            (-1.5, "-1.5"),
            (123.456, "123.456"),
            (1e16, "10000000000000000"),
            (1e20, "100000000000000000000"),
            (1.5e20, "150000000000000000000"),
            (1e21, "1e+21"),
            (1.5e21, "1.5e+21"),
            (1.5e300, "1.5e+300"),
            (f64::MAX, "1.7976931348623157e+308"),
            (0.000001, "0.000001"),
            (0.0000015, "0.0000015"),
            (1e-7, "1e-7"),
            (1.5e-7, "1.5e-7"),
            (-1.5e-7, "-1.5e-7"),
            (5e-324, "5e-324"),
            (u64::MAX as f64, "18446744073709552000"),
            (9_999_999_999_999_999_999_u64 as f64, "10000000000000000000"),
            (9_007_199_254_740_993_i64 as f64, "9007199254740992"),
            (0.1 + 0.2, "0.30000000000000004"),
        ] {
            assert_eq!(javascript_number_size(value), javascript.len(), "{value:e}");
        }
    }

    #[test]
    fn measures_properties_as_the_instance_does() {
        let properties: Vec<(String, Value)> = [
            ("a", Value::from(1e20)),
            ("b", Value::from(1.0)),
            ("c", Value::from(-0.0)),
            ("d", Value::from("é\u{2028}\u{1}\"")),
            ("e", Value::NULL),
            ("f", Value::from(true)),
            ("g", Value::from(false)),
            ("h", Value::from(u64::MAX)),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect();
        // JSON.stringify() of what the instance reads from the body.
        let javascript = concat!(
            r#"{"a":100000000000000000000,"b":1,"c":0,"d":"é"#,
            "\u{2028}",
            r#"\u0001\"","e":null,"f":true,"g":false,"h":18446744073709552000}"#,
        );
        // serde_json writes the numbers otherwise, so its length is not the instance's.
        let sent = serde_json::to_string(&Properties(&properties)).unwrap();
        assert_eq!(
            sent,
            concat!(
                r#"{"a":1e+20,"b":1.0,"c":-0.0,"d":"é"#,
                "\u{2028}",
                r#"\u0001\"","e":null,"f":true,"g":false,"h":18446744073709551615}"#,
            )
        );

        assert_eq!(properties_size(&properties), javascript.len());
    }
}
