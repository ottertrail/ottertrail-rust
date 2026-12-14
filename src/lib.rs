//! The Rust SDK for [Ottertrail](https://ottertrail.dev), web analytics and error tracking.
//!
//! It does three things on your server:
//!
//! - [`sign_user_id`] signs the ID of a signed-in user, so that Ottertrail can trust that the ID
//!   came from you. Put the signature in the page beside the ID: in `data-user-signature` on the
//!   tracker's script tag, or as the second argument of `ottertrail.identify(id, signature)`.
//! - [`track`] sends events of signed-in users from your server, such as a payment.
//! - [`api::Client`] reads and changes the instance's data through its API v1, with a person's
//!   API key.
//!
//! ```
//! # let secret_key = format!("sk_{}", "0123456789abcdef".repeat(4));
//! let signature = ottertrail::sign_user_id_with_key("42", &secret_key)?;
//! assert_eq!(
//!     signature,
//!     "f9ce1dc62773e0138b4971fbc75acaf0986230df854d6e38a0f2758850c4cb87",
//! );
//! # Ok::<(), ottertrail::Error>(())
//! ```
//!
//! ```no_run
//! use ottertrail::{Event, Options};
//!
//! // Reads OTTERTRAIL_HOST and OTTERTRAIL_SECRET_KEY.
//! let result = ottertrail::track(
//!     &[Event::new("subscription_started", "42").property("plan", "team")],
//!     &Options::new(),
//! )?;
//! assert_eq!(result.stored, 1);
//! # Ok::<(), ottertrail::Error>(())
//! ```
//!
//! Anyone who has the secret key can send events with any user ID. Use it only in server code,
//! and never send it to a browser. The public key (`pk_...`) is the one that goes in the page.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod api;
mod http;
mod track;

use std::env;
use std::fmt;

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

pub use track::{Event, Options, RESERVED_EVENT_NAMES, TrackResult, Value, track};

/// The JSON crate of the answers of [`api::Client`], so that callers can use the same version.
pub use serde_json;

/// The environment variable that [`sign_user_id`] and [`track`] read the secret key from.
const SECRET_KEY_VARIABLE: &str = "OTTERTRAIL_SECRET_KEY";

/// The most UTF-16 code units in a user ID: JavaScript's `.length`, which the tracker checks.
const MAX_USER_ID: usize = 200;

/// Signs the ID of a signed-in user with the secret key in `OTTERTRAIL_SECRET_KEY`.
///
/// It reads the variable on each call. To pass the key yourself, use [`sign_user_id_with_key`].
///
/// Returns the HMAC-SHA256 of the trimmed ID, keyed with the project's secret key, as 64
/// lower-case hex characters. The ID is cleaned as the tracker cleans it:
///
/// - It is trimmed with JavaScript's `String.prototype.trim()` rule. That rule removes U+FEFF and
///   keeps U+0085, unlike [`str::trim`].
/// - After trimming, it must be 1 to 200 UTF-16 code units long: a character above U+FFFF, such as
///   an emoji, counts as 2.
/// - It must not contain a control character (Unicode category Cc).
///
/// To sign an integer ID, pass its decimal text: `user.id.to_string()`.
///
/// # Errors
///
/// An invalid user ID is reported before a missing or invalid key. See [`Error`].
///
/// # Examples
///
/// ```no_run
/// let signature = ottertrail::sign_user_id("42")?;
/// # Ok::<(), ottertrail::Error>(())
/// ```
pub fn sign_user_id(user_id: &str) -> Result<String, Error> {
    let id = clean_user_id(user_id)?;
    let secret_key = env::var_os(SECRET_KEY_VARIABLE).unwrap_or_default();
    // A value that is not Unicode cannot be a valid key.
    let secret_key = secret_key.to_str().ok_or(Error::InvalidSecretKey)?;
    sign(id, secret_key)
}

/// Signs the ID of a signed-in user with the given secret key.
///
/// The same as [`sign_user_id`], but with the key as an argument. It never reads
/// `OTTERTRAIL_SECRET_KEY`.
///
/// # Errors
///
/// An invalid user ID is reported before a missing or invalid key. See [`Error`].
///
/// # Examples
///
/// ```
/// # let secret_key = format!("sk_{}", "0123456789abcdef".repeat(4));
/// // Trimmed first, as the tracker trims it.
/// let signature = ottertrail::sign_user_id_with_key("  42 ", &secret_key)?;
/// assert_eq!(signature, ottertrail::sign_user_id_with_key("42", &secret_key)?);
///
/// let error = ottertrail::sign_user_id_with_key("42", "sk_not-a-secret-key").unwrap_err();
/// assert_eq!(error, ottertrail::Error::InvalidSecretKey);
/// # Ok::<(), ottertrail::Error>(())
/// ```
pub fn sign_user_id_with_key(user_id: &str, secret_key: &str) -> Result<String, Error> {
    let id = clean_user_id(user_id)?;
    sign(id, secret_key)
}

/// Why a user ID could not be signed, or events could not be sent.
///
/// No variant holds the secret key, so neither the message nor the debug output can show it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Error {
    /// The user ID is empty, or longer than 200 UTF-16 code units, after trimming.
    UserIdLength,
    /// The user ID has a control character (Unicode category Cc), such as a line break.
    UserIdControlCharacter,
    /// There is no secret key: the argument or option is empty, or `OTTERTRAIL_SECRET_KEY` is not
    /// set or is empty.
    MissingSecretKey,
    /// The secret key is not `sk_` followed by 64 lower-case hex characters.
    InvalidSecretKey,
    /// [`track`] got no events, or more than 50.
    EventCount,
    /// An event's name is empty, longer than 200 characters, or has a control character.
    EventName,
    /// An event's name is one of the tracker's own: see [`RESERVED_EVENT_NAMES`].
    ReservedEventName,
    /// An event's ID is not a UUID.
    EventId,
    /// An event's time is before 1970, or later than the instance can store.
    OccurredAt,
    /// An event's path does not start with exactly one `/`, or is longer than 2,048 UTF-16 code
    /// units.
    Path,
    /// An event has more than 30 properties.
    TooManyProperties,
    /// A property's name is empty, longer than 100 UTF-16 code units, or has a NUL character.
    PropertyName,
    /// A property's text is longer than 500 UTF-16 code units or has a NUL character, or its
    /// number is not finite.
    PropertyValue,
    /// An event's properties are more than 8 KB as JSON.
    PropertiesSize,
    /// The environment is not 1 to 64 letters, digits, `.`, `_`, or `-`, starting with a letter
    /// or a digit.
    Environment,
    /// The release is empty, longer than 200 characters, or has a space or a control character.
    Release,
    /// The timeout is zero.
    ZeroTimeout,
    /// There is no instance address: the option is empty, or `OTTERTRAIL_HOST` is not set or is
    /// empty.
    MissingHost,
    /// The instance address is not an https origin, or an http one for `localhost`, `127.0.0.1`,
    /// or `[::1]`.
    InvalidHost,
    /// The instance answered with a status other than 202, and did not store the events. After
    /// 429 and 503, this is the answer to the last of 3 attempts.
    Http {
        /// The HTTP status, such as 401.
        status: u16,
        /// The instance's code for the error, such as `unknown_key`, when the answer has one.
        code: Option<String>,
        /// The instance's message, when the answer has one.
        message: Option<String>,
    },
    /// The last of 3 attempts could not reach the instance, or lost the connection. It holds the
    /// cause, as text.
    Network(String),
    /// The last of 3 attempts took longer than the timeout.
    TimedOut,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::UserIdLength => {
                "Ottertrail: the user ID must be 1 to 200 characters after trimming"
            }
            Self::UserIdControlCharacter => {
                "Ottertrail: the user ID must not contain control characters"
            }
            Self::MissingSecretKey => {
                "Ottertrail: no secret key; pass it, or set OTTERTRAIL_SECRET_KEY"
            }
            Self::InvalidSecretKey => {
                "Ottertrail: the secret key is not valid; use the project's secret key: sk_ followed by 64 lower-case hex characters"
            }
            Self::EventCount => "Ottertrail: track() sends 1 to 50 events at a time",
            Self::EventName => {
                "Ottertrail: an event's name must be 1 to 200 characters, without control characters"
            }
            Self::ReservedEventName => {
                "Ottertrail: an event's name must not be one of the tracker's: pageview, engagement, experiment, error, outbound_link, file_download, not_found, vitals"
            }
            Self::EventId => {
                "Ottertrail: an event's ID must be a UUID, such as 9b2c1f5e-8d4a-4c3b-a1e2-7f6d5c4b3a29"
            }
            Self::OccurredAt => {
                "Ottertrail: an event's time must be after 1 January 1970 and before the year 275760"
            }
            Self::Path => {
                "Ottertrail: an event's path must start with one /, such as /checkout, and have at most 2,048 characters"
            }
            Self::TooManyProperties => "Ottertrail: an event can have at most 30 properties",
            Self::PropertyName => {
                "Ottertrail: a property's name must be 1 to 100 characters, without NUL characters"
            }
            Self::PropertyValue => {
                "Ottertrail: a property's value must be text of at most 500 characters without NUL characters, a finite number, a boolean, or null"
            }
            Self::PropertiesSize => {
                "Ottertrail: an event's properties must be at most 8 KB as JSON"
            }
            Self::Environment => {
                "Ottertrail: the environment must be 1 to 64 letters, digits, dots, underscores, or hyphens, starting with a letter or a digit"
            }
            Self::Release => {
                "Ottertrail: the release must be 1 to 200 characters, without spaces or control characters"
            }
            Self::ZeroTimeout => "Ottertrail: the timeout must be more than zero",
            Self::MissingHost => {
                "Ottertrail: no instance address; pass it, or set OTTERTRAIL_HOST to the address where the instance's dashboard opens, such as https://name.ottertrail.app"
            }
            Self::InvalidHost => {
                "Ottertrail: the instance address must be https://, or http:// for localhost, with no path, such as https://name.ottertrail.app"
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
            Self::Network(cause) => {
                return write!(
                    f,
                    "Ottertrail: the instance could not be reached after 3 attempts: {cause}"
                );
            }
            Self::TimedOut => "Ottertrail: the instance did not answer in time, after 3 attempts",
        };
        f.write_str(message)
    }
}

impl std::error::Error for Error {}

pub(crate) fn clean_user_id(user_id: &str) -> Result<&str, Error> {
    // The tracker trims the ID before it sends it, so the trimmed text is what the instance checks.
    let id = user_id.trim_matches(is_javascript_whitespace);
    let length = id.encode_utf16().take(MAX_USER_ID + 1).count();
    if length == 0 || length > MAX_USER_ID {
        return Err(Error::UserIdLength);
    }
    // A Rust string cannot hold a surrogate, which the tracker also refuses.
    if id.chars().any(char::is_control) {
        return Err(Error::UserIdControlCharacter);
    }
    Ok(id)
}

/// What JavaScript's `String.prototype.trim()` removes: its WhiteSpace and LineTerminator.
pub(crate) fn is_javascript_whitespace(c: char) -> bool {
    matches!(
        c,
        '\u{9}'..='\u{D}'
            | '\u{20}'
            | '\u{A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

fn sign(id: &str, secret_key: &str) -> Result<String, Error> {
    check_secret_key(secret_key)?;
    let mut mac = Hmac::<Sha256>::new_from_slice(secret_key.as_bytes())
        .expect("HMAC takes a key of any length");
    mac.update(id.as_bytes());
    Ok(to_hex(&mac.finalize().into_bytes()))
}

// The errors never include the value: it is a secret.
pub(crate) fn check_secret_key(secret_key: &str) -> Result<(), Error> {
    if secret_key.is_empty() {
        return Err(Error::MissingSecretKey);
    }
    let valid = secret_key.strip_prefix("sk_").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    });
    if valid {
        Ok(())
    } else {
        Err(Error::InvalidSecretKey)
    }
}

fn to_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        text.push(char::from(DIGITS[usize::from(byte >> 4)]));
        text.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    text
}
