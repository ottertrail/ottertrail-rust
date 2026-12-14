//! Tests of the API's client against a local server that plays the instance.

mod common;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use common::{Answer, Server, Silent};
use ottertrail::api::{self, Client, Error};
use serde::{Deserialize, Serialize};
use serde_json::json;

const PROJECT: &str = "0b6a3f1e-2c4d-4e5f-8a9b-0c1d2e3f4a5b";

// Built from parts, so that secret scanners do not take it for a real key.
fn api_key() -> String {
    format!("otk_{}", "0123456789abcdef".repeat(4))
}

fn hex() -> String {
    api_key()[4..].to_owned()
}

fn client(origin: &str) -> Client {
    Client::builder()
        .host(origin)
        .api_key(api_key())
        .build()
        .unwrap()
}

fn ok(body: &str) -> Answer {
    Answer::json(200, body)
}

fn refusal(status: u16, retry_after: &str) -> Answer {
    Answer::Http(
        status,
        vec![("Retry-After", retry_after.to_owned())],
        r#"{"error":"unavailable","message":"Try again."}"#.to_owned(),
    )
}

mod requests {
    use super::*;

    #[test]
    fn sends_the_key_in_the_authorization_header() {
        let server = Server::start(vec![ok(r#"{"projects":[]}"#)]);
        let answer = client(&format!("{}/", server.origin))
            .list_projects()
            .unwrap();
        assert_eq!(answer, json!({ "projects": [] }));
        let request = &server.finish()[0];
        assert_eq!(request.method, "GET");
        assert_eq!(request.target, "/api/v1/projects");
        assert_eq!(
            request.headers["authorization"],
            format!("Bearer {}", api_key())
        );
        assert_eq!(request.headers["accept"], "application/json");
        assert!(
            request.headers["user-agent"].starts_with("ottertrail-rust/"),
            "{:?}",
            request.headers
        );
        assert_eq!(request.body, "");
    }

    #[test]
    fn the_key_is_only_in_the_authorization_header() {
        let server = Server::start(vec![ok("{}")]);
        client(&server.origin)
            .web_analytics(PROJECT, &[("period", "7d")])
            .unwrap();
        let request = &server.finish()[0];
        let others = request
            .head
            .lines()
            .filter(|line| !line.to_ascii_lowercase().starts_with("authorization:"));
        for line in others {
            assert!(!line.contains(&hex()), "{line}");
        }
    }

    #[test]
    fn sends_the_path_and_the_query() {
        let server = Server::start(vec![ok("{}")]);
        client(&server.origin)
            .web_analytics(
                PROJECT,
                &[
                    ("period", "custom"),
                    ("from", "2026-12-01"),
                    ("country", "MY"),
                    ("country", "SG"),
                    ("page.contains", "/products?a=1&b"),
                ],
            )
            .unwrap();
        assert_eq!(
            server.finish()[0].target,
            format!(
                "/api/v1/projects/{PROJECT}/report?period=custom&from=2026-12-01&country=MY&country=SG&page.contains=%2Fproducts%3Fa%3D1%26b"
            )
        );
    }

    #[test]
    fn encodes_path_parameters() {
        let server = Server::start(vec![ok("{}")]);
        client(&server.origin)
            .service(PROJECT, "api/checkout é", &[])
            .unwrap();
        assert_eq!(
            server.finish()[0].target,
            format!("/api/v1/projects/{PROJECT}/services/api%2Fcheckout%20%C3%A9")
        );
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Goal<'a> {
        name: &'a str,
        page_path: &'a str,
    }

    #[test]
    fn sends_a_body_as_json() {
        let server = Server::start(vec![
            Answer::json(201, r#"{"id":"g1"}"#),
            ok(r#"{"id":"g1"}"#),
        ]);
        let client = client(&server.origin);
        let goal = Goal {
            name: "Sign-up",
            page_path: "/welcome",
        };
        assert_eq!(client.create_goal(PROJECT, &goal).unwrap()["id"], "g1");
        client
            .update_goal(PROJECT, "g1", &json!({ "name": "Signed up" }))
            .unwrap();
        let requests = server.finish();
        assert_eq!(requests[0].method, "POST");
        assert_eq!(
            requests[0].target,
            format!("/api/v1/projects/{PROJECT}/goals")
        );
        assert_eq!(requests[0].headers["content-type"], "application/json");
        assert_eq!(
            requests[0].body,
            r#"{"name":"Sign-up","pagePath":"/welcome"}"#
        );
        assert_eq!(requests[1].method, "PUT");
        assert_eq!(requests[1].body, r#"{"name":"Signed up"}"#);
    }

    #[test]
    fn a_body_that_is_not_json_is_not_sent() {
        let silent = Silent::start();
        let mut body = BTreeMap::new();
        body.insert((1, 2), 3);
        let error = client(&silent.origin).create_project(&body).unwrap_err();
        assert!(matches!(error, Error::Body(_)), "{error:?}");
        silent.assert_nothing_came();
    }

    #[test]
    fn an_empty_answer_is_null() {
        let server = Server::start(vec![ok("")]);
        assert_eq!(
            client(&server.origin).list_projects().unwrap(),
            serde_json::Value::Null
        );
        server.finish();
    }
}

mod answers {
    use super::*;

    #[derive(Deserialize, Debug, PartialEq)]
    #[serde(rename_all = "camelCase")]
    struct Project {
        id: String,
        time_zone: String,
    }

    #[derive(Deserialize, Debug, PartialEq)]
    struct Projects {
        projects: Vec<Project>,
    }

    #[test]
    fn fields_that_the_client_does_not_know_are_kept_and_ignored() {
        let server = Server::start(vec![ok(
            r#"{"projects":[{"id":"p1","timeZone":"UTC","added":{"later":[1,2]}}],"more":false}"#,
        )]);
        let answer = client(&server.origin).list_projects().unwrap();
        assert_eq!(answer["projects"][0]["added"]["later"][1], 2);
        let projects: Projects = api::decode(answer).unwrap();
        assert_eq!(
            projects,
            Projects {
                projects: vec![Project {
                    id: "p1".to_owned(),
                    time_zone: "UTC".to_owned(),
                }],
            }
        );
        server.finish();
    }

    #[test]
    fn an_answer_that_does_not_fit_the_type() {
        let error = api::decode::<Projects>(json!({ "projects": "none" })).unwrap_err();
        assert!(matches!(error, Error::Decode(_)), "{error:?}");
        assert!(error.to_string().starts_with("Ottertrail: "), "{error}");
    }
}

mod errors {
    use super::*;

    #[test]
    fn a_refusal_has_its_status_code_and_message() {
        for (status, body, code, message) in [
            (
                403,
                r#"{"error":"read_only","message":"This key can only read."}"#,
                Some("read_only"),
                Some("This key can only read."),
            ),
            (
                401,
                r#"{"error":"invalid_key","message":"Send a valid key.","extra":1}"#,
                Some("invalid_key"),
                Some("Send a valid key."),
            ),
            (404, "", None, None),
            (500, "<html>Bad gateway</html>", None, None),
            (307, "", None, None),
        ] {
            let server = Server::start(vec![Answer::json(status, body)]);
            let error = client(&server.origin).list_projects().unwrap_err();
            assert_eq!(
                error,
                Error::Http {
                    status,
                    code: code.map(str::to_owned),
                    message: message.map(str::to_owned),
                },
                "{status}"
            );
            assert_eq!(server.finish().len(), 1, "{status}");
        }
    }

    #[test]
    fn messages() {
        for (error, message) in [
            (
                Error::Http {
                    status: 403,
                    code: Some("read_only".to_owned()),
                    message: Some("This key can only read.".to_owned()),
                },
                "Ottertrail: the instance answered 403 read_only: This key can only read.",
            ),
            (
                Error::TimedOut { attempts: 1 },
                "Ottertrail: the instance did not answer in time, after 1 attempt",
            ),
            (
                Error::TimedOut { attempts: 3 },
                "Ottertrail: the instance did not answer in time, after 3 attempts",
            ),
            (
                Error::NotJson { status: 200 },
                "Ottertrail: the instance answered 200, and the answer is not JSON",
            ),
        ] {
            assert_eq!(error.to_string(), message);
        }
        for error in [
            Error::MissingApiKey,
            Error::InvalidApiKey,
            Error::MissingHost,
            Error::InvalidHost,
            Error::ZeroTimeout,
            Error::Body("key must be a string".to_owned()),
            Error::Decode("invalid type".to_owned()),
            Error::Network {
                attempts: 3,
                cause: "io: Connection refused".to_owned(),
            },
        ] {
            let message = error.to_string();
            assert!(message.starts_with("Ottertrail: "), "{message}");
            assert!(!message.contains('\u{2014}'), "{message}");
        }
    }

    #[test]
    fn a_2xx_that_is_not_json() {
        let server = Server::start(vec![ok("<html>Welcome</html>")]);
        let error = client(&server.origin).list_projects().unwrap_err();
        assert_eq!(error, Error::NotJson { status: 200 });
        assert_eq!(server.finish().len(), 1);
    }

    #[test]
    fn the_settings_are_checked_before_any_request() {
        let silent = Silent::start();
        let builder = || Client::builder().host(&silent.origin);
        assert_eq!(builder().build().unwrap_err(), Error::MissingApiKey);
        assert_eq!(
            builder().api_key("").build().unwrap_err(),
            Error::MissingApiKey
        );
        let invalid = format!("otk_{}", "g".repeat(64));
        let error = builder().api_key(&invalid).build().unwrap_err();
        assert_eq!(error, Error::InvalidApiKey);
        assert!(!format!("{error}{error:?}").contains("ggg"));
        for key in [
            format!("sk_{}", hex()),
            format!("otk_{}", hex().to_uppercase()),
            format!("otk_{}", &hex()[1..]),
        ] {
            assert_eq!(
                builder().api_key(key).build().unwrap_err(),
                Error::InvalidApiKey
            );
        }
        assert_eq!(
            builder()
                .api_key(api_key())
                .timeout(Duration::ZERO)
                .build()
                .unwrap_err(),
            Error::ZeroTimeout
        );
        for host in [
            "",
            "http://name.ottertrail.app",
            "https://name.ottertrail.app/api",
        ] {
            let error = Client::builder()
                .host(host)
                .api_key(api_key())
                .build()
                .unwrap_err();
            let expected = if host.is_empty() {
                Error::MissingHost
            } else {
                Error::InvalidHost
            };
            assert_eq!(error, expected, "{host}");
        }
        silent.assert_nothing_came();
    }

    #[test]
    fn the_key_is_never_in_debug_output_or_errors() {
        let builder = Client::builder()
            .host("http://localhost:1")
            .api_key(api_key());
        let client = builder.clone().build().unwrap();
        for text in [format!("{builder:?}"), format!("{client:?}")] {
            assert!(!text.contains(&hex()), "{text}");
            assert!(text.contains("(hidden)"), "{text}");
        }
        // A port that nothing listens on: bound, then closed.
        let origin = Silent::start().origin;
        let error = super::client(&origin)
            .create_project(&json!({ "name": "Shop" }))
            .unwrap_err();
        assert!(
            matches!(error, Error::Network { attempts: 1, .. }),
            "{error:?}"
        );
        assert!(!format!("{error}{error:?}").contains(&hex()));
    }
}

mod retries {
    use super::*;

    #[test]
    fn a_get_is_sent_again_after_429_502_503_and_504() {
        let server = Server::start(vec![
            refusal(503, "0"),
            refusal(502, "0"),
            ok(r#"{"projects":[]}"#),
        ]);
        let client = client(&server.origin);
        assert_eq!(client.list_projects().unwrap()["projects"], json!([]));
        assert_eq!(server.finish().len(), 3);

        let server = Server::start(vec![
            refusal(429, "0"),
            refusal(504, "0"),
            refusal(504, "0"),
        ]);
        let error = super::client(&server.origin).list_projects().unwrap_err();
        assert!(
            matches!(error, Error::Http { status: 504, .. }),
            "{error:?}"
        );
        assert_eq!(server.finish().len(), 3);
    }

    #[test]
    fn put_and_patch_are_sent_again() {
        let server = Server::start(vec![
            refusal(503, "0"),
            ok("{}"),
            refusal(502, "0"),
            ok("{}"),
        ]);
        let client = client(&server.origin);
        client
            .update_goal(PROJECT, "g1", &json!({ "name": "A" }))
            .unwrap();
        client
            .rename_project(PROJECT, &json!({ "name": "B" }))
            .unwrap();
        let requests = server.finish();
        let methods: Vec<&str> = requests.iter().map(|r| r.method.as_str()).collect();
        assert_eq!(methods, ["PUT", "PUT", "PATCH", "PATCH"]);
        assert_eq!(requests[0].body, requests[1].body);
    }

    #[test]
    fn a_post_is_sent_again_only_after_429() {
        let server = Server::start(vec![refusal(429, "0"), Answer::json(201, r#"{"id":"p1"}"#)]);
        let answer = client(&server.origin)
            .create_project(&json!({ "name": "Shop" }))
            .unwrap();
        assert_eq!(answer["id"], "p1");
        assert_eq!(server.finish().len(), 2);

        for status in [502, 503, 504] {
            let server = Server::start(vec![refusal(status, "0")]);
            let error = super::client(&server.origin)
                .create_project(&json!({ "name": "Shop" }))
                .unwrap_err();
            assert!(matches!(error, Error::Http { status: s, .. } if s == status));
            assert_eq!(server.finish().len(), 1);
        }
    }

    #[test]
    fn other_refusals_are_not_sent_again() {
        for status in [400, 401, 403, 404, 409, 500] {
            let server = Server::start(vec![refusal(status, "0")]);
            super::client(&server.origin).list_projects().unwrap_err();
            assert_eq!(server.finish().len(), 1, "{status}");
        }
    }

    #[test]
    fn gives_up_after_3_attempts_with_the_last_answer() {
        let server = Server::start(vec![
            refusal(429, "0"),
            refusal(429, "0"),
            Answer::Http(
                429,
                vec![("Retry-After", "0".to_owned())],
                r#"{"error":"too_many_requests","message":"Wait."}"#.to_owned(),
            ),
        ]);
        let error = client(&server.origin)
            .create_project(&json!({}))
            .unwrap_err();
        assert_eq!(
            error,
            Error::Http {
                status: 429,
                code: Some("too_many_requests".to_owned()),
                message: Some("Wait.".to_owned()),
            }
        );
        assert_eq!(server.finish().len(), 3);
    }

    #[test]
    fn waits_as_long_as_retry_after_says() {
        let server = Server::start(vec![refusal(429, "2"), ok("{}")]);
        let start = Instant::now();
        client(&server.origin).list_projects().unwrap();
        let waited = start.elapsed();
        assert!(waited >= Duration::from_secs(2), "{waited:?}");
        assert!(waited < Duration::from_secs(5), "{waited:?}");
        server.finish();
    }

    #[test]
    fn waits_1_then_2_seconds_without_retry_after() {
        let server = Server::start(vec![
            Answer::json(503, r#"{"error":"unavailable","message":"Try again."}"#),
            Answer::json(503, r#"{"error":"unavailable","message":"Try again."}"#),
            ok("{}"),
        ]);
        let start = Instant::now();
        client(&server.origin).list_projects().unwrap();
        let waited = start.elapsed();
        assert!(waited >= Duration::from_secs(3), "{waited:?}");
        assert!(waited < Duration::from_secs(10), "{waited:?}");
        assert_eq!(server.finish().len(), 3);
    }

    #[test]
    fn a_get_is_sent_again_after_a_lost_connection() {
        let server = Server::start(vec![Answer::Close, ok("{}")]);
        client(&server.origin).list_projects().unwrap();
        assert_eq!(server.finish().len(), 2);
    }

    #[test]
    fn a_post_is_not_sent_again_after_a_lost_connection() {
        let server = Server::start(vec![Answer::Close]);
        let error = client(&server.origin)
            .create_project(&json!({ "name": "Shop" }))
            .unwrap_err();
        assert!(
            matches!(error, Error::Network { attempts: 1, .. }),
            "{error:?}"
        );
        assert!(
            error
                .to_string()
                .starts_with("Ottertrail: the instance could not be reached after 1 attempt: "),
            "{error}"
        );
        assert_eq!(server.finish().len(), 1);
    }

    #[test]
    fn a_network_error_after_3_attempts() {
        let origin = Silent::start().origin;
        let error = client(&origin).list_projects().unwrap_err();
        assert!(
            matches!(error, Error::Network { attempts: 3, .. }),
            "{error:?}"
        );
    }
}

mod timeouts {
    use super::*;

    fn late(answer: Answer) -> Answer {
        Answer::Late(Duration::from_millis(600), Box::new(answer))
    }

    fn quick(origin: &str) -> Client {
        Client::builder()
            .host(origin)
            .api_key(api_key())
            .timeout(Duration::from_millis(200))
            .build()
            .unwrap()
    }

    #[test]
    fn a_late_answer_to_a_get_is_asked_for_again() {
        let server = Server::start(vec![late(ok("{}")), ok(r#"{"a":1}"#)]);
        let start = Instant::now();
        assert_eq!(quick(&server.origin).list_projects().unwrap()["a"], 1);
        assert!(start.elapsed() >= Duration::from_millis(1200));
        assert_eq!(server.finish().len(), 2);
    }

    #[test]
    fn a_late_answer_to_a_post_is_an_error() {
        let server = Server::start(vec![late(ok("{}"))]);
        let error = quick(&server.origin)
            .create_project(&json!({ "name": "Shop" }))
            .unwrap_err();
        assert_eq!(error, Error::TimedOut { attempts: 1 });
        assert_eq!(server.finish().len(), 1);
    }

    #[test]
    fn timed_out_after_3_attempts() {
        let server = Server::start(vec![late(ok("{}")), late(ok("{}")), late(ok("{}"))]);
        let error = quick(&server.origin).list_projects().unwrap_err();
        assert_eq!(error, Error::TimedOut { attempts: 3 });
        assert_eq!(server.finish().len(), 3);
    }

    #[test]
    fn the_default_is_10_seconds() {
        let server = Server::start(vec![Answer::Late(
            Duration::from_secs(4),
            Box::new(ok("{}")),
        )]);
        client(&server.origin).list_projects().unwrap();
        assert_eq!(server.finish().len(), 1);
    }
}
