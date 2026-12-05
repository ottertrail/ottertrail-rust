//! Tests of the default key, from `OTTERTRAIL_SECRET_KEY`.
//!
//! Changing the environment while other tests run is unsafe, so each test runs again in a child
//! process, with the environment that it needs.

use std::env;
use std::ffi::OsStr;
use std::process::Command;

use ottertrail::{Error, sign_user_id, sign_user_id_with_key};

const VARIABLE: &str = "OTTERTRAIL_SECRET_KEY";
const CHILD: &str = "OTTERTRAIL_TEST_CHILD";
const SIGNATURE_42: &str = "f9ce1dc62773e0138b4971fbc75acaf0986230df854d6e38a0f2758850c4cb87";

// Built from parts, so that secret scanners do not take it for a real key.
fn key() -> String {
    format!("sk_{}", "0123456789abcdef".repeat(4))
}

/// Runs the test `name` again in a child process whose `OTTERTRAIL_SECRET_KEY` is `value`, or is
/// not set. Returns true in the child, which then makes the test's checks, and false in the parent.
fn in_child(name: &str, value: Option<&OsStr>) -> bool {
    if env::var_os(CHILD).is_some() {
        return true;
    }
    let mut command = Command::new(env::current_exe().expect("the path of the test binary"));
    command.args(["--exact", name]).env(CHILD, "1");
    match value {
        Some(value) => command.env(VARIABLE, value),
        None => command.env_remove(VARIABLE),
    };
    let output = command.output().expect("the child process to run");
    let stdout = String::from_utf8_lossy(&output.stdout);
    // A wrong name would run no test, and pass.
    assert!(
        output.status.success() && stdout.contains(" 1 passed;"),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr),
    );
    false
}

#[test]
fn defaults_to_the_environment() {
    if in_child("defaults_to_the_environment", Some(key().as_ref())) {
        assert_eq!(sign_user_id("42").as_deref(), Ok(SIGNATURE_42));
    }
}

#[test]
fn an_argument_wins_over_the_environment() {
    let other = format!("sk_{}", "f".repeat(64));
    if in_child(
        "an_argument_wins_over_the_environment",
        Some(other.as_ref()),
    ) {
        assert_eq!(
            sign_user_id_with_key("42", &key()).as_deref(),
            Ok(SIGNATURE_42)
        );
        assert_ne!(sign_user_id("42").as_deref(), Ok(SIGNATURE_42));
        // An empty argument is no key: it does not fall back to the environment.
        assert_eq!(
            sign_user_id_with_key("42", ""),
            Err(Error::MissingSecretKey)
        );
    }
}

#[test]
fn says_when_the_variable_is_not_set() {
    if in_child("says_when_the_variable_is_not_set", None) {
        assert_eq!(sign_user_id("42"), Err(Error::MissingSecretKey));
    }
}

#[test]
fn an_empty_variable_is_no_key() {
    if in_child("an_empty_variable_is_no_key", Some("".as_ref())) {
        assert_eq!(sign_user_id("42"), Err(Error::MissingSecretKey));
    }
}

#[test]
fn an_invalid_user_id_is_reported_before_a_missing_key() {
    if in_child("an_invalid_user_id_is_reported_before_a_missing_key", None) {
        assert_eq!(sign_user_id(" "), Err(Error::UserIdLength));
    }
}

#[test]
fn an_invalid_key_from_the_environment_is_not_shown() {
    let invalid = format!("sk_{}", "g".repeat(64));
    if in_child(
        "an_invalid_key_from_the_environment_is_not_shown",
        Some(invalid.as_ref()),
    ) {
        let error = sign_user_id("42").unwrap_err();
        assert_eq!(error, Error::InvalidSecretKey);
        for text in [error.to_string(), format!("{error:?}")] {
            assert!(!text.contains("ggg"), "{text}");
        }
    }
}

#[cfg(unix)]
#[test]
fn a_variable_that_is_not_unicode_is_invalid() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let invalid = OsString::from_vec(b"sk_\xff".to_vec());
    if in_child("a_variable_that_is_not_unicode_is_invalid", Some(&invalid)) {
        assert_eq!(sign_user_id("42"), Err(Error::InvalidSecretKey));
    }
}
