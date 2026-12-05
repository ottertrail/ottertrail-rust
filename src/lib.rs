//! The Rust SDK for [Ottertrail](https://ottertrail.dev), web analytics and error tracking.
//!
//! Version 0.1 signs the ID of a signed-in user on your server, so that Ottertrail can trust that
//! the ID came from you. Put the signature in the page beside the ID: in `data-user-signature` on
//! the tracker's script tag, or as the second argument of `ottertrail.identify(id, signature)`.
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
//! Anyone who has the secret key can send events with any user ID. Use it only in server code,
//! and never send it to a browser. The public key (`pk_...`) is the one that goes in the page.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use std::env;
use std::fmt;

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

/// The environment variable that [`sign_user_id`] reads the secret key from.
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

/// Why a user ID could not be signed.
///
/// No variant holds the secret key, so neither the message nor the debug output can show it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Error {
    /// The user ID is empty, or longer than 200 UTF-16 code units, after trimming.
    UserIdLength,
    /// The user ID has a control character (Unicode category Cc), such as a line break.
    UserIdControlCharacter,
    /// There is no secret key: the argument is empty, or `OTTERTRAIL_SECRET_KEY` is not set or
    /// is empty.
    MissingSecretKey,
    /// The secret key is not `sk_` followed by 64 lower-case hex characters.
    InvalidSecretKey,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UserIdLength => {
                "Ottertrail: the user ID must be 1 to 200 characters after trimming"
            }
            Self::UserIdControlCharacter => {
                "Ottertrail: the user ID must not contain control characters"
            }
            Self::MissingSecretKey => {
                "Ottertrail: no secret key; pass it to sign_user_id_with_key(), or set OTTERTRAIL_SECRET_KEY"
            }
            Self::InvalidSecretKey => {
                "Ottertrail: the secret key is not valid; use the project's secret key: sk_ followed by 64 lower-case hex characters"
            }
        })
    }
}

impl std::error::Error for Error {}

fn clean_user_id(user_id: &str) -> Result<&str, Error> {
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
fn is_javascript_whitespace(c: char) -> bool {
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
fn check_secret_key(secret_key: &str) -> Result<(), Error> {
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
