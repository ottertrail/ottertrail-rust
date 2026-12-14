//! Tests of the defaults from the environment: the keys from `OTTERTRAIL_SECRET_KEY` and
//! `OTTERTRAIL_API_KEY`, and the instance's address from `OTTERTRAIL_HOST`.
//!
//! Changing the environment while other tests run is unsafe, so each test runs again in a child
//! process, with the environment that it needs.

mod common;

use std::env;
use std::ffi::OsStr;
use std::process::Command;

use common::{Answer, Server, key};
use ottertrail::{Error, Event, Options, sign_user_id, sign_user_id_with_key, track};

const VARIABLE: &str = "OTTERTRAIL_SECRET_KEY";
const HOST: &str = "OTTERTRAIL_HOST";
const CHILD: &str = "OTTERTRAIL_TEST_CHILD";
const SIGNATURE_42: &str = "f9ce1dc62773e0138b4971fbc75acaf0986230df854d6e38a0f2758850c4cb87";

/// Runs the test `name` again in a child process whose `OTTERTRAIL_SECRET_KEY` is `value`, or is
/// not set. Returns true in the child, which then makes the test's checks, and false in the parent.
fn in_child(name: &str, value: Option<&OsStr>) -> bool {
    in_child_with(name, &[(VARIABLE, value), (HOST, None)])
}

/// The same, with each variable set to its value, or not set.
fn in_child_with(name: &str, variables: &[(&str, Option<&OsStr>)]) -> bool {
    if env::var_os(CHILD).is_some() {
        return true;
    }
    let mut command = Command::new(env::current_exe().expect("the path of the test binary"));
    command.args(["--exact", name]).env(CHILD, "1");
    for (variable, value) in variables {
        match value {
            Some(value) => command.env(variable, value),
            None => command.env_remove(variable),
        };
    }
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

mod track {
    use super::*;

    fn event() -> Event {
        Event::new("subscription_started", "42")
    }

    fn some(text: &str) -> Option<&OsStr> {
        Some(text.as_ref())
    }

    #[test]
    fn reads_the_host_and_the_key_from_the_environment() {
        let name = "track::reads_the_host_and_the_key_from_the_environment";
        if env::var_os(CHILD).is_some() {
            assert_eq!(track(&[event()], &Options::new()).unwrap().stored, 1);
            return;
        }
        let server = Server::start(vec![Answer::stored(1)]);
        let host = format!("{}/", server.origin);
        in_child_with(name, &[(VARIABLE, some(&key())), (HOST, some(&host))]);
        let requests = server.finish();
        assert_eq!(
            requests[0].headers["authorization"],
            format!("Bearer {}", key())
        );
    }

    #[test]
    fn options_win_over_the_environment() {
        let name = "track::options_win_over_the_environment";
        if env::var_os(CHILD).is_some() {
            let origin = env::var("TEST_ORIGIN").unwrap();
            let options = Options::new().host(origin).secret_key(key());
            assert_eq!(track(&[event()], &options).unwrap().stored, 1);
            // An empty option is no value: it does not fall back to the environment.
            let empty = Options::new().host("");
            assert_eq!(track(&[event()], &empty), Err(Error::MissingHost));
            let empty = Options::new().secret_key("");
            assert_eq!(track(&[event()], &empty), Err(Error::MissingSecretKey));
            return;
        }
        let server = Server::start(vec![Answer::stored(1)]);
        let other_key = format!("sk_{}", "f".repeat(64));
        in_child_with(
            name,
            &[
                (VARIABLE, some(&other_key)),
                (HOST, some("https://other.ottertrail.app")),
                ("TEST_ORIGIN", some(&server.origin)),
            ],
        );
        let requests = server.finish();
        assert_eq!(
            requests[0].headers["authorization"],
            format!("Bearer {}", key())
        );
    }

    #[test]
    fn says_when_the_host_is_not_set() {
        let name = "track::says_when_the_host_is_not_set";
        if in_child_with(name, &[(VARIABLE, some(&key())), (HOST, None)]) {
            assert_eq!(track(&[event()], &Options::new()), Err(Error::MissingHost));
        }
    }

    #[test]
    fn an_empty_host_variable_is_no_host() {
        let name = "track::an_empty_host_variable_is_no_host";
        if in_child_with(name, &[(VARIABLE, some(&key())), (HOST, some(""))]) {
            assert_eq!(track(&[event()], &Options::new()), Err(Error::MissingHost));
        }
    }

    #[test]
    fn refuses_an_invalid_host_from_the_environment() {
        let name = "track::refuses_an_invalid_host_from_the_environment";
        let host = some("http://name.ottertrail.app");
        if in_child_with(name, &[(VARIABLE, some(&key())), (HOST, host)]) {
            assert_eq!(track(&[event()], &Options::new()), Err(Error::InvalidHost));
        }
    }

    #[test]
    fn says_when_the_key_is_not_set() {
        let name = "track::says_when_the_key_is_not_set";
        let host = some("https://name.ottertrail.app");
        if in_child_with(name, &[(VARIABLE, None), (HOST, host)]) {
            assert_eq!(
                track(&[event()], &Options::new()),
                Err(Error::MissingSecretKey)
            );
        }
    }

    #[test]
    fn an_invalid_key_from_the_environment_is_not_shown() {
        let name = "track::an_invalid_key_from_the_environment_is_not_shown";
        let invalid = format!("sk_{}", "g".repeat(64));
        let host = some("https://name.ottertrail.app");
        if in_child_with(name, &[(VARIABLE, some(&invalid)), (HOST, host)]) {
            let error = track(&[event()], &Options::new()).unwrap_err();
            assert_eq!(error, Error::InvalidSecretKey);
            for text in [error.to_string(), format!("{error:?}")] {
                assert!(!text.contains("ggg"), "{text}");
            }
        }
    }
}

mod api {
    use super::*;
    use ottertrail::api::{Client, Error};

    const API_KEY: &str = "OTTERTRAIL_API_KEY";

    fn api_key() -> String {
        format!("otk_{}", "0123456789abcdef".repeat(4))
    }

    fn some(text: &str) -> Option<&OsStr> {
        Some(text.as_ref())
    }

    #[test]
    fn reads_the_host_and_the_key_from_the_environment() {
        let name = "api::reads_the_host_and_the_key_from_the_environment";
        if env::var_os(CHILD).is_some() {
            let answer = Client::new().unwrap().list_projects().unwrap();
            assert_eq!(answer["projects"], serde_json::json!([]));
            return;
        }
        let server = Server::start(vec![Answer::json(200, r#"{"projects":[]}"#)]);
        let host = format!("{}/", server.origin);
        in_child_with(name, &[(API_KEY, some(&api_key())), (HOST, some(&host))]);
        let requests = server.finish();
        assert_eq!(requests[0].target, "/api/v1/projects");
        assert_eq!(
            requests[0].headers["authorization"],
            format!("Bearer {}", api_key())
        );
    }

    #[test]
    fn settings_win_over_the_environment() {
        let name = "api::settings_win_over_the_environment";
        if env::var_os(CHILD).is_some() {
            let origin = env::var("TEST_ORIGIN").unwrap();
            let client = Client::builder()
                .host(origin)
                .api_key(api_key())
                .build()
                .unwrap();
            client.list_projects().unwrap();
            // An empty setting is no value: it does not fall back to the environment.
            let empty = Client::builder().host("").build();
            assert_eq!(empty.unwrap_err(), Error::MissingHost);
            let empty = Client::builder().api_key("").build();
            assert_eq!(empty.unwrap_err(), Error::MissingApiKey);
            return;
        }
        let server = Server::start(vec![Answer::json(200, "{}")]);
        let other_key = format!("otk_{}", "f".repeat(64));
        in_child_with(
            name,
            &[
                (API_KEY, some(&other_key)),
                (HOST, some("https://other.ottertrail.app")),
                ("TEST_ORIGIN", some(&server.origin)),
            ],
        );
        let requests = server.finish();
        assert_eq!(
            requests[0].headers["authorization"],
            format!("Bearer {}", api_key())
        );
    }

    #[test]
    fn says_when_the_key_is_not_set() {
        let name = "api::says_when_the_key_is_not_set";
        let host = some("https://name.ottertrail.app");
        if in_child_with(name, &[(API_KEY, None), (HOST, host)]) {
            assert_eq!(Client::new().unwrap_err(), Error::MissingApiKey);
        }
    }

    #[test]
    fn says_when_the_host_is_not_set() {
        let name = "api::says_when_the_host_is_not_set";
        if in_child_with(name, &[(API_KEY, some(&api_key())), (HOST, some(""))]) {
            assert_eq!(Client::new().unwrap_err(), Error::MissingHost);
        }
    }

    #[test]
    fn refuses_an_invalid_host_from_the_environment() {
        let name = "api::refuses_an_invalid_host_from_the_environment";
        let host = some("http://name.ottertrail.app");
        if in_child_with(name, &[(API_KEY, some(&api_key())), (HOST, host)]) {
            assert_eq!(Client::new().unwrap_err(), Error::InvalidHost);
        }
    }

    #[test]
    fn an_invalid_key_from_the_environment_is_not_shown() {
        let name = "api::an_invalid_key_from_the_environment_is_not_shown";
        let invalid = format!("otk_{}", "g".repeat(64));
        let host = some("https://name.ottertrail.app");
        if in_child_with(name, &[(API_KEY, some(&invalid)), (HOST, host)]) {
            let error = Client::new().unwrap_err();
            assert_eq!(error, Error::InvalidApiKey);
            for text in [error.to_string(), format!("{error:?}")] {
                assert!(!text.contains("ggg"), "{text}");
            }
        }
    }
}
